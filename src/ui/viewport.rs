//! 3D viewport overlay: gizmo, 3D box selector, tool strip, context bar and view controls.
use super::*;
use glam::Vec2;

pub(super) fn draw_viewport(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    state: &mut UiState,
    comparing: bool,
    view_changed: &mut bool,
) {
    use serde_json::json;
    renderer.compare_split = scene.preview_revision.and(state.compare_split);
    egui::CentralPanel::default().frame(egui::Frame::NONE).show(ctx, |ui| {
        state.viewport_rect = ui.max_rect();
        let rect = ui.max_rect();
        if rect.is_positive() {
            camera.aspect = rect.width() / rect.height().max(1.0);
        }
        if let Some(p) = state.frame_point.take() {
            camera.target = p;
            *view_changed = true;
        }

        let was_dragging_volume = std::mem::take(&mut state.volume_dragging);
        viewport_tool_strip(ctx, rect, scene, camera, state, comparing);
        let context = viewport_context_bar(ctx, rect, scene, state, comparing);
        if !comparing && !state.fly_active {
            viewport_volume(ctx, ui, rect, scene, camera, state);
        }
        if was_dragging_volume && !state.volume_dragging {
            // Drag finished: save once and let the comment panel catch up with the selection.
            state.scene_dirty_for_disk |= std::mem::take(&mut state.volume_drag_changed);
            ctx.request_repaint();
        }
        viewport_view_controls(ctx, rect, scene, camera, renderer, state, context);
        viewport_axis_gizmo(ctx, rect, camera);
        viewport_selection_chip(ctx, rect, scene, state, comparing);

        // Comparison banner (top-centre)
        let mut top = rect.top() + 14.0;
        if let Some((rid, before)) = scene.preview_revision {
            let narrow = rect.width() < 640.0;
            let (label, ready) = scene
                .revisions
                .iter()
                .find(|r| r.id == rid)
                .map(|r| (r.label.clone(), r.status == RevisionStatus::ReadyForReview))
                .unwrap_or_default();
            let resp = egui::Area::new("compare_banner".into())
                .pivot(egui::Align2::CENTER_TOP)
                // In a small window the view controls take two rows, next to the tool strip.
                .fixed_pos(if narrow {
                    egui::pos2(rect.center().x + 26.0, rect.top() + 106.0)
                } else {
                    egui::pos2(rect.center().x, rect.top() + 76.0)
                })
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(OVERLAY)
                        .stroke(egui::Stroke::new(1.5_f32, ACCENT))
                        .corner_radius(10)
                        .inner_margin(egui::Margin::symmetric(14, 10))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if rect.width() >= if ready { 940.0 } else { 730.0 } {
                                    ui.vertical(|ui| {
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        eyebrow(ui, &format!("Comparing revision {rid:02} · read-only"));
                                        ui.set_max_width(260.0);
                                        truncated(ui, semibold(&label, 14.0), &label);
                                    });
                                    ui.add_space(8.0);
                                }
                                let mut choice = match (state.compare_split.is_some(), before) {
                                    (true, _) => 1,
                                    (false, true) => 0,
                                    (false, false) => 2,
                                };
                                if segmented(
                                    ui,
                                    &mut choice,
                                    &[
                                        (0, "Before".into(), "Geometry before the revision  (Space flips)"),
                                        (1, if narrow { icon::SQUARE_HALF.into() } else { icon_text(icon::SQUARE_HALF, "Split") }, "Split · drag the divider to wipe between before and after"),
                                        (2, "After".into(), "Geometry after the revision  (Space flips)"),
                                    ],
                                ) {
                                    state.compare_split = (choice == 1).then_some(0.5);
                                    if choice != 1 {
                                        action(state, "preview_revision", json!({"revision_id": rid, "before": choice == 0}));
                                    }
                                    *view_changed = true;
                                }
                                if ready && state.request_changes_for != Some(rid) {
                                    if primary(ui, &icon_text(icon::CHECK, "Accept"), true) {
                                        action(state, "accept_revision", json!({"revision_id": rid}));
                                        *view_changed = true;
                                    }
                                    let text = if narrow { icon::CHAT_TEXT.into() } else { icon_text(icon::CHAT_TEXT, "Request changes") };
                                    if ui.button(text).on_hover_text("Revert this revision and tell the agent what to change").clicked() {
                                        state.ask_for_changes(rid);
                                    }
                                }
                                if quiet_button(ui, icon::X, "Back to the live scene  (Esc)") {
                                    leave_comparison(scene, state);
                                    *view_changed = true;
                                }
                            });
                        });
                });
            top = resp.response.rect.bottom() + 8.0;
            if let Some(split) = state.compare_split {
                // Wipe divider: drag to reveal before (left) and after (right).
                // Placed in its own Middle-order Area so presses never leak to the 3D viewport.
                let x = rect.left() + rect.width() * split;
                let handle_top = top.min(rect.bottom());
                let handle_height = (rect.bottom() - handle_top).max(1.0);
                let mut dragged = false;
                let mut hovered = false;
                egui::Area::new("compare_split_handle".into())
                    .order(egui::Order::Middle)
                    .fixed_pos(egui::pos2(x - 14.0, handle_top))
                    .show(ctx, |ui| {
                        let (_, drag) = ui.allocate_exact_size(
                            egui::vec2(28.0, handle_height),
                            egui::Sense::drag(),
                        );
                        dragged = drag.dragged();
                        hovered = drag.hovered();
                        if dragged {
                            if let Some(p) = drag.interact_pointer_pos() {
                                state.compare_split =
                                    Some(((p.x - rect.left()) / rect.width()).clamp(0.02, 0.98));
                            }
                        }
                    });
                let painter = ui.painter().with_clip_rect(rect);
                painter.line_segment(
                    [egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())],
                    egui::Stroke::new(2.0_f32, Color32::from_white_alpha(220)),
                );
                let knob = egui::pos2(x, rect.center().y);
                painter.circle(knob, 15.0, OVERLAY, egui::Stroke::new(1.5_f32, Color32::WHITE));
                painter.text(knob, egui::Align2::CENTER_CENTER, icon::ARROWS_OUT_LINE_HORIZONTAL, FontId::proportional(15.0), TEXT);
                for (text, pos, align) in [
                    ("BEFORE", egui::pos2(x - 12.0, rect.bottom() - 60.0), egui::Align2::RIGHT_BOTTOM),
                    ("AFTER", egui::pos2(x + 12.0, rect.bottom() - 60.0), egui::Align2::LEFT_BOTTOM),
                ] {
                    let g = painter.layout_no_wrap(text.into(), medium_font(11.5), TEXT);
                    let r = align.anchor_size(pos, g.size()).expand2(egui::vec2(8.0, 4.0));
                    painter.rect_filled(r, 6, OVERLAY);
                    painter.galley(r.min + egui::vec2(8.0, 4.0), g, TEXT);
                }
                if hovered || dragged {
                    ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
            }
        } else {
            top += 50.0;
        }

        // Error toast
        if let Some(error) = state.last_error.clone() {
            egui::Area::new("error_toast".into())
                .pivot(egui::Align2::CENTER_TOP)
                .fixed_pos(egui::pos2(rect.center().x, top))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(DANGER_BG)
                        .stroke(egui::Stroke::new(1.0_f32, DANGER.gamma_multiply(0.5)))
                        .corner_radius(8)
                        .inner_margin(egui::Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width((rect.width() - 80.0).clamp(240.0, 560.0));
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("!").strong().color(DANGER));
                                ui.label(RichText::new(&error).color(Color32::from_rgb(255, 205, 198)));
                                if quiet_button(ui, "×", "Dismiss") {
                                    state.last_error = None;
                                }
                            });
                        });
                });
        }

        // Comment pins
        let viewport = Vec2::new(rect.width(), rect.height());
        if !comparing {
            // Project every pin, then merge the ones that would overlap into one badge.
            let mut clusters: Vec<(egui::Pos2, Vec<&SpatialComment>)> = Vec::new();
            for c in &scene.comments {
                if c.resolved || c.is_general || scene.comment_needs_reattachment(c) {
                    continue;
                }
                let Some(p) = camera.world_to_screen(scene.current_comment_anchor(c), viewport) else {
                    continue;
                };
                let pos = rect.left_top() + egui::vec2(p.x, p.y);
                if !rect.shrink(20.0).contains(pos) {
                    continue;
                }
                match clusters.iter_mut().find(|(q, _)| q.distance(pos) < 34.0) {
                    Some((_, list)) => list.push(c),
                    None => clusters.push((pos, vec![c])),
                }
            }
            let presence = state.agent.presence(scene);
            for (pos, list) in &clusters {
                let active_in = list.iter().position(|c| scene.active_comment_id == Some(c.id));
                let lead = list[active_in.unwrap_or(0)];
                let active = active_in.is_some();
                let hovered = list.iter().any(|c| state.feedback.hovered == Some(c.id));
                let live = agent::on_pin(ctx, &presence, list);
                let color = if active || hovered || live.is_some() { ACCENT } else { agent::badge(state, lead).1 };
                let bold = hovered || live.is_some_and(|(_, bold)| bold);
                egui::Area::new(egui::Id::new(("comment_pin", list[0].id)))
                    .pivot(egui::Align2::CENTER_BOTTOM)
                    .fixed_pos(*pos - egui::vec2(0.0, 7.0))
                    .show(ctx, |ui| {
                        ui.spacing_mut().button_padding = egui::vec2(9.0, 4.0);
                        ui.spacing_mut().interact_size.y = 25.0;
                        // An area is as wide as it was before a second comment joined the badge.
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                        let label = if list.len() > 1 {
                            format!("#{:02} +{}", lead.id, list.len() - 1)
                        } else {
                            format!("#{:02}", lead.id)
                        };
                        let label = match live {
                            Some((phase, _)) => format!("{label} · {phase}"),
                            None => label,
                        };
                        let text = RichText::new(label)
                            .font(medium_font(12.5))
                            .color(if active { ON_ACCENT } else { color });
                        let resp = ui
                            .add(
                                egui::Button::new(text)
                                    .fill(if active { ACCENT } else { OVERLAY })
                                    .stroke(egui::Stroke::new(if bold { 2.4_f32 } else { 1.2 }, color))
                                    .corner_radius(8)
                                    .min_size(egui::vec2(0.0, 25.0)),
                            )
                            .on_hover_ui(|ui| {
                                ui.set_max_width(300.0);
                                for c in list.iter().take(6) {
                                    ui.horizontal_wrapped(|ui| {
                                        let (status, color) = agent::badge(state, c);
                                        ui.label(semibold(format!("#{:02} · {status}", c.id), 13.0).color(color));
                                        let (target, detail) = comment_targets(c);
                                        truncated(ui, small_muted(target), &detail);
                                    });
                                    clamped_text(ui, &c.comment, 14.0, 19.0, TEXT, 3, false);
                                }
                                if list.len() > 6 {
                                    ui.label(small_muted(format!("+ {} more", list.len() - 6)));
                                }
                                ui.label(small_muted(if list.len() > 1 {
                                    "Click to step through these comments".to_string()
                                } else {
                                    "Click to open the thread".to_string()
                                }));
                            });
                        let tip = resp.rect.center_bottom();
                        ui.painter().add(egui::Shape::convex_polygon(
                            vec![tip - egui::vec2(5.0, 1.0), tip + egui::vec2(5.0, -1.0), tip + egui::vec2(0.0, 6.0)],
                            color, egui::Stroke::NONE,
                        ));
                        if resp.clicked() {
                            // A cluster steps to the next comment each click.
                            let next = match active_in {
                                Some(i) => list[(i + 1) % list.len()],
                                None => lead,
                            };
                            state.focus_comment = Some(next.id);
                            state.show_thread(scene, next.id);
                        }
                    });
            }
        }

        // Measurement overlay
        let painter = ui.painter().with_clip_rect(rect);
        if let Some(r) = state.box_rect {
            let r = r.intersect(rect);
            painter.rect_filled(r, 2.0, ACCENT.gamma_multiply(0.10));
            painter.rect_stroke(r, 2.0, egui::Stroke::new(1.5_f32, ACCENT), egui::StrokeKind::Inside);
        }
        if state.fly_active {
            let c = rect.center();
            let stroke = egui::Stroke::new(1.5_f32, Color32::from_white_alpha(220));
            let shadow = egui::Stroke::new(3.5_f32, Color32::from_black_alpha(140));
            for s in [shadow, stroke] {
                painter.line_segment([c - egui::vec2(9.0, 0.0), c - egui::vec2(3.0, 0.0)], s);
                painter.line_segment([c + egui::vec2(3.0, 0.0), c + egui::vec2(9.0, 0.0)], s);
                painter.line_segment([c - egui::vec2(0.0, 9.0), c - egui::vec2(0.0, 3.0)], s);
                painter.line_segment([c + egui::vec2(0.0, 3.0), c + egui::vec2(0.0, 9.0)], s);
            }
        }
        let mut screen_points = Vec::new();
        for (i, &p) in state.measure_points.iter().enumerate() {
            if let Some(p) = camera.world_to_screen(p, viewport) {
                let p = rect.left_top() + egui::vec2(p.x, p.y);
                screen_points.push(p);
                painter.circle_filled(p, 5.0, ACCENT);
                painter.text(
                    p + egui::vec2(9.0, -9.0),
                    egui::Align2::LEFT_BOTTOM,
                    format!("{}", i + 1),
                    FontId::proportional(12.0),
                    ACCENT,
                );
            }
        }
        for pair in screen_points.windows(2) {
            painter.line_segment([pair[0], pair[1]], egui::Stroke::new(2.0_f32, ACCENT));
        }

        // Contextual hint (bottom-left)
        let mode_hint = if state.fly_active {
            fly_hint(state.fly_speed, scene)
        } else if comparing {
            "Space flips before and after · F frames the changes · Esc goes back".to_string()
        } else if state.measure_active {
            "Measure · click surfaces to place points".to_string()
        } else {
            match state.select_mode {
                SmartSelectMode::SubPart => "Click a connected piece to select it",
                SmartSelectMode::SmartSurface => "Click a surface · the crease angle sets its edges",
                SmartSelectMode::WholeLayer => "Click an object to select all of it",
                SmartSelectMode::Box => "Drag boxes over each place to change · Shift adds · Ctrl removes · each separate patch becomes its own AI target",
                SmartSelectMode::Face => "Click polygons one at a time · Ctrl+click removes · turn on Path to fill between two clicks",
                SmartSelectMode::Volume => "Click a surface to place the 3D box · drag coloured handles to resize, the centre to move · it can sit in empty space",
            }
            .to_string()
        };
        let chip_visible = !comparing
            && !state.fly_active
            && (scene.has_any_selection() || scene.selection_volume.is_some());
        if !chip_visible || state.measure_active || state.select_mode.is_drag() {
        egui::Area::new("viewport_hint".into())
            .pivot(egui::Align2::LEFT_BOTTOM)
            .fixed_pos(egui::pos2(rect.left() + 66.0, rect.bottom() - 12.0))
            .show(ctx, |ui| {
                ui.set_max_width((rect.width() - 220.0).max(200.0));
                egui::Frame::new()
                    .fill(OVERLAY)
                    .corner_radius(8)
                    .inner_margin(egui::Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.label(RichText::new(icon::INFO).size(13.0).color(SUBTLE));
                            ui.add(egui::Label::new(RichText::new(mode_hint).small().color(MUTED)).truncate())
                                .on_hover_text("Middle-drag or Alt+drag orbit · Right-drag pan · Scroll zoom · F frame · ` fly");
                        });
                    });
            });
        }
    });
}

