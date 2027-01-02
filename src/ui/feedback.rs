//! Feedback navigation and thread cards. Only saved comments belong to the scene, or to the library.
use super::*;
use crate::library_feedback::{LibraryPlace, is_library, tag};
use serde_json::json;

/// Where a comment stands, as the user at the window sees it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Stage {
    Draft,
    Sent,
    Working,
    /// The agent had the last word, and no revision is waiting.
    Replied,
    Review,
    Done,
}

impl Stage {
    pub fn of(c: &SpatialComment) -> Self {
        match c.status {
            _ if c.resolved => Self::Done,
            CommentStatus::Accepted => Self::Done,
            _ if c.draft => Self::Draft,
            CommentStatus::InProgress => Self::Working,
            CommentStatus::ReadyForReview => Self::Review,
            CommentStatus::Open if c.awaits_agent() => Self::Sent,
            CommentStatus::Open => Self::Replied,
        }
    }

    /// Amber is for the user to send, teal for the user to look at, blue is being worked on.
    pub fn badge(self) -> (&'static str, Color32) {
        match self {
            Self::Draft => ("Draft", WARN),
            Self::Sent => ("Sent", MUTED),
            Self::Working => ("In progress", INFO),
            Self::Replied => ("Agent replied", READY),
            Self::Review => ("Ready for review", READY),
            Self::Done => ("Done", SUBTLE),
        }
    }
}

/// The unfinished comments by whose move it is.
const GROUPS: [(&str, &[Stage]); 3] = [
    ("Your turn", &[Stage::Review, Stage::Replied]),
    ("Drafts", &[Stage::Draft]),
    ("With the agent", &[Stage::Sent, Stage::Working]),
];

pub(super) fn ready_revision(scene: &Scene) -> Option<&crate::review::Revision> {
    scene.revisions.iter().rev().find(|r| r.status == RevisionStatus::ReadyForReview)
}

/// The thread in which the agent wrote last and waits for the user.
pub(super) fn latest_reply(scene: &Scene) -> Option<&SpatialComment> {
    scene.every_comment().filter(|c| Stage::of(c) == Stage::Replied).max_by_key(|c| (c.last_word_at(), c.id))
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Filter {
    #[default]
    Active,
    Drafts,
    Review,
    Done,
    All,
}

impl Filter {
    fn matches(self, c: &SpatialComment) -> bool {
        match self {
            Self::Active => Stage::of(c) != Stage::Done,
            Self::Drafts => Stage::of(c) == Stage::Draft,
            Self::Review => Stage::of(c) == Stage::Review,
            Self::Done => Stage::of(c) == Stage::Done,
            Self::All => true,
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct Feedback {
    pub(super) composing: bool,
    pub(super) scene_wide: bool,
    pub(super) edit: Option<(u64, String)>,
    filter: Filter,
    search: String,
    selected_only: bool,
    part: Option<u64>,
    expanded: HashSet<u64>,
    scroll_to: Option<u64>,
    reply_to: Option<u64>,
    replies: HashMap<u64, String>,
    focus_input: Option<u64>,
    /// Comment whose card the pointer is on; its pin lights up.
    pub(super) hovered: Option<u64>,
    /// The comment being deleted, until the toast that can bring it back is up.
    pub(super) deleted: Option<Box<SpatialComment>>,
    pub(super) scroll_to_revision: Option<u64>,
    pub(super) focus_notes: bool,
}

impl UiState {
    pub fn compose_comment(&mut self) {
        self.review_tab = 0;
        self.feedback.composing = true;
        self.focus_composer = true;
    }

    /// Scope the list to an outliner badge without disturbing a work-in-progress selection.
    pub(super) fn show_part_feedback(&mut self, id: u64) {
        self.review_tab = 0;
        let f = &mut self.feedback;
        f.composing = false;
        f.filter = Filter::Active;
        f.search.clear();
        f.selected_only = false;
        f.part = Some(id);
    }

    /// Pins and revision links must work even when a filter hides the destination.
    pub(super) fn show_thread(&mut self, scene: &Scene, id: u64) {
        self.review_tab = 0;
        let f = &mut self.feedback;
        f.composing = false;
        let target = scene.comment(id);
        if !target.is_some_and(|c| f.filter.matches(c)) {
            f.filter = match target {
                Some(c) if !c.resolved => Filter::Active,
                _ => Filter::All,
            };
        }
        f.search.clear();
        f.selected_only = false;
        f.part = None;
        f.scroll_to = Some(id);
        f.expanded.insert(id);
    }

    /// Opens the library at what a comment is about, with the comment beside it.
    fn show_in_library(&mut self, id: u64, place: &LibraryPlace) {
        open_library(self);
        self.library.collection = match place {
            LibraryPlace::Collection(path) => Some(path.clone()),
            LibraryPlace::Asset(_) => {
                let sections = crate::library::list(&crate::library::root());
                let asset = place.asset(sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets));
                asset.and_then(|a| a.collections.first().cloned())
            }
        };
        self.library.search.clear();
        self.library.notes.open = true;
        self.feedback.scroll_to = Some(id);
        self.feedback.expanded.insert(id);
    }
}

fn matches_search(c: &SpatialComment, query: &str) -> bool {
    let contains = |s: &str| s.to_lowercase().contains(query);
    query.is_empty()
        || contains(&tag(c.id).to_lowercase())
        || contains(&format!("#{}", c.id))
        || contains(&c.comment)
        || contains(&c.object_name)
        || c.targets
            .iter()
            .any(|t| contains(&t.object_name) || contains(&t.label))
        || c.volume.as_ref().is_some_and(|v| contains(&v.label))
        || c.agent_reply.as_deref().is_some_and(contains)
        || c.replies
            .iter()
            .any(|r| contains(&r.author) || contains(&r.text))
}

fn selected_parts(scene: &Scene) -> HashSet<u64> {
    let mut ids: HashSet<_> = scene
        .objects
        .iter()
        .filter(|o| !o.mesh.selected_faces.is_empty())
        .map(|o| o.id)
        .collect();
    if ids.is_empty() && scene.selection_volume.is_none() {
        if let Some(obj) = scene.active_object() {
            ids.insert(obj.id);
        }
    }
    ids
}

fn on_parts(c: &SpatialComment, ids: &HashSet<u64>) -> bool {
    !c.is_general
        && (ids.contains(&c.object_id) || c.targets.iter().any(|t| ids.contains(&t.object_id)))
}

pub(super) fn post_comment(scene: &mut Scene, state: &mut UiState, scene_wide: bool) {
    let mut text = state.comment_draft.trim().to_string();
    if text.is_empty() {
        return;
    }
    if !state.constraint_draft.trim().is_empty() {
        text.push_str(&format!("\nConstraints: {}", state.constraint_draft.trim()));
    }
    if scene_wide {
        scene.add_general_comment(text);
    } else if scene
        .add_comment_for_selection(text, state.selection_radius)
        .is_none()
    {
        state.last_error =
            Some("Select a region or choose Whole scene to save your comment.".into());
        return;
    }
    let c = scene.comments.last_mut().unwrap();
    c.draft = true;
    c.attachments = std::mem::take(&mut state.draft_attachments);
    let id = c.id;
    state.status_message = if state.auto_send {
        scene.send_draft(id);
        format!("Sent comment #{id:02} to the agent")
    } else {
        format!("Saved draft #{id:02}")
    };
    state.attach_path = None;
    state.comment_draft.clear();
    state.constraint_draft.clear();
    state.feedback.scene_wide = false;
    state.show_thread(scene, id);
    state.scene_dirty_for_disk = true;
}

pub(super) fn send_all(scene: &mut Scene, state: &mut UiState) {
    let on_library = scene.library.send(None).unwrap_or_else(|e| {
        state.last_error = Some(e);
        0
    });
    let n = on_library + scene.send_drafts();
    if n == 0 {
        return;
    }
    if state.feedback.filter == Filter::Drafts {
        state.feedback.filter = Filter::Active;
    }
    state.scene_dirty_for_disk = true;
    state.status_message = format!("Sent {} to the agent", plural(n, "comment", "comments"));
}

fn draft_bar(ui: &mut egui::Ui, scene: &mut Scene, state: &mut UiState, count: usize) {
    card()
        .fill(CARD)
        .stroke(egui::Stroke::new(1.0_f32, BORDER))
        .inner_margin(10)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if let Some((id, _)) = state.feedback.edit {
                    ui.label(small_muted(format!("Editing draft {}", tag(id))));
                    if ui.link("Return to edit").clicked() {
                        state.show_thread(scene, id);
                        state.feedback.focus_input = Some(id);
                    }
                } else {
                    ui.label(
                        semibold(
                            icon_text(
                                icon::PENCIL_LINE,
                                &plural(count, "unsent draft", "unsent drafts"),
                            ),
                            13.5,
                        )
                        .color(WARN),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if primary(
                            ui,
                            &icon_text(
                                icon::PAPER_PLANE_TILT,
                                if count > 1 {
                                    "Send all"
                                } else {
                                    "Send to agent"
                                },
                            ),
                            true,
                        ) {
                            send_all(scene, state);
                        }
                    });
                }
            });
        });
}

