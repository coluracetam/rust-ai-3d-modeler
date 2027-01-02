//! Command palette, modal dialogs, shortcuts window and fly-mode hint.
use super::*;

#[derive(Clone, Copy)]
pub(super) enum Cmd {
    Mode(SmartSelectMode),
    Measure,
    Fly,
    FrameSelection,
    FrameAll,
    ViewFront,
    ViewRight,
    ViewTop,
    Ortho,
    Shading(ViewportShading),
    Edges,
    Grid,
    Ghost,
    Section,
    Undo,
    Redo,
    Save,
    SaveAs,
    Open,
    New,
    Recover,
    Export,
    SendDrafts,
    AutoSend,
    Comment,
    CommentsTab,
    RevisionsTab,
    Library,
    BackToLive,
    ClearSelection,
    Shortcuts,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_command_palette(
    ctx: &egui::Context,
    scene: &mut Scene,
    camera: &mut OrbitCamera,
    renderer: &mut Renderer3D,
    history: &UndoHistory,
    state: &mut UiState,
    comparing: bool,
    in_progress: bool,
) {
    use serde_json::json;
    if !state.palette_open {
        return;
    }
    let drafts = scene.draft_count();
    let editable = !comparing && !in_progress;
    let [undo_key, redo_key, save_key, new_key, library_key] = ["Z", "Shift+Z", "S", "N", "L"].map(command_key);
    let mut commands: Vec<(&str, String, &str, bool, Cmd)> = vec![
        (icon::CUBE, "Select: Part".into(), "1", !comparing, Cmd::Mode(SmartSelectMode::SubPart)),
        (icon::POLYGON, "Select: Surface".into(), "2", !comparing, Cmd::Mode(SmartSelectMode::SmartSurface)),
        (icon::STACK, "Select: Layer (whole object)".into(), "3", !comparing, Cmd::Mode(SmartSelectMode::WholeLayer)),
        (icon::SELECTION, "Select: Box".into(), "4", !comparing, Cmd::Mode(SmartSelectMode::Box)),
        (icon::TRIANGLE, "Select: Face (single polygons)".into(), "5", !comparing, Cmd::Mode(SmartSelectMode::Face)),
        (icon::BOUNDING_BOX, "Select: 3D box (volume)".into(), "6", !comparing, Cmd::Mode(SmartSelectMode::Volume)),
        (icon::X_CIRCLE, "Clear selection".into(), "Esc", scene.has_any_selection(), Cmd::ClearSelection),
        (icon::CHAT_CIRCLE_TEXT, "Comment on selection".into(), "M", !comparing, Cmd::Comment),
        (icon::PAPER_PLANE_TILT, format!("Send {} to the agent", plural(drafts, "draft", "drafts")), "", drafts > 0 && !comparing && state.feedback.edit.is_none(), Cmd::SendDrafts),
        (icon::LIGHTNING, format!("Send comments immediately: {}", if state.auto_send { "on → off" } else { "off → on" }), "", true, Cmd::AutoSend),
        (icon::CHAT_TEXT, "Show comments".into(), "", true, Cmd::CommentsTab),
        (icon::GIT_DIFF, "Show revisions".into(), "", true, Cmd::RevisionsTab),
        (icon::BOOKS, "Open asset library".into(), &library_key, true, Cmd::Library),
        (icon::ARROW_LEFT, "Back to live scene".into(), "", comparing, Cmd::BackToLive),
        (icon::RULER, "Measure".into(), "", !comparing, Cmd::Measure),
        (icon::AIRPLANE_TILT, "Fly mode".into(), "`", true, Cmd::Fly),
        (icon::FRAME_CORNERS, "Frame selection".into(), "F", true, Cmd::FrameSelection),
        (icon::CORNERS_OUT, "Frame all".into(), "", true, Cmd::FrameAll),
        (icon::CUBE, "View: Front".into(), "", true, Cmd::ViewFront),
        (icon::CUBE, "View: Right".into(), "", true, Cmd::ViewRight),
        (icon::CUBE, "View: Top".into(), "", true, Cmd::ViewTop),
        (icon::PERSPECTIVE, "Toggle orthographic camera".into(), "", true, Cmd::Ortho),
        (icon::SUN, "Shading: Lit".into(), "", true, Cmd::Shading(ViewportShading::StudioLit)),
        (icon::SPHERE, "Shading: Clay".into(), "", true, Cmd::Shading(ViewportShading::SculptClay)),
        (icon::CUBE_TRANSPARENT, "Shading: Wireframe".into(), "", true, Cmd::Shading(ViewportShading::WireframeOnly)),
        (icon::POLYGON, "Toggle edges".into(), "", true, Cmd::Edges),
        (icon::GRID_FOUR, "Toggle grid and shadow".into(), "", true, Cmd::Grid),
        (icon::GHOST, "Toggle ghosting".into(), "", true, Cmd::Ghost),
        (icon::KNIFE, "Toggle section plane".into(), "", true, Cmd::Section),
        (icon::ARROW_COUNTER_CLOCKWISE, "Undo".into(), &undo_key, history.can_undo() && editable, Cmd::Undo),
        (icon::ARROW_CLOCKWISE, "Redo".into(), &redo_key, history.can_redo() && editable, Cmd::Redo),
        (icon::FLOPPY_DISK, "Save project".into(), &save_key, !comparing, Cmd::Save),
        (icon::FLOPPY_DISK, "Save project as…".into(), "", true, Cmd::SaveAs),
        (icon::FOLDER_OPEN, "Open project…".into(), "", true, Cmd::Open),
        (icon::FILE_PLUS, "New project…".into(), &new_key, !comparing, Cmd::New),
        (icon::CLOCK_COUNTER_CLOCKWISE, "Recover autosave…".into(), "", true, Cmd::Recover),
        (icon::EXPORT, "Export model…".into(), "", true, Cmd::Export),
        (icon::KEYBOARD, "Keyboard shortcuts".into(), "F1", true, Cmd::Shortcuts),
    ];
    let query = state.palette_query.to_lowercase();
    commands.retain(|(_, label, _, enabled, _)| {
        *enabled && query.split_whitespace().all(|w| label.to_lowercase().contains(w))
    });
    let count = commands.len();
    if count > 0 {
        state.palette_index = state.palette_index.min(count - 1);
    }
    let (up, down, enter, escape) = ctx.input_mut(|i| {
        (
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
            i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
            i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
        )
    });
    if escape {
        state.palette_open = false;
        return;
    }
    if down && count > 0 {
        state.palette_index = (state.palette_index + 1) % count;
    }
    if up && count > 0 {
        state.palette_index = (state.palette_index + count - 1) % count;
    }
    let mut run = enter.then(|| commands.get(state.palette_index).map(|c| c.4)).flatten();

    let screen = ctx.screen_rect();
    // Dim the app behind the palette; clicking outside closes it.
    let backdrop = egui::Area::new("palette_backdrop".into())
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(ctx, |ui| {
            let (r, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
            ui.painter().rect_filled(r, 0, Color32::from_black_alpha(110));
            resp.clicked()
        })
        .inner;
    egui::Area::new("command_palette".into())
        .order(egui::Order::Tooltip)
        .pivot(egui::Align2::CENTER_TOP)
        .fixed_pos(egui::pos2(screen.center().x, screen.top() + 90.0))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(CARD)
                .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(54, 66, 84)))
                .corner_radius(14)
                .shadow(ctx.style().visuals.window_shadow)
                .inner_margin(8)
                .show(ui, |ui| {
                    ui.set_width(560.0);
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        ui.label(RichText::new(icon::MAGNIFYING_GLASS).size(17.0).color(SUBTLE));
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut state.palette_query)
                                .hint_text(hint("Type a command…"))
                                .frame(false)
                                .font(FontId::proportional(16.0))
                                .desired_width(f32::INFINITY)
                                .margin(egui::vec2(4.0, 8.0)),
                        );
                        r.request_focus();
                        if r.changed() {
                            state.palette_index = 0;
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical().max_height(380.0).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        if commands.is_empty() {
                            ui.add_space(8.0);
                            ui.label(small_muted("  No matching commands"));
                            ui.add_space(8.0);
                        }
                        for (i, (glyph, label, keys, _, cmd)) in commands.iter().enumerate() {
                            let active = i == state.palette_index;
                            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
                            if resp.hovered() && ui.input(|i| i.pointer.delta().length_sq() > 0.0) {
                                state.palette_index = i;
                            }
                            let p = ui.painter();
                            if active {
                                p.rect_filled(rect, 8, SELECTED_ROW);
                                if up || down {
                                    ui.scroll_to_rect(rect, None);
                                }
                            }
                            p.text(rect.left_center() + egui::vec2(14.0, 0.0), egui::Align2::LEFT_CENTER, *glyph, FontId::proportional(16.0), if active { ACCENT } else { MUTED });
                            p.text(rect.left_center() + egui::vec2(42.0, 0.0), egui::Align2::LEFT_CENTER, label, FontId::proportional(14.5), TEXT);
                            if !keys.is_empty() {
                                p.text(rect.right_center() - egui::vec2(12.0, 0.0), egui::Align2::RIGHT_CENTER, *keys, medium_font(12.0), SUBTLE);
                            }
                            if resp.clicked() {
                                run = Some(*cmd);
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        ui.label(small_muted("↑↓ move   ·   Enter run   ·   Esc close"));
                    });
                });
        });
    if backdrop && run.is_none() {
        state.palette_open = false;
    }
    let Some(cmd) = run else { return };
    state.palette_open = false;
    match cmd {
        Cmd::Mode(m) => {
            if m == SmartSelectMode::Box && state.select_mode != SmartSelectMode::Box {
                state.prev_select_mode = state.select_mode;
            }
            state.select_mode = m;
            state.measure_active = false;
            state.hover_preview_seed_face = None;
        }
        Cmd::Measure => state.measure_active = !state.measure_active,
        Cmd::Fly => state.fly_toggle_requested = true,
        Cmd::FrameSelection => frame_selection(scene, camera),
        Cmd::FrameAll => frame_all(scene, camera),
        Cmd::ViewFront => camera.set_view_front(),
        Cmd::ViewRight => camera.set_view_right(),
        Cmd::ViewTop => camera.set_view_top(),
        Cmd::Ortho => camera.orthographic = !camera.orthographic,
        Cmd::Shading(s) => renderer.shading = s,
        Cmd::Edges => renderer.show_wireframe_overlay = !renderer.show_wireframe_overlay,
        Cmd::Grid => renderer.show_grid = !renderer.show_grid,
        Cmd::Ghost => renderer.ghost_unselected = !renderer.ghost_unselected,
        Cmd::Section => {
            state.clip_enabled = !state.clip_enabled;
            state.scene_tab = 1;
        }
        Cmd::Undo => action(state, "undo", json!({})),
        Cmd::Redo => action(state, "redo", json!({})),
        Cmd::Save => {
            if scene.project_path.is_some() {
                action(state, "save_project", json!({}));
            } else {
                ask_project_file(state, scene, "save");
            }
        }
        Cmd::SaveAs => ask_project_file(state, scene, "save"),
        Cmd::Open => open_projects(state, false),
        Cmd::New => open_projects(state, true),
        Cmd::Recover => ask_project_file(state, scene, "recover"),
        Cmd::Export => state.show_io_modal = true,
        Cmd::SendDrafts => feedback::send_all(scene, state),
        Cmd::AutoSend => state.auto_send = !state.auto_send,
        Cmd::Comment => {
            state.feedback.scene_wide = false;
            state.compose_comment();
        }
        Cmd::CommentsTab => {
            state.review_tab = 0;
            state.feedback.composing = false;
        }
        Cmd::RevisionsTab => state.review_tab = 1,
        Cmd::Library => open_library(state),
        Cmd::BackToLive => {
            leave_comparison(scene, state);
            scene.invalidate_mesh_caches();
            renderer.invalidate_cache();
        }
        Cmd::ClearSelection => {
            scene.clear_all_selections();
            scene.selected_object = None;
            state.scene_dirty_for_disk = true;
        }
        Cmd::Shortcuts => state.show_shortcuts = true,
    }
}