pub(super) fn mode_icon(mode: SmartSelectMode) -> &'static str {
    match mode {
        SmartSelectMode::SubPart => icon::CUBE,
        SmartSelectMode::SmartSurface => icon::POLYGON,
        SmartSelectMode::WholeLayer => icon::STACK,
        SmartSelectMode::Box => icon::SELECTION,
        SmartSelectMode::Face => icon::TRIANGLE,
        SmartSelectMode::Volume => icon::BOUNDING_BOX,
    }
}

pub(super) const AXIS_COLORS: [Color32; 3] = [
    Color32::from_rgb(240, 96, 96),
    Color32::from_rgb(104, 214, 120),
    Color32::from_rgb(96, 156, 250),
];

/// The 3D box selector: wireframe, size label, six face handles (resize) and a centre handle
/// (move). Handles live in their own egui areas so the viewport does not treat a press on
/// them as a click on the model.
pub(super) fn viewport_volume(
    ctx: &egui::Context,
    ui: &egui::Ui,
    rect: egui::Rect,
    scene: &mut Scene,
    camera: &OrbitCamera,
    state: &mut UiState,
) {
    use crate::scene::SelectionVolume;
    let Some(mut volume) = scene.selection_volume.clone() else {
        return;
    };
    let placed = volume.clone();
    let viewport = Vec2::new(rect.width(), rect.height());
    let to_screen = |p: Vec3| {
        camera
            .world_to_screen(p, viewport)
            .map(|s| rect.left_top() + egui::vec2(s.x, s.y))
    };
    let painter = ui.painter().with_clip_rect(rect);
    let pts: Vec<Option<egui::Pos2>> = volume.corners().iter().map(|&c| to_screen(c)).collect();
    for (a, b) in SelectionVolume::EDGES {
        if let (Some(a), Some(b)) = (pts[a], pts[b]) {
            painter.line_segment([a, b], egui::Stroke::new(3.5_f32, Color32::from_black_alpha(90)));
            painter.line_segment([a, b], egui::Stroke::new(1.5_f32, ACCENT));
        }
    }
    let size = volume.half_extents * 2.0 * scene.unit_factor();
    if let Some(top) = to_screen(volume.face_handle(1, true)) {
        let text = format!(
            "{}{:.2} × {:.2} × {:.2} {}",
            if volume.label.is_empty() { String::new() } else { format!("{} · ", volume.label) },
            size.x,
            size.y,
            size.z,
            scene.units
        );
        let g = painter.layout_no_wrap(text, medium_font(11.5), TEXT);
        let r = egui::Align2::CENTER_BOTTOM
            .anchor_size(top - egui::vec2(0.0, 16.0), g.size())
            .expand2(egui::vec2(7.0, 3.0));
        painter.rect_filled(r, 6, OVERLAY);
        painter.galley(r.min + egui::vec2(7.0, 3.0), g, TEXT);
    }
    if state.select_mode != SmartSelectMode::Volume || state.measure_active {
        return;
    }

    let pointer_ray = |p: egui::Pos2| {
        camera.screen_ray(Vec2::new(p.x - rect.left(), p.y - rect.top()), viewport)
    };
    let handle = |id: egui::Id, pos: egui::Pos2, color: Color32, radius: f32, tip: &str| {
        egui::Area::new(id)
            .pivot(egui::Align2::CENTER_CENTER)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::drag());
                let hot = resp.hovered() || resp.dragged();
                ui.painter().circle(
                    r.center(),
                    if hot { radius + 1.5 } else { radius },
                    color,
                    egui::Stroke::new(1.5_f32, Color32::WHITE),
                );
                if hot {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
                }
                resp.on_hover_text(tip)
            })
            .inner
    };
    for axis in 0..3 {
        for positive in [false, true] {
            let Some(pos) = to_screen(volume.face_handle(axis, positive)) else {
                continue;
            };
            if !rect.contains(pos) {
                continue;
            }
            let resp = handle(
                egui::Id::new(("volume_face", axis, positive)),
                pos,
                AXIS_COLORS[axis],
                5.5,
                &format!("Drag to resize along {}", ["X", "Y", "Z"][axis]),
            );
            state.volume_dragging |= resp.dragged();
            if let (true, Some(p)) = (resp.dragged(), resp.interact_pointer_pos()) {
                let mut dir = Vec3::ZERO;
                dir[axis] = 1.0;
                if let Some(t) = pointer_ray(p).try_closest_t_on_axis(volume.center, dir) {
                    volume.move_face(axis, positive, volume.center[axis] + t);
                }
            }
        }
    }
    if let Some(pos) = to_screen(volume.center).filter(|p| rect.contains(*p)) {
        let resp = handle(
            egui::Id::new("volume_centre"),
            pos,
            ACCENT,
            6.5,
            "Drag to move the box",
        );
        state.volume_dragging |= resp.dragged();
        if let (true, Some(p)) = (resp.dragged(), resp.interact_pointer_pos()) {
            let ray = pointer_ray(p);
            if let Some(t) = ray.intersect_plane(volume.center, camera.forward()) {
                let hit = ray.at(t);
                if hit.is_finite() {
                    volume.center = hit;
                }
            }
        }
    }
    // A held handle reports a drag every frame; only redo the selection when the box moved.
    // The project is saved once, when the drag ends (see `viewport`).
    if volume != placed {
        scene.selection_volume = Some(volume);
        scene.apply_volume_selection();
        update_pending_anchor_from_selection(scene);
        state.volume_drag_changed = true;
    }
}