/// Return the part ids for the optional scope filter.
fn filters(ui: &mut egui::Ui, scene: &Scene, f: &mut Feedback) -> HashSet<u64> {
    let mut parts = selected_parts(scene);
    if parts.is_empty() {
        f.selected_only = false;
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().button_padding.x = 6.0;
        let width = (ui.available_width() - 103.0).max(100.0);
        ui.allocate_ui(egui::vec2(width, 30.0), |ui| {
            search_field(ui, &mut f.search, "Search feedback…");
        });
        ui.add_enabled_ui(!parts.is_empty(), |ui| {
            if ui
                .toggle_value(&mut f.selected_only, icon_text(icon::CROSSHAIR, "Selected"))
                .on_hover_text("Only comments on the selected parts")
                .on_disabled_hover_text("Select a part to filter feedback")
                .changed()
            {
                f.part = None;
            }
        });
    });
    let count = |name: &str, filter: Filter| match scene.every_comment().filter(|c| filter.matches(c)).count() {
        0 => name.to_string(),
        n => format!("{name} {n}"),
    };
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 6.0;
        choice_strip(
            ui,
            &mut f.filter,
            &[
                (Filter::Active, "Active".into(), "All unfinished feedback"),
                (Filter::Drafts, count("Drafts", Filter::Drafts), "Unsent comments"),
                (Filter::Review, count("Review", Filter::Review), "Ready for review"),
                (Filter::Done, "Done".into(), "Accepted feedback"),
                (Filter::All, "All".into(), "All comments"),
            ],
        );
    });

    if let Some(id) = f.part {
        if let Some(o) = scene.objects.iter().find(|o| o.id == id) {
            ui.horizontal(|ui| {
                if quiet_button(ui, icon::X_CIRCLE, "Clear part filter") {
                    f.part = None;
                }
                truncated(
                    ui,
                    semibold(icon_text(icon::CUBE, &o.name), 13.0).color(ACCENT),
                    &o.name,
                );
            });
            parts = HashSet::from([id]);
        } else {
            f.part = None;
        }
    }
    parts
}

pub(super) fn comments_tab(
    ui: &mut egui::Ui,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
) {
    let none = scene.every_comment().next().is_none();
    if !comparing && (state.feedback.composing || none) {
        egui::ScrollArea::vertical()
            .id_salt("composer")
            .auto_shrink([false, false])
            .show(ui, |ui| comment_composer(ui, scene, state));
        return;
    }
    if comparing {
        ui.label(small_muted(
            "Return to the live scene to write or locate comments.",
        ));
    } else {
        if state.feedback.edit.as_ref().is_some_and(|(id, _)| {
            !scene.comment(*id).is_some_and(|c| c.draft && !c.resolved)
        }) {
            state.feedback.edit = None;
        }
        if state
            .feedback
            .reply_to
            .is_some_and(|id| scene.comment(id).is_none())
        {
            state.feedback.reply_to = None;
        }
        let drafts = scene.draft_count();
        if drafts > 0 {
            draft_bar(ui, scene, state, drafts);
        }
    }
    if let Some(r) = ready_revision(scene) {
        review_card(ui, state, r, comparing);
    }

    let f = &mut state.feedback;
    let parts = filters(ui, scene, f);
    let query = f.search.trim().to_lowercase();
    let filter = f.filter;
    let selected_only = f.selected_only || f.part.is_some();
    // The library shows its own comments while it is open, and an editor can only be in one place.
    let library_open = state.library.open;
    let mut picked = Picked::default();
    let list = List {
        scene,
        comparing,
        searching: !query.is_empty(),
        multiple_drafts: scene.draft_count() > 1,
        scroll: if library_open { None } else { state.feedback.scroll_to.take() },
    };
    egui::ScrollArea::vertical()
        .id_salt("feedback_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let comments: Vec<&SpatialComment> = scene
                .every_comment()
                .rev()
                .filter(|c| !library_open || c.library.is_none())
                .filter(|c| filter.matches(c) && (!selected_only || on_parts(c, &parts)) && matches_search(c, &query))
                .collect();
            let shown = comments.len();
            if filter == Filter::Active {
                list.groups(ui, state, comments, &mut picked);
            } else {
                for c in comments {
                    list.card(ui, state, c, &mut picked);
                }
            }
            if shown == 0 {
                ui.add_space(12.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(icon::CHAT_CIRCLE_TEXT)
                            .size(28.0)
                            .color(MUTED),
                    );
                    ui.label(semibold(
                        if selected_only || !query.is_empty() {
                            "No matching comments"
                        } else {
                            match filter {
                                Filter::Active => "All caught up",
                                Filter::Drafts => "No unsent drafts",
                                Filter::Review => "Nothing waiting for review",
                                Filter::Done => "No accepted comments yet",
                                Filter::All => "No comments yet",
                            }
                        },
                        15.0,
                    ));
                    if !none && ui.link("Show all comments").clicked() {
                        state.feedback.filter = Filter::All;
                        state.feedback.search.clear();
                        state.feedback.selected_only = false;
                        state.feedback.part = None;
                    }
                });
            }
        });
    picked.apply(scene, state, &query);
}

/// What the user pressed on the cards.
#[derive(Default)]
struct Picked {
    clicked: Option<u64>,
    send: Option<u64>,
    save_edit: Option<u64>,
}

impl Picked {
    fn apply(self, scene: &mut Scene, state: &mut UiState, query: &str) {
        if let Some(id) = self.clicked {
            // Open or fold the thread, and light up its pin. The selection stays as it is.
            scene.active_comment_id = Some(id);
            let open = &mut state.feedback.expanded;
            if !open.remove(&id) {
                open.insert(id);
            }
        }
        if let Some(id) = self.send {
            let sent = if is_library(id) { scene.library.send(Some(id)).map(|n| n == 1) } else { Ok(scene.send_draft(id)) };
            match sent {
                Ok(true) => {
                    state.scene_dirty_for_disk = true;
                    state.status_message = format!("Sent comment {} to the agent", tag(id));
                    if state.feedback.filter == Filter::Drafts && scene.draft_count() == 0 {
                        state.feedback.filter = Filter::Active;
                    }
                    if state.feedback.filter != Filter::Drafts {
                        state.feedback.scroll_to = Some(id);
                    }
                }
                Ok(false) => {}
                Err(e) => state.last_error = Some(e),
            }
        }
        if let Some(id) = self.save_edit
            && let Some((_, text)) = state.feedback.edit.take()
        {
            let text = text.trim();
            if is_library(id) {
                if let Err(e) = scene.library.reword(id, text) {
                    state.last_error = Some(e);
                    return;
                }
            } else if let Some(c) = scene.comments.iter_mut().find(|c| c.id == id && c.draft && !c.resolved) {
                c.comment = text.to_owned();
            }
            if let Some(c) = scene.comment(id) {
                if !query.is_empty() && !matches_search(c, query) {
                    state.feedback.search.clear();
                }
                state.scene_dirty_for_disk = true;
                state.status_message = format!("Updated draft {}", tag(id));
                state.feedback.scroll_to = Some(id);
            }
        }
    }
}

