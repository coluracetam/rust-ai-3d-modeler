//! Drives the real interface without a window: clicks, types, runs the commands the interface
//! asks for, and saves what it looks like. `UI_PREVIEW=/some/folder cargo test ui_preview --
//! --ignored` writes one picture per step of the comment loop.
use super::*;
use crate::ipc::{IpcRequest, IpcResponse, execute_ipc_command};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Shape};
use serde_json::{Value, json};

pub(super) struct Studio {
    ctx: egui::Context,
    pub scene: Scene,
    pub camera: OrbitCamera,
    pub state: UiState,
    history: UndoHistory,
    gizmo: GizmoState,
    renderer: Renderer3D,
    painter: egui_wgpu::Renderer,
    device: wgpu::Device,
    queue: wgpu::Queue,
    size: egui::Vec2,
    scale: f32,
    time: f64,
    output: Option<egui::FullOutput>,
    /// Every frame is drawn, as in the window, also when no picture of it is saved.
    target: wgpu::Texture,
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

impl Studio {
    pub fn new(scene: Scene, width: f32, height: f32, scale: f32) -> Self {
        let (device, queue) = crate::renderer::headless_device().expect("a GPU");
        let ctx = egui::Context::default();
        apply_theme(&ctx);
        ctx.set_pixels_per_point(scale);
        let pixels = (egui::vec2(width, height) * scale).round();
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("Preview"),
            size: wgpu::Extent3d { width: pixels.x as u32, height: pixels.y as u32, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        Self {
            target,
            ctx,
            scene,
            camera: OrbitCamera::default(),
            state: UiState::default(),
            history: UndoHistory::default(),
            gizmo: GizmoState::default(),
            renderer: Renderer3D::new(&device, FORMAT, pixels.x as u32, pixels.y as u32),
            painter: egui_wgpu::Renderer::new(&device, FORMAT, None, 1, false),
            device,
            queue,
            size: egui::vec2(width, height),
            scale,
            time: 0.0,
            output: None,
        }
    }

    /// One frame with these input events, then the commands it asked for, as in `main.rs`.
    pub fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.5;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            focused: true,
            events,
            ..Default::default()
        };
        let Self { ctx, scene, camera, state, history, gizmo, renderer, .. } = self;
        let output = ctx.run(input, |ctx| draw_ui(ctx, scene, camera, gizmo, renderer, history, state, None));
        for (id, delta) in &output.textures_delta.set {
            self.painter.update_texture(&self.device, &self.queue, *id, delta);
        }
        let encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.draw(&output, encoder, &output.textures_delta.free);
        self.output = Some(output);
        for request in std::mem::take(&mut self.state.actions) {
            let previous = self.history.undo_id();
            let response = self.run(&request);
            let undo_id = self.history.undo_id().filter(|id| Some(*id) != previous);
            after_action(&mut self.state, &request, &response, &mut self.camera, undo_id);
            self.state.status_message = response.message;
        }
    }

