//! Left-hand scene browser panel: Parts list and Inspect tab.
use super::*;

pub(super) fn draw_scene_panel(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    state: &mut UiState,
    comparing: bool,
) {
    use crate::scene::{SavedSelection, SavedView};
    egui::SidePanel::left("scene_panel")
        .default_width((ctx.screen_rect().width() * 0.22).clamp(240.0, 296.0))
        .width_range(230.0..=400.0)
        .frame(egui::Frame::new().fill(PANEL).inner_margin(16))
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.set_height(30.0);
                ui.label(RichText::new(icon::STACK).size(21.0).color(ACCENT));
                ui.heading("Scene");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    pill(ui, &plural(scene.objects.len(), "part", "parts"), MUTED);
                });
            });
            // Four tabs do not fit the panel with labels, so only the open tab shows its name.
            let tab = state.scene_tab;
            let label = |i: usize, glyph: &str, text: &str| {
                if tab == i { icon_text(glyph, text) } else { glyph.to_string() }
            };
            panel_tabs(ui, &mut state.scene_tab, &[
                (label(0, icon::TREE_STRUCTURE, "Parts"), "Parts · browse, show and hide parts"),
                (label(1, icon::SLIDERS, "Inspect"), "Inspect · section plane, ghosting and measurement"),
                (label(2, icon::BOOKMARK_SIMPLE, "Saved"), "Saved · selections and camera views"),
                (label(3, icon::BOOKS, "Library"), "Library · reusable assets shared by every project"),
            ]);
            ui.add_space(4.0);

            match state.scene_tab {
                0 => scene_parts_tab(ui, scene, camera, state, comparing),
                1 => scene_inspect_tab(ui, scene, renderer, state),
                3 => scene_library_tab(ui, scene, camera, state, comparing),
                _ => {
                    egui::ScrollArea::vertical()
                        .id_salt("saved_scroll")
                        .show(ui, |ui| {
                            eyebrow(ui, "Saved selections");
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 70.0).max(80.0);
                                let r =
                                    text_field(ui, &mut state.selection_name, "Selection name", w);
                                let can = scene.has_any_selection() && !comparing;
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if tool_button(
                                    ui,
                                    "Save",
                                    can,
                                    "Save the current selection",
                                    "Select a region first",
                                ) || (enter && can)
                                {
                                    let targets = scene
                                        .collect_current_target_sections(state.selection_radius);
                                    let name = if state.selection_name.trim().is_empty() {
                                        format!("Selection {}", scene.saved_selections.len() + 1)
                                    } else {
                                        state.selection_name.trim().into()
                                    };
                                    scene
                                        .saved_selections
                                        .push(SavedSelection { name, targets });
                                    state.selection_name.clear();
                                    state.scene_dirty_for_disk = true;
                                }
                            });
                            if scene.saved_selections.is_empty() {
                                ui.label(small_muted(
                                    "Save a selection to come back to the same regions later.",
                                ));
                            }
                            let mut restore = None;
                            let mut remove = None;
                            for (i, s) in scene.saved_selections.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let w = ui.available_width() - 34.0;
                                    if ui
                                        .add_enabled(
                                            !comparing,
                                            egui::Button::new(&s.name).min_size(egui::vec2(w, 0.0)),
                                        )
                                        .on_hover_text(format!(
                                            "Restore {}",
                                            plural(s.targets.len(), "region", "regions")
                                        ))
                                        .clicked()
                                    {
                                        restore = Some(s.targets.clone());
                                    }
                                    if quiet_button(ui, "×", "Delete saved selection") {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(targets) = restore {
                                match scene.restore_targets(&targets) {
                                    Ok(()) => {
                                        update_pending_anchor_from_selection(scene);
                                        state.scene_dirty_for_disk = true;
                                    }
                                    Err(e) => state.last_error = Some(e),
                                }
                            }
                            if let Some(i) = remove {
                                scene.saved_selections.remove(i);
                                state.scene_dirty_for_disk = true;
                            }

                            ui.add_space(14.0);
                            eyebrow(ui, "Saved views");
                            ui.horizontal(|ui| {
                                let w = (ui.available_width() - 70.0).max(80.0);
                                let r = text_field(ui, &mut state.view_name, "View name", w);
                                let enter =
                                    r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                                if tool_button(ui, "Save", true, "Save the current camera", "")
                                    || enter
                                {
                                    let name = if state.view_name.trim().is_empty() {
                                        format!("View {}", scene.saved_views.len() + 1)
                                    } else {
                                        state.view_name.trim().into()
                                    };
                                    scene.saved_views.push(SavedView {
                                        name,
                                        camera: camera.clone(),
                                    });
                                    state.view_name.clear();
                                    state.scene_dirty_for_disk = true;
                                }
                            });
                            if scene.saved_views.is_empty() {
                                ui.label(small_muted("Save camera angles you want to revisit."));
                            }
                            let mut remove = None;
                            for (i, v) in scene.saved_views.iter().enumerate() {
                                ui.horizontal(|ui| {
                                    let w = ui.available_width() - 34.0;
                                    if ui
                                        .add(
                                            egui::Button::new(&v.name).min_size(egui::vec2(w, 0.0)),
                                        )
                                        .on_hover_text("Jump to this view")
                                        .clicked()
                                    {
                                        let aspect = camera.aspect;
                                        *camera = v.camera.clone();
                                        camera.aspect = aspect;
                                    }
                                    if quiet_button(ui, "×", "Delete saved view") {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove {
                                scene.saved_views.remove(i);
                                state.scene_dirty_for_disk = true;
                            }
                        });
                }
            }
        });
}