/// Whether a comment is about something the library view shows with `chosen` picked on the left.
fn on_shown(c: &SpatialComment, chosen: Option<&str>, library: &LibraryUi) -> bool {
    let (Some(place), Some(chosen)) = (&c.library, chosen) else {
        return c.library.is_some();
    };
    match place {
        LibraryPlace::Collection(path) => chosen != NO_COLLECTION && crate::library::is_within(path, chosen),
        LibraryPlace::Asset(_) => {
            let asset = place.asset(library.sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets));
            asset.is_some_and(|a| if chosen == NO_COLLECTION { a.collections.is_empty() } else { a.in_collection(chosen) })
        }
    }
}

/// Feedback on the library, beside its assets: the comment being written and the threads about what
/// is shown there.
pub(super) fn library_column(ui: &mut egui::Ui, scene: &mut Scene, state: &mut UiState) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(icon::CHATS_CIRCLE).size(18.0).color(ACCENT));
        ui.label(semibold("Feedback", 16.0));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icon_button(ui, icon::SIDEBAR_SIMPLE, "Hide feedback", false, true).clicked() {
                state.library.notes.open = false;
            }
        });
    });
    ui.add_space(4.0);
    agent::card_now(ui, scene, state);
    library_composer(ui, scene, state);
    let drafts = scene.library.drafts();
    if drafts > 0 && state.feedback.edit.is_none() {
        ui.horizontal(|ui| {
            let label = icon_text(icon::PENCIL_LINE, &plural(drafts, "unsent draft", "unsent drafts"));
            ui.label(semibold(label, 13.5).color(WARN));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let verb = if drafts > 1 { "Send all" } else { "Send to agent" };
                if primary(ui, &icon_text(icon::PAPER_PLANE_TILT, verb), true) {
                    match scene.library.send(None) {
                        Ok(n) => state.status_message = format!("Sent {} to the agent", plural(n, "comment", "comments")),
                        Err(e) => state.last_error = Some(e),
                    }
                }
            });
        });
        ui.add_space(4.0);
    }
    if let Some(problem) = &scene.library.problem {
        ui.add(egui::Label::new(RichText::new(problem).small().color(WARN)).wrap());
    }

    let mut picked = Picked::default();
    let list = List {
        scene,
        comparing: false,
        searching: false,
        multiple_drafts: drafts > 1,
        scroll: state.feedback.scroll_to.take(),
    };
    egui::ScrollArea::vertical().id_salt("library_feedback").auto_shrink([false, false]).show(ui, |ui| {
        let chosen = state.library.collection.clone();
        let comments = scene.library.comments.iter().rev().filter(|c| on_shown(c, chosen.as_deref(), &state.library));
        let (done, open): (Vec<_>, Vec<_>) = comments.partition(|c| c.resolved);
        if open.is_empty() && state.library.notes.on.is_none() {
            ui.add_space(4.0);
            ui.add(egui::Label::new(small_muted(if done.is_empty() { "No feedback here yet." } else { "All caught up." })).wrap());
        }
        list.groups(ui, state, open, &mut picked);
        if !done.is_empty() {
            let show = &mut state.library.notes.show_done;
            let label = if *show { "Hide what is done".into() } else { format!("Show {} done", done.len()) };
            if ui.link(RichText::new(label).small()).clicked() {
                *show = !*show;
            }
            if *show {
                for c in done {
                    list.card(ui, state, c, &mut picked);
                }
            }
        }
        let elsewhere = scene.library.comments.iter().filter(|c| !c.resolved && !on_shown(c, chosen.as_deref(), &state.library)).count();
        if elsewhere > 0 && ui.link(RichText::new(format!("{elsewhere} more in the rest of the library")).small()).clicked() {
            state.library.collection = None;
        }
    });
    picked.apply(scene, state, "");
}

/// The comment being written about a place in the library, or how to begin one.
fn library_composer(ui: &mut egui::Ui, scene: &mut Scene, state: &mut UiState) {
    let Some(place) = state.library.notes.on.clone() else {
        match state.library.collection.clone().filter(|chosen| chosen != NO_COLLECTION) {
            Some(chosen) => {
                let label = icon_text(icon::CHAT_CIRCLE_TEXT, &format!("Comment on “{}”", place_name(&chosen)));
                if primary(ui, &label, true) {
                    state.library.notes.write(LibraryPlace::Collection(chosen));
                }
            }
            None => {
                let how = "Press the comment button of a collection, a folder or an asset to tell your agent what to change there.";
                ui.add(egui::Label::new(small_muted(how)).wrap());
            }
        }
        ui.add_space(6.0);
        return;
    };
    card().inner_margin(12).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let title = icon_text(place_icon(&place), &place.label());
        truncated(ui, semibold(title, 14.0).color(ACCENT), &place.label());
        let focus = std::mem::take(&mut state.library.notes.focus);
        let verb = if state.auto_send { "Send comment" } else { "Save draft" };
        let edited = inline_editor(ui, &mut state.library.notes.text, focus, "What should change here?", verb);
        toggle(ui, &mut state.auto_send, "Send immediately")
            .on_hover_text("Send just this comment when you post it. Other drafts stay unsent.");
        match edited {
            Edited::No => {}
            // The text stays for the next time.
            Edited::Close => state.library.notes.on = None,
            Edited::Cancel => {
                state.library.notes.on = None;
                state.library.notes.text.clear();
            }
            // The text stays here too, for another place.
            Edited::Submit if !place.exists() => {
                state.library.notes.on = None;
                state.last_error = Some(format!(
                    "“{}” is no longer in the library. Your text is kept: press the comment button of another place to use it there.",
                    place.label()
                ));
            }
            Edited::Submit => match scene.library.add(place, state.library.notes.text.trim(), state.auto_send) {
                Ok(id) => {
                    let what = if state.auto_send { "Sent comment" } else { "Saved draft" };
                    state.status_message = format!("{what} {}", tag(id));
                    state.library.notes.on = None;
                    state.library.notes.text.clear();
                    state.feedback.scroll_to = Some(id);
                }
                Err(e) => state.last_error = Some(e),
            },
        }
    });
    ui.add_space(6.0);
}

pub(super) fn place_icon(place: &LibraryPlace) -> &'static str {
    match place {
        LibraryPlace::Collection(path) if path.contains('/') => icon::FOLDER_OPEN,
        LibraryPlace::Collection(_) => icon::STACK,
        LibraryPlace::Asset(_) => icon::CUBE,
    }
}

/// A finished revision that waits for the user's verdict.
fn review_card(ui: &mut egui::Ui, state: &mut UiState, r: &crate::review::Revision, comparing: bool) {
    card()
        .fill(Color32::from_rgb(25, 43, 48))
        .stroke(egui::Stroke::new(1.0_f32, READY.gamma_multiply(0.45)))
        .inner_margin(12)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            ui.horizontal(|ui| {
                ui.label(semibold(icon_text(icon::GIT_DIFF, "Ready for your review"), 13.5).color(READY));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(when(r.at)).small().color(MUTED));
                });
            });
            clamped_text(ui, &r.label, 15.5, 21.0, TEXT, 2, false);
            let answers: Vec<String> = r.comment_ids().map(|id| format!("#{id:02}")).collect();
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if comparing {
                        if ui.button("Back to the review").clicked() {
                            state.show_review(r.id);
                        }
                    } else if primary(ui, "Review changes", true) {
                        state.start_review(r.id);
                    }
                    if !answers.is_empty() {
                        let text = format!("Answers {}", answers.join(", "));
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            truncated(ui, small_muted(&text), &text);
                        });
                    }
                });
            });
        });
    ui.add_space(2.0);
}

/// What the cards of the list have in common.
struct List<'a> {
    scene: &'a Scene,
    comparing: bool,
    searching: bool,
    multiple_drafts: bool,
    /// The comment to bring into view.
    scroll: Option<u64>,
}