    fn draw(&mut self, output: &egui::FullOutput, encoder: wgpu::CommandEncoder, free: &[egui::TextureId]) {
        let triangles = self.ctx.tessellate(output.shapes.clone(), output.pixels_per_point);
        let screen = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [self.target.width(), self.target.height()],
            pixels_per_point: output.pixels_per_point,
        };
        let view = self.target.create_view(&wgpu::TextureViewDescriptor::default());
        crate::renderer::submit_ui(&mut self.painter, &self.device, &self.queue, encoder, &view, &triangles, &screen, free);
    }

    pub fn settle(&mut self) {
        for _ in 0..4 {
            self.frame(Vec::new());
        }
    }

    fn run(&mut self, request: &IpcRequest) -> IpcResponse {
        let response = execute_ipc_command(
            request,
            &mut self.scene,
            &mut self.camera,
            &mut self.history,
            &mut self.state,
            &mut self.renderer.shading,
            &mut self.renderer.show_wireframe_overlay,
            &mut self.renderer.show_grid,
        );
        self.scene.invalidate_mesh_caches();
        self.renderer.invalidate_cache();
        response
    }

    /// A tool call by the agent, which also shows up as agent activity.
    pub fn agent(&mut self, tool: &str, args: Value) -> Value {
        let call = self.state.agent.begin(tool, &args, &self.scene);
        let response = self.run(&IpcRequest { tool: tool.into(), args });
        if let Some(call) = call {
            self.state.agent.end(call, response.ok, &response.message);
        }
        assert!(response.ok, "{tool}: {}", response.message);
        response.data
    }

    /// Every piece of text on screen with its centre.
    pub fn texts(&self) -> Vec<(String, Pos2)> {
        fn collect(shape: &Shape, clip: egui::Rect, out: &mut Vec<(String, Pos2)>) {
            match shape {
                Shape::Text(t) => {
                    let rect = t.galley.rect.translate(t.pos.to_vec2());
                    if clip.contains(rect.center()) {
                        out.push((t.galley.text().to_string(), rect.center()));
                    }
                }
                Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, clip, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        for s in self.output.iter().flat_map(|o| &o.shapes) {
            collect(&s.shape, s.clip_rect, &mut out);
        }
        out
    }

    /// The last text that matches, so a button wins over a filter or tab of the same name.
    pub fn point_at(&mut self, text: &str) -> Pos2 {
        let texts = self.texts();
        let pos = texts
            .iter()
            .rev()
            .find(|(t, _)| t == text)
            .or_else(|| texts.iter().rev().find(|(t, _)| t.contains(text)))
            .unwrap_or_else(|| panic!("“{text}” is not on screen: {:?}", texts.iter().map(|t| &t.0).collect::<Vec<_>>()))
            .1;
        self.frame(vec![Event::PointerMoved(pos)]);
        pos
    }

    /// The topmost text that contains this.
    pub fn click_first(&mut self, text: &str) {
        let pos = self.texts().into_iter().filter(|(t, _)| t.contains(text)).map(|t| t.1).min_by(|a, b| a.y.total_cmp(&b.y));
        self.click_at(pos.unwrap_or_else(|| panic!("“{text}” is not on screen")));
    }

    pub fn click(&mut self, text: &str) {
        let pos = self.point_at(text);
        self.click_at(pos);
    }

    pub fn click_at(&mut self, pos: Pos2) {
        let button = |pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
        self.frame(vec![Event::PointerMoved(pos), button(true)]);
        self.frame(vec![button(false)]);
        self.frame(vec![Event::PointerGone]);
        self.settle();
    }

    pub fn type_text(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.into())]);
        self.settle();
    }

    pub fn key(&mut self, key: Key, modifiers: Modifiers) {
        let event = |pressed| Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
        self.frame(vec![event(true), event(false)]);
        self.settle();
    }

    pub fn save(&mut self, path: &std::path::Path) {
        let r = self.state.viewport_rect;
        self.camera.aspect = r.width() / r.height().max(1.0);
        self.frame(Vec::new());
        self.renderer.viewport = Some([r.left(), r.top(), r.width(), r.height()].map(|v| v * self.scale));
        let view = self.target.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.renderer.render_scene(&self.device, &self.queue, &mut encoder, &view, &self.camera, &self.scene, &self.gizmo, None, None);
        let output = self.output.take().unwrap();
        self.draw(&output, encoder, &[]);
        self.output = Some(output);
        let encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        crate::renderer::save_texture(&self.device, &self.queue, encoder, &self.target, path).unwrap();
    }
}

/// A small reading corner to comment on.
pub(super) fn reading_corner() -> Scene {
    let mut scene = Scene::empty();
    scene.project_name = "Reading corner".into();
    let mut part = |name: &str, size: Vec3, at: Vec3, color: [f32; 3]| {
        let mut mesh = crate::mesh::Mesh::cube(1.0);
        for p in mesh.positions.iter_mut() {
            *p *= size;
        }
        mesh.recalculate_normals();
        let i = scene.add_mesh_object(name, mesh, color);
        scene.objects[i].transform.translation = at;
    };
    part("Floor", Vec3::new(4.0, 0.1, 3.0), Vec3::new(0.0, -0.05, 0.0), [0.55, 0.42, 0.30]);
    part("Bookcase/Frame", Vec3::new(1.4, 2.0, 0.4), Vec3::new(-1.1, 1.0, -1.1), [0.42, 0.27, 0.16]);
    part("Table/Top", Vec3::new(1.1, 0.08, 0.7), Vec3::new(0.9, 0.75, 0.2), [0.70, 0.52, 0.34]);
    for (i, (x, z)) in [(0.42, -0.08), (1.38, -0.08), (0.42, 0.48), (1.38, 0.48)].into_iter().enumerate() {
        part(&format!("Table/Leg {}", i + 1), Vec3::new(0.08, 0.71, 0.08), Vec3::new(x, 0.355, z), [0.62, 0.45, 0.29]);
    }
    part("Lamp", Vec3::new(0.18, 0.4, 0.18), Vec3::new(1.1, 0.99, 0.1), [0.95, 0.85, 0.55]);
    scene
}

