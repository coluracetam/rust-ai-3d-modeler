//! The conversation between the user at the window and an agent that waits for them.
use crate::{
    camera::OrbitCamera,
    history::UndoHistory,
    ipc::{IpcRequest, IpcResponse, execute_ipc_command},
    mesh::Mesh,
    renderer::ViewportShading,
    scene::{CommentStatus, Scene},
    ui::UiState,
};
use serde_json::{Value, json};

/// A project with one part, and everything a command needs.
pub(crate) struct Editor {
    pub scene: Scene,
    pub ui: UiState,
    camera: OrbitCamera,
    history: UndoHistory,
}

impl Editor {
    pub fn new() -> Self {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Part", Mesh::cube(2.0), [0.6, 0.7, 0.8]);
        Self { scene, ui: UiState::default(), camera: OrbitCamera::default(), history: UndoHistory::default() }
    }

    pub fn call(&mut self, tool: &str, args: Value) -> IpcResponse {
        execute_ipc_command(
            &IpcRequest { tool: tool.into(), args },
            &mut self.scene,
            &mut self.camera,
            &mut self.history,
            &mut self.ui,
            &mut ViewportShading::StudioLit,
            &mut false,
            &mut true,
        )
    }
}

/// What the agent gets from `wait_for_feedback`, or `None` when nothing woke it.
fn wait(e: &mut Editor, since: &mut u64) -> Option<Value> {
    let args = json!({"since_batch": *since, "timeout_seconds": 1});
    let r = crate::listen::wait_for_feedback(&args, |req| e.call(&req.tool, req.args.clone()));
    assert!(r.ok, "{}", r.message);
    *since = r.data["feedback_batch"].as_u64().unwrap();
    (r.data["woke"] == true).then_some(r.data)
}

fn ok(e: &mut Editor, tool: &str, args: Value) -> Value {
    let r = e.call(tool, args);
    assert!(r.ok, "{tool}: {}", r.message);
    r.data
}

/// An editor with these comments sent, and the batch the agent has seen.
fn with_comments(texts: &[&str]) -> (Editor, Vec<u64>, u64) {
    let mut e = Editor::new();
    let ids = texts.iter().map(|t| e.scene.add_general_comment(*t).id).collect();
    e.scene.comments.iter_mut().for_each(|c| c.draft = true);
    ok(&mut e, "send_comments", json!({}));
    let batch = e.scene.feedback_batch;
    (e, ids, batch)
}

fn statuses(scene: &Scene) -> Vec<CommentStatus> {
    scene.comments.iter().map(|c| c.status).collect()
}

#[test]
fn the_agent_hears_every_answer_and_verdict() {
    use CommentStatus::*;
    let (mut e, ids, mut seen) = with_comments(&["Taller", "Warmer"]);

    // It asks; only the user's answer wakes it.
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "How much taller?"}));
    assert_eq!(e.scene.feedback_batch, seen, "its own messages must not wake it");
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "Twice", "author": "You"}));
    let news = wait(&mut e, &mut seen).expect("a reply");
    assert_eq!(news["comments"][0]["awaits_agent"], true);
    assert_eq!(news["comments"][0]["replies"][1]["text"], "Twice");

    // Accepting the work wakes it for the next comment.
    let id = ok(&mut e, "begin_revision", json!({"label": "Taller", "comment_id": ids[0]}))["revision_id"].clone();
    e.scene.objects[0].transform.scale.y = 2.0;
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Twice as tall"}));
    assert_eq!(e.scene.feedback_batch, seen);
    ok(&mut e, "accept_revision", json!({"revision_id": id}));
    let news = wait(&mut e, &mut seen).expect("the verdict");
    assert_eq!(news["last_review"]["status"], "accepted");
    assert_eq!((&news["count"], &news["comments"][0]["id"]), (&json!(1), &json!(ids[1])));

    // So does a plain revert, which leaves no notes.
    let id = ok(&mut e, "begin_revision", json!({"label": "Warmer", "comment_id": ids[1]}))["revision_id"].clone();
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Warmer"}));
    ok(&mut e, "revert_revision", json!({"revision_id": id}));
    let news = wait(&mut e, &mut seen).expect("the verdict");
    assert_eq!(news["last_review"]["status"], "reverted");
    assert_eq!(news["last_review"]["change_request"], Value::Null);

    // Writing under a finished comment opens it again. Cancelled work is no news.
    assert_eq!(statuses(&e.scene), [Accepted, Open]);
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "A bit less", "author": "You"}));
    assert_eq!(statuses(&e.scene), [Open, Open]);
    assert_eq!(wait(&mut e, &mut seen).expect("a reopened comment")["count"], 2);
    ok(&mut e, "update_comment", json!({"comment_id": ids[1], "status": "accepted", "author": "You"}));
    assert_eq!(e.scene.feedback_batch, seen);
    ok(&mut e, "update_comment", json!({"comment_id": ids[1], "status": "open", "author": "You"}));
    assert!(wait(&mut e, &mut seen).is_some());
    let id = ok(&mut e, "begin_revision", json!({"label": "Again"}))["revision_id"].clone();
    ok(&mut e, "cancel_revision", json!({"revision_id": id}));
    assert_eq!(e.scene.feedback_batch, seen);
}

