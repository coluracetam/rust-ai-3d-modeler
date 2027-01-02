//! What the agent is doing, in words for the user at the window.
//!
//! The app only sees tool calls. Between two calls the agent is thinking, as long as it has work
//! in hand; after `QUIET` without a call the window says that instead of guessing. An agent can
//! also say it itself with `report_progress`.
use crate::review::RevisionStatus;
use crate::scene::{Scene, SpatialComment};
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

/// `wait_for_feedback` asks twice a second; without a question for this long nobody is waiting.
const LISTENING: Duration = Duration::from_secs(3);
/// How long the last call is still what the agent "is doing" once it has returned.
const SETTLE: Duration = Duration::from_millis(1500);
/// Agents take a minute or two between calls when they write something long. This is longer.
pub const QUIET: Duration = Duration::from_secs(180);
/// Without a comment or a revision in hand, a pause this long means the agent is done.
const DONE: Duration = Duration::from_secs(60);
/// Work that was left lying this long is no longer worth a warning.
const GONE: Duration = Duration::from_secs(30 * 60);
const MAX_STEPS: usize = 40;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Phase {
    Reading,
    Thinking,
    Building,
    Looking,
    Checking,
    Writing,
}

impl Phase {
    /// One word for the header, the pins and the cards.
    pub fn label(self) -> &'static str {
        match self {
            Self::Reading => "Reading",
            Self::Thinking => "Thinking",
            Self::Building => "Building",
            Self::Looking => "Looking",
            Self::Checking => "Checking",
            Self::Writing => "Writing",
        }
    }
}

/// A tool call that has come in; give it back to `end`.
#[derive(Clone, Debug)]
pub struct Call {
    id: u64,
    phase: Phase,
    text: String,
    /// Selecting and moving the camera are not worth a line of their own.
    minor: bool,
    /// Said with `report_progress`.
    said: bool,
    hands_over: bool,
    prev_note: Option<Option<Note>>,
    prev_focus: Option<Option<u64>>,
}

/// Something the agent did, for the list of recent steps.
#[derive(Clone, Debug)]
pub struct Step {
    pub text: String,
    /// Why it did not work.
    pub problem: Option<String>,
    pub times: usize,
    pub at: Instant,
    pub said: bool,
}