/// The right panel of several pictures next to each other.
fn panel_strips(dir: &std::path::Path, scale: f32, panel: f32) {
    let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().filter_map(|f| Some(f.ok()?.path())).collect();
    files.retain(|f| f.file_name().is_some_and(|n| n.to_string_lossy().starts_with(|c: char| c.is_ascii_digit())));
    files.sort();
    for (n, group) in files.chunks(4).enumerate() {
        let w = (panel * scale) as u32;
        let shots: Vec<_> = group.iter().map(|f| image::open(f).unwrap().to_rgba8()).collect();
        let mut strip = image::RgbaImage::from_pixel((w + 16) * shots.len() as u32, shots[0].height(), image::Rgba([255; 4]));
        for (i, shot) in shots.iter().enumerate() {
            let crop = image::imageops::crop_imm(shot, shot.width() - w, 0, w, shot.height()).to_image();
            image::imageops::replace(&mut strip, &crop, i as i64 * (w as i64 + 16), 0);
        }
        strip.save(dir.join(format!("panels-{}.png", n + 1))).unwrap();
    }
}

#[test]
#[ignore = "writes pictures of the comment loop to UI_PREVIEW"]
fn ui_preview() {
    let dir = std::path::PathBuf::from(std::env::var("UI_PREVIEW").expect("set UI_PREVIEW to a folder"));
    std::fs::create_dir_all(&dir).unwrap();
    for old in std::fs::read_dir(&dir).unwrap().flatten().filter(|f| f.path().extension().is_some_and(|e| e == "png")) {
        let _ = std::fs::remove_file(old.path());
    }
    let mut s = Studio::new(reading_corner(), 1440.0, 900.0, 2.0);
    let mut n = 0;
    let mut shot = |s: &mut Studio, name: &str| {
        n += 1;
        s.save(&dir.join(format!("{n:02}-{name}.png")));
    };
    s.settle();
    frame_all(&s.scene, &mut s.camera);
    s.settle();
    shot(&mut s, "start");

    // Pin a comment on the table top, then leave two more.
    let table = s.scene.objects.iter().position(|o| o.name == "Table/Top").unwrap();
    s.scene.selected_object = Some(table);
    s.scene.objects[table].mesh.selected_faces.extend([0, 1]);
    s.settle();
    s.state.compose_comment();
    s.settle();
    s.type_text("Round the corners of the table top, it looks too sharp next to the lamp.");
    shot(&mut s, "composer");
    s.key(Key::Enter, Modifiers::COMMAND);
    shot(&mut s, "first-draft");
    s.scene.clear_all_selections();
    let lamp = s.scene.objects.iter().position(|o| o.name == "Lamp").unwrap();
    s.scene.selected_object = Some(lamp);
    s.settle();
    s.state.compose_comment();
    s.settle();
    s.type_text("Make the lamp a real lamp: a round foot, a thin stem and a shade.");
    s.key(Key::Enter, Modifiers::COMMAND);
    s.state.compose_comment();
    s.state.feedback.scene_wide = true;
    s.settle();
    s.type_text("The whole corner feels cold. Use warmer wood tones.");
    s.key(Key::Enter, Modifiers::COMMAND);
    shot(&mut s, "three-drafts");
    s.click("Send all");
    shot(&mut s, "sent");

    // It reads them, asks about one, and works on the others together.
    let ids: Vec<u64> = s.scene.comments.iter().map(|c| c.id).collect();
    s.agent("get_comments", json!({}));
    s.agent("update_comment", json!({"comment_id": ids[2], "reply": "Should the bookcase get warmer too, or only the table and the floor?"}));
    s.settle();
    shot(&mut s, "question");
    s.click_first("Reply");
    s.type_text("Everything except the lamp.");
    shot(&mut s, "answering");
    s.key(Key::Enter, Modifiers::COMMAND);
    shot(&mut s, "answered");
    let revision = s.agent("begin_revision", json!({"label": "Rounded table top and a proper lamp", "comment_ids": ids[..2]}))["revision_id"].clone();
    s.settle();
    shot(&mut s, "agent-working");
    s.agent("transform_object", json!({"name": "Table/Top", "scale": [1.05, 1.4, 1.05]}));
    s.agent("transform_object", json!({"name": "Lamp", "scale": [0.4, 1.0, 0.4]}));
    s.agent("add_primitive", json!({"shape": "cylinder", "name": "Lamp/Shade", "scale": [0.16, 0.1, 0.16], "position": [1.1, 1.25, 0.1]}));
    let picture = dir.join("agent.png");
    s.agent("capture_viewport", json!({"path": picture, "width": 960, "height": 600}));
    s.agent("finish_revision", json!({
        "revision_id": revision,
        "summary": "Rounded the table top and rebuilt the lamp from three parts.",
        "replies": [
            {"comment_id": ids[0], "text": "Rounded the four corners with a 6 cm radius. The legs moved in by 2 cm so they stay under the top."},
            {"comment_id": ids[1], "text": "The lamp now has a stem and a shade. I left out the foot because the table hides it."},
        ],
        "screenshots": [picture],
    }));
    s.settle();
    shot(&mut s, "ready");
    s.click("Review changes");
    shot(&mut s, "review");
    s.key(Key::Space, Modifiers::NONE);
    shot(&mut s, "space-before");
    s.key(Key::Space, Modifiers::NONE);
    s.click("Shade · new");
    shot(&mut s, "one-part");
    s.click("Request changes");
    s.type_text("Closer, but the radius is too big. Half of it.");
    shot(&mut s, "request-changes");
    s.click("Revert & send notes");
    shot(&mut s, "changes-sent");
    s.scene.active_comment_id = None;
    s.click_first("Make the lamp a real");
    shot(&mut s, "thread-open");

    // The second try is accepted from the viewport.
    s.agent("get_comments", json!({}));
    let revision = s.agent("begin_revision", json!({"label": "Smaller radius", "comment_ids": ids[..2]}))["revision_id"].clone();
    s.agent("transform_object", json!({"name": "Table/Top", "scale": [1.02, 1.2, 1.02]}));
    s.agent("finish_revision", json!({"revision_id": revision, "summary": "Halved the radius to 3 cm. The lamp has a foot now."}));
    s.settle();
    s.click("Review ready");
    shot(&mut s, "second-review");
    s.click("Accept");
    shot(&mut s, "accepted");
    s.click("Done");
    shot(&mut s, "done");
    panel_strips(&dir, 2.0, 400.0);
}