/// Vertical tool strip on the viewport's left edge.
pub(super) fn viewport_tool_strip(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &Scene,
    camera: &mut OrbitCamera,
    state: &mut UiState,
    comparing: bool,
) {
    egui::Area::new("viewport_tools".into())
        .fixed_pos(rect.left_top() + egui::vec2(12.0, 12.0))
        .show(ctx, |ui| {
            overlay_frame()
                .inner_margin(egui::Margin::same(4))
                .corner_radius(11)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.vertical(|ui| {
                        for (key, mode, what) in [
                            ("1", SmartSelectMode::SubPart, "Click selects one connected piece"),
                            ("2", SmartSelectMode::SmartSurface, "Click selects a surface bounded by sharp edges"),
                            ("3", SmartSelectMode::WholeLayer, "Click selects the entire object"),
                            ("4", SmartSelectMode::Box, "Drag rectangles over the places to change; Shift adds, Ctrl removes  ·  Ctrl+C"),
                            ("5", SmartSelectMode::Face, "Click single polygons; Path fills the faces between two clicks"),
                            ("6", SmartSelectMode::Volume, "Place a 3D box and resize it; selects everything inside from any angle, and can mark empty space"),
                        ] {
                            let selected = state.select_mode == mode && !state.measure_active;
                            let resp = icon_button(ui, mode_icon(mode), "", selected, !comparing);
                            // Shortcut digit in the corner, so the keys teach themselves.
                            ui.painter().text(
                                resp.rect.right_bottom() - egui::vec2(4.0, 2.0),
                                egui::Align2::RIGHT_BOTTOM,
                                key,
                                FontId::proportional(9.0),
                                if selected { ACCENT } else { SUBTLE },
                            );
                            let resp = resp.on_hover_ui_at_pointer(|ui| {
                                ui.set_max_width(280.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(mode_icon(mode)).size(16.0).color(ACCENT));
                                    ui.label(semibold(format!("{} select", mode.label()), 14.0));
                                    pill(ui, key, MUTED);
                                });
                                ui.label(small_muted(what));
                            });
                            if resp.clicked() {
                                if mode == SmartSelectMode::Box && state.select_mode != SmartSelectMode::Box {
                                    state.prev_select_mode = state.select_mode;
                                }
                                state.select_mode = mode;
                                state.hover_preview_seed_face = None;
                                state.measure_active = false;
                            }
                        }
                        hdivider(ui);
                        if icon_button(ui, icon::RULER, "Measure distances and angles", state.measure_active, !comparing).clicked() {
                            state.measure_active = !state.measure_active;
                        }
                        if icon_button(
                            ui,
                            icon::AIRPLANE_TILT,
                            "Fly  ·  ` (backtick)\nWASD move · Q/E down/up · mouse look · Esc exits",
                            state.fly_active,
                            true,
                        )
                        .clicked()
                        {
                            state.fly_toggle_requested = true;
                        }
                        hdivider(ui);
                        let has_sel = scene.has_any_selection();
                        if icon_button(
                            ui,
                            icon::FRAME_CORNERS,
                            if has_sel { "Frame selection  ·  F" } else { "Frame everything  ·  F" },
                            false,
                            true,
                        )
                        .clicked()
                        {
                            frame_selection(scene, camera);
                        }
                        if icon_button(ui, icon::KEYBOARD, "Keyboard shortcuts  ·  F1", state.show_shortcuts, true).clicked() {
                            state.show_shortcuts = !state.show_shortcuts;
                        }
                    });
                });
        });
}

