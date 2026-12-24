//! Feedback navigation and thread cards. Only saved comments belong to the scene.
use super::*;
use serde_json::json;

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
            Self::Active => !c.resolved,
            Self::Drafts => c.draft && !c.resolved,
            Self::Review => effective_status(c) == CommentStatus::ReadyForReview,
            Self::Done => effective_status(c) == CommentStatus::Accepted,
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
        let target = scene.comments.iter().find(|c| c.id == id);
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
}

fn matches_search(c: &SpatialComment, query: &str) -> bool {
    let contains = |s: &str| s.to_lowercase().contains(query);
    query.is_empty()
        || contains(&format!("#{:02}", c.id))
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
    let n = scene.send_drafts();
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
                    ui.label(small_muted(format!("Editing draft #{id:02}")));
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
    ui.scope(|ui| {
        ui.spacing_mut().button_padding.x = 6.0;
        choice_strip(
            ui,
            &mut f.filter,
            &[
                (Filter::Active, "Active".into(), "All unfinished feedback"),
                (Filter::Drafts, "Drafts".into(), "Unsent comments"),
                (Filter::Review, "Review".into(), "Ready for review"),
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
    if !comparing && (state.feedback.composing || scene.comments.is_empty()) {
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
            !scene
                .comments
                .iter()
                .any(|c| c.id == *id && c.draft && !c.resolved)
        }) {
            state.feedback.edit = None;
        }
        if state
            .feedback
            .reply_to
            .is_some_and(|id| !scene.comments.iter().any(|c| c.id == id))
        {
            state.feedback.reply_to = None;
        }
        let drafts = scene.draft_count();
        if drafts > 0 {
            draft_bar(ui, scene, state, drafts);
        }
        if let Some(r) = scene
            .revisions
            .iter()
            .rev()
            .find(|r| r.status == RevisionStatus::ReadyForReview)
        {
            ui.horizontal(|ui| {
                if ui
                    .link(
                        semibold(
                            icon_text(icon::GIT_DIFF, &format!("Review revision #{:02}", r.id)),
                            13.5,
                        )
                        .color(READY),
                    )
                    .clicked()
                {
                    state.review_tab = 1;
                }
                truncated(ui, small_muted(&r.label), &r.label);
            });
        }
    }

    let f = &mut state.feedback;
    let parts = filters(ui, scene, f);
    let query = f.search.trim().to_lowercase();
    let filter = f.filter;
    let selected_only = f.selected_only || f.part.is_some();
    let scroll = f.scroll_to.take();
    let mut save_edit = None;
    let mut send = None;
    let multiple_drafts = scene.draft_count() > 1;
    let revision = scene.revisions.iter().rev().find(|r| {
        matches!(
            r.status,
            RevisionStatus::InProgress | RevisionStatus::ReadyForReview
        )
    });
    egui::ScrollArea::vertical()
        .id_salt("feedback_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut shown = 0;
            for c in scene.comments.iter().rev() {
                if !filter.matches(c)
                    || selected_only && !on_parts(c, &parts)
                    || !matches_search(c, &query)
                {
                    continue;
                }
                shown += 1;
                let active = scene.active_comment_id == Some(c.id);
                let linked = revision.filter(|r| r.answers(c.id));
                let stale = scene.comment_needs_reattachment(c);
                let response = ui.push_id(c.id, |ui| {
                    card()
                        .fill(if active {
                            Color32::from_rgb(39, 36, 58)
                        } else {
                            CARD
                        })
                        .stroke(egui::Stroke::new(
                            1.0_f32,
                            if active {
                                ACCENT.gamma_multiply(0.65)
                            } else {
                                BORDER
                            },
                        ))
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 7.0;
                            thread_header(ui, c, state, comparing || linked.is_some());
                            if !comparing
                                && state
                                    .feedback
                                    .edit
                                    .as_ref()
                                    .is_some_and(|(id, _)| *id == c.id)
                            {
                                if draft_editor(ui, &mut state.feedback) {
                                    save_edit = Some(c.id);
                                }
                                return;
                            }
                            thread_body(ui, c, state, !query.is_empty());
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
                            if !comparing
                                && thread_actions(ui, state, c, stale, linked, multiple_drafts)
                            {
                                send = Some(c.id);
                            }
                        })
                        .response
                });
                if scroll == Some(c.id) {
                    response.inner.scroll_to_me(Some(egui::Align::TOP));
                }
                ui.add_space(3.0);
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
                    if !scene.comments.is_empty() && ui.link("Show all comments").clicked() {
                        state.feedback.filter = Filter::All;
                        state.feedback.search.clear();
                        state.feedback.selected_only = false;
                        state.feedback.part = None;
                    }
                });
            }
        });
    if let Some(id) = send {
        if scene.send_draft(id) {
            state.scene_dirty_for_disk = true;
            state.status_message = format!("Sent comment #{id:02} to the agent");
            if state.feedback.filter == Filter::Drafts && scene.draft_count() == 0 {
                state.feedback.filter = Filter::Active;
            }
            if state.feedback.filter != Filter::Drafts {
                state.feedback.scroll_to = Some(id);
            }
        }
    }
    if let Some(id) = save_edit {
        if let Some((_, text)) = state.feedback.edit.take() {
            if let Some(c) = scene
                .comments
                .iter_mut()
                .find(|c| c.id == id && c.draft && !c.resolved)
            {
                c.comment = text.trim().to_owned();
                if !query.is_empty() && !matches_search(c, &query) {
                    state.feedback.search.clear();
                }
                state.scene_dirty_for_disk = true;
                state.status_message = format!("Updated draft #{id:02}");
                state.feedback.scroll_to = Some(id);
            }
        }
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
            if r.status == RevisionStatus::ReadyForReview && primary(ui, "Review", true) {
                state.compare_split = Some(0.5);
                action(
                    state,
                    "preview_revision",
                    json!({"revision_id":r.id,"before":false}),
                );
                state.review_tab = 1;
            }
        } else if ui
            .button(if c.resolved {
                icon_text(icon::ARROW_COUNTER_CLOCKWISE, "Reopen")
            } else {
                icon_text(icon::CHECK, "Accept")
            })
            .clicked()
        {
            action(
                state,
                "update_comment",
                json!({"comment_id":c.id, "status":if c.resolved {"open"} else {"accepted"}, "author":"You"}),
            );
        }
        let f = &mut state.feedback;
        if f.reply_to != Some(c.id) {
            let label = if f.replies.get(&c.id).is_some_and(|s| !s.trim().is_empty()) {
                "Resume reply"
            } else {
                "Reply"
            };
            if ui.button(icon_text(icon::CHAT_CIRCLE, label)).clicked() {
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
    let status = effective_status(c);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.spacing_mut().interact_size.y = 22.0;
        ui.spacing_mut().button_padding = egui::vec2(5.0, 1.0);
        ui.label(semibold(format!("#{:02}", c.id), 13.0).color(MUTED));
        if c.draft && !c.resolved {
            pill(ui, "Draft", WARN);
        } else {
            pill(ui, status.label(), comment_status_color(status));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.visuals_mut().widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
            ui.menu_button(
                RichText::new(icon::DOTS_THREE).size(18.0).color(MUTED),
                |ui| {
                    ui.spacing_mut().button_padding = egui::vec2(10.0, 6.0);
                    if tool_button(
                        ui,
                        "Delete comment",
                        !locked,
                        "Delete this thread",
                        "Return to live and finish the linked revision first",
                    ) {
                        action(state, "delete_comment", json!({"comment_id":c.id}));
                        ui.close_menu();
                    }
                },
            );
        });
    });
    let (title, detail) = if c.is_general {
        (
            "Whole scene".into(),
            "Feedback about the entire scene".into(),
        )
    } else {
        comment_targets(c)
    };
    let glyph = if c.is_general {
        icon::GLOBE
    } else if c.volume.is_some() {
        icon::BOUNDING_BOX
    } else {
        icon::MAP_PIN
    };
    truncated(
        ui,
        semibold(icon_text(glyph, &title), 14.0).color(if c.is_general { MUTED } else { ACCENT }),
        &detail,
    );
}

