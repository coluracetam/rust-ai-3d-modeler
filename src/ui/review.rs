//! Right-hand review panel: comment composer, revisions tab and screenshot loading.
use super::*;

pub(super) fn draw_review_panel(
    ctx: &egui::Context,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
    view_changed: &mut bool,
) {
    use serde_json::json;
    egui::SidePanel::right("review_panel")
        .default_width((ctx.screen_rect().width() * 0.30).clamp(328.0, 390.0))
        .width_range(320.0..=500.0)
        .frame(egui::Frame::new().fill(PANEL).inner_margin(16))
        .show(ctx, |ui| {
            state.feedback.hovered = None;
            // "2m ago" has to count on while nothing else happens.
            let count = scene.every_comment().count();
            if count > 0 {
                ctx.request_repaint_after(std::time::Duration::from_secs(60));
            }
            let to_review = scene.revisions.iter().any(|r| r.status == RevisionStatus::ReadyForReview);
            let show_new = !comparing && count > 0
                && (state.review_tab != 0 || !state.feedback.composing);
            ui.horizontal(|ui| {
                ui.label(RichText::new(icon::CHATS_CIRCLE).size(21.0).color(ACCENT));
                ui.heading("Feedback");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if show_new {
                        let resume = !state.comment_draft.is_empty() || !state.constraint_draft.is_empty()
                            || !state.draft_attachments.is_empty();
                        let label = if resume { "Continue writing" } else { "New comment" };
                        if primary(ui, &icon_text(if resume { icon::PENCIL_LINE } else { icon::PLUS }, label), true) {
                            state.compose_comment();
                        }
                    } else if to_review {
                        pill(ui, "Review ready", READY);
                    }
                });
            });
            let revision_label = format!("Revisions   {}{}", scene.revisions.len(), if to_review { "  ●" } else { "" });
            panel_tabs(ui, &mut state.review_tab, &[
                (icon_text(icon::CHAT_TEXT, &format!("Comments   {count}{}", if feedback::latest_reply(scene).is_some() { "  ●" } else { "" })), "Feedback anchored in 3D"),
                (icon_text(icon::GIT_DIFF, &revision_label), "Compare agent changes before accepting"),
            ]);
            ui.add_space(4.0);
            agent::card_now(ui, scene, state);
            // An operation of the user's own, such as an export.
            if let Some(BusyOperation { name, started, can_cancel }) = state.busy_operation.clone().filter(|_| !state.agent.is_running()) {
                card()
                    .stroke(egui::Stroke::new(1.0_f32, INFO.gamma_multiply(0.5)))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new(name).strong());
                            ui.label(small_muted(format!(
                                "{:.1}s",
                                started.elapsed().as_secs_f32()
                            )));
                        });
                        if can_cancel
                            && ui.button("Cancel operation")
                            .on_hover_text(
                                "Discard this operation's result; your live scene stays unchanged",
                            )
                            .clicked()
                        {
                            action(state, "cancel_operation", json!({}));
                        }
                    });
                ui.add_space(4.0);
            }
            if state.review_tab == 0 {
                feedback::comments_tab(ui, scene, state, comparing);
            } else {
                revisions_tab(ui, ctx, scene, state, comparing, view_changed);
            }
        });
}