pub(super) fn draw_dialogs(ctx: &egui::Context, scene: &Scene, state: &mut UiState) {
    use serde_json::json;
    let escape = ctx.input(|i| i.key_pressed(egui::Key::Escape));

    if let Some(mode) = state.project_dialog.clone() {
        let mut open = true;
        let (title, verb, help) = match mode.as_str() {
            "open" => (
                "Open project",
                "Open project",
                "Loads geometry, feedback, saved views and revision history.",
            ),
            "recover" => (
                "Recover autosave",
                "Recover autosave",
                "Loads the most recent .autosave copy of this project.",
            ),
            _ => (
                "Save project",
                "Save project",
                "Saves geometry, feedback, saved views and revision history, and puts the model in your library.",
            ),
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(480.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                eyebrow(ui, "Project file (.spatial.json)");
                let r = text_field(ui, &mut state.project_file, "path/to/project.spatial.json", f32::INFINITY);
                if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                ui.label(small_muted(help));
                ui.add_space(4.0);
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ok = !state.project_file.trim().is_empty();
                // Another file is another project, also when this one is in the library.
                let mut place = String::new();
                if mode == "save" && (scene.library_asset.is_none() || scene.project_path.is_some()) {
                    eyebrow(ui, "In the library");
                    let (collection, folder) = (&mut state.projects.collection, &mut state.projects.folder);
                    place = library_place_fields(ui, &state.library.collections, collection, folder, "Collection (optional)");
                    ui.add_space(4.0);
                }
                ui.horizontal(|ui| {
                    if primary(ui, verb, ok) || (enter && ok) {
                        let path = expand_home(&state.project_file);
                        if mode == "save" {
                            let place = Some(place).filter(|place| !place.is_empty());
                            action(state, "save_project", json!({ "path": path, "collection": place }));
                        } else {
                            action(state, "open_project", json!({ "path": path, "recover": mode == "recover" }));
                        }
                        state.project_dialog = None;
                    }
                    if ui.button("Cancel").clicked() {
                        state.project_dialog = None;
                    }
                });
            });
        if !open || escape {
            state.project_dialog = None;
        }
    }

    if state.show_io_modal {
        let mut open = true;
        egui::Window::new("Export model")
            .open(&mut open)
            .default_width(460.0)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                eyebrow(ui, "Format");
                let ext = std::path::Path::new(state.io_file_path.trim())
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_lowercase())
                    .unwrap_or_default();
                let mut chosen: &str = &ext;
                if segmented(
                    ui,
                    &mut chosen,
                    &[
                        ("obj", "OBJ".into(), "Wavefront OBJ"),
                        ("stl", "STL".into(), "STL for 3D printing"),
                        ("glb", "GLB".into(), "Binary glTF 2.0"),
                    ],
                ) {
                    state.io_file_path = std::path::Path::new(state.io_file_path.trim())
                        .with_extension(chosen)
                        .to_string_lossy()
                        .into_owned();
                }
                eyebrow(ui, "Destination");
                let r = text_field(
                    ui,
                    &mut state.io_file_path,
                    "model_export.obj",
                    f32::INFINITY,
                );
                if !r.has_focus() && ui.memory(|m| m.focused().is_none()) {
                    r.request_focus();
                }
                let valid = matches!(ext.as_str(), "obj" | "stl" | "glb");
                if !valid && !state.io_file_path.trim().is_empty() {
                    ui.label(
                        RichText::new("Use a .obj, .stl or .glb file name")
                            .small()
                            .color(WARN),
                    );
                }
                let path = expand_home(&state.io_file_path);
                if ext == "glb" {
                    // The game-ready format: Godot and Blender both import it.
                    let godot = crate::gltf::godot_resource_path(std::path::Path::new(&path));
                    if let Some((_, res)) = &godot {
                        ui.label(small_muted(format!("Godot project file · {res}")));
                    }
                    load_export_choices(&mut state.library.export, &crate::library::root());
                    export_options(ui, &mut state.library.export, true, "scene_export_collision");
                    ui.label(small_muted(
                        "Collision shapes are read by Godot. Save inside a Godot project and it imports the file by itself.",
                    ));
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                ui.horizontal(|ui| {
                    let ready = valid && state.busy_operation.is_none();
                    if primary(ui, "Export scene", ready) || (enter && ready) {
                        let export = &state.library.export;
                        let mut args = json!({ "path": path });
                        if ext == "glb" {
                            args["merge"] = json!(!export.separate);
                            args["collision"] = json!(export.collision.name());
                            args["max_triangles"] = json!(export.max_triangles().unwrap_or(0));
                            args["bake_texture"] = json!(export.bake);
                            args["texture_size"] = json!(export.bake_texture());
                        }
                        action(state, "export_model", args);
                        state.show_io_modal = false;
                    }
                    if ui.button("Cancel").clicked() {
                        state.show_io_modal = false;
                    }
                });
            });
        if !open || escape {
            state.show_io_modal = false;
        }
    }

    if let Some(path) = state.lightbox.clone() {
        let screen = ctx.screen_rect();
        egui::Area::new("lightbox_scrim".into())
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0, Color32::from_black_alpha(200));
                if let Ok(texture) = load_screenshot(ctx, state, &path) {
                    let size = texture.size_vec2();
                    let scale = ((screen.width() * 0.88) / size.x)
                        .min((screen.height() * 0.85) / size.y)
                        .min(2.0);
                    let img_rect = egui::Rect::from_center_size(screen.center(), size * scale);
                    ui.painter().image(
                        texture.id(),
                        img_rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    ui.painter().text(
                        egui::pos2(img_rect.left(), img_rect.bottom() + 10.0),
                        egui::Align2::LEFT_TOP,
                        format!("{path}   ·   click or press Esc to close"),
                        FontId::proportional(12.0),
                        MUTED,
                    );
                }
                if resp.clicked() {
                    state.lightbox = None;
                }
            });
        if escape {
            state.lightbox = None;
        }
    }

    if state.show_shortcuts {
        let mut open = true;
        shortcuts_window(ctx, &mut open);
        if !open || (escape && !state.modal_open()) {
            state.show_shortcuts = false;
        }
    }
}