impl List<'_> {
    /// The unfinished comments by whose move it is.
    fn groups(&self, ui: &mut egui::Ui, state: &mut UiState, mut comments: Vec<&SpatialComment>, picked: &mut Picked) {
        comments.sort_by_key(|c| std::cmp::Reverse((Stage::of(c) == Stage::Working, c.last_word_at(), c.id)));
        for (title, stages) in GROUPS {
            let group: Vec<_> = comments.iter().filter(|c| stages.contains(&Stage::of(c))).collect();
            if group.is_empty() {
                continue;
            }
            ui.horizontal(|ui| {
                ui.label(semibold(title, 13.0).color(TEXT));
                ui.label(semibold(group.len().to_string(), 13.0).color(SUBTLE));
            });
            if stages.contains(&Stage::Sent) {
                agent::delivery(ui, self.scene, state);
            }
            for c in group {
                self.card(ui, state, c, picked);
            }
            ui.add_space(8.0);
        }
    }

    fn card(&self, ui: &mut egui::Ui, state: &mut UiState, c: &SpatialComment, picked: &mut Picked) {
        let revision = self.scene.revisions.iter().rev().find(|r| r.status.is_pending());
        let linked = revision.filter(|r| r.answers(c.id));
        let response = self.thread_card(ui, state, c, linked, &mut picked.send, &mut picked.save_edit);
        if response.contains_pointer() {
            state.feedback.hovered = Some(c.id);
        }
        if response.clicked() {
            picked.clicked = Some(c.id);
        }
        if self.scroll == Some(c.id) {
            response.scroll_to_me(Some(egui::Align::TOP));
        }
        ui.add_space(3.0);
    }

    fn thread_card(
        &self,
        ui: &mut egui::Ui,
        state: &mut UiState,
        c: &SpatialComment,
        linked: Option<&crate::review::Revision>,
        send: &mut Option<u64>,
        save_edit: &mut Option<u64>,
    ) -> egui::Response {
        let Self { scene, comparing, searching, multiple_drafts, .. } = *self;
        let active = scene.active_comment_id == Some(c.id);
        let stale = scene.comment_needs_reattachment(c);
        let open = searching || state.feedback.expanded.contains(&c.id);
        let builder = egui::UiBuilder::new().id_salt(("thread", c.id)).sense(egui::Sense::click());
        ui.scope_builder(builder, |ui| {
            // Text that can be selected swallows the click that opens the thread.
            ui.style_mut().interaction.selectable_labels = open;
            let hovered = ui.response().hovered();
            card()
                .fill(if active {
                    Color32::from_rgb(39, 36, 58)
                } else if hovered {
                    HOVER_ROW
                } else {
                    CARD
                })
                .stroke(egui::Stroke::new(
                    1.0_f32,
                    if active { ACCENT.gamma_multiply(0.65) } else { BORDER },
                ))
                .inner_margin(12)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing.y = 7.0;
                    thread_header(ui, c, state, comparing || linked.is_some());
                    agent::live_line(ui, &state.agent.presence(scene), c.id);
                    if !comparing && state.feedback.edit.as_ref().is_some_and(|(id, _)| *id == c.id) {
                        if draft_editor(ui, &mut state.feedback) {
                            *save_edit = Some(c.id);
                        }
                        return;
                    }
                    thread_body(ui, c, state, searching);
                    if stale {
                        ui.label(
                            RichText::new("Geometry changed. Select a replacement region.")
                                .small()
                                .color(WARN),
                        );
                        if tool_button(
                            ui,
                            "Attach current selection",
                            scene.has_any_selection() && !comparing,
                            "Move this pin to the current selection",
                            "Select the intended region in the live scene first",
                        ) {
                            action(state, "reattach_comment", json!({"comment_id":c.id}));
                        }
                    }
                    if !comparing && thread_actions(ui, state, c, stale, linked, multiple_drafts) {
                        *send = Some(c.id);
                    }
                });
        })
        .response
    }
}

/// Returns true when the user asks to send this draft alone.
fn thread_actions(
    ui: &mut egui::Ui,
    state: &mut UiState,
    c: &SpatialComment,
    stale: bool,
    linked: Option<&crate::review::Revision>,
    multiple_drafts: bool,
) -> bool {
    let mut send = false;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().button_padding.x = 7.0;
        ui.spacing_mut().item_spacing.x = 5.0;
        ui.spacing_mut().interact_size.y = 27.0;
        ui.style_mut()
            .text_styles
            .insert(egui::TextStyle::Button, medium_font(13.0));
        ui.visuals_mut().widgets.inactive.weak_bg_fill = CARD_HI;
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
        if !c.is_general
            && !stale
            && ui
                .button(icon_text(icon::CROSSHAIR, "Locate"))
                .on_hover_text("Select and frame the pinned region")
                .clicked()
        {
            state.focus_comment = Some(c.id);
        }
        if let Some(place) = c.library.as_ref().filter(|_| !state.library.open)
            && ui
                .button(icon_text(icon::BOOKS, "Show in library"))
                .on_hover_text("Open the library at what this comment is about")
                .clicked()
        {
            state.show_in_library(c.id, place);
        }
        if c.draft && !c.resolved {
            if tool_button(
                ui,
                &icon_text(icon::PENCIL, "Edit draft"),
                state.feedback.edit.is_none() && linked.is_none(),
                "Change the wording without moving this pin",
                "Finish the current edit or review first",
            ) {
                state.feedback.edit = Some((c.id, c.comment.clone()));
                state.feedback.focus_input = Some(c.id);
                state.feedback.reply_to = None;
            }
            if multiple_drafts
                && linked.is_none()
                && ui
                    .button("Send")
                    .on_hover_text("Send only this draft to the agent")
                    .clicked()
            {
                send = true;
            }
            return;
        }
        if let Some(r) = linked {
            if r.status == RevisionStatus::ReadyForReview
                && ui.button(RichText::new("Review").color(READY)).on_hover_text("Compare before and after").clicked()
            {
                state.start_review(r.id);
            }
        } else {
            let (label, tip) = if c.resolved {
                (icon_text(icon::ARROW_COUNTER_CLOCKWISE, "Reopen"), "Send this comment to the agent again")
            } else {
                (icon_text(icon::CHECK, "Mark done"), "Close this comment without a revision")
            };
            // Work without a revision, as on the library, is judged with this button.
            let clicked = match Stage::of(c) {
                Stage::Review => primary(ui, &label, true),
                _ => ui.button(label).on_hover_text(tip).clicked(),
            };
            if clicked {
                action(
                    state,
                    "update_comment",
                    json!({"comment_id":c.id, "status":if c.resolved {"open"} else {"accepted"}, "author":"You"}),
                );
            }
        }
        let f = &mut state.feedback;
        if f.reply_to != Some(c.id) {
            let label = if f.replies.get(&c.id).is_some_and(|s| !s.trim().is_empty()) {
                "Resume reply"
            } else {
                "Reply"
            };
            let label = icon_text(icon::CHAT_CIRCLE, label);
            // An answer is what the agent is waiting for.
            let clicked = if Stage::of(c) == Stage::Replied { primary(ui, &label, true) } else { ui.button(label).clicked() };
            if clicked {
                f.reply_to = Some(c.id);
                f.expanded.insert(c.id);
                f.focus_input = Some(c.id);
            }
        }
    });
    if state.feedback.reply_to == Some(c.id) {
        reply_editor(ui, state, c.id);
    }
    send
}

fn thread_header(ui: &mut egui::Ui, c: &SpatialComment, state: &mut UiState, locked: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.spacing_mut().interact_size.y = 22.0;
        ui.spacing_mut().button_padding = egui::vec2(5.0, 1.0);
        ui.label(semibold(tag(c.id), 13.0).color(MUTED));
        let (label, color) = agent::badge(state, c);
        pill(ui, label, color);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
            crate::viewport_input::menu_button(
                ui,
                RichText::new(icon::DOTS_THREE).size(18.0).color(MUTED),
                |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(10.0, 6.0);
                    if ui.button("Copy text").clicked() {
                        ui.ctx().copy_text(c.comment.clone());
                        ui.close_menu();
                    }
                    if tool_button(
                        ui,
                        "Delete comment",
                        !locked,
                        "Delete this thread",
                        "Return to live and finish the linked revision first",
                    ) {
                        state.feedback.deleted = Some(Box::new(c.clone()));
                        action(state, "delete_comment", json!({"comment_id":c.id}));
                        ui.close_menu();
                    }
                },
            );
            ui.label(RichText::new(when(c.last_word_at())).small().color(SUBTLE));
        });
    });
    let (title, detail) = if let Some(place) = &c.library {
        (place.label(), "Feedback about the asset library, which every project shares".into())
    } else if c.is_general {
        (
            "Whole scene".into(),
            "Feedback about the entire scene".into(),
        )
    } else {
        comment_targets(c)
    };
    let glyph = if let Some(place) = &c.library {
        place_icon(place)
    } else if c.is_general {
        icon::GLOBE
    } else if c.volume.is_some() {
        icon::BOUNDING_BOX
    } else {
        icon::MAP_PIN
    };
    truncated(
        ui,
        semibold(icon_text(glyph, &title), 14.0).color(if c.is_general && c.library.is_none() { MUTED } else { ACCENT }),
        &detail,
    );
}