pub(super) fn comment_composer(ui: &mut egui::Ui, scene: &mut Scene, state: &mut UiState) {
    ui.horizontal(|ui| {
        ui.label(semibold(icon_text(icon::NOTE_PENCIL, "New comment"), 16.0));
        if scene.every_comment().next().is_some() {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if quiet_button(ui, &icon_text(icon::ARROW_LEFT, "Comments"), "Return to comments and keep your text here") {
                    state.feedback.composing = false;
                }
            });
        }
    });
    card().show(ui, |ui| {
        ui.set_width(ui.available_width());
        let has_faces = scene.objects.iter().any(|o| !o.mesh.selected_faces.is_empty());
        // A 3D box over empty space is a target of its own.
        let volume_only = scene.selection_volume.is_some() && !has_faces;
        let has_target = has_faces || volume_only || scene.active_object().is_some();
        let mut scene_wide = !has_target || state.feedback.scene_wide;
        if has_target {
            if choice_strip(ui, &mut scene_wide, &[
                (false, icon_text(icon::CROSSHAIR, "Selection"), "Follow the current viewport selection"),
                (true, icon_text(icon::GLOBE, "Whole scene"), "Leave feedback without a pin"),
            ]) {
                state.feedback.scene_wide = scene_wide;
            }
        } else {
            ui.label(semibold(icon_text(icon::GLOBE, "Whole scene"), 14.0).color(ACCENT));
            ui.label(small_muted("Select a part or draw a 3D box to pin this comment."));
        }
        if !scene_wide && volume_only {
            ui.label(small_muted("Your 3D box marks empty space. Describe what belongs there."));
        } else if !scene_wide {
            let sections = current_target_sections(scene, state);
            if let Some(v) = &scene.selection_volume {
                ui.label(small_muted(if v.label.is_empty() { "3D box" } else { &v.label }));
            }
            // One row per part, however many regions it contributes.
            let mut groups: Vec<(u64, String, usize, usize)> = Vec::new();
            for t in sections.iter() {
                match groups.iter_mut().find(|g| g.0 == t.object_id) {
                    Some(g) => {
                        g.2 += 1;
                        g.3 += t.selected_faces.len();
                    }
                    None => groups.push((t.object_id, t.object_name.clone(), 1, t.selected_faces.len())),
                }
            }
            let mut remove = None;
            for (id, name, regions, faces) in groups.iter().take(4) {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::MAP_PIN).size(15.0).color(ACCENT));
                    let detail = match (*regions, *faces) {
                        (_, 0) => "whole part".to_string(),
                        (1, f) => plural(f, "face", "faces"),
                        (r, f) => format!("{} · {}", plural(r, "region", "regions"), plural(f, "face", "faces")),
                    };
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if quiet_button(ui, "×", "Remove this part from the selection") {
                            remove = Some(*id);
                        }
                        ui.label(small_muted(&detail));
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            truncated(ui, RichText::new(name).small(), name);
                        });
                    });
                });
            }
            if groups.len() > 4 {
                ui.label(small_muted(format!("+ {} more", plural(groups.len() - 4, "part", "parts"))));
            }
            if let Some(id) = remove {
                if let Some(o) = scene.objects.iter_mut().find(|o| o.id == id) {
                    o.mesh.selected_faces.clear();
                    o.mesh.bump_version();
                }
                if scene.active_object().map(|o| o.id) == Some(id) {
                    scene.selected_object =
                        scene.objects.iter().position(|o| !o.mesh.selected_faces.is_empty());
                }
                update_pending_anchor_from_selection(scene);
                state.scene_dirty_for_disk = true;
            }
            // Individual regions: name them for the agent, or drop one.
            let regions: Vec<_> = sections.iter().filter(|t| !t.selected_faces.is_empty()).collect();
            if !regions.is_empty() {
                egui::CollapsingHeader::new(
                    RichText::new(format!("Name or remove {}", if regions.len() == 1 { "this region".to_string() } else { plural(regions.len(), "region", "regions") }))
                        .small()
                        .color(MUTED),
                )
                .id_salt("region_names")
                .show(ui, |ui| {
                    let mut drop_region: Option<(u64, Vec<usize>)> = None;
                    egui::ScrollArea::vertical().id_salt("region_list").max_height(150.0)
                        .show_rows(ui, ui.spacing().interact_size.y, regions.len(), |ui, rows| {
                            for i in rows {
                                let t = regions[i];
                                let key = (t.object_id, t.selected_faces[0]);
                                let mut label = scene.region_labels.get(&key).cloned().unwrap_or_default();
                                ui.horizontal(|ui| {
                                    ui.label(small_muted(format!("{:>2}", i + 1)));
                                    let w = (ui.available_width() - 96.0).max(60.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut label)
                                            .id_salt(("region_name", key))
                                            .hint_text(hint(&format!("{} · {}", t.object_name, plural(t.selected_faces.len(), "face", "faces"))))
                                            .desired_width(w),
                                    );
                                    if resp.changed() {
                                        if label.trim().is_empty() {
                                            scene.region_labels.remove(&key);
                                        } else {
                                            scene.region_labels.insert(key, label.clone());
                                        }
                                    }
                                    if quiet_button(ui, icon::CROSSHAIR, "Show this region") {
                                        state.frame_point = Some(t.world_anchor);
                                    }
                                    if quiet_button(ui, "×", "Remove this region from the selection") {
                                        drop_region = Some((t.object_id, t.selected_faces.clone()));
                                    }
                                });
                            }
                        });
                    if let Some((id, faces)) = drop_region {
                        if let Some(o) = scene.objects.iter_mut().find(|o| o.id == id) {
                            for f in &faces {
                                o.mesh.selected_faces.remove(f);
                            }
                            o.mesh.bump_version();
                        }
                        scene.region_labels.remove(&(id, faces[0]));
                        update_pending_anchor_from_selection(scene);
                        state.scene_dirty_for_disk = true;
                    }
                });
            }
        }
        let draft = ui.add(
            egui::TextEdit::multiline(&mut state.comment_draft)
                .id_salt("new_comment_text")
                .margin(egui::vec2(12.0, 11.0))
                .hint_text(hint(if scene_wide {
                    "What would you like to change about the scene?"
                } else if volume_only {
                    "What should be added inside this box?"
                } else {
                    "What would you like to change here?"
                }))
                .desired_rows(5)
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut state.focus_composer) {
            draft.request_focus();
            draft.scroll_to_me(None);
        }
        let mut constraint_focused = false;
        egui::CollapsingHeader::new(RichText::new("Dimensions & constraints").small().color(MUTED))
            .id_salt("constraints")
            .show(ui, |ui| {
                let r = text_field(
                    ui,
                    &mut state.constraint_draft,
                    "e.g. opening +20 mm; keep pillars equal",
                    f32::INFINITY,
                );
                constraint_focused = r.has_focus();
            });
        let submit_key = (draft.has_focus() || constraint_focused)
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter));
        // Reference images for the agent.
        ui.separator();
        eyebrow(ui, "Reference images");
        let mut remove_attachment = None;
        if !state.draft_attachments.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (i, path) in state.draft_attachments.clone().iter().enumerate() {
                    let resp = match load_screenshot(ui.ctx(), state, path) {
                        Ok(t) => ui.add(
                            egui::Image::new((t.id(), t.size_vec2()))
                                .max_height(54.0)
                                .max_width(86.0)
                                .corner_radius(6)
                                .sense(egui::Sense::click()),
                        ),
                        Err(_) => ui.add(egui::Button::new(RichText::new(icon::IMAGE).size(20.0)).min_size(egui::vec2(54.0, 54.0))),
                    };
                    let file = std::path::Path::new(path).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                    if resp.on_hover_text(format!("{file}\nClick to remove")).clicked() {
                        remove_attachment = Some(i);
                    }
                }
            });
        }
        if let Some(i) = remove_attachment {
            state.draft_attachments.remove(i);
        }
        if let Some(path) = state.attach_path.as_mut() {
            let mut add = false;
            ui.horizontal(|ui| {
                let w = (ui.available_width() - 60.0).max(80.0);
                let r = text_field(ui, path, "/path/to/reference.png", w);
                add = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                add |= ui.button("Add").clicked();
            });
            if add {
                let p = path.trim().to_string();
                if !p.is_empty() {
                    match crate::project::absolute_path(&p) {
                        Ok(abs) if std::path::Path::new(&abs).is_file() => {
                            state.draft_attachments.push(abs);
                            state.attach_path = None;
                        }
                        _ => state.last_error = Some(format!("No image at {p}")),
                    }
                }
            }
        }
        ui.horizontal(|ui| {
            let width = (ui.available_width() - ui.spacing().item_spacing.x) * 0.5;
            if ui.add_sized([width, 33.0], egui::Button::new(icon_text(icon::CAMERA, "Snapshot")))
                .on_hover_text("Attach the current viewport")
                .clicked()
            {
                let dir = attachments_dir(scene);
                let _ = std::fs::create_dir_all(&dir);
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis())
                    .unwrap_or(0);
                let path = dir.join(format!("snapshot-{stamp}.png")).to_string_lossy().into_owned();
                action(state, "capture_viewport", serde_json::json!({"path": path, "width": 1280, "height": 800}));
                state.draft_attachments.push(path);
            }
            if ui.add_sized([width, 33.0], egui::Button::new(icon_text(icon::PAPERCLIP, "Image path")))
                .on_hover_text("Enter an image path or drop files on the window")
                .clicked()
            {
                state.attach_path = if state.attach_path.is_some() { None } else { Some(String::new()) };
            }
        });
        ui.label(small_muted("Or drop images anywhere in the window."));
        ui.separator();
        ui.horizontal(|ui| {
            toggle(ui, &mut state.auto_send, "Send immediately")
                .on_hover_text("Send just this comment when you post it. Other drafts stay unsent.");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(small_muted(command_key("Enter")));
            });
        });
        let enabled = !state.comment_draft.trim().is_empty();
        let label = if state.auto_send {
            icon_text(icon::PAPER_PLANE_TILT, "Send comment")
        } else {
            icon_text(icon::FLOPPY_DISK, "Save draft")
        };
        let button = egui::Button::new(semibold(label, 14.0).color(if enabled { ON_ACCENT } else { TEXT }))
            .fill(if enabled { ACCENT } else { SELECTED_ROW })
            .stroke(egui::Stroke::NONE);
        let submit = ui.add_enabled_ui(enabled, |ui| {
            ui.add_sized([ui.available_width(), 37.0], button).clicked()
        }).inner;
        if submit || (submit_key && enabled) {
            feedback::post_comment(scene, state, scene_wide);
        }
    });
    if !state.auto_send {
        ui.label(small_muted(icon_text(icon::LOCK_SIMPLE, "Drafts stay here until you send them.")));
    }
    let presence = state.agent.presence(scene);
    agent::invite(ui, state, &presence);
}