fn message(ui: &mut egui::Ui, author: &str, text: &str, expanded: bool) -> bool {
    let user = author.eq_ignore_ascii_case("user") || author.eq_ignore_ascii_case("you");
    let color = if user { ACCENT } else { READY };
    egui::Frame::new()
        .fill(FIELD.gamma_multiply(0.55))
        .inner_margin(9)
        .corner_radius(6)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 2.0;
            let glyph = if user { icon::USER_CIRCLE } else { icon::ROBOT };
            ui.label(
                semibold(icon_text(glyph, if user { "You" } else { author }), 13.0).color(color),
            );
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
        more |= message(ui, "Agent update", update, expanded);
    }
    let replies = if !expanded && c.replies.len() > 1 {
        more = true;
        &c.replies[c.replies.len() - 1..]
    } else {
        &c.replies[..]
    };
    for r in replies {
        more |= message(ui, &r.author, &r.text, expanded);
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

fn inline_editor(
    ui: &mut egui::Ui,
    text: &mut String,
    focus: bool,
    placeholder: &str,
    label: &str,
) -> (bool, bool) {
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
    ui.horizontal(|ui| {
        let enabled = !text.trim().is_empty();
        let submit = primary(ui, label, enabled) || (enabled && enter);
        (submit, ui.button("Cancel").clicked())
    })
    .inner
}

fn draft_editor(ui: &mut egui::Ui, f: &mut Feedback) -> bool {
    let (id, text) = f.edit.as_mut().unwrap();
    let focus = f.focus_input.take_if(|target| *target == *id).is_some();
    let (save, cancel) = inline_editor(ui, text, focus, "Describe your change…", "Save draft");
    if cancel {
        f.edit = None;
    }
    save
}

fn reply_editor(ui: &mut egui::Ui, state: &mut UiState, id: u64) {
    let f = &mut state.feedback;
    let text = f.replies.entry(id).or_default();
    let focus = f.focus_input.take_if(|target| *target == id).is_some();
    let (post, cancel) = inline_editor(ui, text, focus, "Write a reply…", "Post reply");
    if post || cancel {
        f.reply_to = None;
        let text = f.replies.remove(&id).unwrap();
        if post {
            action(
                state,
                "update_comment",
                json!({"comment_id":id,"reply":text.trim(),"author":"You"}),
            );
        }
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
}