#[test]
fn a_draft_stays_private_when_the_user_adds_to_it() {
    let (mut e, ids, seen) = with_comments(&["Taller"]);
    e.scene.comments[0].draft = true;
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "Or wider", "author": "You"}));
    assert_eq!(e.scene.feedback_batch, seen);
}

#[test]
fn one_revision_answers_several_comments() {
    use CommentStatus::*;
    let (mut e, ids, _) = with_comments(&["Taller", "Warmer", "Rounder", "Later"]);
    let bad = e.call("begin_revision", json!({"label": "All", "comment_ids": [ids[0], 99]}));
    assert!(!bad.ok && bad.message.contains("#99"), "{}", bad.message);
    assert_eq!(statuses(&e.scene), [Open; 4], "a refused call must not touch the others");

    let id = ok(&mut e, "begin_revision", json!({"label": "All", "comment_ids": [ids[0], ids[1], ids[1]]}))["revision_id"].clone();
    assert_eq!(statuses(&e.scene), [InProgress, InProgress, Open, Open]);
    e.scene.objects[0].transform.scale.y = 2.0;
    let replies = json!([{"comment_id": ids[1], "text": "Now oak"}, {"comment_id": ids[2], "text": "Came along"}]);
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Taller and oak", "replies": replies}));
    assert_eq!(statuses(&e.scene), [ReadyForReview, ReadyForReview, ReadyForReview, Open]);
    let said: Vec<_> = e.scene.comments.iter().map(|c| c.replies.last().map(|r| r.text.as_str())).collect();
    assert_eq!(said, [Some("Taller and oak"), Some("Now oak"), Some("Came along"), None]);
    assert_eq!(ok(&mut e, "get_revisions", json!({}))["revisions"][0]["comment_ids"], json!(ids[..3]));
    for tool in ["delete_comment", "resolve_comment"] {
        assert!(!e.call(tool, json!({"comment_id": ids[2]})).ok, "{tool} on a comment under review");
    }

    // The notes reach every thread, and the threads read in the order things were said.
    ok(&mut e, "request_changes", json!({"revision_id": id, "notes": "Too tall"}));
    assert_eq!(statuses(&e.scene), [Open; 4]);
    for c in &e.scene.comments[..3] {
        assert!(c.replies.len() == 2 && c.replies[1].by_user() && c.replies[1].text == "Too tall");
    }

    // Accepting closes them together, and undo and redo follow.
    let id = ok(&mut e, "begin_revision", json!({"label": "Second try", "comment_ids": ids[..3]}))["revision_id"].clone();
    e.scene.objects[0].transform.scale.y = 1.5;
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Half as much"}));
    ok(&mut e, "accept_revision", json!({"revision_id": id}));
    assert_eq!(statuses(&e.scene), [Accepted, Accepted, Accepted, Open]);
    ok(&mut e, "undo", json!({}));
    assert_eq!(statuses(&e.scene), [Open; 4]);
    ok(&mut e, "redo", json!({}));
    assert_eq!(statuses(&e.scene), [Accepted, Accepted, Accepted, Open]);
}