pub(super) fn revisions_tab(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
    view_changed: &mut bool,
) {
    use serde_json::json;
    ui.horizontal(|ui| {
        if toggle(ui, &mut scene.highlight_changes, "Highlight changed parts").changed() {
            *view_changed = true;
        }
        if comparing {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Back to live").on_hover_text("Close the comparison and decide later  (Esc)").clicked() {
                    leave_comparison(scene, state);
                    *view_changed = true;
                }
            });
        }
    });
    let mut go_to_comment = None;
    let scroll_to = state.feedback.scroll_to_revision.take();
    egui::ScrollArea::vertical()
        .id_salt("revision_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if scene.revisions.is_empty() {
                card().show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    eyebrow(ui, "No revisions yet");
                    ui.label(RichText::new("When your agent changes the model it submits a revision here. You can compare before and after, then accept or revert it.").color(MUTED));
                });
            }
            let live_names = std::cell::LazyCell::new(|| part_names(&scene.objects));
            for r in scene.revisions.iter().rev() {
                let rid = r.id;
                let previewing = scene.preview_revision.filter(|(id, _)| *id == rid);
                let (status_text, status_color) = revision_status(r.status);
                let shown = card()
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        if previewing.is_some() {
                            ACCENT
                        } else if r.status == RevisionStatus::ReadyForReview {
                            ACCENT.gamma_multiply(0.45)
                        } else {
                            BORDER
                        },
                    ))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            eyebrow(ui, &format!("Revision {:02}", r.id));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                pill(ui, status_text, status_color);
                                ui.label(RichText::new(when(r.at)).small().color(SUBTLE));
                            });
                        });
                        ui.label(semibold(&r.label, 17.0).line_height(Some(23.0)));
                        let several = r.comment_ids().nth(1).is_some();
                        for id in r.comment_ids() {
                            if let Some(c) = scene.comments.iter().find(|c| c.id == id) {
                                egui::Frame::new().fill(FIELD).corner_radius(6).inner_margin(9).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 3.0;
                                    if ui.link(semibold(icon_text(icon::CHAT_CIRCLE, &format!("Comment #{id:02}")), 13.0).color(ACCENT))
                                        .on_hover_text("Open the full thread").clicked() {
                                        go_to_comment = Some(id);
                                    }
                                    clamped_text(ui, &c.comment, 14.0, 20.0, MUTED, if several { 1 } else { 3 }, false);
                                    // What was done for this one, when the agent said so.
                                    let done = c.agent_reply.as_deref().filter(|t| *t != r.summary && r.status == RevisionStatus::ReadyForReview);
                                    if let Some(done) = done {
                                        clamped_text(ui, &format!("{}  {done}", icon::ROBOT), 14.0, 20.0, TEXT, 2, false);
                                    }
                                });
                            } else {
                                ui.label(small_muted(format!("Comment #{id:02} was deleted")));
                            }
                        }
                        if !r.summary.is_empty() {
                            clamped_text(ui, &r.summary, 14.5, 21.0, TEXT, usize::MAX, true);
                        }
                        if r.status != RevisionStatus::InProgress {
                            changed_parts(ui, &live_names, state, r, &r.changes(&scene.objects));
                        }
                        ui.add_space(2.0);
                        if r.geometry_pruned {
                            ui.label(small_muted("History only · older geometry is dropped to keep the project small"));
                        } else {
                            ui.horizontal(|ui| {
                                let mut choice = match previewing {
                                    Some(_) if state.compare_split.is_some() => 3,
                                    Some((_, true)) => 1,
                                    Some((_, false)) => 2,
                                    None => 0,
                                };
                                if choice_strip(
                                    ui,
                                    &mut choice,
                                    &[
                                        (0, "Live".into(), "The current scene"),
                                        (1, "Before".into(), "Geometry before this revision"),
                                        (3, "Split".into(), "Split view · drag the divider between before and after"),
                                        (2, "After".into(), "Geometry after this revision"),
                                    ],
                                ) {
                                    state.compare_split = (choice == 3).then_some(0.5);
                                    if previewing.is_none() {
                                        state.frame_changes = Some((rid, None));
                                    }
                                    match choice {
                                        0 => scene.preview_revision = None,
                                        n => action(state, "preview_revision", json!({"revision_id": rid, "before": n == 1})),
                                    }
                                    *view_changed = true;
                                }
                            });
                        }
                        if let Some(notes) = &r.change_request {
                            egui::Frame::new()
                                .fill(WARN.gamma_multiply(0.08))
                                .corner_radius(6)
                                .inner_margin(8)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    eyebrow(ui, "You asked for changes");
                                    ui.label(RichText::new(notes).size(13.5).color(TEXT));
                                });
                        }
                        if r.status == RevisionStatus::ReadyForReview {
                            if state.request_changes_for == Some(rid) {
                                use feedback::Edited;
                                let focus = std::mem::take(&mut state.feedback.focus_notes);
                                match feedback::inline_editor(ui, &mut state.request_notes, focus, "What should be different? The agent gets this as a reply.", "Revert & send notes") {
                                    Edited::Submit => {
                                        action(state, "request_changes", json!({"revision_id": rid, "notes": state.request_notes.trim()}));
                                        *view_changed = true;
                                    }
                                    Edited::Cancel => {
                                        state.request_changes_for = None;
                                        state.request_notes.clear();
                                    }
                                    Edited::Close => state.request_changes_for = None,
                                    Edited::No => {}
                                }
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    if primary(ui, &icon_text(icon::CHECK, "Accept"), true) {
                                        action(state, "accept_revision", json!({"revision_id": rid}));
                                        *view_changed = true;
                                    }
                                    if ui
                                        .button(icon_text(icon::CHAT_TEXT, "Request changes"))
                                        .on_hover_text("Revert this revision and tell the agent what to change")
                                        .clicked()
                                    {
                                        state.ask_for_changes(rid);
                                    }
                                    if ui
                                        .button(icon::ARROW_U_UP_LEFT)
                                        .on_hover_text("Revert without notes")
                                        .clicked()
                                    {
                                        action(state, "revert_revision", json!({"revision_id": rid, "author": "You"}));
                                        *view_changed = true;
                                    }
                                });
                            }
                        } else if r.status == RevisionStatus::InProgress
                            && ui
                                .button("Cancel revision")
                                .on_hover_text("Restore its starting geometry between agent operations")
                                .clicked()
                        {
                            action(state, "cancel_revision", json!({"revision_id": rid}));
                            *view_changed = true;
                        }
                        let shots = r.screenshots.clone();
                        if !shots.is_empty() {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                let w = if shots.len() == 1 {
                                    ui.available_width()
                                } else {
                                    (ui.available_width() - ui.spacing().item_spacing.x) / 2.0
                                };
                                for path in &shots {
                                    match load_screenshot(ctx, state, path) {
                                        Ok(texture) => {
                                            let resp = ui
                                                .add(
                                                    egui::Image::new((texture.id(), texture.size_vec2()))
                                                        .max_width(w)
                                                        .max_height(200.0)
                                                        .corner_radius(6)
                                                        .sense(egui::Sense::click()),
                                                )
                                                .on_hover_text("Click to enlarge")
                                                .on_hover_cursor(egui::CursorIcon::ZoomIn);
                                            if resp.clicked() {
                                                state.lightbox = Some(path.clone());
                                            }
                                        }
                                        Err(_) => {
                                            ui.label(small_muted("Screenshot unavailable")).on_hover_text(path);
                                        }
                                    }
                                }
                            });
                        }
                    });
                if scroll_to == Some(rid) {
                    shown.response.scroll_to_me(Some(egui::Align::TOP));
                }
                ui.add_space(8.0);
            }
        });
    if let Some(id) = go_to_comment {
        state.show_thread(scene, id);
    }
}