pub(super) fn scene_parts_tab(
    ui: &mut egui::Ui,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    state: &mut UiState,
    comparing: bool,
) {
    let has_selection = scene.has_any_selection();
    let any_hidden = scene.objects.iter().any(|o| !o.visible);
    search_field(ui, &mut state.outliner_search, "Search parts…");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        if ui.available_width() > 240.0 {
            eyebrow(ui, "Objects");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let chosen = crate::library::selected_parts(scene);
            let tip = match (comparing, chosen.len()) {
                (true, _) => "Return to the live scene to delete parts".to_string(),
                (_, 0) => "Select a part to delete it".to_string(),
                (_, n) => format!("Delete {}  ·  Del  ({} brings it back)", plural(n, "selected part", "selected parts"), command_key("Z")),
            };
            if icon_button(ui, icon::TRASH, &tip, false, !chosen.is_empty() && !comparing).clicked() {
                delete_parts(state, scene, &chosen);
            }
            if icon_button(ui, icon::EYE, if any_hidden { "Show every part" } else { "Every part is visible" }, false, any_hidden).clicked() {
                for o in &mut scene.objects {
                    o.visible = true;
                }
                state.scene_dirty_for_disk = true;
            }
            if icon_button(ui, icon::CUBE_FOCUS, if has_selection { "Isolate · hide everything except the selection" } else { "Select a part to isolate it" }, false, has_selection).clicked() {
                let selected = scene.selected_object;
                for (i, o) in scene.objects.iter_mut().enumerate() {
                    o.visible = selected == Some(i) || !o.mesh.selected_faces.is_empty();
                }
                state.scene_dirty_for_disk = true;
            }
            if icon_button(ui, icon::FRAME_CORNERS, if has_selection { "Frame selection  ·  F" } else { "Frame everything  ·  F" }, false, true).clicked() {
                frame_selection(scene, camera);
            }
        });
    });
    ui.add_space(2.0);

    let mut open_counts: HashMap<u64, usize> = HashMap::new();
    for c in scene
        .comments
        .iter()
        .filter(|c| !c.resolved && !c.is_general)
    {
        let mut ids: Vec<u64> = c.targets.iter().map(|t| t.object_id).collect();
        ids.push(c.object_id);
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            *open_counts.entry(id).or_default() += 1;
        }
    }
    let selected_idx = scene.selected_object;
    let search = state.outliner_search.to_lowercase();
    let mut clicked = None;
    let mut frame = false;
    let mut matches = 0;
    let mut delete_group: Option<Vec<usize>> = None;
    egui::ScrollArea::vertical()
        .id_salt("scene_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            // Parts named "Group/Part" are listed under a collapsible "Group" heading.
            let mut order: Vec<(Option<String>, Vec<usize>)> = Vec::new();
            for (i, obj) in scene.objects.iter().enumerate() {
                if !obj.name.to_lowercase().contains(&search) {
                    continue;
                }
                matches += 1;
                let group = obj
                    .name
                    .split_once('/')
                    .map(|(g, _)| g.trim().to_string())
                    .filter(|g| !g.is_empty());
                match (&group, order.iter_mut().find(|(g, _)| g.is_some() && *g == group)) {
                    (Some(_), Some((_, list))) => list.push(i),
                    _ => order.push((group, vec![i])),
                }
            }
            for (group, indices) in order {
                let grouped = group.is_some() && indices.len() > 1;
                let mut collapsed = false;
                if let (true, Some(name)) = (grouped, &group) {
                    collapsed = state.collapsed_groups.contains(name) && search.is_empty();
                    let any_visible = indices.iter().any(|&i| scene.objects[i].visible);
                    let faces: usize = indices.iter().map(|&i| scene.objects[i].mesh.faces.len()).sum();
                    let (rect, row) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 28.0),
                        egui::Sense::click(),
                    );
                    let eye_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.left() + 17.0, rect.center().y),
                        egui::vec2(28.0, 24.0),
                    );
                    let eye = ui
                        .interact(eye_rect, row.id.with("group_eye"), egui::Sense::click())
                        .on_hover_text(if any_visible { "Hide this group" } else { "Show this group" });
                    let p = ui.painter();
                    if row.hovered() {
                        p.rect_filled(rect, 6, HOVER_ROW);
                    }
                    p.text(
                        eye_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        if any_visible { icon::EYE } else { icon::EYE_SLASH },
                        FontId::proportional(15.0),
                        if eye.hovered() { TEXT } else { SUBTLE },
                    );
                    p.text(
                        egui::pos2(rect.left() + 40.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        if collapsed { icon::CARET_RIGHT } else { icon::CARET_DOWN },
                        FontId::proportional(12.0),
                        MUTED,
                    );
                    p.text(
                        egui::pos2(rect.left() + 58.0, rect.center().y),
                        egui::Align2::LEFT_CENTER,
                        name,
                        medium_font(13.5),
                        TEXT,
                    );
                    // Deleting the group removes every part in it (an inserted asset, say).
                    let bin_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.right() - 15.0, rect.center().y),
                        egui::vec2(26.0, 24.0),
                    );
                    let show_bin = !comparing && search.is_empty() && ui.rect_contains_pointer(rect);
                    let bin = ui
                        .interact(bin_rect, row.id.with("group_delete"), egui::Sense::click())
                        .on_hover_text(format!(
                            "Delete “{name}” and its {}  ({} brings it back)",
                            plural(indices.len(), "part", "parts"),
                            command_key("Z")
                        ));
                    let p = ui.painter();
                    if show_bin {
                        p.text(
                            bin_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            icon::TRASH,
                            FontId::proportional(15.0),
                            if bin.hovered() { DANGER } else { SUBTLE },
                        );
                    }
                    p.text(
                        egui::pos2(rect.right() - if show_bin { 34.0 } else { 8.0 }, rect.center().y),
                        egui::Align2::RIGHT_CENTER,
                        format!("{} · {}", indices.len(), compact_count(faces)),
                        FontId::proportional(11.5),
                        SUBTLE,
                    );
                    if show_bin && bin.clicked() {
                        delete_group = Some(indices.clone());
                    } else if eye.clicked() {
                        for &i in &indices {
                            scene.objects[i].visible = !any_visible;
                        }
                        state.scene_dirty_for_disk = true;
                    } else if row.clicked() {
                        if !state.collapsed_groups.remove(name) {
                            state.collapsed_groups.insert(name.clone());
                        }
                    }
                }
                if collapsed {
                    continue;
                }
                for i in indices {
                    let obj = &mut scene.objects[i];
                    let selected = selected_idx == Some(i) || !obj.mesh.selected_faces.is_empty();
                    let open = open_counts.get(&obj.id).copied().unwrap_or(0);
                    let shown = if grouped {
                        obj.name.split_once('/').map(|(_, n)| n.trim()).unwrap_or(&obj.name).to_string()
                    } else {
                        obj.name.clone()
                    };
                    let row = ui
                        .push_id(obj.id, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                if grouped {
                                    ui.add_space(14.0);
                                }
                                part_row(
                                    ui,
                                    &shown,
                                    obj.mesh.faces.len(),
                                    open,
                                    obj.visible,
                                    selected,
                                    swatch_color(obj),
                                )
                            })
                            .inner
                        })
                        .inner;
                    if row.toggle_visibility {
                        obj.visible = !obj.visible;
                        state.scene_dirty_for_disk = true;
                    } else if row.show_comments {
                        state.show_part_feedback(obj.id);
                    } else if row.clicked || row.double_clicked {
                        clicked = Some(i);
                        frame |= row.double_clicked;
                    }
                }
            }
            if matches == 0 {
                ui.add_space(12.0);
                ui.label(small_muted(if scene.objects.is_empty() {
                    "This scene is empty. Ask your agent to build something, or add an asset from the Library tab."
                } else {
                    "No parts match your search."
                }));
            }
        });
    if let Some(indices) = delete_group {
        delete_parts(state, scene, &indices);
    }
    if let Some(i) = clicked {
        if !comparing {
            select_part_from_list(scene, i);
            state.scene_dirty_for_disk = true;
        }
        if frame {
            frame_selection(scene, camera);
        }
    }
}