/// A batch left one step per command. Sixty of them filled the whole history, and the user could
/// not get back to the scene they had before.
#[test]
fn a_batch_is_one_undo_step() {
    let mut e = Editor::new();
    let parts = |e: &Editor| e.scene.objects.iter().map(|o| o.name.clone()).collect::<Vec<_>>();
    let add = |name: String| json!({"tool": "add_primitive", "args": {"shape": "cube", "name": name}});
    ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Mine"}));
    let many: Vec<Value> = (0..60).map(|i| add(format!("B{i}"))).collect();
    ok(&mut e, "batch", json!({ "commands": many }));
    assert_eq!(e.scene.objects.len(), 62);

    let undone = e.call("undo", json!({}));
    assert!(undone.message.contains("Batch of 60 commands"), "{}", undone.message);
    assert_eq!(parts(&e), ["Part", "Mine"]);
    ok(&mut e, "redo", json!({}));
    assert_eq!(e.scene.objects.len(), 62);
    ok(&mut e, "undo", json!({}));
    ok(&mut e, "undo", json!({}));
    assert_eq!(parts(&e), ["Part"], "the step before the batch is still there");
    assert!(!e.call("undo", json!({})).ok);

    // One change keeps its own name, and looking around is no step.
    ok(&mut e, "batch", json!({"commands": [add("Solo".into()), {"tool": "get_scene_info"}]}));
    assert!(e.call("undo", json!({})).message.contains("Add cube"));
    ok(&mut e, "batch", json!({"commands": [{"tool": "get_scene_info"}, {"tool": "clear_selection"}]}));
    assert!(!e.call("undo", json!({})).ok);
    // Going back inside a batch, then on: undo returns to the scene before the batch.
    ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Old"}));
    ok(&mut e, "batch", json!({"commands": [{"tool": "undo"}, add("New".into())]}));
    assert_eq!(parts(&e), ["Part", "New"]);
    ok(&mut e, "undo", json!({}));
    assert_eq!(parts(&e), ["Part", "Old"]);
    // Only going back leaves the way forward open.
    ok(&mut e, "batch", json!({"commands": [{"tool": "undo"}]}));
    ok(&mut e, "redo", json!({}));
    assert_eq!(parts(&e), ["Part", "Old"]);
}

#[test]
fn a_batch_in_a_revision_is_taken_back_with_the_revision() {
    let mut e = Editor::new();
    let add = |name: &str| json!({"tool": "add_primitive", "args": {"shape": "cube", "name": name}});
    let revision = ok(&mut e, "begin_revision", json!({"label": "More parts"}))["revision_id"].clone();
    let steps = e.history.undo_id();
    ok(&mut e, "batch", json!({"commands": [add("A"), add("B")]}));
    assert_eq!(e.history.undo_id(), steps, "no step of its own");
    ok(&mut e, "cancel_revision", json!({ "revision_id": revision }));
    assert_eq!(e.scene.objects.len(), 1);
}

#[test]
fn projects_from_before_still_open() {
    let (mut e, ids, _) = with_comments(&["Taller"]);
    let id = ok(&mut e, "begin_revision", json!({"label": "Taller", "comment_id": ids[0]}))["revision_id"].clone();
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Done"}));
    let mut old = serde_json::to_value(&e.scene).unwrap();
    old["revisions"][0].as_object_mut().unwrap().remove("at");
    let comment = old["comments"][0].as_object_mut().unwrap();
    comment.remove("at");
    comment["replies"][0].as_object_mut().unwrap().remove("at");
    assert!(old["revisions"][0].get("also_answers").is_none(), "only written when it is needed");
    let mut scene: Scene = serde_json::from_value(old).unwrap();
    scene.validate().unwrap();
    assert!(scene.revisions[0].answers(ids[0]) && scene.comments[0].at == 0);
}