pub(super) fn part_names(parts: &[crate::scene::SceneObject]) -> HashMap<u64, &str> {
    parts.iter().map(|part| (part.id, part.name.as_str())).collect()
}

/// The parts a revision touched; a click shows one of them.
pub(super) fn changed_parts(
    ui: &mut egui::Ui,
    live: &HashMap<u64, &str>,
    state: &mut UiState,
    r: &crate::review::Revision,
    changed: &[u64],
) {
    const SHOWN: usize = 8;
    const TOOLTIP: usize = 40;
    if changed.is_empty() {
        ui.label(small_muted("No parts changed"));
        return;
    }
    let before = part_names(&r.before);
    let after = r.after.as_deref().map(part_names);
    let after = after.as_ref().unwrap_or(live);
    let parts: Vec<_> = changed
        .iter()
        .filter_map(|&id| {
            Some(match (before.get(&id), after.get(&id)) {
                (Some(_), Some(&name)) => (id, name, ""),
                (None, Some(&name)) => (id, name, "new"),
                (Some(&name), None) => (id, name, "removed"),
                (None, None) => (id, *live.get(&id)?, ""),
            })
        })
        .take(SHOWN + TOOLTIP)
        .collect();
    ui.label(RichText::new(plural(changed.len(), "changed part", "changed parts")).small().color(ACCENT));
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(5.0, 5.0);
        ui.spacing_mut().button_padding = egui::vec2(7.0, 2.0);
        ui.spacing_mut().interact_size.y = 24.0;
        for (id, name, note) in parts.iter().take(SHOWN) {
            let short = name.rsplit('/').next().unwrap_or(name);
            let text = if note.is_empty() { short.to_string() } else { format!("{short} · {note}") };
            let shown = ui
                .add_enabled(!r.geometry_pruned, egui::Button::new(RichText::new(text).size(13.0)).stroke(egui::Stroke::NONE).truncate())
                .on_hover_text(format!("{name}\nClick to look at it"));
            if shown.clicked() {
                state.frame_changes = Some((r.id, Some(*id)));
            }
        }
        if parts.len() > SHOWN {
            let rest: Vec<&str> = parts[SHOWN..].iter().map(|p| p.1).collect();
            ui.label(small_muted(format!("+ {} more", changed.len() - SHOWN))).on_hover_text(rest.join("\n"));
        }
    });
}