fn message(ui: &mut egui::Ui, author: &str, text: &str, at: u64, expanded: bool) -> bool {
    let user = crate::scene::is_user(author);
    let color = if user { ACCENT } else { READY };
    egui::Frame::new()
        .fill(FIELD.gamma_multiply(0.55))
        .inner_margin(9)
        .corner_radius(6)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            let glyph = if user { icon::USER_CIRCLE } else { icon::ROBOT };
            ui.horizontal(|ui| {
                ui.label(semibold(icon_text(glyph, if user { "You" } else { author }), 13.0).color(color));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(RichText::new(when(at)).small().color(SUBTLE));
                });
            });
            clamped_text(ui, text, 14.0, 20.0, TEXT, 2, expanded)
        })
        .inner
}

fn thread_body(ui: &mut egui::Ui, c: &SpatialComment, state: &mut UiState, searching: bool) {
    let expanded = searching || state.feedback.expanded.contains(&c.id);
    let mut more = clamped_text(ui, &c.comment, 15.0, 21.0, TEXT, 3, expanded);
    if !c.attachments.is_empty() {
        ui.horizontal_wrapped(|ui| {
            for path in &c.attachments {
                if let Ok(t) = load_screenshot(ui.ctx(), state, path) {
                    if ui
                        .add(
                            egui::Image::new((t.id(), t.size_vec2()))
                                .max_height(60.0)
                                .max_width(90.0)
                                .corner_radius(5)
                                .sense(egui::Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::ZoomIn)
                        .clicked()
                    {
                        state.lightbox = Some(path.clone());
                    }
                } else {
                    ui.label(small_muted("Image unavailable"))
                        .on_hover_text(path);
                }
            }
        });
    }
    // Older projects keep the agent's account only here, not in the thread.
    if let Some(update) = c.agent_reply.as_deref().filter(|s| !s.is_empty() && c.replies.iter().all(|r| r.text != *s)) {
        more |= message(ui, "Agent update", update, 0, expanded);
    }
    let replies = if !expanded && c.replies.len() > 1 {
        more = true;
        &c.replies[c.replies.len() - 1..]
    } else {
        &c.replies[..]
    };
    for r in replies {
        more |= message(ui, &r.author, &r.text, r.at, expanded);
    }
    if !searching && (more || c.replies.len() > 1) {
        let label = if expanded {
            "Show less".into()
        } else if c.replies.len() > 1 {
            format!("View thread · {} replies", c.replies.len())
        } else {
            "Show more".into()
        };
        if ui.link(RichText::new(label).small()).clicked() {
            if expanded {
                state.feedback.expanded.remove(&c.id);
            } else {
                state.feedback.expanded.insert(c.id);
            }
        }
    }
}

/// What the user did with an editor this frame.
#[derive(PartialEq)]
pub(super) enum Edited {
    No,
    Submit,
    Cancel,
    /// Escape: put it away, but keep the text.
    Close,
}

pub(super) fn inline_editor(
    ui: &mut egui::Ui,
    text: &mut String,
    focus: bool,
    placeholder: &str,
    label: &str,
) -> Edited {
    let response = ui.add(
        egui::TextEdit::multiline(text)
            .id_salt(label)
            .hint_text(hint(placeholder))
            .margin(egui::vec2(8.0, 6.0))
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
    if focus {
        response.request_focus();
        response.scroll_to_me(None);
    }
    let enter = response.has_focus()
        && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
    // Escape takes the focus away before the interface sees the key.
    if response.lost_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        return Edited::Close;
    }
    ui.horizontal(|ui| {
        let enabled = !text.trim().is_empty();
        let submit = primary(ui, label, enabled) || (enabled && enter);
        let cancel = ui.button("Cancel").clicked();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.available_width() > 48.0 {
                ui.label(small_muted(command_key("Enter")));
            }
        });
        match (submit, cancel) {
            (true, _) => Edited::Submit,
            (_, true) => Edited::Cancel,
            _ => Edited::No,
        }
    })
    .inner
}

fn draft_editor(ui: &mut egui::Ui, f: &mut Feedback) -> bool {
    let (id, text) = f.edit.as_mut().unwrap();
    let focus = f.focus_input.take_if(|target| *target == *id).is_some();
    let edited = inline_editor(ui, text, focus, "Describe your change…", "Save draft");
    if matches!(edited, Edited::Cancel | Edited::Close) {
        f.edit = None;
    }
    edited == Edited::Submit
}