/// What the agent said about its work.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Note {
    pub text: String,
    /// The current step and how many there are.
    pub step: Option<(u64, u64)>,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Work {
    pub phase: Phase,
    /// The call it is making, or has just made.
    pub doing: Option<String>,
    pub note: Option<Note>,
    /// The comments this is for.
    pub comments: Vec<u64>,
    /// How long ago it picked up the work.
    pub since: Duration,
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Presence {
    /// No call since the window opened.
    Absent,
    /// Not working and not waiting; its last call was this long ago.
    Idle(Duration),
    Listening,
    Working(Work),
    /// It has work in hand, but made no call for this long.
    Quiet(Duration, Work),
}

impl Presence {
    pub fn work(&self) -> Option<&Work> {
        match self {
            Self::Working(w) | Self::Quiet(_, w) => Some(w),
            _ => None,
        }
    }
}

#[derive(Clone, Default, Debug)]
pub struct AgentActivity {
    next_id: u64,
    /// When the last call came in or returned.
    last: Option<Instant>,
    listening: Option<Instant>,
    /// When the agent picked up what it is working on.
    turn: Option<Instant>,
    running: Option<Call>,
    phase: Option<Phase>,
    doing: Option<String>,
    note: Option<Note>,
    /// The comment its calls are about.
    focus: Option<u64>,
    /// What each comment looked like when the agent read it.
    read: HashMap<u64, (u64, usize)>,
    steps: VecDeque<Step>,
}

fn version(c: &SpatialComment) -> (u64, usize) {
    (c.last_word_at(), c.replies.len())
}

impl AgentActivity {
    /// A tool call arrived from an agent. `None` when it only asks whether there is feedback.
    pub fn begin(&mut self, tool: &str, args: &Value, scene: &Scene) -> Option<Call> {
        self.begin_at(tool, args, scene, Instant::now())
    }

    pub fn begin_at(&mut self, tool: &str, args: &Value, scene: &Scene, now: Instant) -> Option<Call> {
        if tool == "get_feedback_state" {
            // Going back to waiting ends the work in hand. A wait can also go on in the background
            // while the agent does something else (explicit `new_wait: false` never cancels active work).
            let gap = self.listening.is_none_or(|t| now.saturating_duration_since(t) >= LISTENING);
            if args["new_wait"].as_bool().unwrap_or(gap) {
                self.turn = None;
                self.focus = None;
                self.note = None;
            }
            self.listening = Some(now);
            return None;
        }
        // It has been away: this is new work.
        let away = self.last.is_some_and(|t| now.saturating_duration_since(t) > GONE);
        if self.turn.is_none() || away {
            self.turn = Some(now);
            self.focus = None;
            self.note = None;
        }
        self.last = Some(now);
        let mut prev_focus = None;
        if let Some(id) = args["comment_id"].as_u64() {
            prev_focus = Some(self.focus);
            self.focus = Some(id);
        }
        let mut prev_note = None;
        let batch = args["commands"].as_array().filter(|_| tool == "batch").into_iter().flatten();
        for (tool, args) in batch.map(|c| (c["tool"].as_str().unwrap_or(""), &c["args"])).chain([(tool, args)]) {
            if tool == "report_progress" && let Some(next_note) = note(args) {
                if prev_note.is_none() {
                    prev_note = Some(self.note.clone());
                }
                self.note = Some(next_note);
            }
        }
        let (phase, text) = describe(tool, args, scene);
        self.next_id += 1;
        let call = Call {
            id: self.next_id,
            phase: phase.unwrap_or(self.phase.unwrap_or(Phase::Building)),
            text,
            minor: phase.is_none(),
            said: tool == "report_progress",
            hands_over: tool == "finish_revision",
            prev_note,
            prev_focus,
        };
        if !call.minor {
            self.phase = Some(call.phase);
            self.doing = (!call.said).then(|| call.text.clone());
        }
        // A quick question can come in while a long operation runs; that stays what it does.
        self.running.get_or_insert_with(|| call.clone());
        Some(call)
    }

    pub fn end(&mut self, call: Call, ok: bool, message: &str) {
        self.end_at(call, ok, message, Instant::now());
    }

    pub fn end_at(&mut self, call: Call, ok: bool, message: &str, now: Instant) {
        self.last = Some(now);
        if self.running.as_ref().is_some_and(|r| r.id == call.id) {
            self.running = None;
        }
        if !ok {
            if let Some(prev) = call.prev_note {
                self.note = prev;
            }
            if let Some(prev) = call.prev_focus {
                self.focus = prev;
            }
        }
        if ok && call.hands_over {
            self.turn = None;
            self.note = None;
            self.focus = None;
        }
        if ok && call.minor {
            return;
        }
        let problem = (!ok).then(|| message.to_string());
        match self.steps.back_mut() {
            Some(s) if s.text == call.text && s.problem.is_some() == problem.is_some() => {
                s.times += 1;
                s.at = now;
                s.problem = problem;
            }
            _ => self.steps.push_back(Step { text: call.text, problem, times: 1, at: now, said: call.said }),
        }
        if self.steps.len() > MAX_STEPS {
            self.steps.pop_front();
        }
    }

    /// The agent has been given these comments.
    pub fn read_comments(&mut self, scene: &Scene) {
        self.read = scene.every_comment().filter(|c| !c.draft).map(|c| (c.id, version(c))).collect();
    }

    /// Takes over what an agent was given by a command that ran on a copy of the scene, in the
    /// version it got it. `same` says whether a number still stands for the same comment here.
    pub fn read_in_background(&mut self, copy: &AgentActivity, same: impl Fn(u64) -> bool) {
        for (&id, &version) in copy.read.iter().filter(|(id, _)| same(**id)) {
            let read = self.read.entry(id).or_insert(version);
            *read = version.max(*read);
        }
    }

    /// Whether the agent has read this comment as it is now, with the last reply.
    pub fn has_read(&self, c: &SpatialComment) -> bool {
        self.read.get(&c.id) == Some(&version(c))
    }

    /// Another project was opened. The comments on the library stay the same.
    pub fn forget_comments(&mut self) {
        self.read.retain(|&id, _| crate::library_feedback::is_library(id));
        self.focus = self.focus.filter(|&id| crate::library_feedback::is_library(id));
        self.note = None;
    }

    /// Newest first.
    pub fn steps(&self) -> impl Iterator<Item = &Step> {
        self.steps.iter().rev()
    }

    /// The steps of the work in hand, newest first.
    pub fn steps_now(&self) -> impl Iterator<Item = &Step> {
        self.steps().take_while(|s| self.turn.is_some_and(|t| s.at >= t))
    }

    /// Whether a call of the agent runs at this moment.
    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Moves everything that happened into the past.
    #[cfg(test)]
    pub fn pretend_silence(&mut self, by: Duration) {
        for t in [&mut self.last, &mut self.listening, &mut self.turn].into_iter().flatten() {
            *t -= by;
        }
        self.steps.iter_mut().for_each(|s| s.at -= by);
    }

    pub fn presence(&self, scene: &Scene) -> Presence {
        self.presence_at(scene, Instant::now())
    }

    pub fn presence_at(&self, scene: &Scene, now: Instant) -> Presence {
        let ago = |t: Instant| now.saturating_duration_since(t);
        let open = scene.revisions.iter().rev().find(|r| r.status == RevisionStatus::InProgress);
        // The next revision has to wait until the user has reviewed this one.
        let blocked = scene.revisions.iter().any(|r| r.status == RevisionStatus::ReadyForReview);
        let to_do = || scene.every_comment().filter(|c| c.awaits_agent() && self.has_read(c));
        let listening = self.listening.is_some_and(|t| ago(t) < LISTENING);
        if self.running.is_none() && open.is_none() && listening && self.turn.is_none() {
            return Presence::Listening;
        }
        let Some(last) = self.last.map(ago) else {
            return Presence::Absent;
        };
        let has_work = open.is_some() || (self.turn.is_some() && !blocked && to_do().next().is_some());
        let limit = match self.turn {
            _ if has_work => GONE,
            // It said what it is doing, but nothing here will tell when that is done.
            Some(_) if !blocked && self.note.is_some() => QUIET,
            Some(_) if !blocked => DONE,
            _ => Duration::ZERO,
        };
        if self.running.is_none() && last >= limit {
            return if listening { Presence::Listening } else { Presence::Idle(last) };
        }
        let current = self.running.is_some() || last < SETTLE;
        // Once it has answered, it thinks about something else.
        let focus = self.focus.filter(|id| {
            scene.every_comment().any(|c| c.id == *id && !c.resolved && (current || open.is_some() || c.awaits_agent()))
        });
        let comments = match (focus, open) {
            (Some(id), None) => vec![id],
            (Some(id), Some(r)) if r.answers(id) => vec![id],
            (_, Some(r)) => r.comment_ids().collect(),
            // With several to choose from it is not known which one it thinks about.
            _ if to_do().count() == 1 => to_do().map(|c| c.id).collect(),
            _ => Vec::new(),
        };
        let (phase, doing) = match &self.running {
            Some(r) if !r.minor => (Some(r.phase), (!r.said).then(|| r.text.clone())),
            _ => (self.phase, self.doing.clone()),
        };
        let work = Work {
            phase: phase.filter(|_| current).unwrap_or(Phase::Thinking),
            doing: doing.filter(|_| current),
            note: self.note.clone(),
            comments,
            since: self.turn.map_or(last, ago),
        };
        if self.running.is_none() && last >= QUIET { Presence::Quiet(last, work) } else { Presence::Working(work) }
    }
}

fn note(args: &Value) -> Option<Note> {
    let text = args["text"].as_str()?.trim();
    if text.is_empty() {
        return None;
    }
    let step = match (args["step"].as_u64(), args["steps"].as_u64()) {
        (Some(step), Some(steps)) if steps > 0 && (1..=steps).contains(&step) => Some((step, steps)),
        (None, None) => None,
        _ => return None,
    };
    Some(Note { text: text.to_string(), step })
}

/// What a tool does, as "Adding “Lamp”". No phase: it does not say what the agent is up to.
fn describe(tool: &str, args: &Value, scene: &Scene) -> (Option<Phase>, String) {
    use Phase::*;
    let short = |name: &str| format!("“{}”", name.rsplit('/').next().unwrap_or(name));
    let named = |key: &str| args[key].as_str().filter(|s| !s.trim().is_empty()).map(short);
    let by_id = |key: &str| {
        let id = args[key].as_u64()?;
        scene.objects.iter().find(|o| o.id == id).map(|o| short(&o.name))
    };
    let several = || args["object_ids"].as_array().map(|ids| format!("{} parts", ids.len()));
    let part = || {
        let one = by_id("object_id").or_else(|| named("name"));
        one.or_else(|| named("group")).or_else(several).unwrap_or_else(|| "the selected part".into())
    };
    let new = |kind: &str| named("name").unwrap_or_else(|| kind.to_string());
    let about = args["comment_id"].as_u64().map(|id| format!(" {}", crate::library_feedback::tag(id)));
    let (phase, text) = match tool {
        "get_comments" | "wait_for_feedback" => (Reading, "Reading your comments".into()),
        "select_comment_region" => (Reading, format!("Finding the place you marked in{}", about.unwrap_or(" a comment".into()))),
        "get_scene_info" => (Reading, "Reading the scene".into()),
        "get_revisions" => (Reading, "Reading the earlier revisions".into()),
        "query_geometry" => (Reading, "Measuring the shape of the selection".into()),
        "list_projects" => (Reading, "Looking through your projects".into()),
        "library_list" | "library_show" => (Reading, "Looking through the library".into()),
        "measure" => (Checking, "Measuring distances".into()),
        "check_mesh" => (Checking, "Checking for holes and loose parts".into()),
        "capture_viewport" | "capture_views" | "capture_studio" | "preview_revision" => {
            (Looking, "Taking a picture to check the result".into())
        }
        "report_progress" => (Thinking, note(args).map_or("Reporting progress".into(), |n| n.text)),
        "update_comment" if args["reply"].is_string() => (Writing, format!("Writing to you in{}", about.unwrap_or(" a comment".into()))),
        "update_comment" | "resolve_comment" | "reattach_comment" | "delete_comment" => {
            (Writing, format!("Updating comment{}", about.unwrap_or_default()))
        }
        "send_comments" => (Writing, "Sending the drafts".into()),
        "begin_revision" => (Building, args["label"].as_str().map_or("Starting a revision".into(), |l| format!("Starting “{l}”"))),
        "finish_revision" => (Writing, "Handing the result to you".into()),
        "cancel_revision" | "revert_revision" | "request_changes" => (Building, "Taking the changes back".into()),
        "accept_revision" => (Writing, "Accepting the revision".into()),
        "add_primitive" => {
            let shape = args["shape"].as_str().unwrap_or("part").replace('_', " ");
            (Building, format!("Adding {}", new(&format!("a {shape}"))))
        }
        "add_mesh" | "add_extrude" | "add_loft" | "add_sdf_mesh" | "add_lathe" | "add_sweep" => (Building, format!("Adding {}", new("a part"))),
        "library_insert_asset" => (Building, "Adding a part from the library".into()),
        "library_sync_copies" => (Building, "Reloading copies from the library".into()),
        "edit_mesh" => (Building, format!("Shaping {}", part())),
        "deform_object" => (Building, format!("Bending {} into shape", part())),
        "sculpt_stroke" | "voxel_brush" | "voxel_remesh" => (Building, format!("Sculpting {}", part())),
        "boolean" => {
            let how = match args["operation"].as_str() {
                Some("union") => "Joining a part to",
                Some("intersect") => "Trimming",
                _ => "Cutting",
            };
            (Building, format!("{how} {}", part()))
        }
        "transform_object" | "align_object" => (Building, format!("Placing {}", part())),
        "set_parent" if args["parent_id"].is_null() => (Building, format!("Detaching {}", part())),
        "set_parent" => (Building, format!("Attaching {} to {}", part(), by_id("parent_id").unwrap_or_else(|| "another part".into()))),
        "set_pivot" => (Building, format!("Setting the pivot of {}", part())),
        "make_unique" => (Building, format!("Giving {} a shape of its own", part())),
        "duplicate_object" | "array_object" | "scatter_object" | "instantiate_object" => (Building, format!("Making copies of {}", part())),
        "mirror_object" => (Building, format!("Mirroring {}", part())),
        "update_part_recipe" | "set_modifiers" | "add_modifier" | "remove_modifier" | "apply_modifiers" => {
            (Building, format!("Shaping {}", part()))
        }
        "run_geometry_script" => (Building, "Running a geometry script".into()),
        "join_objects" => (Building, "Joining parts into one".into()),
        "separate_object" => (Building, format!("Taking {} apart", part())),
        "delete_object" => (Building, format!("Removing {}", part())),
        "clear_scene" => (Building, "Clearing the scene".into()),
        "paint_faces" => (Building, format!("Painting {}", part())),
        "set_material" => (Building, format!("Changing the material of {}", part())),
        "set_texture" => (Building, format!("Putting a picture on {}", part())),
        "batch" => match args["commands"].as_array().map(Vec::as_slice) {
            Some([one]) => return describe(one["tool"].as_str().unwrap_or(""), &one["args"], scene),
            Some(many) => (Building, format!("Making {} changes", many.len())),
            None => (Building, "Making several changes".into()),
        },
        "undo" => (Building, "Undoing a step".into()),
        "redo" => (Building, "Redoing a step".into()),
        "import_model" => (Building, "Importing a model".into()),
        "new_project" | "open_project" => (Building, "Opening a project".into()),
        "save_project" => (Building, "Saving the project".into()),
        "export_model" | "library_export" => (Building, "Exporting".into()),
        _ if tool.starts_with("library_") => (Building, "Updating the library".into()),
        _ => return (None, tool.replace('_', " ")),
    };
    (Some(phase), text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const S: Duration = Duration::from_secs(1);

    struct Agent {
        scene: Scene,
        activity: AgentActivity,
        now: Instant,
    }

    impl Agent {
        fn new(comments: &[&str]) -> Self {
            let mut scene = Scene::empty();
            scene.add_mesh_object("Table/Top", crate::mesh::Mesh::cube(1.0), [1.0; 3]);
            for text in comments {
                scene.add_general_comment(*text);
            }
            Self { scene, activity: AgentActivity::default(), now: Instant::now() }
        }

        fn call(&mut self, tool: &str, args: Value) {
            let call = self.activity.begin_at(tool, &args, &self.scene, self.now);
            if tool == "get_comments" {
                self.activity.read_comments(&self.scene);
            }
            if let Some(call) = call {
                self.activity.end_at(call, true, "", self.now);
            }
        }

        fn after(&mut self, wait: Duration) -> Presence {
            self.now += wait;
            self.activity.presence_at(&self.scene, self.now)
        }

        fn work(&mut self, wait: Duration) -> Work {
            match self.after(wait) {
                Presence::Working(w) => w,
                other => panic!("not working: {other:?}"),
            }
        }
    }

    #[test]
    fn a_comment_from_reading_to_the_review() {
        let mut a = Agent::new(&["Rounder corners"]);
        assert_eq!(a.after(S), Presence::Absent);
        a.call("get_feedback_state", json!({}));
        assert_eq!(a.after(S), Presence::Listening);
        assert_eq!(a.after(3 * S), Presence::Absent);

        a.call("get_feedback_state", json!({}));
        a.call("get_comments", json!({}));
        let w = a.work(S);
        assert_eq!((w.phase, w.comments), (Phase::Reading, vec![1]));
        // The only comment it has read is the one it thinks about.
        let w = a.work(90 * S);
        assert_eq!((w.phase, w.comments, w.doing), (Phase::Thinking, vec![1], None));
        assert_eq!(w.since, 91 * S);

        let id = a.scene.begin_revision("Round corners".into(), [1]).unwrap();
        a.call("begin_revision", json!({"label": "Round corners", "comment_ids": [1]}));
        a.call("report_progress", json!({"text": "Rounding the four corners", "step": 1, "steps": 2}));
        a.call("edit_mesh", json!({"object_id": 1, "operation": "bevel"}));
        let w = a.work(S);
        assert_eq!((w.phase, w.doing.as_deref()), (Phase::Building, Some("Shaping “Top”")));
        assert_eq!(w.note, Some(Note { text: "Rounding the four corners".into(), step: Some((1, 2)) }));

        // Long silence is said as it is, and ends with the next call.
        assert!(matches!(a.after(QUIET - 2 * S), Presence::Working(_)));
        assert!(matches!(a.after(2 * S), Presence::Quiet(..)));
        a.call("capture_views", json!({}));
        assert_eq!(a.work(S).phase, Phase::Looking);

        a.scene.finish_revision_with(id, "Done".into(), vec![], vec![]).unwrap();
        a.call("finish_revision", json!({"revision_id": id}));
        assert!(matches!(a.after(S), Presence::Idle(_)));
        a.call("get_feedback_state", json!({}));
        assert_eq!(a.after(S), Presence::Listening);
    }

    #[test]
    fn it_only_names_a_comment_it_knows_about() {
        let mut a = Agent::new(&["One", "Two", "Three"]);
        a.scene.comments[2].draft = true;
        a.call("get_comments", json!({}));
        assert!(a.work(5 * S).comments.is_empty());
        assert!(a.activity.has_read(&a.scene.comments[1]) && !a.activity.has_read(&a.scene.comments[2]));
        a.call("select_comment_region", json!({"comment_id": 2}));
        assert_eq!(a.work(5 * S).comments, [2]);
        // An answer makes a comment unread again.
        a.scene.add_reply(1, "You", "Bigger").unwrap();
        assert!(!a.activity.has_read(&a.scene.comments[0]));

        a.scene.begin_revision("Both".into(), [1, 2]).unwrap();
        assert_eq!(a.work(S).comments, [2]);
        a.activity.focus = None;
        assert_eq!(a.work(S).comments, [1, 2]);
    }

    /// Claude Code keeps a long wait going in the background while the user asks for other things.
    #[test]
    fn a_wait_in_the_background_does_not_hide_the_work() {
        let mut a = Agent::new(&[]);
        a.call("get_feedback_state", json!({"new_wait": true}));
        assert_eq!(a.after(S), Presence::Listening);
        a.call("add_primitive", json!({"shape": "cube", "name": "Shelf"}));
        for _ in 0..5 {
            a.call("get_feedback_state", json!({"new_wait": false}));
            assert!(matches!(a.after(S), Presence::Working(_)));
        }
        a.call("get_feedback_state", json!({"new_wait": true}));
        assert_eq!(a.after(S), Presence::Listening);
    }

    #[test]
    fn background_poll_after_long_tool_keeps_active_work_and_bad_progress_does_not_clobber_note() {
        let mut a = Agent::new(&["Fix hinge"]);
        a.call("get_feedback_state", json!({"new_wait": true}));
        a.call("report_progress", json!({"text": "Cutting hinge", "comment_id": 1, "step": 1, "steps": 3}));
        // Simulate a heavy tool taking 5 seconds (> LISTENING = 3s) before the background poll resumes.
        a.now += 5 * S;
        a.call("get_feedback_state", json!({"new_wait": false}));
        let w = a.work(S);
        assert_eq!(w.note, Some(Note { text: "Cutting hinge".into(), step: Some((1, 3)) }));
        assert_eq!(w.comments, [1]);

        // An invalid report_progress (out-of-range step or empty text) must not clobber the valid note.
        let bad_step = a.activity.begin_at(
            "report_progress",
            &json!({"text": "Broken", "step": 5, "steps": 3}),
            &a.scene,
            a.now,
        ).unwrap();
        a.activity.end_at(bad_step, false, "step exceeds steps", a.now);
        assert_eq!(a.work(S).note, Some(Note { text: "Cutting hinge".into(), step: Some((1, 3)) }));

        let empty_text = a.activity.begin_at(
            "report_progress",
            &json!({"text": "   "}),
            &a.scene,
            a.now,
        ).unwrap();
        a.activity.end_at(empty_text, false, "text empty", a.now);
        assert_eq!(a.work(S).note, Some(Note { text: "Cutting hinge".into(), step: Some((1, 3)) }));

        // A quick call on the exact same Instant must not clear an already-running operation.
        let heavy = a.activity.begin_at("boolean", &json!({"object_id": 1}), &a.scene, a.now).unwrap();
        let quick = a.activity.begin_at("get_scene_info", &json!({}), &a.scene, a.now).unwrap();
        a.activity.end_at(quick, true, "ok", a.now);
        assert!(a.activity.is_running());
        a.activity.end_at(heavy, true, "ok", a.now);
        assert!(!a.activity.is_running());
    }

    #[test]
    fn work_without_comments_ends_with_a_pause() {
        let mut a = Agent::new(&[]);
        a.call("add_primitive", json!({"shape": "cube", "name": "Shelf"}));
        assert_eq!(a.work(S).doing.as_deref(), Some("Adding “Shelf”"));
        assert_eq!(a.work(30 * S).phase, Phase::Thinking);
        assert!(matches!(a.after(40 * S), Presence::Idle(_)));
        // Having said something it gets more time, but no warning: it may well be done.
        a.call("report_progress", json!({"text": "Planning the shelves"}));
        assert_eq!(a.work(100 * S).phase, Phase::Thinking);
        assert!(matches!(a.after(100 * S), Presence::Idle(_)));
    }

    #[test]
    fn an_answered_comment_is_no_longer_worked_on() {
        let mut a = Agent::new(&["One", "Two", "Three"]);
        a.call("get_comments", json!({}));
        a.scene.comments[0].answer("Which side?");
        a.call("update_comment", json!({"comment_id": 1, "reply": "Which side?"}));
        let w = a.work(S);
        assert_eq!((w.phase, w.comments), (Phase::Writing, vec![1]));
        assert!(a.work(5 * S).comments.is_empty());
    }

    #[test]
    fn steps_are_counted_and_keep_what_went_wrong() {
        let mut a = Agent::new(&[]);
        for _ in 0..3 {
            a.call("transform_object", json!({"object_id": 1}));
        }
        a.call("clear_selection", json!({}));
        let call = a.activity.begin("boolean", &json!({"object_id": 1}), &a.scene).unwrap();
        assert!(a.activity.is_running());
        a.activity.end(call, false, "The tool does not touch the part");
        assert!(!a.activity.is_running());
        let steps: Vec<_> = a.activity.steps().map(|s| (s.text.as_str(), s.times, s.problem.as_deref())).collect();
        assert_eq!(steps, [("Cutting “Top”", 1, Some("The tool does not touch the part")), ("Placing “Top”", 3, None)]);
    }

    /// A new tool without words of its own would show up under its technical name.
    #[test]
    fn every_tool_has_words_for_the_user() {
        let minor = ["select_object", "select_faces", "clear_selection", "set_camera_and_viewport", "launch_gui_window", "cancel_operation"];
        let tools = crate::mcp::mcp_tool_definitions();
        for name in tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()) {
            let (phase, text) = describe(name, &json!({}), &Scene::empty());
            assert_eq!(phase.is_none(), minor.contains(&name), "{name}: {text}");
            assert!(phase.is_none() || text.starts_with(|c: char| c.is_uppercase()), "{name}: {text}");
        }
    }
}