pub(super) fn attachments_dir(scene: &Scene) -> std::path::PathBuf {
    match &scene.project_path {
        Some(p) => {
            let p = std::path::Path::new(p);
            let stem = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
            let stem = stem.trim_end_matches(".spatial").to_string();
            p.parent().unwrap_or(std::path::Path::new(".")).join(format!("{stem}.attachments"))
        }
        None => crate::project::data_dir().join("attachments"),
    }
}

pub(super) fn screenshot_cache_key(path: &str) -> Option<(String, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some((format!("{path}#{modified}#{}", meta.len()), meta.len()))
}

pub(super) fn load_screenshot(
    ctx: &egui::Context,
    state: &mut UiState,
    path: &str,
) -> Result<egui::TextureHandle, String> {
    let prefix = format!("{path}#");
    // A snapshot may still be rendering; wait until a non-empty file exists before caching.
    let Some((key, len)) = screenshot_cache_key(path) else {
        state.screenshot_cache.retain(|k, _| k != path && !k.starts_with(&prefix));
        return Err("Not rendered yet".into());
    };
    if len == 0 {
        state.screenshot_cache.retain(|k, _| k != path && !k.starts_with(&prefix));
        return Err("Not rendered yet".into());
    }
    if let Some(cached) = state.screenshot_cache.get(&key) {
        return cached.clone();
    }
    // Evict older cached versions of the same path before loading the updated file.
    state.screenshot_cache.retain(|k, _| k != path && !k.starts_with(&prefix));
    let loaded = (|| {
        let img = image::open(path).map_err(|e| e.to_string())?;
        let image = if img.width() > 1600 || img.height() > 1200 {
            img.thumbnail(1600, 1200).into_rgba8()
        } else {
            img.into_rgba8()
        };
        let pixels = egui::ColorImage::from_rgba_unmultiplied(
            [image.width() as usize, image.height() as usize],
            image.as_raw(),
        );
        Ok(ctx.load_texture(key.clone(), pixels, egui::TextureOptions::LINEAR))
    })();
    state.screenshot_cache.insert(key, loaded.clone());
    loaded
}