fn reply_editor(ui: &mut egui::Ui, state: &mut UiState, id: u64) {
    let f = &mut state.feedback;
    let text = f.replies.entry(id).or_default();
    let focus = f.focus_input.take_if(|target| *target == id).is_some();
    let edited = inline_editor(ui, text, focus, "Write a reply…", "Send reply");
    if edited == Edited::No {
        return;
    }
    f.reply_to = None;
    if edited == Edited::Close {
        return;
    }
    let text = f.replies.remove(&id).unwrap();
    if edited == Edited::Submit {
        action(
            state,
            "update_comment",
            json!({"comment_id":id,"reply":text.trim(),"author":"You"}),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use egui::{Event, Key, Modifiers};

    #[test]
    fn immediate_and_individual_sends_leave_other_drafts_private() {
        let mut scene = Scene::empty();
        let mut state = UiState::default();
        scene.add_mesh_object("Lamp", Mesh::cube(1.0), [1.0; 3]);
        state.comment_draft = "Warm the light".into();
        state.draft_attachments.push("reference.png".into());
        state.constraint_draft = "Keep the base".into();
        post_comment(&mut scene, &mut state, false);
        let first = scene.comments[0].id;
        assert_eq!(scene.feedback_batch, 0);
        assert_eq!(scene.comments[0].attachments, ["reference.png"]);
        assert!(scene.comments[0].comment.contains("Keep the base"));
        assert!(!scene.comments[0].is_general);
        state.comment_draft = "Move the camera".into();
        post_comment(&mut scene, &mut state, true);
        state.auto_send = true;
        state.comment_draft = "More contrast".into();
        post_comment(&mut scene, &mut state, true);
        assert_eq!(scene.feedback_batch, 1);
        assert_eq!(scene.draft_count(), 2);
        assert!(!scene.comments[2].draft);
        assert!(scene.comments[2].is_general && scene.comments[2].attachments.is_empty());
        assert!(scene.send_draft(first));
        assert!(!scene.send_draft(first));
        assert_eq!(scene.feedback_batch, 2);
        assert!(scene.comments[1].draft);
        send_all(&mut scene, &mut state);
        assert_eq!(scene.draft_count(), 0);
        assert_eq!(scene.feedback_batch, 3);
    }

    #[test]
    fn thread_links_reveal_filtered_multi_part_discussions_without_losing_input() {
        let mut scene = Scene::empty();
        for part in ["Arch", "Pillar"] {
            let i = scene.add_mesh_object(part, Mesh::cube(1.0), [1.0; 3]);
            scene.objects[i].mesh.selected_faces.insert(0);
        }
        let id = scene.objects[1].id;
        scene.region_labels.insert((id, 0), "South edge".into());
        let mut c = scene.add_comment_for_selection("Bevel", 0.2).unwrap();
        c.replies.push(crate::scene::CommentReply::new("Agent", "Check the clearance"));
        scene.objects[0].mesh.selected_faces.clear();
        assert!(on_parts(&c, &selected_parts(&scene)));
        assert!(matches_search(&c, "south edge"));
        assert!(matches_search(&c, "clearance"));
        scene.selection_volume = Some(crate::scene::SelectionVolume::new(Vec3::ZERO, Vec3::ONE));
        scene.focus_comment(c.id).unwrap();
        assert!(scene.selection_volume.is_none());
        assert!(matches_search(&c, "#01"));
        assert!(!matches_search(&c, "north"));
        let mut state = UiState::default();
        state.show_part_feedback(id);
        state.feedback.filter = Filter::Done;
        state.feedback.search = "north".into();
        state.comment_draft = "Still writing".into();
        state.compose_comment();
        state.show_thread(&scene, c.id);
        assert!(state.feedback.filter == Filter::Active);
        assert!(state.feedback.filter.matches(&c));
        assert!(state.feedback.part.is_none() && state.feedback.search.is_empty());
        assert!(state.feedback.expanded.contains(&c.id));
        assert_eq!(state.feedback.scroll_to, Some(c.id));
        assert_eq!(state.comment_draft, "Still writing");

        // Opening a resolved comment switches to All so it is never hidden.
        scene.set_comment_status(c.id, CommentStatus::Accepted).unwrap();
        state.feedback.filter = Filter::Active;
        state.show_thread(&scene, c.id);
        assert!(state.feedback.filter == Filter::All);
        assert!(state.feedback.filter.matches(&scene.comments[0]));
    }

    #[test]
    fn keyboard_submission_and_editing_in_a_narrow_panel() {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut scene = Scene::empty();
        let mut state = UiState::default();
        state.compose_comment();
        let frame = |scene: &mut Scene, state: &mut UiState, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(288.0, 580.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        comments_tab(ui, scene, state, false);
                        assert!(ui.min_rect().width() <= 289.0, "{:?}", ui.min_rect());
                    });
            });
        };
        let submit = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        frame(&mut scene, &mut state, vec![]);
        frame(
            &mut scene,
            &mut state,
            vec![Event::Text("New skylight".into()), submit.clone()],
        );
        assert_eq!(scene.draft_count(), 1);
        assert_eq!(scene.comments[0].comment, "New skylight");
        assert!(!state.feedback.composing);
        let id = scene.comments[0].id;
        state.feedback.edit = Some((id, "Larger skylight".into()));
        state.feedback.focus_input = Some(id);
        frame(&mut scene, &mut state, vec![]);
        frame(&mut scene, &mut state, vec![submit]);
        assert_eq!(scene.comments[0].comment, "Larger skylight");
        assert_eq!(scene.feedback_batch, 0);
        assert!(state.feedback.filter == Filter::Active);
        assert_eq!(state.status_message, "Updated draft #01");
        frame(&mut scene, &mut state, vec![]);
    }

    #[test]
    fn editing_and_sending_drafts_keep_current_filter_and_empty_send_is_noop() {
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut scene = Scene::empty();
        let mut state = UiState::default();
        let first = scene.add_general_comment("First draft").id;
        scene.comments.last_mut().unwrap().draft = true;
        let second = scene.add_general_comment("Second draft").id;
        scene.comments.last_mut().unwrap().draft = true;
        let resolved = scene.add_general_comment("Old note").id;
        scene
            .set_comment_status(resolved, CommentStatus::Accepted)
            .unwrap();

        state.feedback.filter = Filter::Drafts;
        state.feedback.edit = Some((first, "First draft refined".into()));
        state.feedback.focus_input = Some(first);
        let submit = Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        let frame = |scene: &mut Scene, state: &mut UiState, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(340.0, 580.0),
                )),
                events,
                ..Default::default()
            };
            let _ = ctx.run(input, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE)
                    .show(ctx, |ui| {
                        comments_tab(ui, scene, state, false);
                    });
            });
        };
        frame(&mut scene, &mut state, vec![]);
        frame(&mut scene, &mut state, vec![submit]);
        assert_eq!(scene.comments[0].comment, "First draft refined");
        assert!(
            state.feedback.filter == Filter::Drafts,
            "saving a draft edit should stay on the Drafts filter"
        );

        // Sending every remaining draft leaves no drafts; calling send_all again is a no-op.
        send_all(&mut scene, &mut state);
        assert_eq!(scene.draft_count(), 0);
        assert!(state.feedback.filter == Filter::Active);
        assert!(!scene.comments.iter().find(|c| c.id == second).unwrap().draft);
        state.scene_dirty_for_disk = false;
        let batch = scene.feedback_batch;
        send_all(&mut scene, &mut state);
        assert!(!state.scene_dirty_for_disk);
        assert_eq!(scene.feedback_batch, batch);
    }

    #[test]
    fn review_split_preview_survives_the_same_frame() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Cube", Mesh::cube(1.0), [0.8; 3]);
        let cid = scene.add_general_comment("Bevel edges").id;
        let rid = scene.begin_revision("Bevel".into(), Some(cid)).unwrap();
        scene.finish_revision(rid, "Beveled".into(), vec![]).unwrap();

        let ctx = egui::Context::default();
        apply_theme(&ctx);
        let mut state = UiState::default();
        let mut view_changed = false;
        // Frame 1: locate the "Review" button rendered inside draw_review_panel.
        let mut review_pos = None;
        let run_panel = |scene: &mut Scene,
                         state: &mut UiState,
                         view_changed: &mut bool,
                         events: Vec<Event>| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                let comparing = scene.preview_revision.is_some();
                if !comparing {
                    state.compare_split = None;
                }
                draw_review_panel(ctx, scene, state, comparing, view_changed);
            })
        };
        let out = run_panel(&mut scene, &mut state, &mut view_changed, vec![]);
        for shape in &out.shapes {
            if let egui::epaint::Shape::Text(t) = &shape.shape {
                if t.galley.text() == "Review" {
                    review_pos = Some(t.pos + t.galley.size() * 0.5);
                }
            }
        }
        let pos = review_pos.expect("Review button should be rendered on linked comment");
        // Frame 2: click the Review button.
        let _ = run_panel(
            &mut scene,
            &mut state,
            &mut view_changed,
            vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: Modifiers::NONE,
                },
                Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                },
            ],
        );
        assert_eq!(state.compare_split, Some(0.5));
        assert_eq!(state.review_tab, 1);
        assert!(state
            .actions
            .iter()
            .any(|a| a.tool == "preview_revision"));
    }

    /// The panel, the keys of the comparison and the toast, without a GPU.
    struct Window {
        ctx: egui::Context,
        editor: crate::comment_loop_tests::Editor,
        texts: Vec<(String, egui::Pos2)>,
    }

    impl Window {
        fn new(comments: &[&str]) -> Self {
            let ctx = egui::Context::default();
            apply_theme(&ctx);
            let mut editor = crate::comment_loop_tests::Editor::new();
            for text in comments {
                editor.scene.add_general_comment(*text);
            }
            let mut w = Self { ctx, editor, texts: Vec::new() };
            w.frame(vec![]);
            w
        }

        /// One frame, then the commands it asked for, as in `main.rs`.
        fn frame(&mut self, events: Vec<Event>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 1600.0))),
                events,
                ..Default::default()
            };
            let crate::comment_loop_tests::Editor { scene, ui, .. } = &mut self.editor;
            let output = self.ctx.run(input, |ctx| {
                let comparing = scene.preview_revision.is_some();
                draw_review_panel(ctx, scene, ui, comparing, &mut false);
                if comparing && !ctx.wants_keyboard_input() {
                    comparison_keys(ctx, scene, ui);
                }
                scene.library.sync();
                draw_library_view(ctx, scene, &OrbitCamera::default(), ui, comparing);
                draw_toast(ctx, scene, ui, None);
            });
            self.texts = output
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos + t.galley.size() * 0.5)),
                    _ => None,
                })
                .collect();
            for a in std::mem::take(&mut self.editor.ui.actions) {
                let r = self.editor.call(&a.tool, a.args.clone());
                assert!(r.ok, "{}: {}", a.tool, r.message);
                after_action(&mut self.editor.ui, &a, &r, &mut OrbitCamera::default(), None);
            }
        }

        /// A tool call by the agent, as `main.rs` handles it.
        fn agent(&mut self, tool: &str, args: serde_json::Value) -> serde_json::Value {
            let call = self.editor.ui.agent.begin(tool, &args, &self.editor.scene);
            let r = self.editor.call(tool, args);
            if let Some(call) = call {
                self.editor.ui.agent.end(call, r.ok, &r.message);
            }
            assert!(r.ok, "{tool}: {}", r.message);
            self.frame(vec![]);
            self.frame(vec![]);
            r.data
        }

        fn at(&self, text: &str) -> egui::Pos2 {
            let found = self.texts.iter().find(|(t, _)| t.contains(text));
            found.unwrap_or_else(|| panic!("no “{text}” in {:?}", self.texts)).1
        }

        fn shows(&self, text: &str) -> bool {
            self.texts.iter().any(|(t, _)| t.contains(text))
        }

        fn click(&mut self, text: &str) {
            self.click_at(self.at(text));
        }

        /// Clicks what was drawn last, which is what lies on top of the panel.
        fn click_on_top(&mut self, text: &str) {
            let found = self.texts.iter().rev().find(|(t, _)| t.contains(text));
            self.click_at(found.unwrap_or_else(|| panic!("no “{text}” in {:?}", self.texts)).1);
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            let button = |pressed| Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            };
            self.frame(vec![Event::PointerMoved(pos), button(true)]);
            self.frame(vec![button(false)]);
            self.frame(vec![]);
            self.frame(vec![]);
        }

        fn key(&mut self, key: Key, modifiers: Modifiers) {
            self.frame(vec![Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.frame(vec![]);
        }
    }

    #[test]
    fn the_panel_says_what_the_agent_does_and_what_it_waits_for() {
        let mut w = Window::new(&["Rounder corners", "A taller back"]);
        w.agent("get_comments", json!({}));
        assert!(w.shows("Reading") && w.shows("Read by the agent"));
        let id = w.agent("begin_revision", json!({"label": "Round corners", "comment_ids": [1]}))["revision_id"].clone();
        w.agent("report_progress", json!({"text": "Rounding the front", "comment_id": 1, "step": 1, "steps": 3}));
        assert!(w.shows("Rounding the front") && w.shows("Step 1 of 3") && w.shows("Working on #01 first"));
        assert_eq!(agent::window_title(&w.editor.scene, &w.editor.ui), "Working on #01 · Anima Engine");
        w.editor.ui.agent.pretend_silence(std::time::Duration::from_secs(200));
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(w.shows("No sign of the agent for 3m 20s") && w.shows("Silent for 3m 20s"));
        w.agent("add_primitive", json!({"shape": "cube", "name": "Corner"}));
        assert!(!w.shows("No sign of the agent") && w.shows("Building"));
        w.agent("finish_revision", json!({"revision_id": id, "summary": "Rounder"}));
        assert!(w.shows("The agent can start on these once you have reviewed “Round corners”"));
        assert_eq!(agent::window_title(&w.editor.scene, &w.editor.ui), "Ready for your review · Anima Engine");
    }

    #[test]
    fn feedback_on_a_folder_is_written_sent_and_judged_in_the_library() {
        let root = std::env::temp_dir().join(format!("rust_modeler_library_column_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut w = Window::new(&["Rounder corners"]);
        for (name, place) in [("Barrel", "Castle/Props"), ("Gate", "Castle/Walls")] {
            w.agent("library_save_asset", json!({"name": name, "all": true, "collection": place, "thumbnail": false}));
        }
        open_library(&mut w.editor.ui);
        w.frame(vec![]);
        w.frame(vec![]);

        // The folder is picked on the left, and the comment is written beside its assets.
        w.click("Props");
        w.click(&icon_text(icon::CHAT_CIRCLE_TEXT, "Comment"));
        w.frame(vec![Event::Text("Too few barrels".into())]);
        w.key(Key::Enter, Modifiers::COMMAND);
        let library = |w: &Window| w.editor.scene.library.comments.clone();
        let id = library(&w)[0].id;
        assert_eq!(library(&w)[0].library, Some(LibraryPlace::Collection("Castle/Props".into())));
        assert!(library(&w)[0].draft && w.shows("1 unsent draft") && w.shows("Too few barrels"));
        // The draft is reworded where it stands, and Escape leaves the window open.
        w.click("Edit draft");
        w.frame(vec![Event::Text("!".into())]);
        w.key(Key::Enter, Modifiers::COMMAND);
        assert_eq!(library(&w)[0].comment.len(), "Too few barrels!".len());
        w.click_on_top("Send to agent");
        assert!(!library(&w)[0].draft && w.editor.scene.draft_count() == 0);

        // Another folder shows its own feedback, and says that there is more.
        w.click("Walls");
        assert!(!w.shows("Too few barrels") && w.shows("1 more in the rest of the library"));
        w.click("1 more in the rest of the library");
        assert!(w.shows("Too few barrels"));

        // The agent finishes it without a revision. The panel lists it with the comments on parts.
        w.agent("get_comments", json!({}));
        w.agent("update_comment", json!({"comment_id": id, "status": "ready_for_review", "reply": "Added two"}));
        assert!(w.shows("Ready for review") && w.shows("Added two") && w.shows("Mark done"));
        w.key(Key::Escape, Modifiers::NONE);
        assert!(!w.editor.ui.library.open && w.shows("Castle › Props") && w.shows("L01") && w.shows("#01"));
        w.click("Show in library");
        assert!(w.editor.ui.library.open);
        assert_eq!(w.editor.ui.library.collection.as_deref(), Some("Castle/Props"));
        w.click_on_top("Mark done");
        assert!(library(&w)[0].resolved && w.shows("Show 1 done"));
        assert!(!w.editor.scene.comments[0].resolved, "the comment on the scene was not meant");

        // Escape leaves the comment being written before it closes the library.
        w.click("Comment on “Props”");
        w.key(Key::Escape, Modifiers::NONE);
        assert!(w.editor.ui.library.open && w.editor.ui.library.notes.on.is_none());
        w.key(Key::Escape, Modifiers::NONE);
        assert!(!w.editor.ui.library.open);

        // A deleted one comes back from the toast.
        let before = library(&w);
        w.editor.ui.feedback.deleted = Some(Box::new(before[0].clone()));
        action(&mut w.editor.ui, "delete_comment", json!({"comment_id": id}));
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(library(&w).is_empty());
        w.click("Undo");
        assert_eq!(library(&w), before);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_comment_being_written_keeps_its_place_in_the_library() {
        let root = std::env::temp_dir().join(format!("rust_modeler_library_moves_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
        let mut w = Window::new(&["Rounder corners"]);
        w.agent("library_save_asset", json!({"name": "Barrel", "all": true, "collection": "Castle/Props", "thumbnail": false}));
        open_library(&mut w.editor.ui);
        w.frame(vec![]);
        w.frame(vec![]);
        let places = |w: &Window| w.editor.scene.library.comments.iter().filter_map(|c| c.library.clone()).collect::<Vec<_>>();
        let folder = LibraryPlace::Collection("Fortress/Items".into());

        // The agent renames the collection and then the folder while the user is typing.
        w.click("Props");
        w.click(&icon_text(icon::CHAT_CIRCLE_TEXT, "Comment"));
        w.frame(vec![Event::Text("Too few barrels".into())]);
        w.agent("library_edit_collection", json!({"collection": "Castle", "new_name": "Fortress"}));
        w.agent("library_edit_collection", json!({"collection": "Fortress/Props", "new_name": "Items"}));
        assert_eq!(w.editor.ui.library.notes.on, Some(folder.clone()));
        w.key(Key::Enter, Modifiers::COMMAND);
        assert_eq!(places(&w), std::slice::from_ref(&folder));

        // An asset that is moved, and a new one with its old name, which is not meant.
        let asset = w.editor.ui.library.sections[0].subsections[0].assets[0].reference();
        w.editor.ui.library.notes.write(LibraryPlace::Asset(asset));
        w.frame(vec![]);
        w.frame(vec![Event::Text("Add rings".into())]);
        w.agent("library_move_asset", json!({"asset": "Barrel", "section": "Wood", "subsection": "Round", "name": "Cask"}));
        w.agent("library_save_asset", json!({"name": "Barrel", "all": true, "thumbnail": false}));
        w.key(Key::Enter, Modifiers::COMMAND);
        let cask = LibraryPlace::Asset("Wood/Round/Cask".into());
        assert_eq!(places(&w), [folder.clone(), cask.clone()]);

        // A place that is gone takes no comment, and the text is not lost.
        w.editor.ui.library.notes.write(cask.clone());
        w.frame(vec![]);
        w.frame(vec![Event::Text("Darker wood".into())]);
        w.agent("library_delete_asset", json!({"asset": "Wood/Round/Cask"}));
        w.key(Key::Enter, Modifiers::COMMAND);
        assert_eq!(places(&w), [folder, cask]);
        let ui = &w.editor.ui;
        assert!(ui.last_error.as_ref().unwrap().contains("“Cask” is no longer in the library"));
        assert_eq!((&ui.library.notes.on, ui.library.notes.text.as_str()), (&None, "Darker wood"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_window_without_an_agent_says_how_to_get_one() {
        let mut w = Window::new(&["Rounder corners"]);
        assert!(w.shows("No agent is listening yet"));
        w.click("Copy what to tell your agent");
        assert!(w.shows("Copied. Paste it into your agent."));
        w.editor.ui.agent.begin("get_feedback_state", &json!({"new_wait": true}), &w.editor.scene);
        w.frame(vec![]);
        w.frame(vec![]);
        assert!(!w.shows("Copy what to tell your agent"));
    }

    #[test]
    fn progress_that_cannot_be_shown_is_refused() {
        let mut w = Window::new(&["Rounder corners"]);
        for bad in [
            json!({"text": " "}),
            json!({"text": "Rounding", "comment_id": 9}),
            json!({"text": "Rounding", "step": 1}),
            json!({"text": "Rounding", "step": 4, "steps": 3}),
        ] {
            assert!(!w.editor.call("report_progress", bad.clone()).ok, "{bad}");
        }
    }

    #[test]
    fn what_needs_the_user_comes_first() {
        let mut w = Window::new(&["Old question", "Being worked on", "Just sent", "Not sent"]);
        w.editor.scene.comments[3].draft = true;
        w.editor.scene.comments[1].status = CommentStatus::InProgress;
        w.editor.scene.comments[2].at += 5;
        assert!(w.editor.call("update_comment", json!({"comment_id":1,"reply":"Which one?"})).ok);
        w.frame(vec![]);
        w.frame(vec![]);
        let order = ["Your turn", "Old question", "Which one?", "Not sent", "With the agent", "No agent is listening", "Being worked on", "Just sent"];
        for pair in order.windows(2) {
            assert!(w.at(pair[0]).y < w.at(pair[1]).y, "{pair:?}");
        }
        w.agent("get_scene_info", json!({}));
        assert!(w.shows("The agent is busy"));
        w.agent("get_comments", json!({}));
        assert!(w.shows("The agent has read these"));

        // Escape puts the answer away without losing it; sending it gives the turn to the agent.
        let batch = w.editor.scene.feedback_batch;
        w.click("Reply");
        w.frame(vec![Event::Text("The left one".into())]);
        w.key(Key::Escape, Modifiers::NONE);
        assert!(w.shows("Resume reply"));
        assert_eq!(w.editor.scene.comments[0].replies.len(), 1);
        w.click("Resume reply");
        w.key(Key::Enter, Modifiers::COMMAND);
        assert_eq!(w.editor.scene.comments[0].replies[1].text, "The left one");
        assert_eq!(w.editor.scene.feedback_batch, batch + 1);
        w.frame(vec![]);
        assert!(!w.shows("Your turn") && w.shows("Sent your reply to the agent"));
    }

    #[test]
    fn a_deleted_comment_can_be_brought_back() {
        let mut w = Window::new(&["First", "Second", "Third"]);
        let before = serde_json::to_value(&w.editor.scene.comments).unwrap();
        w.editor.ui.feedback.deleted = Some(Box::new(w.editor.scene.comments[1].clone()));
        action(&mut w.editor.ui, "delete_comment", json!({"comment_id": 2}));
        w.frame(vec![]);
        assert_eq!(w.editor.scene.comments.len(), 2);
        w.frame(vec![]);
        w.frame(vec![]);
        w.click("Undo");
        assert_eq!(serde_json::to_value(&w.editor.scene.comments).unwrap(), before);
    }

    #[test]
    fn a_review_from_the_first_click_to_the_verdict() {
        let mut w = Window::new(&["Taller", "Warmer"]);
        let begin = |w: &mut Window| {
            let r = w.editor.call("begin_revision", json!({"label":"Taller and warmer","comment_ids":[1,2]}));
            w.editor.scene.objects[0].transform.scale.y = 2.0;
            assert!(w.editor.call("finish_revision", json!({"revision_id":r.data["revision_id"],"summary":"Both done"})).ok);
            w.frame(vec![]);
            r.data["revision_id"].as_u64().unwrap()
        };
        let id = begin(&mut w);
        w.click("Review changes");
        assert_eq!(w.editor.scene.preview_revision, Some((id, false)));
        assert_eq!(w.editor.ui.compare_split, Some(0.5));
        assert_eq!(w.editor.ui.frame_changes.take(), Some((id, None)));
        w.key(Key::Space, Modifiers::NONE);
        assert_eq!((w.editor.scene.preview_revision, w.editor.ui.compare_split), (Some((id, true)), None));
        w.key(Key::Space, Modifiers::NONE);
        assert_eq!(w.editor.scene.preview_revision, Some((id, false)));

        // A space in the notes is a space, and Escape closes the notes, not the comparison.
        w.click("Request changes");
        w.frame(vec![Event::Text("Not so".into())]);
        w.key(Key::Space, Modifiers::NONE);
        w.frame(vec![Event::Text(" tall".into())]);
        w.key(Key::Escape, Modifiers::NONE);
        assert_eq!(w.editor.scene.preview_revision, Some((id, false)));
        assert!(w.editor.ui.request_changes_for.is_none());
        w.click("Request changes");
        w.key(Key::Enter, Modifiers::COMMAND);
        assert_eq!(w.editor.scene.comments[1].replies.last().unwrap().text, "Not so tall");
        assert_eq!((w.editor.ui.review_tab, w.editor.scene.preview_revision), (0, None));

        // Thrown away without a word: the threads say so, and it is the agent's move.
        let id = begin(&mut w);
        w.editor.ui.show_review(id);
        w.frame(vec![]);
        w.frame(vec![]);
        w.click(icon::ARROW_U_UP_LEFT);
        let last = w.editor.scene.comments[0].replies.last().unwrap();
        assert!(last.by_user() && last.text.contains("without notes"), "{}", last.text);
        assert!(w.editor.scene.comments[0].awaits_agent());

        // Escape leaves the comparison and keeps the decision open; accepting closes both.
        let id = begin(&mut w);
        w.click("Review changes");
        w.key(Key::Escape, Modifiers::NONE);
        assert!(w.editor.scene.preview_revision.is_none());
        assert!(w.editor.scene.pending_revision_for(1).is_some_and(|r| r.id == id));
        w.click("Accept");
        assert!(w.editor.scene.comments.iter().all(|c| c.resolved));
        assert!(w.shows("All caught up") && w.shows("Accepted “Taller and warmer”"));
    }

    #[test]
    fn escape_closes_draft_editor_and_active_filter_excludes_accepted() {
        let mut w = Window::new(&[]);
        let id = w.editor.scene.add_general_comment("Draft note").id;
        w.editor.scene.comments[0].draft = true;
        w.editor.ui.feedback.edit = Some((id, "Draft note edited".into()));
        w.editor.ui.feedback.focus_input = Some(id);
        w.frame(vec![]);
        w.key(Key::Escape, Modifiers::NONE);
        assert!(w.editor.ui.feedback.edit.is_none(), "Escape must close the draft editor");

        // An Accepted comment (even if resolved flag is false) must not match Filter::Active.
        let mut c = w.editor.scene.comments[0].clone();
        c.draft = false;
        c.resolved = false;
        c.status = crate::scene::CommentStatus::Accepted;
        assert!(!Filter::Active.matches(&c));
        assert!(Filter::Done.matches(&c));
    }
}