/// A copy from the library that is changed and saved back with one click.
#[test]
#[ignore = "writes pictures of updating a library asset to UI_PREVIEW"]
fn ui_preview_library_update() {
    let dir = std::path::PathBuf::from(std::env::var("UI_PREVIEW").expect("set UI_PREVIEW to a folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let root = std::env::temp_dir().join(format!("rust_modeler_library_preview_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
    let mut s = Studio::new(reading_corner(), 1440.0, 900.0, 1.0);
    s.agent("library_save_asset", json!({"name": "Oak table", "group": "Table", "collection": "Living room"}));
    s.agent("delete_object", json!({"group": "Table"}));
    s.state.scene_tab = 3;
    s.settle();
    frame_all(&s.scene, &mut s.camera);
    s.settle();
    s.save(&dir.join("update-1-no-copy.png"));
    let stored = || crate::library::load_asset(&crate::library::find_asset(&root, "Oak table").unwrap()).unwrap().objects;

    s.agent("library_insert_asset", json!({"asset": "Oak table", "position": [0.6, 0, 0.3], "rotation_y_deg": 30}));
    s.agent("set_material", json!({"group": "Oak table", "color": [0.25, 0.45, 0.55]}));
    s.settle();
    s.point_at("Update “Oak table” in library");
    for _ in 0..4 {
        s.frame(Vec::new());
    }
    s.save(&dir.join("update-2-button.png"));
    s.click("Update “Oak table” in library");
    s.save(&dir.join("update-3-updated.png"));
    assert_eq!(s.state.last_error, None);
    assert!(stored().iter().all(|o| o.color == [0.25, 0.45, 0.55] && o.transform.rotation_deg.y.abs() < 0.01));

    s.agent("library_insert_asset", json!({"asset": "Oak table", "position": [-0.8, 0, 0.6]}));
    s.scene.clear_all_selections();
    s.scene.selected_object = None;
    s.settle();
    assert!(!s.texts().iter().any(|(t, _)| t.contains("Update “") || t.contains("Update in library")), "nothing is selected");
    s.save(&dir.join("update-4-nothing-selected.png"));

    // Saved as a whole, the tables in it are still copies of the table.
    s.click("Save model to library");
    s.state.library.asset_name = "Reading corner with a bookcase and two blue tables".into();
    s.settle();
    s.click("Save to library");
    let top = |s: &Studio| s.scene.objects.iter().position(|o| o.name == "Oak table/Top");
    s.scene.selected_object = top(&s);
    s.agent("set_material", json!({"group": "Oak table", "color": [0.5, 0.3, 0.2]}));
    s.settle();
    s.click("Update “Oak table” in library");
    s.save(&dir.join("update-5-in-a-saved-room.png"));
    assert_eq!(s.state.last_error, None);
    assert!(stored().len() == 5 && stored().iter().all(|o| o.color == [0.5, 0.3, 0.2]));

    // A long name is cut.
    let room = crate::library::find_asset(&root, "Reading corner with a bookcase and two blue tables").unwrap();
    let mut long = Studio::new(crate::scene::Scene::empty(), 1440.0, 900.0, 1.0);
    long.agent("library_insert_asset", json!({"asset": room.reference()}));
    long.settle();
    long.point_at("Update “Reading corner with a bo…” in library");
    long.save(&dir.join("update-6-long-name.png"));

    // Only the icon fits in the smallest window.
    let mut small = Studio::new(s.scene.clone(), 1100.0, 700.0, 1.0);
    small.settle();
    frame_all(&small.scene, &mut small.camera);
    small.point_at(icon::ARROWS_CLOCKWISE);
    for _ in 0..4 {
        small.frame(Vec::new());
    }
    small.save(&dir.join("update-7-small-window.png"));

    // A copy from before there were ties, with the name of two assets in different folders.
    let mut old = Studio::new(reading_corner(), 1440.0, 900.0, 1.0);
    for collection in ["Ember Rails/Train/On board", "Ember Rails"] {
        old.agent("library_save_asset", json!({"name": "Reading nook", "all": true, "collection": collection}));
        old.agent("delete_object", json!({"name": "Lamp"}));
        old.agent("add_primitive", json!({"shape": "cylinder", "name": "Lamp", "scale": [0.16, 0.1, 0.16], "position": [1.1, 1.25, 0.1]}));
        old.agent("add_primitive", json!({"shape": "cylinder", "name": "Vase", "scale": [0.1, 0.2, 0.1], "position": [0.6, 0.95, 0.1]}));
    }
    old.state.library.saved.clear();
    for object in &mut old.scene.objects {
        object.name = format!("Reading nook/{}", object.name);
        object.library = None;
    }
    old.scene.library_asset = None;
    old.settle();
    frame_all(&old.scene, &mut old.camera);
    old.click("Update in library");
    old.save(&dir.join("update-8-which.png"));
    old.click("Ember Rails › Train › On board");
    old.save(&dir.join("update-9-answered.png"));
    assert_eq!(old.state.last_error, None);
    let tied = old.scene.objects[0].library.clone();
    assert!(tied.is_some());

    // The chosen one is deleted: the button stays and offers the other one.
    let find = |place: &str| {
        let sections = crate::library::list(&crate::library::root());
        let mut assets = sections.iter().flat_map(|s| &s.subsections).flat_map(|s| &s.assets);
        assets.find(|a| a.name.starts_with("Reading nook") && a.is_at(place)).cloned()
    };
    crate::library::delete_asset(&crate::library::root(), &find("Ember Rails/Train/On board").unwrap()).unwrap();
    old.state.library.scanned = None;
    old.settle();
    old.click("Update in library");
    old.save(&dir.join("update-10-asset-deleted.png"));
    old.click("Ember Rails");
    assert_eq!(old.state.last_error, None);
    assert_ne!(old.scene.objects[0].library, tied);
    let _ = std::fs::remove_dir_all(&root);
}

/// A project from its start in a collection to its earlier versions in the library.
#[test]
#[ignore = "writes pictures of saving projects to the library to UI_PREVIEW"]
fn ui_preview_saved_project() {
    let dir = std::path::PathBuf::from(std::env::var("UI_PREVIEW").expect("set UI_PREVIEW to a folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let root = std::env::temp_dir().join(format!("rust_modeler_project_preview_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root.join("library"));
    crate::project::set_test_folder("RUST_MODELER_PROJECTS", &root.join("projects"));
    let library = root.join("library");
    let save = icon_text(icon::FLOPPY_DISK, "Save");
    let find = |name: &str| crate::library::find_asset(&library, name).unwrap();
    // The title of the dialog says the same as its button.
    let press_save = |s: &mut Studio| {
        let pos = s.texts().into_iter().filter(|(t, _)| t == "Save project").map(|t| t.1).max_by(|a, b| a.y.total_cmp(&b.y));
        s.click_at(pos.unwrap());
    };
    crate::library::create_collection(&library, "Living room/Furniture").unwrap();
    crate::library::create_collection(&library, "Garden").unwrap();

    // Saved without a collection, with the question for a file that the first save asks.
    let mut s = Studio::new(reading_corner(), 1440.0, 900.0, 1.0);
    s.scene.project_name = "Reading corner".into();
    s.settle();
    frame_all(&s.scene, &mut s.camera);
    s.click_first(&save);
    s.save(&dir.join("project-1-first-save.png"));
    press_save(&mut s);
    s.save(&dir.join("project-2-saved.png"));
    assert_eq!(s.state.last_error, None);
    assert!(find("Reading corner").collections.is_empty());

    // Changed and saved: the library follows, and keeps what it was.
    for color in [[0.25, 0.45, 0.55], [0.7, 0.3, 0.2]] {
        s.agent("set_material", json!({"group": "Table", "color": color}));
        s.click_first(&save);
        assert_eq!(s.state.last_error, None);
        assert!(s.state.status_message.contains("updated in the library"), "{}", s.state.status_message);
    }
    s.save(&dir.join("project-3-saved-again.png"));
    assert_eq!(find("Reading corner").versions, 2);

    // In the library it waits under No collection, and goes to a folder with one click.
    s.state.library.open = true;
    s.state.library.collection = None;
    s.settle();
    let over_card = |s: &mut Studio| {
        let card = s.point_at("Reading corner") - egui::vec2(0.0, 80.0);
        s.frame(vec![Event::PointerMoved(card)]);
        s.frame(Vec::new());
    };
    over_card(&mut s);
    s.save(&dir.join("project-4-no-collection.png"));
    s.click("Move to…");
    s.save(&dir.join("project-5-move-to.png"));
    s.click("Furniture");
    assert_eq!(find("Reading corner").collections, ["Living room/Furniture"]);
    s.key(Key::Escape, Modifiers::NONE);
    over_card(&mut s);
    s.save(&dir.join("project-6-moved.png"));

    // The version before, brought back.
    s.click(icon::CLOCK_COUNTER_CLOCKWISE);
    s.save(&dir.join("project-7-versions.png"));
    let table = || {
        let asset = crate::library::load_asset(&find("Reading corner")).unwrap();
        asset.objects.iter().find(|o| o.name == "Table/Top").unwrap().color
    };
    assert_eq!(table(), [0.7, 0.3, 0.2]);
    s.click_first("Saved ");
    assert_eq!((s.state.last_error.take(), table()), (None, [0.25, 0.45, 0.55]));
    s.save(&dir.join("project-8-brought-back.png"));
    assert_eq!(find("Reading corner").versions, 3);

    // A new project that belongs to a folder from the start.
    s.state.library.collection = Some("Living room/Furniture".into());
    s.settle();
    s.click("New project");
    s.type_text("Oak stool");
    s.save(&dir.join("project-9-new.png"));
    s.click("Create");
    assert_eq!((s.state.last_error.take(), s.scene.library_place.as_deref()), (None, Some("Living room/Furniture")));
    s.agent("add_primitive", json!({"shape": "cylinder", "name": "Seat", "scale": [0.4, 0.1, 0.4]}));
    s.click_first(&save);
    assert_eq!(find("Oak stool").collections, ["Living room/Furniture"]);
    s.settle();
    s.save(&dir.join("project-10-in-its-folder.png"));

    // One with the name of an asset that it may not be.
    s.agent("new_project", json!({"name": "Oak stool"}));
    s.agent("add_primitive", json!({"shape": "cube", "name": "Seat", "scale": [0.4, 0.1, 0.4]}));
    s.agent("add_primitive", json!({"shape": "cube", "name": "Leg", "scale": [0.05, 0.4, 0.05], "position": [0, -0.2, 0]}));
    frame_all(&s.scene, &mut s.camera);
    s.click_first(&save);
    press_save(&mut s);
    s.save(&dir.join("project-11-which.png"));
    assert_eq!(find("Oak stool").parts, 1);
    s.click("Add as a new asset");
    assert_eq!((s.state.last_error.take(), find("Oak stool").parts, find("Oak stool 2").parts), (None, 1, 2));
    s.click_first(&save);
    s.save(&dir.join("project-12-answered.png"));
    assert!(s.state.library.asking.is_none() && s.scene.library_asset == Some(find("Oak stool 2").id));
    let file = crate::project::load(std::path::Path::new(s.scene.project_path.as_deref().unwrap())).unwrap();
    assert_eq!(file.scene.library_asset, s.scene.library_asset, "the file knows the answer");

    let mut small = Studio::new(s.scene.clone(), 1100.0, 700.0, 1.0);
    small.state.library.open = true;
    small.state.library.collection = Some("Living room/Furniture".into());
    small.settle();
    small.save(&dir.join("project-13-small-window.png"));

    // Two library locations for the same name. Switch the saved project to the garden copy.
    let garden = crate::library::save_asset(&library, &s.scene, &[0], crate::library::SaveOptions {
        section: "Garden", subsection: "General", name: "Oak stool 2", description: "", tags: Vec::new(), overwrite: false,
    }).unwrap();
    crate::library::set_in_collection(&garden, "Garden", true).unwrap();
    s.state.library.scanned = None;
    s.settle();
    s.click("Save to…");
    s.save(&dir.join("project-14-destination.png"));
    s.click("Garden");
    assert_eq!(s.scene.library_asset.as_ref(), Some(&garden.id));
    assert_eq!(find("Garden/General/Oak stool 2").parts, 2);
    s.save(&dir.join("project-15-switched.png"));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "writes pictures of the library the app opens in to UI_PREVIEW"]
fn ui_preview_launch() {
    let dir = std::path::PathBuf::from(std::env::var("UI_PREVIEW").expect("set UI_PREVIEW to a folder")).join("launch");
    std::fs::create_dir_all(&dir).unwrap();
    let root = std::env::temp_dir().join(format!("rust_modeler_launch_preview_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root.join("library"));
    crate::project::set_test_folder("RUST_MODELER_PROJECTS", &root.join("projects"));
    crate::library::seed_examples(&root.join("library"));
    let launch = |scene: Scene, width: f32, height: f32| {
        let mut s = Studio::new(scene, width, height, 1.0);
        s.state.library.open = true;
        s.state.library.on_launch = true;
        s.settle();
        s
    };

    launch(Scene::empty(), 1440.0, 900.0).save(&dir.join("1-first-start.png"));
    launch(reading_corner(), 1100.0, 700.0).save(&dir.join("2-small-window.png"));
    let mut s = launch(reading_corner(), 1440.0, 900.0);
    s.save(&dir.join("3-with-a-last-scene.png"));
    s.click("Continue Reading corner");
    frame_all(&s.scene, &mut s.camera);
    s.save(&dir.join("4-continued.png"));

    let mut s = launch(Scene::empty(), 1440.0, 900.0);
    s.click("Oak Barrel");
    s.save(&dir.join("5-opened.png"));
    assert_eq!((s.state.last_error.take(), s.scene.project_name.as_str()), (None, "Oak Barrel"));
    assert_eq!(crate::project::list_projects(&root.join("projects")).len(), 1, "only the one that was opened");
    let _ = std::fs::remove_dir_all(&root);
}

/// The same loop in the smallest window the app allows.
#[test]
#[ignore = "writes pictures of a small window to UI_PREVIEW"]
fn ui_preview_small_window() {
    let dir = std::path::PathBuf::from(std::env::var("UI_PREVIEW").expect("set UI_PREVIEW to a folder")).join("small");
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = reading_corner();
    for (i, text) in ["Warmer wood", "A thinner table top", "Taller lamp", "Add a rug under the table"].into_iter().enumerate() {
        scene.selected_object = Some(1 + i);
        let _ = scene.add_comment_for_selection(text, 0.3);
    }
    let ids: Vec<u64> = scene.comments.iter().map(|c| c.id).collect();
    scene.comments[3].draft = true;
    let mut s = Studio::new(scene, 1100.0, 700.0, 2.0);
    s.settle();
    frame_all(&s.scene, &mut s.camera);
    let revision = s.agent("begin_revision", json!({"label": "Warmer and thinner", "comment_ids": ids[..2]}))["revision_id"].clone();
    s.agent("transform_object", json!({"name": "Table/Top", "scale": [1.0, 0.6, 1.0]}));
    s.agent("finish_revision", json!({"revision_id": revision, "summary": "Thinner top, warmer wood."}));
    s.settle();
    s.save(&dir.join("1-list.png"));
    s.click("Review changes");
    s.save(&dir.join("2-review.png"));
}

/// Every way the window tells what the agent is doing.
#[test]
#[ignore = "writes pictures of the agent at work to UI_PREVIEW"]
fn ui_preview_agent() {
    let dir = std::path::PathBuf::from(std::env::var("UI_PREVIEW").expect("set UI_PREVIEW to a folder")).join("agent");
    std::fs::create_dir_all(&dir).unwrap();
    let mut scene = reading_corner();
    for (part, text) in [("Lamp", "Make this a real lamp with a shade."), ("Table/Top", "Round the corners of the table top.")] {
        scene.selected_object = scene.objects.iter().position(|o| o.name == part);
        let _ = scene.add_comment_for_selection(text, 0.3);
    }
    scene.clear_all_selections();
    let ids: Vec<u64> = scene.comments.iter().map(|c| c.id).collect();
    let mut s = Studio::new(scene, 1440.0, 900.0, 2.0);
    s.settle();
    frame_all(&s.scene, &mut s.camera);
    let mut n = 0;
    let mut shot = |s: &mut Studio, name: &str| {
        n += 1;
        s.settle();
        s.save(&dir.join(format!("{n:02}-{name}.png")));
    };
    let pause = std::time::Duration::from_millis(1600);
    shot(&mut s, "nobody");
    let _ = s.state.agent.begin("get_feedback_state", &json!({}), &s.scene);
    shot(&mut s, "listening");
    s.agent("get_comments", json!({}));
    shot(&mut s, "reading");
    std::thread::sleep(pause);
    shot(&mut s, "thinking");
    s.agent("select_comment_region", json!({"comment_id": ids[0]}));
    s.agent("query_geometry", json!({}));
    let revision = s.agent("begin_revision", json!({"label": "A real lamp", "comment_ids": [ids[0]]}))["revision_id"].clone();
    s.agent("clear_selection", json!({}));
    s.agent("report_progress", json!({"text": "Drawing the lampshade", "comment_id": ids[0], "step": 2, "steps": 3}));
    std::thread::sleep(pause);
    shot(&mut s, "says-what");
    s.agent("transform_object", json!({"name": "Lamp", "scale": [0.4, 1.0, 0.4]}));
    s.agent("add_primitive", json!({"shape": "cylinder", "name": "Lamp/Shade", "scale": [0.16, 0.1, 0.16], "position": [1.1, 1.25, 0.1]}));
    shot(&mut s, "building");
    // A long operation runs, after a step that did not work.
    let boolean = json!({"object_id": s.scene.objects[0].id, "operation": "subtract"});
    let failed = s.state.agent.begin("boolean", &boolean, &s.scene).unwrap();
    s.state.agent.end(failed, false, "The parts do not touch");
    let remesh = s.state.agent.begin("voxel_remesh", &json!({"name": "Lamp/Shade"}), &s.scene).unwrap();
    let started = std::time::Instant::now() - std::time::Duration::from_secs(4);
    s.state.busy_operation = Some(BusyOperation { name: "voxel remesh".into(), started, can_cancel: true });
    shot(&mut s, "long-operation");
    s.state.busy_operation = None;
    s.state.agent.end(remesh, true, "");
    s.state.agent.pretend_silence(std::time::Duration::from_secs(250));
    shot(&mut s, "silent");
    s.agent("finish_revision", json!({"revision_id": revision, "summary": "A foot, a stem and a shade."}));
    shot(&mut s, "waits-for-review");
    s.agent("accept_revision", json!({"revision_id": revision}));
    s.agent("update_comment", json!({"comment_id": ids[1], "reply": "All four corners, or only the front ones?"}));
    let _ = s.state.agent.begin("get_feedback_state", &json!({}), &s.scene);
    shot(&mut s, "asks");
    panel_strips(&dir, 2.0, 432.0);
}

/// Feedback on the library, from the comment button to the verdict, in a large and a small window.
#[test]
#[ignore = "writes pictures of feedback on the library to UI_PREVIEW"]
fn ui_preview_library() {
    let dir = std::path::PathBuf::from(std::env::var("UI_PREVIEW").expect("set UI_PREVIEW to a folder")).join("library");
    std::fs::create_dir_all(&dir).unwrap();
    let root = std::env::temp_dir().join(format!("library-{}", std::process::id()));
    crate::project::set_test_folder("RUST_MODELER_LIBRARY", &root);
    let mut s = Studio::new(reading_corner(), 1440.0, 900.0, 2.0);
    for (name, group, place) in [
        ("Side table", "Table", "Reading room/Furniture"),
        ("Bookcase", "Bookcase", "Reading room/Furniture"),
        ("Desk lamp", "Lamp", "Reading room/Lighting"),
        ("Oak floor", "Floor", "Castle game"),
    ] {
        s.agent("library_save_asset", json!({"name": name, "group": group, "collection": place}));
    }
    let mut n = 0;
    let mut shot = |s: &mut Studio, name: &str| {
        n += 1;
        s.settle();
        s.save(&dir.join(format!("{n:02}-{name}.png")));
    };
    s.settle();
    frame_all(&s.scene, &mut s.camera);
    open_library(&mut s.state);
    shot(&mut s, "library");
    s.click_first("Furniture");
    s.click_first(&icon_text(icon::CHAT_CIRCLE_TEXT, "Comment"));
    s.type_text("These should look like one set. Give the bookcase the same light wood as the side table.");
    shot(&mut s, "writing");
    s.key(Key::Enter, Modifiers::COMMAND);
    shot(&mut s, "draft");
    s.click("All assets");
    s.state.library.notes.write(LibraryPlace::Asset("Reading room/Lighting/Desk lamp".into()));
    s.settle();
    s.type_text("Add a round foot.");
    s.key(Key::Enter, Modifiers::COMMAND);
    shot(&mut s, "two-drafts");
    s.click("Send all");
    s.agent("get_comments", json!({}));
    let ids: Vec<u64> = s.scene.library.comments.iter().map(|c| c.id).collect();
    s.agent("report_progress", json!({"text": "Matching the wood of the bookcase", "comment_id": ids[0]}));
    shot(&mut s, "working");
    s.agent("update_comment", json!({"comment_id": ids[0], "status": "ready_for_review", "reply": "The bookcase has the light wood of the side table now, on the frame and the shelves."}));
    s.agent("update_comment", json!({"comment_id": ids[1], "reply": "How wide should the foot be?"}));
    s.agent("get_feedback_state", json!({"new_wait": true}));
    s.click_first("Reading room");
    shot(&mut s, "answered");
    s.key(Key::Escape, Modifiers::NONE);
    shot(&mut s, "panel");
    s.click_first("Show in library");
    shot(&mut s, "shown");
    s.click("Mark done");
    shot(&mut s, "done");

    let mut small = Studio::new(reading_corner(), 1100.0, 700.0, 2.0);
    open_library(&mut small.state);
    small.settle();
    small.click_first("Furniture");
    small.click_first(icon::CHAT_CIRCLE_TEXT);
    small.save(&dir.join("small-writing.png"));
    small.key(Key::Escape, Modifiers::NONE);
    small.save(&dir.join("small.png"));
    let _ = std::fs::remove_dir_all(&root);
}