/// Every key, in two columns where there is room. It scrolls when the window is lower than the list.
pub(super) fn shortcuts_window(ctx: &egui::Context, open: &mut bool) {
    let spaced = ["Enter", "K", "O", "N", "L", "S", "Z", "Shift+Z"].map(|k| command_key(k).replace('+', " + "));
    let [submit_key, palette_key, projects_key, new_key, library_key, save_key, undo_key, redo_key] =
        spaced.each_ref().map(String::as_str);
    let groups: [(&str, &[(&str, &str)]); 5] = [
        (
            "Select",
            &[
                ("1  2  3", "Part · Surface · Layer"),
                ("4  5  6", "Box · Face · 3D box"),
                ("3D box", "Click a surface to place it, drag handles to resize"),
                ("I", "Invert selection"),
                ("Ctrl + C", "Toggle the box selector"),
                ("Box: drag", "Select visible faces in a rectangle"),
                ("Tab", "Cycle selection mode"),
                ("Shift + click", "Add to selection"),
                ("Ctrl + click", "Remove from selection"),
                ("A", "Select all faces of the active part"),
                ("]  /  [", "Grow / shrink selection"),
                ("Esc  or  C", "Clear selection"),
                ("M", "Write a comment"),
                (submit_key, "Save a draft, send or reply"),
            ],
        ),
        (
            "Navigate",
            &[
                ("Middle-drag  /  Alt + drag", "Orbit"),
                ("Right-drag  /  Shift + middle", "Pan"),
                ("Scroll", "Zoom"),
                ("F", "Frame selection"),
                ("`  (backtick)", "Enter / leave fly mode"),
            ],
        ),
        (
            "Review",
            &[
                ("Space", "Flip between before and after"),
                ("F", "Frame what changed"),
                ("Esc", "Back to the live scene"),
            ],
        ),
        (
            "Fly mode",
            &[
                ("W A S D  /  arrows", "Move"),
                ("Q  /  E  or  Space", "Down / up"),
                ("Mouse", "Look around"),
                ("Shift  /  Ctrl", "Fast / slow"),
                ("Scroll", "Change fly speed"),
                ("Click", "Select at the crosshair"),
                ("Esc  /  `  /  right-click", "Leave fly mode"),
            ],
        ),
        (
            "Project",
            &[
                (palette_key, "Command palette"),
                (projects_key, "Projects"),
                (new_key, "New project"),
                (library_key, "Asset library"),
                (save_key, "Save project"),
                (undo_key, "Undo"),
                (redo_key, "Redo"),
                ("Del", "Delete the selected parts"),
                ("Drop images", "Attach references to your next comment"),
                ("F1  or  ?", "Toggle this panel"),
            ],
        ),
    ];
    let list = |ui: &mut egui::Ui, groups: &[(&str, &[(&str, &str)])]| {
        for (group, rows) in groups {
            eyebrow(ui, group);
            egui::Grid::new(group).num_columns(2).min_row_height(20.0).spacing([18.0, 5.0]).show(ui, |ui| {
                for (keys, what) in *rows {
                    ui.label(RichText::new(*keys).font(medium_font(13.0)).color(ACCENT));
                    ui.label(RichText::new(*what).size(13.5));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
        }
    };
    let screen = ctx.screen_rect().size();
    egui::Window::new("Keyboard shortcuts")
        .open(open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            egui::ScrollArea::vertical().max_height((screen.y - 110.0).max(120.0)).show(ui, |ui| {
                if screen.x < 940.0 {
                    return list(ui, &groups);
                }
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 28.0;
                    for half in [&groups[..2], &groups[2..]] {
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            list(ui, half);
                        });
                    }
                });
            });
        });
}

/// Speeds are in metres; the user reads them in the project's unit.
pub(super) fn fly_hint(speed: f32, scene: &Scene) -> String {
    format!(
        "Fly · WASD move · Q/E down/up · Shift fast · Ctrl slow · Scroll speed ({:.1} {}/s) · Click selects at the crosshair · Esc exits",
        speed * scene.unit_factor(),
        scene.units
    )
}