/// Select a single whole part from the Parts list, clearing any stale face selections or 3D box.
pub(super) fn select_part_from_list(scene: &mut Scene, i: usize) {
    scene.clear_all_selections();
    scene.selection_volume = None;
    scene.selected_object = Some(i);
    let o = &scene.objects[i];
    let (min, max) = o.mesh.bounds();
    let local = (min + max) * 0.5;
    scene.pending_anchor = Some((
        o.id,
        o.transform.matrix().transform_point3(local),
        local,
        Vec3::Y,
    ));
}

pub(super) fn scene_inspect_tab(
    ui: &mut egui::Ui,
    scene: &mut Scene,
    renderer: &mut Renderer3D,
    state: &mut UiState,
) {
    egui::ScrollArea::vertical()
        .id_salt("inspect_scroll")
        .show(ui, |ui| {
            eyebrow(ui, "Display");
            toggle(ui, &mut renderer.xray_selection, "Show selection through geometry")
                .on_hover_text("Selection outlines stay visible behind other parts");
            toggle(ui, &mut renderer.ghost_unselected, "Ghost unselected parts")
                .on_hover_text("Fade everything except the selection");
            ui.add_space(8.0);
            eyebrow(ui, "Section plane");
            toggle(ui, &mut state.clip_enabled, "Cut the model with a plane");
            if state.clip_enabled {
                ui.horizontal(|ui| {
                    segmented(
                        ui,
                        &mut state.clip_axis,
                        &[
                            (0, "X".into(), "Cut along X"),
                            (1, "Y".into(), "Cut along Y"),
                            (2, "Z".into(), "Cut along Z"),
                        ],
                    );
                    toggle(ui, &mut state.clip_flip, "Flip");
                });
                ui.add(
                    egui::DragValue::new(&mut state.clip_offset)
                        .speed(0.05)
                        .prefix("Position  ")
                        .suffix(" m"),
                )
                .on_hover_text("Drag to move the plane");
            }
            ui.add_space(8.0);
            eyebrow(ui, "Measure");
            toggle(ui, &mut state.measure_active, "Pick measurement points");
            ui.label(small_muted(
                "Two points give a distance; a third gives the angle at the middle point.",
            ));
            if let Some(text) =
                measurement_text(&state.measure_points, scene.unit_factor(), &scene.units)
            {
                card().inner_margin(10).show(ui, |ui| {
                    ui.label(RichText::new(&text).strong().color(ACCENT));
                    ui.horizontal(|ui| {
                        if ui
                            .button("Add to comment")
                            .on_hover_text("Insert this measurement into the comment draft")
                            .clicked()
                        {
                            if !state.comment_draft.is_empty() {
                                state.comment_draft.push('\n');
                            }
                            state.comment_draft.push_str(&format!(
                                "Measurement: {text}. World points (m): {:?}. ",
                                state
                                    .measure_points
                                    .iter()
                                    .map(|p| p.to_array())
                                    .collect::<Vec<_>>()
                            ));
                            state.compose_comment();
                        }
                        if ui.button("Clear points").clicked() {
                            state.measure_points.clear();
                        }
                    });
                });
            } else if !state.measure_points.is_empty() && ui.button("Clear points").clicked() {
                state.measure_points.clear();
            }
            ui.add_space(8.0);
            eyebrow(ui, "Agent activity");
            if state.agent.steps().next().is_none() {
                ui.label(small_muted("What the agent does appears here."));
            }
            agent::recent(ui, state, 12);
        });
}