/// Options for the active selection tool, top-left of the viewport.
pub(super) fn viewport_context_bar(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
) -> Option<egui::Rect> {
    if comparing || state.fly_active {
        return None;
    }
    let area = egui::Area::new("viewport_context".into())
        .fixed_pos(rect.left_top() + egui::vec2(66.0, 12.0))
        .show(ctx, |ui| {
            overlay_frame()
                .inner_margin(egui::Margin::symmetric(10, 5))
                .corner_radius(11)
                .show(ui, |ui| {
                    ui.set_max_width((rect.width() - 100.0).max(180.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let (glyph, label) = if state.measure_active {
                            (icon::RULER, "Measure")
                        } else {
                            (mode_icon(state.select_mode), state.select_mode.label())
                        };
                        ui.label(RichText::new(glyph).size(15.0).color(ACCENT));
                        ui.label(semibold(label, 13.5));
                        if !state.measure_active {
                            match state.select_mode {
                                SmartSelectMode::SmartSurface => {
                                    vdivider(ui);
                                    ui.label(small_muted("Crease"));
                                    ui.spacing_mut().slider_width = 90.0;
                                    if ui
                                        .add(egui::Slider::new(&mut state.crease_angle_deg, 5.0..=85.0).suffix("°"))
                                        .on_hover_text("Edges sharper than this angle stop the surface fill")
                                        .changed()
                                    {
                                        state.hover_preview_seed_face = None;
                                    }
                                }
                                SmartSelectMode::Box => {
                                    vdivider(ui);
                                    toggle(ui, &mut state.box_through, "Through")
                                        .on_hover_text("Also pick faces hidden behind other geometry inside the box");
                                }
                                SmartSelectMode::Face => {
                                    vdivider(ui);
                                    toggle(ui, &mut state.face_path, "Path")
                                        .on_hover_text("Each click also selects the shortest run of faces from the previous click");
                                }
                                SmartSelectMode::Volume => {
                                    vdivider(ui);
                                    let factor = scene.unit_factor();
                                    let units = scene.units.clone();
                                    let mut changed = false;
                                    let mut remove = false;
                                    let mut dragging = false;
                                    if let Some(volume) = scene.selection_volume.as_mut() {
                                        ui.label(small_muted("Size"));
                                        for axis in 0..3 {
                                            let mut v = volume.half_extents[axis] * 2.0 * factor;
                                            let resp = ui.add(
                                                egui::DragValue::new(&mut v)
                                                    .speed(0.01 * factor)
                                                    .range(0.01 * factor..=10_000.0 * factor)
                                                    .max_decimals(2)
                                                    .prefix(["X ", "Y ", "Z "][axis]),
                                            );
                                            dragging |= resp.dragged();
                                            if resp.on_hover_text(format!("Box size in {units}")).changed() {
                                                volume.half_extents[axis] = (v / factor * 0.5)
                                                    .max(crate::scene::SelectionVolume::MIN_HALF);
                                                changed = true;
                                            }
                                        }
                                        ui.add(
                                            egui::TextEdit::singleline(&mut volume.label)
                                                .hint_text(hint("Name this region"))
                                                .desired_width(120.0),
                                        )
                                        .on_hover_text("The agent sees this name with your comment");
                                        if quiet_button(ui, icon::TRASH, "Remove the 3D box") {
                                            remove = true;
                                        }
                                    } else {
                                        ui.label(small_muted("Click a surface to place the box"));
                                    }
                                    if remove {
                                        scene.selection_volume = None;
                                        scene.clear_all_selections();
                                        scene.selected_object = None;
                                        state.scene_dirty_for_disk = true;
                                    } else if changed {
                                        scene.apply_volume_selection();
                                        update_pending_anchor_from_selection(scene);
                                        // A dragged size field saves once, when the drag ends.
                                        state.volume_drag_changed |= dragging;
                                        state.scene_dirty_for_disk |= !dragging;
                                    }
                                    state.volume_dragging |= dragging;
                                }
                                _ => {}
                            }
                            if state.select_mode != SmartSelectMode::Volume {
                                vdivider(ui);
                                toggle(ui, &mut state.multi_select, "Add")
                                    .on_hover_text("Multi-select: each click adds to the selection; click a selected region to remove it.\nOff: Shift+click adds, Ctrl+click removes.");
                            }
                        }
                    });
                });
        });
    Some(area.response.rect)
}

/// Floating selection summary with grow / shrink / clear, bottom-centre of the viewport.
pub(super) fn viewport_selection_chip(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &mut Scene,
    state: &mut UiState,
    comparing: bool,
) {
    if comparing || state.fly_active || !(scene.has_any_selection() || scene.selection_volume.is_some()) {
        return;
    }
    let Some(summary) = selection_summary(scene) else {
        return;
    };
    egui::Area::new("viewport_selection".into())
        .pivot(egui::Align2::CENTER_BOTTOM)
        .fixed_pos(egui::pos2(rect.center().x, rect.bottom() - if rect.width() < 500.0 { 106.0 } else { 14.0 }))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(OVERLAY)
                .stroke(egui::Stroke::new(1.0_f32, ACCENT.gamma_multiply(0.45)))
                .corner_radius(20)
                .inner_margin(egui::Margin { left: 14, right: 6, top: 4, bottom: 4 })
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(RichText::new(icon::SELECTION_ALL).size(14.0).color(ACCENT));
                        ui.add_space(2.0);
                        let wide = rect.width() > 660.0;
                        let available = (rect.width() - if wide { 558.0 } else if rect.width() < 500.0 { 300.0 } else { 465.0 }).clamp(30.0, 340.0);
                        let mut job = egui::text::LayoutJob::simple_singleline(
                            summary.clone(), FontId::proportional(13.0), TEXT);
                        job.wrap = egui::text::TextWrapping::truncate_at_width(available);
                        let galley = ui.fonts(|fonts| fonts.layout_job(job));
                        ui.label(galley).on_hover_text(&summary);
                        ui.add_space(6.0);
                        let has_faces = scene.objects.iter().any(|o| !o.mesh.selected_faces.is_empty());
                        let small = |ui: &mut egui::Ui, glyph: &str, tip: &str, enabled: bool| {
                            ui.add_enabled(
                                enabled,
                                egui::Button::new(RichText::new(glyph).size(16.0))
                                    .frame(false)
                                    .min_size(egui::vec2(28.0, 28.0)),
                            )
                            .on_hover_text(tip)
                            .on_disabled_hover_text("Select faces (Part, Surface, Face or Box) to grow or shrink")
                            .clicked()
                        };
                        if small(ui, icon::PLUS_CIRCLE, "Grow selection by one ring  ·  ]", has_faces) {
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    o.mesh.grow_selection();
                                }
                            }
                            update_pending_anchor_from_selection(scene);
                            state.scene_dirty_for_disk = true;
                        }
                        if small(ui, icon::MINUS_CIRCLE, "Shrink selection by one ring  ·  [", has_faces) {
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    o.mesh.shrink_selection();
                                }
                            }
                            update_pending_anchor_from_selection(scene);
                            state.scene_dirty_for_disk = true;
                        }
                        if small(ui, icon::SELECTION_INVERSE, "Invert selection on the selected parts  ·  I", has_faces) {
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    o.mesh.invert_selection();
                                }
                            }
                            scene.selection_volume = None;
                            scene.region_labels.clear();
                            update_pending_anchor_from_selection(scene);
                            state.scene_dirty_for_disk = true;
                        }
                        let mut similar = None;
                        ui.add_enabled_ui(has_faces, |ui| {
                            crate::viewport_input::menu_button(ui, RichText::new(icon::MAGIC_WAND).size(16.0), |ui| {
                                ui.label(small_muted("Also select faces with a similar…"));
                                for (label, by, tip) in [
                                    ("Direction", crate::mesh::SimilarBy::Normal, "Faces pointing the same way, e.g. every sill or every roof slope"),
                                    ("Size", crate::mesh::SimilarBy::Area, "Faces of about the same area"),
                                    ("Colour", crate::mesh::SimilarBy::Color, "Faces painted about the same colour"),
                                ] {
                                    if ui.button(label).on_hover_text(tip).clicked() {
                                        similar = Some(by);
                                        ui.close_menu();
                                    }
                                }
                            })
                            .response
                            .on_hover_text("Select similar faces on the selected parts");
                        });
                        if let Some(by) = similar {
                            let mut added = 0;
                            for o in &mut scene.objects {
                                if !o.mesh.selected_faces.is_empty() {
                                    added += o.mesh.select_similar(by, by.default_tolerance());
                                }
                            }
                            scene.selection_volume = None;
                            update_pending_anchor_from_selection(scene);
                            state.status_message = format!("Added {}", plural(added, "similar face", "similar faces"));
                            state.scene_dirty_for_disk = true;
                        }
                        let comment = if wide { icon_text(icon::CHAT_CIRCLE_TEXT, "Comment") } else { icon::CHAT_CIRCLE_TEXT.into() };
                        if ui.button(RichText::new(comment).color(ACCENT))
                            .on_hover_text("Write a comment about this selection  ·  M").clicked() {
                            state.feedback.scene_wide = false;
                            state.compose_comment();
                        }
                        if small(ui, icon::X_CIRCLE, "Clear selection  ·  Esc", true) {
                            scene.selection_volume = None;
                            scene.clear_all_selections();
                            scene.selected_object = None;
                            state.scene_dirty_for_disk = true;
                        }
                    });
                });
        });
}

/// Shading, overlays and camera menu, top-right of the viewport.
pub(super) fn viewport_view_controls(
    ctx: &egui::Context,
    rect: egui::Rect,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    state: &mut UiState,
    context: Option<egui::Rect>,
) {
    // Stack the floating controls only when the current tool options need the space.
    let top = context.filter(|bar| rect.right() - bar.right() < 385.0)
        .map_or(rect.top() + 12.0, |bar| bar.bottom() + 9.0);
    egui::Area::new("viewport_view".into())
        .pivot(egui::Align2::RIGHT_TOP)
        .fixed_pos(egui::pos2(rect.right() - 12.0, top))
        .show(ctx, |ui| {
            overlay_frame()
                .inner_margin(egui::Margin::same(4))
                .corner_radius(11)
                .show(ui, |ui| {
                    ui.set_max_width((rect.width() - 90.0).max(160.0));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        for (mode, glyph, tip) in [
                            (ViewportShading::StudioLit, icon::SUN, "Lit · materials and studio lighting"),
                            (ViewportShading::SculptClay, icon::SPHERE, "Clay · neutral material to judge form"),
                            (ViewportShading::WireframeOnly, icon::CUBE_TRANSPARENT, "Wireframe only"),
                        ] {
                            if icon_button(ui, glyph, tip, renderer.shading == mode, true).clicked() {
                                renderer.shading = mode;
                            }
                        }
                        vdivider(ui);
                        if icon_button(ui, icon::POLYGON, "Show edges", renderer.show_wireframe_overlay, true).clicked() {
                            renderer.show_wireframe_overlay = !renderer.show_wireframe_overlay;
                        }
                        if icon_button(ui, icon::GRID_FOUR, "Ground grid and contact shadow", renderer.show_grid, true).clicked() {
                            renderer.show_grid = !renderer.show_grid;
                        }
                        if icon_button(ui, icon::GHOST, "Ghost everything except the selection", renderer.ghost_unselected, true).clicked() {
                            renderer.ghost_unselected = !renderer.ghost_unselected;
                        }
                        if icon_button(ui, icon::KNIFE, "Section plane · cut the model to see inside", state.clip_enabled, true).clicked() {
                            state.clip_enabled = !state.clip_enabled;
                            if state.clip_enabled {
                                state.scene_tab = 1;
                            }
                        }
                        vdivider(ui);
                        crate::viewport_input::menu_button(
                            ui,
                            RichText::new(format!(
                                "{}  {}",
                                if camera.orthographic { "Ortho" } else { "Persp" },
                                icon::CARET_DOWN
                            ))
                            .size(13.0),
                            |ui| {
                                ui.set_min_width(190.0);
                                for (name, f) in [
                                    ("Front", OrbitCamera::set_view_front as fn(&mut OrbitCamera)),
                                    ("Right", OrbitCamera::set_view_right),
                                    ("Top", OrbitCamera::set_view_top),
                                ] {
                                    if ui.button(name).clicked() {
                                        f(camera);
                                        ui.close_menu();
                                    }
                                }
                                ui.separator();
                                toggle(ui, &mut camera.orthographic, "Orthographic");
                                ui.separator();
                                if ui.add(egui::Button::new("Frame selection").shortcut_text("F")).clicked() {
                                    frame_selection(scene, camera);
                                    ui.close_menu();
                                }
                                if ui.button("Frame all").clicked() {
                                    frame_all(scene, camera);
                                    ui.close_menu();
                                }
                            },
                        )
                        .response
                        .on_hover_text("Camera views and projection");
                    });
                });
        });
}

/// Orientation gizmo; click an axis to look along it.
pub(super) fn viewport_axis_gizmo(ctx: &egui::Context, rect: egui::Rect, camera: &mut OrbitCamera) {
    let radius = 34.0;
    let center = rect.right_bottom() + egui::vec2(-radius - 22.0, -radius - 22.0);
    let area = egui::Rect::from_center_size(center, egui::vec2(radius * 2.0 + 24.0, radius * 2.0 + 24.0));
    egui::Area::new("axis_gizmo".into())
        .fixed_pos(area.min)
        .show(ctx, |ui| {
            let (r, bg) = ui.allocate_exact_size(area.size(), egui::Sense::hover());
            let p = ui.painter();
            if bg.hovered() {
                p.circle_filled(center, radius + 12.0, OVERLAY);
            }
            let view = camera.view_matrix();
            let mut axes: Vec<(Vec3, Color32, &str, f32, f32, f32)> = Vec::new();
            for (dir, color, label, yaw, pitch) in [
                (Vec3::X, Color32::from_rgb(236, 92, 104), "X", std::f32::consts::FRAC_PI_2, 0.0),
                (Vec3::Y, Color32::from_rgb(132, 214, 96), "Y", 0.0, std::f32::consts::FRAC_PI_2 - 0.021),
                (Vec3::Z, Color32::from_rgb(92, 150, 240), "Z", 0.0, 0.0),
                (-Vec3::X, Color32::from_rgb(236, 92, 104), "", -std::f32::consts::FRAC_PI_2, 0.0),
                (-Vec3::Y, Color32::from_rgb(132, 214, 96), "", 0.0, -(std::f32::consts::FRAC_PI_2 - 0.021)),
                (-Vec3::Z, Color32::from_rgb(92, 150, 240), "", std::f32::consts::PI, 0.0),
            ] {
                let v = view.transform_vector3(dir);
                axes.push((v, color, label, yaw, pitch, v.z));
            }
            // Far axes first so near ones draw on top.
            axes.sort_by(|a, b| a.5.total_cmp(&b.5));
            let mut clicked = None;
            for (i, (v, color, label, yaw, pitch, _)) in axes.iter().enumerate() {
                let tip = center + egui::vec2(v.x, -v.y) * radius;
                let positive = !label.is_empty();
                if positive {
                    p.line_segment([center, tip], egui::Stroke::new(2.0_f32, *color));
                }
                let knob = if positive { 9.0 } else { 6.5 };
                let resp = ui.interact(
                    egui::Rect::from_center_size(tip, egui::vec2(knob * 2.0, knob * 2.0)),
                    ui.id().with(("axis", i)),
                    egui::Sense::click(),
                );
                let fill = if positive { *color } else { color.gamma_multiply(0.35) };
                p.circle(tip, knob, fill, egui::Stroke::new(if resp.hovered() { 1.5_f32 } else { 0.0 }, Color32::WHITE));
                if positive {
                    p.text(tip, egui::Align2::CENTER_CENTER, *label, medium_font(11.0), Color32::from_rgb(16, 18, 24));
                }
                if resp.clicked() {
                    clicked = Some((*yaw, *pitch));
                }
                resp.on_hover_text("Look along this axis");
            }
            if let Some((yaw, pitch)) = clicked {
                camera.yaw = yaw;
                camera.pitch = pitch;
            }
            let _ = r;
        });
}
