use crate::{
    camera::{OrbitCamera, Ray},
    history::UndoHistory,
    ipc::{IpcRequest, execute_ipc_command},
    mesh::Mesh,
    project,
    renderer::ViewportShading,
    scene::{CommentStatus, Scene},
    ui::{UiState, measurement_text},
};
use glam::Vec3;
use serde_json::{Value, json};

fn scene() -> Scene {
    let mut s = Scene::empty();
    s.add_mesh_object("Review part", Mesh::cube(2.0), [0.6, 0.7, 0.8]);
    s.objects[0].mesh.selected_faces.insert(5);
    s
}

fn workspace(scene: &Scene) -> crate::Workspace {
    crate::Workspace {
        scene: scene.clone(),
        camera: OrbitCamera::default(),
        shading: ViewportShading::StudioLit,
        wireframe: false,
        grid: true,
    }
}

struct Editor {
    scene: Scene,
    camera: OrbitCamera,
    history: UndoHistory,
    ui: UiState,
    shading: ViewportShading,
    wireframe: bool,
    grid: bool,
}
impl Editor {
    fn new() -> Self {
        Self {
            scene: scene(),
            camera: OrbitCamera::default(),
            history: UndoHistory::default(),
            ui: UiState::default(),
            shading: ViewportShading::StudioLit,
            wireframe: false,
            grid: true,
        }
    }
    fn call(&mut self, tool: &str, args: Value) -> crate::ipc::IpcResponse {
        execute_ipc_command(
            &IpcRequest {
                tool: tool.into(),
                args,
            },
            &mut self.scene,
            &mut self.camera,
            &mut self.history,
            &mut self.ui,
            &mut self.shading,
            &mut self.wireframe,
            &mut self.grid,
        )
    }
}

#[test]
fn undo_for_an_older_action_leaves_the_latest_edit_alone() {
    let mut e = Editor::new();
    let id = e.scene.objects[0].id;
    assert!(e.call("delete_object", json!({ "object_ids": [id] })).ok);
    let deletion = e.history.undo_id().unwrap();
    assert!(e.call("add_primitive", json!({ "shape": "cube" })).ok);
    let addition = e.history.undo_id().unwrap();

    assert!(!e.call("undo", json!({ "history_id": deletion })).ok);
    assert_eq!(e.scene.objects.len(), 1);
    assert!(e.call("undo", json!({ "history_id": addition })).ok);
    assert!(e.scene.objects.is_empty());
    assert!(e.call("undo", json!({ "history_id": deletion })).ok);
    assert_eq!(e.scene.objects[0].id, id);
}

#[test]
fn measure_units_deform_selection_select_faces_and_batch_view_rollback() {
    let mut e = Editor::new();
    let id = e.scene.objects[0].id;

    // measure(points) always reports metres even when display units are centimetres or millimetres.
    e.scene.units = "cm".into();
    let measured = e.call("measure", json!({"points": [[0, 0, 0], [1, 0, 0]]}));
    assert!(measured.ok);
    assert!(measured.message.contains("1.0000 m"), "{}", measured.message);
    assert_eq!(measured.data["units"], "m");
    // So do the other tools that name a unit: the part is 2 m wide, and once this said "cm".
    let read = e.call("query_geometry", json!({"object_id": id, "scope": "object"})).data;
    assert_eq!((&read["units"], &read["object_size"]), (&json!("m"), &json!([2.0, 2.0, 2.0])));
    let info = e.call("get_scene_info", json!({})).data;
    assert_eq!((&info["units"], &info["display_units"]), (&json!("m"), &json!("cm")));

    // deform_object with selected_only=false preserves the user's face selection.
    assert!(e.call("select_faces", json!({"object_id": id, "mode": "indices", "faces": [0, 2]})).ok);
    assert!(e.call("deform_object", json!({"object_id": id, "mode": "taper", "axis": "y", "factor": 0.5, "selected_only": false})).ok);
    let mut sel: Vec<usize> = e.scene.objects[0].mesh.selected_faces.iter().copied().collect();
    sel.sort_unstable();
    assert_eq!(sel, [0, 2]);

    // select_faces rejects zero normals and out-of-range path endpoints with clear errors.
    let bad_normal = e.call("select_faces", json!({"object_id": id, "mode": "normal", "normal": [0, 0, 0]}));
    assert!(!bad_normal.ok && bad_normal.message.contains("non-zero"), "{}", bad_normal.message);
    let bad_path = e.call("select_faces", json!({"object_id": id, "mode": "path", "from_face": 99, "to_face": 0}));
    assert!(!bad_path.ok && bad_path.message.contains("below 6"), "{}", bad_path.message);

    // Failed batch with stop_on_error rolls back camera and viewport flags along with geometry.
    let cam_before = e.camera.clone();
    let shading_before = e.shading;
    let wf_before = e.wireframe;
    let grid_before = e.grid;
    let failed = e.call("batch", json!({"commands": [
        {"tool": "add_primitive", "args": {"shape": "cube", "name": "Temp"}},
        {"tool": "set_camera_and_viewport", "args": {"yaw_deg": 120, "shading": "clay", "wireframe_overlay": true, "show_grid": false}},
        {"tool": "transform_object", "args": {"name": "DoesNotExist", "position": [1, 2, 3]}},
    ]}));
    assert!(!failed.ok);
    assert_eq!(e.scene.objects.len(), 1);
    assert_eq!(e.camera, cam_before);
    assert_eq!(e.shading, shading_before);
    assert_eq!(e.wireframe, wf_before);
    assert_eq!(e.grid, grid_before);
}

#[test]
fn comment_remaps_reordered_faces_and_rejects_remeshing() {
    let mut scene = scene();
    let c = scene
        .add_comment_for_selection("Change this face", 0.3)
        .unwrap();
    scene.objects[0].mesh.faces.remove(0);
    scene.objects[0].mesh.recalculate_normals();
    assert!(!scene.comment_needs_reattachment(&c));
    scene.focus_comment(c.id).unwrap();
    assert_eq!(
        scene.objects[0]
            .mesh
            .selected_faces
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![4]
    );
    scene.objects[0].mesh.subdivide_or_loop_cut();
    assert!(scene.comment_needs_reattachment(&c));
    assert!(scene.focus_comment(c.id).is_none());
    scene.objects[0].mesh.selected_faces.clear();
    scene.objects[0].mesh.selected_faces.insert(0);
    scene.reattach_comment(c.id, 0.3).unwrap();
    assert!(scene.focus_comment(c.id).is_some());
}

#[test]
fn cached_topology_detects_a_face_reorder_without_a_version_bump() {
    let mut scene = scene();
    let comment = scene
        .add_comment_for_selection("Track this face", 0.3)
        .unwrap();
    let anchor = scene.current_comment_anchor(&comment);

    scene.objects[0].mesh.faces.swap(0, 5);

    assert_eq!(scene.target_faces(&comment.targets[0]), Some(vec![0]));
    assert_eq!(scene.current_comment_anchor(&comment), anchor);

    let mesh = &mut scene.objects[0].mesh;
    let duplicate = mesh.faces[0].clone();
    mesh.faces[2] = duplicate;
    assert!(scene.comment_needs_reattachment(&comment));
}

#[test]
fn comment_geometry_cache_tracks_target_edits_and_ignores_selection() {
    let mut scene = scene();
    let mut comment = scene
        .add_comment_for_selection("Track this face", 0.3)
        .unwrap();
    let mesh = &mut scene.objects[0].mesh;
    mesh.faces.swap(0, 5);
    let expected_anchor = mesh.face_center(1);
    let new_signature = mesh.face_signature(1);
    let original = scene.comment_geometry(&comment);

    scene.objects[0].mesh.clear_selection();
    assert!(std::sync::Arc::ptr_eq(
        &original,
        &scene.comment_geometry(&comment)
    ));

    comment.targets[0].face_signatures[0] = new_signature;
    let updated = scene.comment_geometry(&comment);
    assert_eq!(updated.anchor, expected_anchor);
    assert!(!updated.needs_reattachment);
    assert_eq!(
        scene.current_comment_anchor(&scene.comments[0]),
        original.anchor
    );
}

#[test]
fn comment_anchor_follows_transform_and_deformation() {
    let mut scene = scene();
    let comment = scene.add_comment_for_selection("Track me", 0.3).unwrap();
    let old = scene.current_comment_anchor(&comment);
    scene.objects[0].transform.translation = Vec3::new(4.0, 2.0, -1.0);
    assert!(
        (scene.current_comment_anchor(&comment) - old - Vec3::new(4.0, 2.0, -1.0)).length() < 1e-6
    );
    scene.objects[0]
        .mesh
        .translate_selected(Vec3::X, crate::mesh::EditElementMode::Face);
    assert!(
        (scene.current_comment_anchor(&comment) - old - Vec3::new(5.0, 2.0, -1.0)).length() < 1e-6
    );
}

#[test]
fn disconnected_regions_in_one_object_remain_independent() {
    let mut s = scene();
    let cube = Mesh::cube(2.0);
    let offset = s.objects[0].mesh.positions.len();
    s.objects[0]
        .mesh
        .positions
        .extend(cube.positions.iter().map(|p| *p + Vec3::X * 5.0));
    s.objects[0].mesh.faces.extend(
        cube.faces
            .iter()
            .map(|f| f.iter().map(|v| v + offset).collect::<Vec<_>>()),
    );
    s.objects[0].mesh.selected_faces = [0, 6].into_iter().collect();
    let sections = s.collect_current_target_sections(0.3);
    assert_eq!(sections.len(), 2);
    assert_eq!(sections[0].object_id, sections[1].object_id);
    assert_eq!(sections[0].selected_faces, vec![0]);
    assert_eq!(sections[1].selected_faces, vec![6]);
}

#[test]
fn revision_preview_is_read_only_and_revert_preserves_feedback() {
    let mut e = Editor::new();
    let c = e
        .scene
        .add_comment_for_selection("Make taller", 0.3)
        .unwrap();
    let before = e.scene.objects[0].mesh.positions.clone();
    let r = e.call(
        "begin_revision",
        json!({"label":"Taller roof","comment_id":c.id}),
    );
    assert!(r.ok);
    let id = r.data["revision_id"].as_u64().unwrap();
    assert!(
        e.call(
            "edit_mesh",
            json!({"operation":"translate_selected","delta":[0,2,0]})
        )
        .ok
    );
    assert!(
        e.call(
            "edit_mesh",
            json!({"operation":"translate_selected","delta":[0,1,0]})
        )
        .ok
    );
    assert_eq!(e.history.undo_stack.len(), 1, "all operations are grouped");
    assert!(
        e.call(
            "finish_revision",
            json!({"revision_id":id,"summary":"Raised the selected roof"})
        )
        .ok
    );
    assert_eq!(e.scene.comments[0].status, CommentStatus::ReadyForReview);
    let after = e.scene.objects[0].mesh.positions.clone();
    assert_ne!(before, after);
    assert!(
        e.call("preview_revision", json!({"revision_id":id,"before":true}))
            .ok
    );
    assert_eq!(e.scene.display_scene().objects[0].mesh.positions, before);
    assert_eq!(e.scene.objects[0].mesh.positions, after);
    assert!(!e.call("add_primitive", json!({"shape":"cube"})).ok);
    e.scene.add_general_comment("Keep the trim blue");
    assert!(e.call("revert_revision", json!({"revision_id":id})).ok);
    assert_eq!(e.scene.objects[0].mesh.positions, before);
    assert_eq!(e.scene.comments.len(), 2);
    assert_eq!(e.scene.comments[0].status, CommentStatus::Open);
}

#[test]
fn revision_conflicts_and_cancel_are_safe() {
    let mut e = Editor::new();
    let r = e.call("begin_revision", json!({"label":"Change"}));
    let id = r.data["revision_id"].as_u64().unwrap();
    assert!(!e.call("begin_revision", json!({"label":"Overlap"})).ok);
    e.scene.objects[0].transform.translation.x = 2.0;
    assert!(
        e.call(
            "finish_revision",
            json!({"revision_id":id,"summary":"Moved"})
        )
        .ok
    );
    e.scene.objects[0].transform.translation.x = 3.0;
    assert!(!e.call("revert_revision", json!({"revision_id":id})).ok);
    assert_eq!(e.scene.objects[0].transform.translation.x, 3.0);
    e.scene.objects[0].transform.translation.x = 2.0;
    assert!(e.call("accept_revision", json!({"revision_id":id})).ok);
    let r = e.call("begin_revision", json!({"label":"Cancel me"}));
    let id = r.data["revision_id"].as_u64().unwrap();
    e.scene.objects[0].transform.translation.x = 9.0;
    e.scene.objects[0].visible = false;
    assert!(e.call("cancel_revision", json!({"revision_id":id})).ok);
    assert_eq!(e.scene.objects[0].transform.translation.x, 2.0);
    assert!(!e.scene.objects[0].visible);
}

#[test]
fn undo_geometry_keeps_new_comments_and_unique_ids() {
    let mut e = Editor::new();
    assert!(e.call("add_primitive", json!({"shape":"cube"})).ok);
    let id = e.scene.objects.last().unwrap().id;
    e.scene.add_general_comment("Do not lose this");
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.scene.comments.len(), 1);
    assert!(e.call("add_primitive", json!({"shape":"cube"})).ok);
    assert!(e.scene.objects.last().unwrap().id > id);
}

#[test]
fn projects_roundtrip_with_backup_and_autosave_recovery() {
    let dir = std::env::temp_dir().join(format!("spatial-project-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("project.spatial.json");
    let mut e = Editor::new();
    e.scene.add_general_comment("Persist me");
    e.camera.distance = 14.0;
    e.scene
        .begin_revision("Unfinished work".into(), None)
        .unwrap();
    project::save(&path, &e.scene, &e.camera).unwrap();
    e.scene.project_name = "Changed title".into();
    project::save(&path, &e.scene, &e.camera).unwrap();
    assert_eq!(
        project::load(&project::backup_path(&path))
            .unwrap()
            .scene
            .project_name,
        "Untitled project"
    );
    let restored = project::load(&path).unwrap();
    assert_eq!(restored.scene.comments.len(), 1);
    assert_eq!(restored.scene.revisions.len(), 1);
    assert_eq!(restored.camera.distance, 14.0);
    project::save(&project::autosave_path(&path), &e.scene, &e.camera).unwrap();
    assert!(
        e.call("open_project", json!({"path":path,"recover":true}))
            .ok
            == false,
        "active revision cannot be overwritten"
    );
    e.scene.review_revision(1, false).unwrap();
    assert!(
        e.call("open_project", json!({"path":path,"recover":true}))
            .ok
    );
    let previous = std::fs::read(&path).unwrap();
    let bad_destination = dir.join("missing/scene.json");
    assert!(project::save(&bad_destination, &e.scene, &e.camera).is_err());
    assert_eq!(previous, std::fs::read(&path).unwrap());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn clipping_picks_visible_back_surface_and_units_are_correct() {
    let mut s = scene();
    s.clip_plane = Some([0.0, 0.0, -1.0, 0.0]);
    let hit = s
        .raycast(&Ray::new(Vec3::new(0.0, 0.0, 5.0), -Vec3::Z))
        .unwrap();
    assert!(hit.world_point.z < 0.0);
    let text = measurement_text(&[Vec3::ZERO, Vec3::X, Vec3::X + Vec3::Y], 1000.0, "mm").unwrap();
    assert!(text.contains("1000.000 mm"));
    assert!(text.contains("90.0°"));
}

#[test]
fn legacy_scene_deserialization_and_invalid_project_validation() {
    let source =
        std::fs::read_to_string("assets/scenes/clockwork_astral_cathedral_scene.json").unwrap();
    let mut s: Scene = serde_json::from_str(&source).unwrap();
    s.validate().unwrap();
    assert_eq!(s.project_name, "Untitled project");
    s.objects[0].mesh.faces[0][0] = usize::MAX;
    assert!(s.validate().is_err());
}

#[test]
fn accepting_and_undoing_revision_updates_lifecycle_without_losing_replies() {
    let mut e = Editor::new();
    let c = e
        .scene
        .add_comment_for_selection("Raise roof", 0.3)
        .unwrap();
    let r = e.call(
        "begin_revision",
        json!({"label":"Raise roof","comment_id":c.id}),
    );
    let id = r.data["revision_id"].as_u64().unwrap();
    assert!(
        e.call(
            "edit_mesh",
            json!({"operation":"translate_selected","delta":[0,1,0]})
        )
        .ok
    );
    assert!(
        e.call(
            "finish_revision",
            json!({"revision_id":id,"summary":"Raised"})
        )
        .ok
    );
    assert!(!e.call("resolve_comment", json!({"comment_id":c.id})).ok);
    assert!(
        !e.call(
            "edit_mesh",
            json!({"operation":"translate_selected","delta":[0,1,0]})
        )
        .ok
    );
    assert!(
        e.call(
            "update_comment",
            json!({"comment_id":c.id,"reply":"Keep the color","author":"You"})
        )
        .ok
    );
    assert!(e.call("accept_revision", json!({"revision_id":id})).ok);
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.scene.comments[0].status, CommentStatus::Open);
    // The agent's account of its work, then the user's answer.
    assert_eq!(e.scene.comments[0].replies.len(), 2);
    assert!(e.call("redo", json!({})).ok);
    assert_eq!(e.scene.comments[0].status, CommentStatus::Accepted);
    // The agent's account of its work, then the user's answer.
    assert_eq!(e.scene.comments[0].replies.len(), 2);
}

#[test]
fn cancelled_background_result_cannot_change_live_geometry() {
    let mut app = crate::ModelerApp::with_scene(scene());
    let before = app.scene.objects[0].mesh.positions.clone();
    let (tx, receiver) = std::sync::mpsc::channel();
    let (reply, reply_rx) = std::sync::mpsc::channel();
    app.background = Some(crate::BackgroundOperation {
        receiver,
        reply,
        tool: "voxel_remesh".into(),
        call: None,
        before: workspace(&app.scene),
    });
    assert!(app.cancel_operation().ok);
    assert!(!reply_rx.recv().unwrap().ok);
    let mut changed = app.scene.clone();
    changed.objects.clear();
    assert!(
        tx.send(crate::BackgroundResult {
            response: crate::ipc::IpcResponse::success("Finished late", json!({})),
            after: workspace(&changed),
            history: UndoHistory::default(),
            library_opened: false,
            library_saved: Vec::new(),
            agent: Default::default(),
            cleared_request_changes: false,
            speaks: false,
            works_on_scene: false,
        })
        .is_err()
    );
    app.poll_operation();
    assert_eq!(app.scene.objects[0].mesh.positions, before);
}

#[test]
fn sculpt_strokes_push_along_the_surface_and_say_when_they_miss() {
    let mut h = Editor::new();
    let floor = h.call("add_primitive", json!({"shape": "plane", "size": 4.0, "subdivisions": 40, "name": "Floor"})).data["object_id"].as_u64().unwrap();
    let height = |h: &Editor, x: f32| {
        let part = h.scene.objects.iter().find(|o| o.id == floor).unwrap();
        part.mesh.positions.iter().filter(|p| (p.x - x).abs() < 0.3).fold(0.0, |top: f32, p| top.max(p.y))
    };
    // Away from the part's origin the default direction used to run along the floor.
    assert!(h.call("sculpt_stroke", json!({"object_id": floor, "brush": "draw", "point": [1.5, 0, 1.5], "radius": 0.5})).ok);
    assert!(height(&h, 1.5) > 0.02);
    // An explicit direction applies to every point of a stroke.
    let stroke = h.call("sculpt_stroke", json!({"object_id": floor, "brush": "draw", "points": [[-1.5, 0, 0], [-1.0, 0, 0], [0, 9, 0]], "normal": [0, 1, 0], "radius": 0.5}));
    assert!(stroke.ok && height(&h, -1.5) > 0.02 && height(&h, -1.0) > 0.02);
    assert!(stroke.data["warnings"][0].as_str().unwrap().starts_with("1 of 3 points"));

    // A stroke that changes nothing is an error and leaves no undo step.
    let cube = h.call("add_primitive", json!({"shape": "cube", "size": 1.0, "name": "Block"})).data["object_id"].as_u64().unwrap();
    let far = h.call("sculpt_stroke", json!({"object_id": cube, "brush": "draw", "point": [9, 9, 9]}));
    assert!(!far.ok && far.message.contains("away"), "{}", far.message);
    let bare = h.call("sculpt_stroke", json!({"object_id": cube, "brush": "draw", "point": [0, 0.5, 0], "radius": 0.3}));
    assert!(!bare.ok && bare.message.contains("dyntopo"), "{}", bare.message);
    let refined = h.call("sculpt_stroke", json!({"object_id": cube, "brush": "draw", "point": [0, 0.5, 0], "radius": 0.3, "dyntopo": true}));
    assert!(refined.ok && refined.data["faces"].as_u64().unwrap() > 50);
    h.call("undo", json!({}));
    assert_eq!(h.scene.objects.iter().find(|o| o.id == cube).unwrap().mesh.faces.len(), 6);
}

#[test]
fn background_export_keeps_inspection_changes() {
    let mut app = crate::ModelerApp::with_scene(scene());
    let snapshot = app.scene.clone();
    let (tx, receiver) = std::sync::mpsc::channel();
    let (reply, reply_rx) = std::sync::mpsc::channel();
    app.background = Some(crate::BackgroundOperation {
        receiver,
        reply,
        tool: "export_model".into(),
        call: None,
        before: workspace(&app.scene),
    });
    app.scene.objects[0].mesh.selected_faces.insert(0);
    assert!(!app.cancel_operation().ok);
    assert!(!crate::ipc::allowed_during_operation("export_model"));
    assert!(!crate::ipc::allowed_during_operation("library_export"));
    tx.send(crate::BackgroundResult {
        response: crate::ipc::IpcResponse::success("Exported model", json!({})),
        after: workspace(&snapshot),
        history: UndoHistory::default(),
        library_opened: false,
        library_saved: Vec::new(),
        agent: Default::default(),
        cleared_request_changes: false,
        speaks: false,
        works_on_scene: false,
    }).unwrap();
    app.poll_operation();
    assert!(reply_rx.recv().unwrap().ok);
    assert!(app.scene.objects[0].mesh.selected_faces.contains(&0));
}

#[test]
fn shared_project_resolves_screenshots_relative_to_its_directory() {
    let dir = std::env::temp_dir().join(format!("spatial-relative-project-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("images")).unwrap();
    let path = dir.join("shared.spatial.json");
    let screenshot = dir.join("images/after.png");
    std::fs::write(&screenshot, b"image-placeholder").unwrap();
    let mut scene = scene();
    let id = scene.begin_revision("Shared review".into(), None).unwrap();
    scene
        .finish_revision(id, "Updated".into(), vec!["images/after.png".into()])
        .unwrap();
    project::save(&path, &scene, &OrbitCamera::default()).unwrap();
    let loaded = project::load(&path).unwrap();
    assert_eq!(
        std::path::Path::new(&loaded.scene.revisions[0].screenshots[0]),
        screenshot
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn new_project_starts_blank_and_undo_restores_unsaved_work() {
    let mut e = Editor::new();
    e.scene.project_name = "Chair study".into();
    e.scene.add_general_comment("Keep this feedback");
    e.scene.saved_views.push(crate::scene::SavedView {
        name: "Hero".into(),
        camera: OrbitCamera::default(),
    });
    e.camera.distance = 42.0;
    e.camera.aspect = 1.75;
    e.camera.target = Vec3::new(15.0, 7.0, -4.0);
    e.camera.orthographic = true;
    let study = e.camera.clone();
    // The last autosave need not have caught up with navigation.
    e.scene.last_camera = Some(OrbitCamera::default());
    e.ui.clip_enabled = true;
    e.ui.measure_points.push(Vec3::ONE);

    let r = e.call("new_project", json!({"name":"  Fresh start  "}));
    assert!(r.ok, "{}", r.message);
    assert_eq!(e.scene.project_name, "Fresh start");
    assert!(e.scene.project_path.is_none());
    assert!(e.scene.objects.is_empty());
    assert!(e.scene.comments.is_empty());
    assert!(e.scene.revisions.is_empty());
    assert!(e.scene.saved_views.is_empty());
    assert_eq!(e.camera.distance, OrbitCamera::default().distance);
    assert_eq!(e.camera.aspect, 1.75, "viewport aspect survives the reset");
    assert!(!e.ui.clip_enabled && e.ui.measure_points.is_empty());
    assert!(e.ui.scene_dirty_for_disk, "the blank project is persisted");

    // Neither project has a file path, but undo must still bring back the whole previous project.
    e.camera.aspect = 1.25;
    e.camera.distance = 9.0;
    let fresh = e.camera.clone();
    e.ui.measure_points.push(Vec3::X);
    e.ui.focus_comment = Some(1);
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.scene.project_name, "Chair study");
    assert_eq!(e.scene.objects.len(), 1);
    assert_eq!(e.scene.comments.len(), 1);
    assert_eq!(e.scene.saved_views.len(), 1);
    assert_eq!(e.camera, OrbitCamera { aspect: 1.25, ..study });
    assert!(e.ui.measure_points.is_empty() && e.ui.focus_comment.is_none());

    e.camera.yaw = 0.125;
    let revisited = e.camera.clone();
    assert!(e.call("redo", json!({})).ok);
    assert_eq!(e.scene.project_name, "Fresh start");
    assert!(e.scene.objects.is_empty() && e.scene.comments.is_empty());
    assert_eq!(e.camera, fresh);
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.camera, revisited);

    // Unnamed new projects get the default title.
    assert!(e.call("new_project", json!({})).ok);
    assert_eq!(e.scene.project_name, "Untitled project");
}

#[test]
fn ordinary_edits_keep_the_current_view_and_open_project_history_restores_it() {
    let dir = std::env::temp_dir().join(format!("spatial-camera-history-{}", std::process::id()));
    project::set_test_folder("RUST_MODELER_PROJECTS", &dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("Camera test.spatial.json");
    let saved = OrbitCamera { target: Vec3::Y * 50.0, distance: 16.0, ..Default::default() };
    project::save(&path, &Scene::empty(), &saved).unwrap();
    let mut e = Editor::new();
    assert!(e.call("add_primitive", json!({"shape":"cube"})).ok);
    e.camera.target = Vec3::X * 90.0;
    let mine = e.camera.clone();
    e.ui.measure_points.push(Vec3::Y);
    for tool in ["undo", "redo"] {
        assert!(e.call(tool, json!({})).ok);
        assert_eq!(e.camera, mine);
        assert_eq!(e.ui.measure_points, [Vec3::Y]);
    }
    assert!(e.call("open_project", json!({"path":path})).ok);
    assert_eq!(e.camera, saved);
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.camera, mine);
    assert!(e.call("redo", json!({})).ok);
    assert_eq!(e.camera, saved);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn new_project_keeps_saved_file_and_undo_reopens_it() {
    let dir = std::env::temp_dir().join(format!("spatial-new-project-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("kept.spatial.json");
    project::set_test_folder("RUST_MODELER_LIBRARY", &dir.join("library"));
    let mut e = Editor::new();
    assert!(e.call("save_project", json!({"path":path})).ok);
    let saved = std::fs::read(&path).unwrap();

    assert!(e.call("new_project", json!({})).ok);
    assert!(e.scene.project_path.is_none());
    assert_eq!(
        saved,
        std::fs::read(&path).unwrap(),
        "the saved file is untouched"
    );

    assert!(e.call("undo", json!({})).ok);
    assert_eq!(
        e.scene.project_path.as_deref(),
        Some(path.to_string_lossy().as_ref())
    );
    assert_eq!(e.scene.objects.len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn new_project_waits_for_pending_revisions() {
    let mut e = Editor::new();
    let id = e.scene.begin_revision("Agent work".into(), None).unwrap();
    assert!(!e.call("new_project", json!({})).ok, "in-progress revision");
    e.scene
        .finish_revision(id, "Done".into(), Vec::new())
        .unwrap();
    assert!(
        !e.call("new_project", json!({})).ok,
        "revision awaiting review"
    );
    assert_eq!(e.scene.objects.len(), 1);
    e.scene.review_revision(id, true).unwrap();
    assert!(e.call("new_project", json!({})).ok);
    assert!(e.scene.revisions.is_empty());
}

#[test]
fn finished_revisions_keep_only_changed_objects_and_revert_in_place() {
    let mut e = Editor::new();
    e.scene
        .add_mesh_object("Untouched", Mesh::cube(1.0), [0.2, 0.2, 0.2]);
    e.scene
        .add_mesh_object("Deleted", Mesh::cube(1.0), [0.3, 0.3, 0.3]);
    let order: Vec<u64> = e.scene.objects.iter().map(|o| o.id).collect();
    let r = e.call("begin_revision", json!({"label":"Edit"}));
    let id = r.data["revision_id"].as_u64().unwrap();
    e.scene.objects[0].transform.translation.y = 4.0;
    e.scene.objects.remove(2);
    assert!(e.call("add_primitive", json!({"shape":"sphere"})).ok);
    assert!(
        e.call("finish_revision", json!({"revision_id":id,"summary":"Done"}))
            .ok
    );
    let rev = e.scene.revisions.iter().find(|r| r.id == id).unwrap();
    assert!(rev.partial);
    assert_eq!(rev.before.len(), 2, "moved + deleted");
    assert_eq!(rev.after.as_ref().unwrap().len(), 2, "moved + added");
    assert_eq!(e.scene.changed_objects(id).len(), 3);
    // Comparison views rebuild the full scene from live parts.
    e.scene.preview_revision = Some((id, true));
    let before: Vec<u64> = e.scene.display_scene().objects.iter().map(|o| o.id).collect();
    assert_eq!(before, order);
    e.scene.preview_revision = None;
    assert!(e.call("revert_revision", json!({"revision_id":id})).ok);
    let ids: Vec<u64> = e.scene.objects.iter().map(|o| o.id).collect();
    assert_eq!(ids, order);
    assert_eq!(e.scene.objects[0].transform.translation.y, 0.0);
}

#[test]
fn old_reviewed_revisions_drop_geometry() {
    let mut e = Editor::new();
    for i in 0..4 {
        let r = e.call("begin_revision", json!({"label": format!("R{i}")}));
        let id = r.data["revision_id"].as_u64().unwrap();
        e.scene.objects[0].transform.translation.x = i as f32 + 1.0;
        assert!(e.call("finish_revision", json!({"revision_id":id,"summary":"s"})).ok);
        assert!(e.call("accept_revision", json!({"revision_id":id})).ok);
    }
    let pruned: Vec<bool> = e.scene.revisions.iter().map(|r| r.geometry_pruned).collect();
    assert_eq!(pruned, vec![true, true, false, false]);
    assert!(e.call("get_revisions", json!({})).ok);
}

#[test]
fn drafts_are_hidden_until_sent_and_change_requests_reopen_comments() {
    let mut e = Editor::new();
    let c = e.scene.add_comment_for_selection("Taller", 0.3).unwrap();
    e.scene.comments.iter_mut().for_each(|c| c.draft = true);
    let r = e.call("get_comments", json!({}));
    assert_eq!(r.data["count"], 0);
    assert_eq!(r.data["drafts_pending"], 1);
    let state = e.call("get_feedback_state", json!({}));
    assert_eq!(state.data["open_comments"], 0);
    assert_eq!(e.call("send_comments", json!({})).data["sent"], 1);
    assert_eq!(e.scene.feedback_batch, 1);
    assert_eq!(e.call("get_comments", json!({})).data["count"], 1);

    // wait_for_feedback returns at once for waiting comments, and times out otherwise.
    let resp = crate::listen::wait_for_feedback(&json!({}), |req| e.call(&req.tool, req.args.clone()));
    assert_eq!(resp.data["woke"], true);
    let resp = crate::listen::wait_for_feedback(
        &json!({"since_batch": 1, "timeout_seconds": 1}),
        |req| e.call(&req.tool, req.args.clone()),
    );
    assert_eq!(resp.data["woke"], false);

    let r = e.call("begin_revision", json!({"label":"Taller","comment_id":c.id}));
    let id = r.data["revision_id"].as_u64().unwrap();
    e.scene.objects[0].transform.scale.y = 2.0;
    assert!(e.call("finish_revision", json!({"revision_id":id,"summary":"Scaled"})).ok);
    // Notes must go through while the user is looking at Before / After, not only Current.
    assert!(e.call("preview_revision", json!({"revision_id":id,"before":true})).ok);
    e.ui.request_changes_for = Some(id);
    e.ui.request_notes = "Only the top half".into();
    e.scene.objects[0].transform.scale.y = 3.0;
    assert!(
        !e.call("request_changes", json!({"revision_id":id,"notes":"Only the top half"}))
            .ok
    );
    assert_eq!(e.ui.request_changes_for, Some(id));
    assert_eq!(e.ui.request_notes, "Only the top half");
    e.scene.objects[0].transform.scale.y = 2.0;
    assert!(
        e.call("request_changes", json!({"revision_id":id,"notes":"Only the top half"}))
            .ok
    );
    assert!(e.scene.preview_revision.is_none(), "the comparison closes with the review");
    assert!(e.ui.request_changes_for.is_none());
    assert!(e.ui.request_notes.is_empty());
    assert_eq!(e.scene.objects[0].transform.scale.y, 1.0);
    let comment = e.scene.comments.iter().find(|x| x.id == c.id).unwrap();
    assert_eq!(comment.status, CommentStatus::Open);
    assert_eq!(comment.replies.last().unwrap().text, "Only the top half");
    assert_eq!(e.scene.feedback_batch, 2);
    let resp = crate::listen::wait_for_feedback(
        &json!({"since_batch": 1, "timeout_seconds": 1}),
        |req| e.call(&req.tool, req.args.clone()),
    );
    assert_eq!(resp.data["woke"], true);
}

#[test]
fn modeling_tools_through_the_dispatcher() {
    let mut e = Editor::new();
    let base = e.scene.objects[0].id;
    assert!(e.call("add_primitive", json!({"shape":"cube","size":1.0,"position":[1.0,0.0,0.0]})).ok);
    let cutter = e.scene.objects.last().unwrap().id;
    let r = e.call("boolean", json!({"object_id":base,"tool_object_id":cutter,"operation":"subtract"}));
    assert!(r.ok, "{}", r.message);
    assert_eq!(e.scene.objects.len(), 1);
    let v = crate::modeling::signed_volume(&e.scene.objects[0].mesh);
    assert!((v - 7.5).abs() < 1e-2, "{v}");
    assert!(e.call("array_object", json!({"object_id":base,"count":4,"offset":[3.0,0.0,0.0]})).ok);
    assert_eq!(e.scene.objects.len(), 4);
    assert!((e.scene.objects[3].transform.translation.x - 9.0).abs() < 1e-4);
    assert!(e.call("mirror_object", json!({"object_id":base,"axis":"x","merge":false})).ok);
    assert_eq!(e.scene.objects.len(), 5);
    let lathe = e.call("add_lathe", json!({"profile":[[0.0,0.0],[0.5,0.0],[0.3,1.0],[0.0,1.2]]}));
    assert!(lathe.ok, "{}", lathe.message);
    let sweep = e.call("add_sweep", json!({"path":[[0,0,0],[0,1,0],[1,2,0]],"radius":0.05}));
    assert!(sweep.ok, "{}", sweep.message);
    let id = sweep.data["object_id"].as_u64().unwrap();
    let r = e.call("edit_mesh", json!({"object_id":id,"operation":"bevel","select_faces":[0],"width":0.01}));
    assert!(r.ok, "{}", r.message);
    assert!(e.call("undo", json!({})).ok);
}

#[test]
fn clear_selection_tool_clears_everything() {
    let mut e = Editor::new();
    e.scene.selected_object = Some(0);
    assert!(e.scene.has_any_selection());
    let r = e.call("clear_selection", json!({}));
    assert!(r.ok, "{}", r.message);
    assert_eq!(r.data["cleared_faces"], 1);
    assert!(!e.scene.has_any_selection());
    assert!(e.scene.objects[0].mesh.selected_faces.is_empty());
}

#[test]
fn volume_selection_follows_the_box_and_survives_topology_changes() {
    use crate::scene::SelectionVolume;
    let mut s = Scene::empty();
    let a = s.add_mesh_object("Left", Mesh::cube(1.0), [0.7; 3]);
    let b = s.add_mesh_object("Right", Mesh::cube(1.0), [0.7; 3]);
    s.objects[b].transform.translation = Vec3::new(3.0, 0.0, 0.0);

    // A box around the top of the left cube only.
    s.selection_volume = Some(SelectionVolume::from_min_max(
        Vec3::new(-0.6, 0.4, -0.6),
        Vec3::new(0.6, 0.6, 0.6),
    ));
    let (faces, parts) = s.apply_volume_selection();
    assert_eq!((faces, parts), (1, 1));
    assert!(s.objects[b].mesh.selected_faces.is_empty());
    let top = *s.objects[a].mesh.selected_faces.iter().next().unwrap();
    assert!(s.objects[a].mesh.face_normal(top).y > 0.9);

    let id = s.add_comment_for_selection("Raise the lid", 0.3).unwrap().id;
    assert!(s.comments[0].volume.is_some());
    // Change the topology: stored face indices are now stale, the box is not.
    s.objects[a].mesh.select_all(crate::mesh::EditElementMode::Face);
    assert!(s.objects[a].mesh.subdivide_or_loop_cut());
    s.clear_all_selections();
    let comment = s.comments[0].clone();
    assert!(!s.comment_needs_reattachment(&comment));
    let targets = s.resolved_targets(&comment);
    assert!(!targets.is_empty());
    assert!(targets.iter().all(|t| t.object_id == s.objects[a].id));
    assert!(s.focus_comment(id).is_some());
    assert!(!s.objects[a].mesh.selected_faces.is_empty());

    // A box over empty space is a valid target on its own.
    s.clear_all_selections();
    s.selection_volume = Some(SelectionVolume::new(Vec3::new(0.0, 5.0, 0.0), Vec3::splat(0.5)));
    assert_eq!(s.apply_volume_selection(), (0, 0));
    let empty = s.add_comment_for_selection("Add a balcony here", 0.3).unwrap();
    assert!(empty.targets.is_empty() && empty.volume.is_some() && !empty.is_general);
    assert!(!s.comment_needs_reattachment(&empty));
    assert_eq!(s.current_comment_anchor(&empty), Vec3::new(0.0, 5.0, 0.0));
}

#[test]
fn edit_mesh_keeps_painted_parts_watertight_compacts_deletes_and_guards_empty_normal_matches() {
    let mut e = Editor::new();
    let id = e.scene.objects[0].id;

    // Painting the top face splits its corners; scaling/translating it must still stay watertight.
    assert!(e.call("paint_faces", json!({"object_id": id, "faces": [4], "color": [0.9, 0.2, 0.2]})).ok);
    assert!(e.call("edit_mesh", json!({"object_id": id, "operation": "scale_selected", "select_faces": [4], "scale": [0.5, 1.0, 0.5]})).ok);
    assert!(e.call("edit_mesh", json!({"object_id": id, "operation": "translate_selected", "select_faces": [4], "delta": [0, 0.5, 0]})).ok);
    let check = e.call("check_mesh", json!({"object_id": id}));
    assert!(check.ok && check.data["parts"][0]["watertight"] == true, "{}", check.data);

    // Zero or unmatched select_faces_by_normal fails cleanly instead of succeeding as a no-op.
    let zero_n = e.call("edit_mesh", json!({"object_id": id, "operation": "translate_selected", "select_faces_by_normal": [0, 0, 0], "delta": [0, 1, 0]}));
    assert!(!zero_n.ok && zero_n.message.contains("non-zero"), "{}", zero_n.message);
    let no_match = e.call("edit_mesh", json!({"object_id": id, "operation": "delete_selected", "select_faces_by_normal": [1, 1, 1], "min_dot": 0.999}));
    assert!(!no_match.ok && no_match.message.contains("No faces selected"), "{}", no_match.message);

    // Bridging touching faces on a cube is rejected instead of making collapsed quads.
    let touch = e.call("edit_mesh", json!({"object_id": id, "operation": "bridge", "select_faces": [0, 4]}));
    assert!(!touch.ok && touch.message.contains("share a corner"), "{}", touch.message);

    // Insetting opposite faces then bridging them produces a watertight tunnel.
    let mut e2 = Editor::new();
    let id2 = e2.scene.objects[0].id;
    assert!(e2.call("edit_mesh", json!({"object_id": id2, "operation": "inset", "select_faces": [4, 5], "inset_factor": 0.4})).ok);
    assert!(e2.call("edit_mesh", json!({"object_id": id2, "operation": "bridge", "select_faces": [4, 5]})).ok);
    let tunnel = e2.call("check_mesh", json!({"object_id": id2}));
    assert!(tunnel.ok && tunnel.data["parts"][0]["watertight"] == true, "{}", tunnel.data);

    // Deleting extruded top faces shrinks world bounds instead of keeping orphaned vertices.
    assert!(e2.call("edit_mesh", json!({"object_id": id2, "operation": "extrude", "select_faces_by_normal": [0, 1, 0], "distance": 3.0})).ok);
    let info_tall = e2.call("get_scene_info", json!({}));
    assert!(info_tall.data["objects"][0]["world_bounds_max"][1].as_f64().unwrap() > 3.5);
    let top_faces: Vec<usize> = (0..e2.scene.objects[0].mesh.faces.len())
        .filter(|&fi| e2.scene.objects[0].mesh.face_center(fi).y > 1.05)
        .collect();
    assert!(e2.call("edit_mesh", json!({"object_id": id2, "operation": "delete_selected", "select_faces": top_faces})).ok);
    let info_short = e2.call("get_scene_info", json!({}));
    assert!(info_short.data["objects"][0]["world_bounds_max"][1].as_f64().unwrap() < 1.05, "{}", info_short.data);
}

#[test]
fn face_paths_inversion_similarity_and_region_names() {
    use crate::mesh::SimilarBy;
    let mut plane = Mesh::plane(4.0, 4);
    let total = plane.faces.len();
    assert_eq!(total, 16);
    // A path between opposite corners is edge-connected and includes both ends.
    let path = plane.face_path(0, total - 1).unwrap();
    assert_eq!((path[0], *path.last().unwrap()), (0, total - 1));
    assert!(path.len() >= 7);
    for pair in path.windows(2) {
        assert!(plane.face_neighbors(pair[0]).contains(&pair[1]));
    }

    plane.selected_faces.insert(0);
    plane.invert_selection();
    assert_eq!(plane.selected_faces.len(), total - 1);
    assert!(!plane.selected_faces.contains(&0));

    // Every face of a flat grid points the same way and has the same area.
    plane.selected_faces = [3].into_iter().collect();
    assert_eq!(plane.select_similar(SimilarBy::Normal, 5.0), total - 1);
    plane.selected_faces = [3].into_iter().collect();
    assert_eq!(plane.select_similar(SimilarBy::Area, 0.1), total - 1);

    // On a cube only the clicked side matches by direction.
    let mut cube = Mesh::cube(1.0);
    cube.selected_faces = [0].into_iter().collect();
    assert_eq!(cube.select_similar(SimilarBy::Normal, 5.0), 0);

    // Region names travel with the comment target.
    let mut s = Scene::empty();
    let i = s.add_mesh_object("Tower", Mesh::cube(1.0), [0.7; 3]);
    s.objects[i].mesh.selected_faces.insert(2);
    let id = s.objects[i].id;
    s.region_labels.insert((id, 2), "north wall".into());
    let c = s.add_comment_for_selection("Add a window", 0.3).unwrap();
    assert_eq!(c.targets[0].label, "north wall");
}

/// These once left an empty part or did nothing, and still counted as done.
#[test]
fn mesh_edits_that_cannot_work_are_refused() {
    let mut h = Editor::new();
    let id = h.call("add_primitive", json!({"shape": "cube", "size": 1.0, "name": "Block"})).data["object_id"].clone();
    for (args, reason) in [
        (json!({"operation": "extrude", "select_faces": [0, 1, 2, 3, 4, 5]}), "no open border"),
        (json!({"operation": "bevel", "select_faces": [0], "width": 5.0}), "up to 0.49 fits"),
        (json!({"operation": "weld", "tolerance": 3.0}), "leave nothing"),
    ] {
        let mut args = args;
        args["object_id"] = id.clone();
        let refused = h.call("edit_mesh", args);
        assert!(!refused.ok && refused.message.contains(reason), "{}", refused.message);
    }
    let block = h.scene.objects.last().unwrap();
    assert_eq!((block.mesh.faces.len(), block.mesh.positions.len()), (6, 8));
}

#[test]
fn agent_tools_build_query_select_and_verify() {
    let mut e = Editor::new();
    e.scene = Scene::empty();
    let ok = |r: crate::ipc::IpcResponse| {
        assert!(r.ok, "{}", r.message);
        r.data
    };

    // Build: an L-shaped slab, a raw-vertex pyramid and a lofted post.
    let slab = ok(e.call(
        "add_extrude",
        json!({"name": "Slab", "profile": [[0,0],[4,0],[4,2],[2,2],[2,4],[0,4]], "height": 0.5}),
    ));
    let slab_id = slab["object_id"].as_u64().unwrap();
    let pyramid = ok(e.call(
        "add_mesh",
        json!({
            "name": "Pyramid",
            "vertices": [[-0.5,0,-0.5],[0.5,0,-0.5],[0.5,0,0.5],[-0.5,0,0.5],[0,1,0]],
            // Deliberately inside-out: the tool fixes the winding.
            "faces": [[3,2,1,0],[1,4,0],[2,4,1],[3,4,2],[0,4,3]],
            "position": [8, 0, 0]
        }),
    ));
    assert_eq!(pyramid["watertight"], true);
    assert_eq!(pyramid["winding_fixed"], true);
    let pyramid_id = pyramid["object_id"].as_u64().unwrap();
    assert!(!e.call("add_mesh", json!({"vertices": [[0,0,0],[1,0,0],[0,1,0]], "faces": [[0,1,7]]})).ok);

    // Stack the pyramid on the slab and confirm with a measurement.
    ok(e.call("align_object", json!({"object_id": pyramid_id, "target_object_id": slab_id, "x": "min", "z": "min", "y": "after"})));
    let m = ok(e.call("measure", json!({"object_id": pyramid_id, "other_object_id": slab_id})));
    assert!(m["axis_gap"][1].as_f64().unwrap().abs() < 1e-4, "{m}");

    // Select the slab's top by a world-space box, then read what was selected.
    let sel = ok(e.call(
        "select_faces",
        json!({"object_id": slab_id, "mode": "box", "min": [-1, 0.45, -1], "max": [5, 0.55, 5]}),
    ));
    let top_faces = sel["selected_faces"].as_u64().unwrap();
    assert!(top_faces >= 4, "{sel}");
    let q = ok(e.call("query_geometry", json!({"object_id": slab_id})));
    assert_eq!(q["scope"], "selection");
    assert_eq!(q["face_count"].as_u64().unwrap(), top_faces);
    assert!((q["total_area"].as_f64().unwrap() - 12.0).abs() < 1e-3, "{q}");
    assert!(q["faces"][0]["normal"][1].as_f64().unwrap() > 0.99);
    assert!((q["object_size"][0].as_f64().unwrap() - 4.0).abs() < 1e-3);

    // Paint only those faces, then grow / invert through the selection tool.
    let painted = ok(e.call("paint_faces", json!({"object_id": slab_id, "color": [0.9, 0.2, 0.1]})));
    assert_eq!(painted["painted_faces"].as_u64().unwrap(), top_faces);
    let similar = ok(e.call("select_faces", json!({"object_id": slab_id, "mode": "similar", "by": "color", "op": "add"})));
    assert_eq!(similar["selected_faces"].as_u64().unwrap(), top_faces);
    let inverted = ok(e.call("select_faces", json!({"object_id": slab_id, "mode": "invert"})));
    assert!(inverted["selected_faces"].as_u64().unwrap() > 0);
    ok(e.call("select_faces", json!({"object_id": slab_id, "mode": "none"})));

    // Scatter studs over the slab's upward faces, deform a post, run extra mesh edits in a batch.
    let stud = ok(e.call("add_primitive", json!({"shape": "cube", "size": 0.1, "name": "Stud"})));
    let scattered = ok(e.call(
        "scatter_object",
        json!({"object_id": stud["object_id"], "target_object_id": slab_id, "count": 12, "seed": 3, "min_normal_y": 0.9}),
    ));
    assert_eq!(scattered["copies"], 12);
    let batch = ok(e.call(
        "batch",
        json!({"commands": [
            {"tool": "add_loft", "args": {"name": "Post", "sections": [
                [[-0.2,0,-0.2],[0.2,0,-0.2],[0.2,0,0.2],[-0.2,0,0.2]],
                [[-0.2,1,-0.2],[0.2,1,-0.2],[0.2,1,0.2],[-0.2,1,0.2]],
                [[-0.1,2,-0.1],[0.1,2,-0.1],[0.1,2,0.1],[-0.1,2,0.1]]
            ]}},
            {"tool": "edit_mesh", "args": {"name": "Post", "operation": "subdivide_smooth", "levels": 1}},
            {"tool": "deform_object", "args": {"name": "Post", "mode": "twist", "axis": "y", "angle_deg": 90}},
            {"tool": "check_mesh", "args": {"name": "Post"}}
        ]}),
    ));
    assert_eq!(batch["ran"], 4);
    assert_eq!(batch["results"][3]["data"]["parts"][0]["watertight"], true, "{batch}");
    assert_eq!(batch["results"][3]["data"]["parts"][0]["issues"].as_array().unwrap().len(), 0);
    // A failing command stops the batch and reports where.
    let stopped = e.call("batch", json!({"commands": [{"tool": "deform_object", "args": {"name": "Post", "mode": "wobble"}}, {"tool": "clear_selection"}]}));
    assert!(!stopped.ok);
    assert_eq!(stopped.data["ran"], 1);

    let report = ok(e.call("check_mesh", json!({})));
    assert!(report["parts"].as_array().unwrap().len() >= 4);
    let info = ok(e.call("get_scene_info", json!({})));
    assert!(info["objects"][0]["world_bounds_max"][0].as_f64().is_some());

    // One call, four angles. Rendering needs a GPU adapter; skip the pixel check without one.
    let path = std::env::temp_dir().join(format!("rust_modeler_views_{}.png", std::process::id()));
    let shot = e.call("capture_views", json!({"path": path, "cell_width": 200, "cell_height": 150, "frame": "object", "object_id": slab_id}));
    if shot.ok {
        let img = image::open(&path).unwrap();
        assert_eq!((img.width(), img.height()), (400, 300));
        assert_eq!(shot.data["cells"].as_array().unwrap().len(), 4);
        let _ = std::fs::remove_file(&path);
    } else {
        eprintln!("capture_views skipped: {}", shot.message);
    }
}

#[test]
fn heavy_models_are_reported_while_they_are_cheap_to_fix() {
    let mut e = Editor::new();
    let light = e.call("check_mesh", json!({}));
    assert_eq!(light.data["weight"]["total_triangles"], 12);
    assert_eq!(light.data["weight"]["over_budget"], false);
    assert!(light.data["weight"]["warnings"].as_array().unwrap().is_empty());
    assert_eq!(e.call("get_scene_info", json!({})).data["objects"][0]["triangles"], 12);

    let r = e.call("begin_revision", json!({"label":"Dense ball"}));
    let id = r.data["revision_id"].as_u64().unwrap();
    e.scene.add_mesh_object("Ball", Mesh::sphere(1.0, 80, 80), [0.5; 3]);
    let checked = e.call("check_mesh", json!({ "triangle_budget": 5000 }));
    let weight = &checked.data["weight"];
    assert_eq!(weight["over_budget"], true);
    assert_eq!(weight["heavy_parts"], 1);
    assert_eq!(weight["heaviest_parts"][0]["name"], "Ball");
    let ball = checked.data["parts"].as_array().unwrap().iter().find(|p| p["name"] == "Ball").unwrap();
    assert!(ball["issues"].as_array().unwrap().iter().any(|i| i.as_str().unwrap().contains("heavy for one part")));
    let finished = e.call("finish_revision", json!({"revision_id":id,"summary":"Added a ball"}));
    assert!(finished.ok && finished.message.contains("Weight warning"), "{}", finished.message);
}

#[test]
fn text_and_images_go_on_a_part_without_adding_geometry() {
    let mut e = Editor::new();
    let id = e.scene.objects[0].id; // a 2 m cube centred at the origin
    let faces = e.scene.objects[0].mesh.faces.len();
    let put = e.call("set_texture", json!({ "object_id": id, "text": "Moby Dick", "side": "front" }));
    assert!(put.ok, "{}", put.message);
    assert_eq!(e.scene.objects[0].mesh.faces.len(), faces);
    let layer = e.scene.objects[0].textures[0].clone();
    assert_eq!(layer.name, "Moby Dick");
    assert_eq!((layer.origin, layer.u_axis, layer.v_axis), (Vec3::new(-1.0, 1.0, 1.0), Vec3::X * 2.0, Vec3::NEG_Y * 2.0));
    assert_eq!(layer.normal(), Vec3::Z);
    // It reaches the front face only, and the letters cover part of it.
    assert!(layer.uv(Vec3::new(0.0, 0.0, 1.0), Vec3::Z).is_some());
    assert!(layer.uv(Vec3::new(0.0, 0.0, -1.0), Vec3::Z).is_none());
    let inked = layer.image.rgba.chunks_exact(4).filter(|p| p[3] > 128).count();
    assert!(inked > 200 && layer.image.width == 512 && layer.image.height == 512);
    assert_eq!(e.call("get_scene_info", json!({})).data["objects"][0]["texture_layers"], json!(["Moby Dick"]));

    // A region of the right side, turned a quarter so the text runs down it.
    let spine = e.call(
        "set_texture",
        json!({ "object_id": id, "text": "Spine", "side": "right", "region": [0.25, 0.0, 0.75, 1.0],
                "rotate_deg": 90, "background": [0.1, 0.1, 0.4], "layer": "spine" }),
    );
    assert!(spine.ok, "{}", spine.message);
    let layer = e.scene.objects[0].textures[1].clone();
    // Right side seen from +X: left edge at z = +1. The middle half spans z 0.5..-0.5.
    assert_eq!(layer.origin, Vec3::new(1.0, 1.0, -0.5));
    assert_eq!((layer.u_axis, layer.v_axis), (Vec3::NEG_Y * 2.0, Vec3::Z));
    assert_eq!(layer.normal(), Vec3::X);
    assert!(layer.image.width > layer.image.height, "drawn along the long edge");
    assert!(layer.image.rgba.chunks_exact(4).all(|p| p[3] == 255));

    // Reusing a name replaces the layer; four is the limit; clearing and undo work.
    assert!(e.call("set_texture", json!({ "object_id": id, "text": "New", "side": "top", "layer": "spine" })).ok);
    assert_eq!(e.scene.objects[0].textures.len(), 2);
    assert_eq!(e.scene.objects[0].textures[1].normal(), Vec3::Y);
    for name in ["a", "b"] {
        assert!(e.call("set_texture", json!({ "object_id": id, "text": name, "side": "back" })).ok);
    }
    assert!(!e.call("set_texture", json!({ "object_id": id, "text": "c", "side": "back" })).ok);
    assert!(!e.call("set_texture", json!({ "object_id": id, "side": "front" })).ok, "needs text or an image");
    assert!(!e.call("set_texture", json!({ "object_id": id, "text": "x", "side": "inside" })).ok);
    assert!(e.call("set_texture", json!({ "object_id": id, "clear": true, "layer": "a" })).ok);
    assert_eq!(e.scene.objects[0].textures.len(), 3);
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.scene.objects[0].textures.len(), 4);

    // With no side, the selected faces say where it goes (face 5 is selected in this scene).
    let normal = e.scene.objects[0].mesh.face_normal(5);
    assert!(e.call("set_texture", json!({ "object_id": id, "clear": true })).ok);
    assert!(e.call("set_texture", json!({ "object_id": id, "text": "Here" })).ok);
    assert!(e.scene.objects[0].textures[0].normal().dot(normal) > 0.99);

    // Layers are part of the project file and of the part's identity for revisions.
    let path = std::env::temp_dir().join(format!("rust_modeler_textured_{}.spatial.json", std::process::id()));
    project::save(&path, &e.scene, &e.camera).unwrap();
    let loaded = project::load(&path).unwrap();
    assert_eq!(loaded.scene.objects[0].textures[0].image, e.scene.objects[0].textures[0].image);
    assert_eq!(crate::review::object_hash(&loaded.scene.objects[0]), crate::review::object_hash(&e.scene.objects[0]));
    let mut plain = e.scene.objects[0].clone();
    plain.textures.clear();
    assert_ne!(crate::review::object_hash(&plain), crate::review::object_hash(&e.scene.objects[0]));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(project::backup_path(&path));
}

/// Renders a few textured books so the result can be looked at:
/// `TEXTURE_PREVIEW=/some/file.png cargo test textured_books_preview -- --ignored`
#[test]
#[ignore]
fn textured_books_preview() {
    let out = std::env::var("TEXTURE_PREVIEW").expect("set TEXTURE_PREVIEW to a .png path");
    let mut e = Editor::new();
    e.scene = Scene::empty();
    let books = [("Moby Dick", [0.10, 0.16, 0.30]), ("Dune", [0.45, 0.22, 0.08]), ("Walden", [0.12, 0.28, 0.14])];
    for (i, (title, color)) in books.iter().enumerate() {
        let index = e.scene.add_mesh_object(format!("Book {}", i + 1), Mesh::cube(1.0), *color);
        let obj = &mut e.scene.objects[index];
        obj.flat_shading = true;
        // A book standing upright: 4 cm thick, 24 cm tall, 16 cm deep, spine towards +Z.
        obj.transform.scale = Vec3::new(0.04 + 0.01 * i as f32, 0.24, 0.16);
        obj.transform.translation = Vec3::new(0.06 * i as f32, 0.12, 0.0);
        let id = obj.id;
        let spine = e.call(
            "set_texture",
            json!({ "object_id": id, "text": title, "side": "front", "rotate_deg": 90,
                    "region": [0.0, 0.08, 1.0, 0.8], "text_color": [0.9, 0.78, 0.4] }),
        );
        assert!(spine.ok, "{}", spine.message);
        let band = e.call(
            "set_texture",
            json!({ "object_id": id, "text": "*", "side": "front", "region": [0.0, 0.84, 1.0, 0.96],
                    "text_color": [0.9, 0.78, 0.4], "background": [0.05, 0.05, 0.05], "layer": "band" }),
        );
        assert!(band.ok, "{}", band.message);
    }
    e.scene.clear_all_selections();
    e.scene.selected_object = None;
    let shot = e.call(
        "capture_viewport",
        json!({ "path": out, "width": 900, "height": 700, "frame": "scene", "yaw_deg": 25, "pitch_deg": 12, "padding": 1.3 }),
    );
    assert!(shot.ok, "{}", shot.message);
}

#[test]
fn splines_extrude_holes_and_new_mesh_ops_through_dispatcher() {
    let mut e = Editor::new();
    e.scene = Scene::empty();

    // 1) add_extrude with parametric profile_shape, hole, and cap bevel.
    let ext = e.call(
        "add_extrude",
        json!({
            "name": "Gear",
            "profile_shape": {"type": "gear", "teeth": 8, "outer_radius": 1.0, "inner_radius": 0.8},
            "holes": [{"type": "circle", "radius": 0.25, "segments": 12}],
            "height": 0.3,
            "bevel_size": 0.03,
            "bevel_segments": 2
        }),
    );
    assert!(ext.ok, "{}", ext.message);
    let gear_id = ext.data["object_id"].as_u64().unwrap();
    let chk = e.call("check_mesh", json!({"object_id": gear_id}));
    assert!(chk.data["parts"][0]["watertight"].as_bool().unwrap());

    // 2) add_sweep with catmull_rom path + scale_curve + profile_shape.
    let sw = e.call(
        "add_sweep",
        json!({
            "name": "Branch",
            "path": [[0, 0, 0], [0.5, 0.8, 0.2], [1.2, 1.5, -0.1], [1.8, 2.0, 0.3]],
            "curve": "catmull_rom",
            "curve_steps": 6,
            "profile_shape": {"type": "polygon", "sides": 8, "radius": 0.15},
            "scale_curve": [[0.0, 1.2], [0.5, 0.7], [1.0, 0.2]]
        }),
    );
    assert!(sw.ok, "{}", sw.message);

    // 3) add_lathe with bezier profile.
    let la = e.call(
        "add_lathe",
        json!({
            "name": "Vase",
            "profile": [[0.0, 0.0], [0.5, 0.0], [0.7, 0.6], [0.3, 1.2]],
            "curve": "bezier",
            "curve_steps": 8,
            "segments": 16
        }),
    );
    assert!(la.ok, "{}", la.message);

    // 4) add_loft with unequal ring counts (auto-resampled).
    let lf = e.call(
        "add_loft",
        json!({
            "name": "Transition",
            "sections": [
                [[-1,0,-1],[1,0,-1],[1,0,1],[-1,0,1]],
                [[0.8,1,0],[0.4,1,0.7],[-0.4,1,0.7],[-0.8,1,0],[-0.4,1,-0.7],[0.4,1,-0.7]]
            ]
        }),
    );
    assert!(lf.ok, "{}", lf.message);

    // 5) edit_mesh: bevel_edges, bisect, and solidify.
    let cube = e.call("add_primitive", json!({"shape": "cube", "name": "Block", "size": 1.0}));
    let cid = cube.data["object_id"].as_u64().unwrap();
    let bev = e.call("edit_mesh", json!({"object_id": cid, "operation": "bevel_edges", "width": 0.08, "segments": 2, "angle_deg": 30.0}));
    assert!(bev.ok, "{}", bev.message);
    let bis = e.call("edit_mesh", json!({"object_id": cid, "operation": "bisect", "plane_point": [0, 0, 0], "plane_normal": [0, 1, 0], "clear_outer": true, "fill": true}));
    assert!(bis.ok, "{}", bis.message);
    assert!(e.call("check_mesh", json!({"object_id": cid})).data["parts"][0]["watertight"].as_bool().unwrap());

    let plane = e.call("add_primitive", json!({"shape": "plane", "name": "Plate", "size": 1.0}));
    let pid = plane.data["object_id"].as_u64().unwrap();
    let sol = e.call("edit_mesh", json!({"object_id": pid, "operation": "solidify", "thickness": 0.1}));
    assert!(sol.ok, "{}", sol.message);
    assert!(e.call("check_mesh", json!({"object_id": pid})).data["parts"][0]["watertight"].as_bool().unwrap());

    // 6) deform_object: displace & lattice.
    let disp = e.call("deform_object", json!({"object_id": cid, "mode": "displace", "amplitude": 0.03, "frequency": 3.0, "seed": 9}));
    assert!(disp.ok, "{}", disp.message);
    let lat = e.call("deform_object", json!({"object_id": cid, "mode": "lattice", "resolution": [2, 2, 2], "points": [{"ijk": [1, 1, 1], "delta": [0.2, 0.2, 0.0]}]}));
    assert!(lat.ok, "{}", lat.message);

    // 7) join_objects & separate_object (loose + selected).
    let a = e.call("add_primitive", json!({"shape": "cube", "name": "JoinA", "position": [5, 0, 0], "color": [1, 0, 0]}));
    let b = e.call("add_primitive", json!({"shape": "cube", "name": "JoinB", "position": [8, 0, 0], "color": [0, 0, 1]}));
    let (aid, bid) = (a.data["object_id"].as_u64().unwrap(), b.data["object_id"].as_u64().unwrap());
    let joined = e.call("join_objects", json!({"object_ids": [aid, bid], "new_name": "Combined"}));
    assert!(joined.ok, "{}", joined.message);
    assert!(e.scene.objects.iter().all(|o| o.id != bid));

    let sep_loose = e.call("separate_object", json!({"object_id": aid, "mode": "loose"}));
    assert!(sep_loose.ok, "{}", sep_loose.message);
    let created = sep_loose.data["created"].as_array().unwrap();
    assert!(created.len() == 1 && created[0]["name"] == "Combined 2", "{}", sep_loose.data);

    assert!(e.call("select_faces", json!({"object_id": aid, "mode": "indices", "faces": [0]})).ok);
    let sep_sel = e.call("separate_object", json!({"object_id": aid, "mode": "selected", "new_name": "FaceOff"}));
    assert!(sep_sel.ok, "{}", sep_sel.message);
    assert_eq!(sep_sel.data["created"][0]["name"], "FaceOff");
}

#[test]
fn voxel_tools_keep_the_part_they_are_used_on() {
    let mut h = Editor::new();
    let made = h.call("add_primitive", json!({"shape": "cube", "size": 1.0, "name": "Chest", "position": [5.0, 0.0, 0.0]}));
    let id = made.data["object_id"].as_u64().unwrap();
    let volume = |h: &Editor| {
        let part = h.scene.objects.iter().find(|o| o.id == id).unwrap();
        crate::modeling::signed_volume(&part.mesh)
    };

    // Carving a mesh part used to replace it with a default ball.
    let carved = h.call("voxel_brush", json!({"object_id": id, "operation": "subtract_sphere", "center": [0.0, 0.5, 0.0], "radius": 0.3}));
    assert!(carved.ok, "{}", carved.message);
    assert_eq!(carved.data["converted_from_mesh"], true);
    let half_ball = 2.0 / 3.0 * std::f32::consts::PI * 0.3f32.powi(3);
    assert!((volume(&h) - (1.0 - half_ball)).abs() < 0.03, "{}", volume(&h));
    // The second stroke works on the voxels that are already there.
    let again = h.call("voxel_brush", json!({"object_id": id, "operation": "add_box", "center": [0.9, 0.0, 0.0], "radius": 0.3}));
    assert_eq!(again.data["converted_from_mesh"], false);
    assert!(volume(&h) > 1.0 - half_ball + 0.05);
    h.scene.validate().unwrap();
    // A saved project keeps the grid where it is.
    let saved: Scene = serde_json::from_str(&serde_json::to_string(&h.scene).unwrap()).unwrap();
    let grid = |s: &Scene| s.objects.iter().find(|o| o.id == id).unwrap().voxel_grid.clone().unwrap();
    assert_eq!(grid(&saved).center, grid(&h.scene).center);
    assert_ne!(grid(&saved).center, glam::Vec3::ZERO);

    // A part without an inside is refused, and the refusal is not an undo step.
    let sheet = h.call("add_primitive", json!({"shape": "plane", "size": 1.0, "name": "Sheet"})).data["object_id"].as_u64().unwrap();
    let before = h.scene.objects.iter().find(|o| o.id == sheet).unwrap().mesh.faces.len();
    for (tool, args) in [
        ("voxel_remesh", json!({"object_id": sheet})),
        ("voxel_brush", json!({"object_id": sheet, "operation": "add_sphere", "center": [0, 0, 0]})),
    ] {
        let refused = h.call(tool, args);
        assert!(!refused.ok && refused.message.contains("fill_holes"), "{}", refused.message);
    }
    assert_eq!(h.scene.objects.iter().find(|o| o.id == sheet).unwrap().mesh.faces.len(), before);
    h.call("undo", json!({}));
    assert!(h.scene.objects.iter().all(|o| o.id != sheet), "undo should remove the sheet");
}

/// `.obj` and `.stl` once held the whole scene, whatever parts and scale were asked for, and any
/// other ending was filled with `.obj` text.
#[test]
fn every_export_format_writes_the_parts_that_were_asked_for() {
    let mut h = Editor::new();
    h.scene = Scene::empty();
    for (name, x) in [("Chair/Seat", 0.0), ("Chair/Leg", 4.0), ("Lamp", 8.0)] {
        assert!(h.call("add_primitive", json!({"shape": "cube", "size": 1.0, "name": name, "position": [x, 0, 0]})).ok);
    }
    let folder = std::env::temp_dir().join(format!("rust_modeler_formats_{}", std::process::id()));
    for ext in ["glb", "obj", "stl"] {
        let path = folder.join(format!("part.{ext}"));
        let done = h.call("export_model", json!({"path": path, "names": ["Lamp"], "scale": 3.0}));
        assert!(done.ok, "{}", done.message);
        assert_eq!((&done.data["parts"], &done.data["triangles"]), (&json!(1), &json!(12)), "{ext}");
        assert_eq!(done.data["size"], json!([3.0, 3.0, 3.0]), "{ext}");
        let done = h.call("export_model", json!({"path": path, "group": "Chair"}));
        assert_eq!(done.data["parts"], 2, "{ext}");
        assert_eq!(h.call("export_model", json!({"path": path})).data["parts"], 3, "{ext}");
    }
    let refused = |h: &mut Editor, args: serde_json::Value, reason: &str| {
        let r = h.call("export_model", args.clone());
        assert!(!r.ok && r.message.contains(reason), "{args}: {}", r.message);
    };
    refused(&mut h, json!({"path": folder.join("part.obj"), "merge": true}), "`merge` only works for .glb");
    refused(&mut h, json!({"path": folder.join("part.stl"), "max_triangles": 50}), "`max_triangles` only works for .glb");
    refused(&mut h, json!({"path": folder.join("part.fbx")}), "must end in .glb, .obj or .stl");
    refused(&mut h, json!({"path": folder.join("part.gltf")}), "same format");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 3);
    std::fs::remove_dir_all(&folder).unwrap();
}

/// An import was always one part, so nothing in it could be moved, recoloured or named.
#[test]
fn imported_models_keep_their_parts() {
    let mut h = Editor::new();
    h.scene = Scene::empty();
    for (name, x) in [("Chair/Seat", 0.0), ("Chair/Leg", 4.0), ("Table/Leg", 8.0)] {
        assert!(h.call("add_primitive", json!({"shape": "cube", "size": 1.0, "name": name, "position": [x, 0, 0], "color": [0.5, 0.25, 0.0]})).ok);
    }
    let folder = std::env::temp_dir().join(format!("rust_modeler_import_{}", std::process::id()));
    for ext in ["glb", "obj"] {
        let path = folder.join(format!("my chair.{ext}"));
        assert!(h.call("export_model", json!({"path": path, "names": ["Chair/Seat", "Chair/Leg", "Table/Leg"]})).ok);
        let done = h.call("import_model", json!({"path": path, "scale": 0.5}));
        assert!(done.ok, "{}", done.message);
        let group = if ext == "glb" { "my chair" } else { "my chair 2" };
        let names: Vec<String> = done.data["parts"].as_array().unwrap().iter().map(|p| p["name"].as_str().unwrap().into()).collect();
        assert_eq!(names, ["Seat", "Leg", "Leg 2"].map(|n| format!("{group}/{n}")));
        let last = h.scene.objects.last().unwrap();
        assert_eq!(last.color, [0.5, 0.25, 0.0]);
        let (min, max) = crate::mesh::Mesh::bounds(&crate::modeling::transformed(&last.mesh, last.transform.matrix()));
        assert!((min.x - 3.75).abs() < 1e-5 && (max.x - 4.25).abs() < 1e-5, "{ext}: {min} {max}");
        h.scene.validate().unwrap();
    }
    // One undo takes the whole import back.
    h.call("undo", json!({}));
    assert_eq!(h.scene.objects.len(), 6);
    let joined = h.call("import_model", json!({"path": folder.join("my chair.glb"), "merge": true, "name": "Block"}));
    assert_eq!((&joined.data["name"], &joined.data["faces"]), (&json!("Block"), &json!(36)));
    let count = h.scene.objects.len();
    std::fs::write(folder.join("scan.ply"), "ply").unwrap();
    for (file, reason) in [("scan.ply", "only .glb, .obj and .stl"), ("gone.obj", "Could not read")] {
        let refused = h.call("import_model", json!({"path": folder.join(file)}));
        assert!(!refused.ok && refused.message.contains(reason), "{}", refused.message);
    }
    assert_eq!(h.scene.objects.len(), count);
    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn revision_lifecycle_guards_pruning_reload_and_monotonic_batch() {
    let mut e = Editor::new();
    let base_id = e.scene.objects[0].id;
    let draft = e.scene.add_general_comment("Private note").id;
    e.scene.comments[0].draft = true;
    let sent = e.scene.add_general_comment("Raise the roof").id;
    e.scene.feedback_batch = 1;

    // Drafts cannot be linked when starting or finishing a revision.
    let bad = e.call("begin_revision", json!({"label": "Draft steal", "comment_id": draft}));
    assert!(!bad.ok && bad.message.contains("draft"), "{}", bad.message);
    assert_eq!(e.scene.comments[0].status, CommentStatus::Open);

    let r = e.call("begin_revision", json!({"label": "Step 1", "comment_id": sent}));
    assert!(r.ok);
    let r1 = r.data["revision_id"].as_u64().unwrap();
    // InProgress cannot be accepted, reverted or requested changes on; only cancelled or finished.
    assert!(!e.call("accept_revision", json!({"revision_id": r1})).ok);
    assert!(!e.call("revert_revision", json!({"revision_id": r1})).ok);
    assert!(!e.call("request_changes", json!({"revision_id": r1, "notes": "Too early"})).ok);
    let bad_reply = e.call("finish_revision", json!({"revision_id": r1, "summary": "Done", "replies": [{"comment_id": draft, "text": "Nope"}]}));
    assert!(!bad_reply.ok && bad_reply.message.contains("draft"), "{}", bad_reply.message);

    // Edit with signed-zero coordinates, add a part, finish, save and reload before accepting.
    e.scene.objects[0].transform.translation = Vec3::new(-0.0, 2.5, 0.0);
    let added = e.call("add_primitive", json!({"shape": "cube", "name": "Tower", "position": [4, 0, 0]}));
    assert!(added.ok);
    let tower_id = added.data["object_id"].as_u64().unwrap();
    assert!(e.call("finish_revision", json!({"revision_id": r1, "summary": "Raised and added tower"})).ok);
    // ReadyForReview cannot be cancelled (must revert so agent wakes).
    assert!(!e.call("cancel_revision", json!({"revision_id": r1})).ok);

    let dir = std::env::temp_dir().join(format!("rust_modeler_rev_deep_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("rev.spatial.json");
    project::save(&path, &e.scene, &e.camera).unwrap();
    let loaded = project::load(&path).unwrap();
    e.scene = loaded.scene;
    e.camera = loaded.camera;
    std::fs::remove_dir_all(&dir).unwrap();

    // After reload, signed zero / normal recalculation still matches live, and bounds include changes.
    let (bmin, bmax) = e.scene.changed_bounds(r1, None).expect("changed bounds");
    assert!(bmax.x >= 4.0 && bmax.y >= 3.0 && bmin.y <= -1.0, "{bmin}..{bmax}");
    let (tmin, tmax) = e.scene.changed_bounds(r1, Some(tower_id)).expect("tower bounds");
    assert!(tmin.x > 2.5 && tmax.x > 4.5);

    // Drifting the live scene blocks accepting with an accept-specific error.
    e.scene.objects[0].transform.translation.x = 9.0;
    let drift = e.call("accept_revision", json!({"revision_id": r1}));
    assert!(!drift.ok && drift.message.contains("accepting"), "{}", drift.message);
    e.scene.objects[0].transform.translation.x = 0.0;
    assert!(e.call("accept_revision", json!({"revision_id": r1})).ok);
    let batch_after_accept = e.scene.feedback_batch;

    // Undo after accepting reopens the comment, keeps newer comments, and never rewinds feedback_batch.
    assert!(e.scene.comments.iter().find(|c| c.id == draft).unwrap().draft);
    let newer = e.scene.add_general_comment("Also paint it").id;
    e.scene.comments.iter_mut().find(|c| c.id == newer).unwrap().draft = true;
    assert_eq!(e.call("send_comments", json!({})).data["sent"], 2);
    let batch_before_undo = e.scene.feedback_batch;
    assert!(batch_before_undo > batch_after_accept);
    assert!(e.call("undo", json!({})).ok);
    assert!(e.scene.feedback_batch >= batch_before_undo, "undo must not rewind feedback_batch");
    assert_eq!(e.scene.comments.iter().find(|c| c.id == sent).unwrap().status, CommentStatus::Open);
    assert!(e.scene.comments.iter().any(|c| c.id == newer));
    // Sending another comment still advances above batch_before_undo so wait_for_feedback wakes.
    let later = e.scene.add_general_comment("One more").id;
    e.scene.comments.iter_mut().find(|c| c.id == later).unwrap().draft = true;
    assert_eq!(e.call("send_comments", json!({})).data["sent"], 1);
    let woke = crate::listen::wait_for_feedback(
        &json!({"since_batch": batch_before_undo, "timeout_seconds": 1}),
        |req| e.call(&req.tool, req.args.clone()),
    );
    assert_eq!(woke.data["woke"], true);

    // Redo restores the accepted revision and keeps feedback_batch monotonic.
    let batch_before_redo = e.scene.feedback_batch;
    assert!(e.call("redo", json!({})).ok);
    assert!(e.scene.feedback_batch >= batch_before_redo);
    assert_eq!(e.scene.comments.iter().find(|c| c.id == sent).unwrap().status, CommentStatus::Accepted);

    // Accept two more revisions so r1's geometry is pruned; preview_revision must refuse r1 without locking edits.
    let mut ids = vec![r1];
    for i in 2..=3 {
        let id = e.call("begin_revision", json!({"label": format!("Step {i}")})).data["revision_id"].as_u64().unwrap();
        e.scene.objects.iter_mut().find(|o| o.id == base_id).unwrap().transform.translation.x = i as f32;
        assert!(e.call("finish_revision", json!({"revision_id": id, "summary": "Moved"})).ok);
        assert!(e.call("accept_revision", json!({"revision_id": id})).ok);
        ids.push(id);
    }
    assert!(e.scene.revisions.iter().find(|r| r.id == ids[0]).unwrap().geometry_pruned);
    let pruned_preview = e.call("preview_revision", json!({"revision_id": ids[0], "before": true}));
    assert!(!pruned_preview.ok, "pruned revision must refuse preview");
    assert!(e.scene.preview_revision.is_none(), "refused preview must not lock editing");
    // The two newest reviewed revisions can still be compared before/after and exited cleanly.
    for &rid in &ids[1..] {
        assert!(e.call("preview_revision", json!({"revision_id": rid, "before": true})).ok);
        assert!(!e.call("add_primitive", json!({"shape": "cube"})).ok, "edits blocked while comparing");
        assert!(e.call("preview_revision", json!({"live": true})).ok);
    }
    assert!(e.call("add_primitive", json!({"shape": "cube", "name": "AfterPreview"})).ok);

    // Retaining more than MAX_REVISIONS evicts the oldest reviewed revisions and caps history length.
    for i in 0..crate::review::MAX_REVISIONS {
        let id = e.call("begin_revision", json!({"label": format!("Bulk {i}")})).data["revision_id"].as_u64().unwrap();
        assert!(e.call("finish_revision", json!({"revision_id": id, "summary": "Ok"})).ok);
        assert!(e.call("accept_revision", json!({"revision_id": id})).ok);
    }
    assert_eq!(e.scene.revisions.len(), crate::review::MAX_REVISIONS);
}

#[test]
fn camera_ipc_and_ui_framing_edge_cases() {
    let mut e = Editor::new();
    // Moving eye without look_at preserves distance and forward direction.
    assert!(e.call("set_camera_and_viewport", json!({"target": [0, 0, 0], "distance": 12.0, "yaw_deg": 0, "pitch_deg": 0})).ok);
    let fwd_before = e.camera.forward();
    assert!(e.call("set_camera_and_viewport", json!({"eye": [5, 3, 12]})).ok);
    assert!(e.camera.eye().distance(Vec3::new(5.0, 3.0, 12.0)) < 1e-3);
    assert!((e.camera.distance - 12.0).abs() < 1e-3, "distance was {}", e.camera.distance);
    assert!(e.camera.forward().dot(fwd_before) > 0.999);

    // Identical eye and look_at is refused without mutating the camera.
    let snapshot = e.camera.clone();
    assert!(!e.call("set_camera_and_viewport", json!({"eye": [2, 2, 2], "look_at": [2, 2, 2]})).ok);
    assert_eq!(e.camera, snapshot);

    // Look_at alone keeps eye fixed and aims at the new target.
    let eye_before = e.camera.eye();
    assert!(e.call("set_camera_and_viewport", json!({"look_at": [0, 0, 0]})).ok);
    assert!(e.camera.eye().distance(eye_before) < 1e-3);
    assert!(e.camera.target.distance(Vec3::ZERO) < 1e-3);

    // Invalid shading/preset/mode leaves camera untouched (atomic validation).
    let before = e.camera.clone();
    assert!(!e.call("set_camera_and_viewport", json!({"distance": 50.0, "preset": "underneath"})).ok);
    assert!(!e.call("set_camera_and_viewport", json!({"distance": 50.0, "shading": "neon"})).ok);
    assert!(!e.call("set_camera_and_viewport", json!({"distance": 50.0, "mode": "magic"})).ok);
    assert_eq!(e.camera, before);

    // Distances above 200 m up to MAX_DISTANCE are preserved.
    assert!(e.call("set_camera_and_viewport", json!({"distance": 350.0})).ok);
    assert!((e.camera.distance - 350.0).abs() < 1e-3);

    // ui::frame_selection frames an empty 3D box instead of falling back to the whole scene.
    e.scene.clear_all_selections();
    e.scene.selected_object = None;
    e.scene.selection_volume = Some(crate::scene::SelectionVolume::new(Vec3::new(15.0, 4.0, -8.0), Vec3::splat(0.5)));
    crate::ui::frame_selection(&e.scene, &mut e.camera);
    assert!(e.camera.target.distance(Vec3::new(15.0, 4.0, -8.0)) < 1e-4);
    assert!(e.camera.distance < 5.0, "framed whole scene instead of box: {}", e.camera.distance);

    // ui::frame_all fits a wide object inside a narrow portrait viewport.
    e.scene.selection_volume = None;
    e.scene.objects[0].transform.scale = Vec3::new(10.0, 1.0, 1.0);
    e.camera.aspect = 0.5;
    e.camera.set_view_front();
    crate::ui::frame_all(&e.scene, &mut e.camera);
    let view = glam::Vec2::new(400.0, 800.0);
    for x in [-10.0, 10.0] {
        let p = e.camera.world_to_screen(Vec3::new(x, 0.0, 0.0), view).expect("corner visible");
        assert!((0.0..=view.x).contains(&p.x), "clipped horizontally at {}", p.x);
    }
}

#[test]
fn volume_comments_reattachment_focus_and_get_comments_stay_consistent() {
    use crate::scene::SelectionVolume;
    let mut e = Editor::new();
    let first_id = e.scene.objects[0].id;

    // 1. Empty 3D box comment -> later filled -> original moved out, second moved in -> hidden.
    e.scene.clear_all_selections();
    e.scene.selected_object = None;
    let box_center = Vec3::new(10.0, 0.0, 0.0);
    e.scene.selection_volume = Some(SelectionVolume::new(box_center, Vec3::splat(1.5)));
    let vol_cid = e.scene.add_comment_for_selection("Put a vase here", 0.3).unwrap().id;
    let list = e.call("get_comments", json!({})).data;
    let c = &list["comments"][0];
    assert_eq!(c["is_general"], false);
    assert_eq!(c["volume"]["contains_geometry"], false);
    assert_eq!(c["targets_count"], 0);
    assert_eq!(c["targets"].as_array().unwrap().len(), 0);
    assert_eq!(c["selected_faces_count"], 0);
    assert_eq!(c["needs_reattachment"], false);

    // Add a part inside the box: get_comments & select_comment_region immediately find it.
    let vase_id = e.call("add_primitive", json!({"shape": "cube", "name": "Vase", "size": 1.0, "position": [10, 0, 0]})).data["object_id"].as_u64().unwrap();
    let list = e.call("get_comments", json!({})).data;
    let c = &list["comments"][0];
    assert_eq!(c["volume"]["contains_geometry"], true);
    assert_eq!(c["targets_count"], 1);
    assert_eq!(c["object_id"], vase_id);
    assert_eq!(c["object_name"], "Vase");
    assert_eq!(c["selected_faces_count"], 6);
    assert!(e.call("select_comment_region", json!({"comment_id": vol_cid})).ok);
    let vase = e.scene.objects.iter().find(|o| o.id == vase_id).unwrap();
    assert_eq!(vase.mesh.selected_faces.len(), 6);

    // Move Vase outside the box and place Bowl inside: box tracks Bowl and stays anchored at box_center.
    assert!(e.call("transform_object", json!({"object_id": vase_id, "position": [30, 0, 0]})).ok);
    let bowl_id = e.call("add_primitive", json!({"shape": "cube", "name": "Bowl", "size": 1.0, "position": [10, 0, 0]})).data["object_id"].as_u64().unwrap();
    let list = e.call("get_comments", json!({})).data;
    let c = &list["comments"][0];
    assert_eq!(c["object_id"], bowl_id);
    assert_eq!(c["object_name"], "Bowl");
    assert_eq!(c["world_anchor"], json!([10.0, 0.0, 0.0]));
    assert!(e.call("select_comment_region", json!({"comment_id": vol_cid})).ok);
    assert!(e.scene.objects.iter().find(|o| o.id == vase_id).unwrap().mesh.selected_faces.is_empty());
    assert_eq!(e.scene.objects.iter().find(|o| o.id == bowl_id).unwrap().mesh.selected_faces.len(), 6);

    // Resolving the focused volume comment clears selection_volume too.
    assert!(e.call("resolve_comment", json!({"comment_id": vol_cid, "reply": "Added bowl"})).ok);
    assert!(e.scene.selection_volume.is_none());

    // 2. General comment focus clears prior face selection so edits cannot hit stale faces.
    assert!(e.call("select_faces", json!({"object_id": first_id, "mode": "indices", "faces": [0, 1]})).ok);
    let gen_cid = e.scene.add_general_comment("Warmer light").id;
    assert!(e.call("select_comment_region", json!({"comment_id": gen_cid})).ok);
    assert!(e.scene.objects.iter().all(|o| o.mesh.selected_faces.is_empty()));
    assert!(e.scene.selected_object.is_none());

    // 3. Rename & transform update top-level get_comments fields; broken empty target refuses focus.
    assert!(e.call("select_faces", json!({"object_id": first_id, "mode": "indices", "faces": [0]})).ok);
    let face_cid = e.scene.add_comment_for_selection("Bevel this", 0.3).unwrap().id;
    assert!(e.call("transform_object", json!({"object_id": first_id, "new_name": "Pedestal", "position": [0, 5, 0]})).ok);
    let list = e.call("get_comments", json!({})).data;
    let fc = list["comments"].as_array().unwrap().iter().find(|c| c["id"] == face_cid).unwrap();
    assert_eq!(fc["object_name"], "Pedestal");
    assert_eq!(fc["targets_count"], 1);
    assert_eq!(fc["selected_faces_count"], 1);
    assert!(fc["world_anchor"][1].as_f64().unwrap() > 3.5);

    // Reattach: missing comment error, multi-part aggregation, empty 3D box, and back to faces clears volume.
    assert!(!e.call("reattach_comment", json!({"comment_id": 9999})).ok);
    e.scene.clear_all_selections();
    e.scene.selected_object = None;
    e.scene.selection_volume = Some(SelectionVolume::new(Vec3::new(-10.0, 0.0, 0.0), Vec3::splat(0.5)));
    assert!(e.call("reattach_comment", json!({"comment_id": face_cid})).ok);
    assert!(e.scene.comments.iter().find(|c| c.id == face_cid).unwrap().volume.is_some());
    assert!(!e.scene.comment_needs_reattachment(e.scene.comments.iter().find(|c| c.id == face_cid).unwrap()));

    // Now reattach across two parts (without a volume): clears volume and summarizes both parts.
    e.scene.selection_volume = None;
    assert!(e.call("select_faces", json!({"object_id": first_id, "mode": "indices", "faces": [0]})).ok);
    assert!(e.call("select_faces", json!({"object_id": bowl_id, "mode": "indices", "faces": [1], "op": "add"})).ok);
    assert!(e.call("reattach_comment", json!({"comment_id": face_cid})).ok);
    let updated = e.scene.comments.iter().find(|c| c.id == face_cid).unwrap();
    assert!(updated.volume.is_none(), "reattaching to faces must clear old volume");
    assert_eq!(updated.targets.len(), 2);
    assert!(updated.object_name.starts_with("2 Parts ("), "{}", updated.object_name);

    // A non-general, non-volume comment with empty targets needs reattachment and refuses focus.
    let mut broken = e.scene.add_general_comment("Broken");
    broken.is_general = false;
    e.scene.comments.last_mut().unwrap().is_general = false;
    assert!(e.scene.comment_needs_reattachment(e.scene.comments.last().unwrap()));
    assert!(!e.call("select_comment_region", json!({"comment_id": broken.id})).ok);

    // Setting status="open" on a private draft must not wake the agent.
    let draft_id = e.scene.add_general_comment("Still writing").id;
    e.scene.comments.iter_mut().find(|c| c.id == draft_id).unwrap().draft = true;
    let batch_before = e.scene.feedback_batch;
    assert!(e.call("update_comment", json!({"comment_id": draft_id, "status": "open", "author": "You"})).ok);
    assert_eq!(e.scene.feedback_batch, batch_before);
}

/// A box comment once handed the agent everything inside the box: parts the user had taken out came
/// back, and the names of the places were gone.
#[test]
fn a_box_comment_keeps_what_was_picked_and_takes_in_what_is_new() {
    use crate::scene::SelectionVolume;
    fn places(e: &mut Editor) -> Vec<(String, String, usize)> {
        let list = e.call("get_comments", json!({})).data;
        list["comments"][0]["targets"].as_array().unwrap().iter().map(|t| {
            let text = |key: &str| t[key].as_str().unwrap().to_string();
            (text("object_name"), text("label"), t["selected_faces"].as_array().unwrap().len())
        }).collect()
    }
    let place = |name: &str, label: &str, faces: usize| (name.to_string(), label.to_string(), faces);
    let selected = |e: &Editor| -> Vec<(String, usize)> {
        let picked = e.scene.objects.iter().filter(|o| !o.mesh.selected_faces.is_empty());
        picked.map(|o| (o.name.clone(), o.mesh.selected_faces.len())).collect()
    };
    // Roof and Door are in the box, Shed is hidden in it, and Wall is outside.
    let start = || {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        for (name, x) in [("Roof", 0.0), ("Door", 3.0), ("Shed", 1.5), ("Wall", 20.0)] {
            let i = e.scene.add_mesh_object(name, Mesh::cube(1.0), [0.7; 3]);
            e.scene.objects[i].transform.translation.x = x;
        }
        e.scene.objects[2].visible = false;
        e.scene.selection_volume = Some(SelectionVolume::new(Vec3::new(1.5, 0.0, 0.0), Vec3::new(3.0, 1.0, 1.0)));
        assert_eq!(e.scene.apply_volume_selection(), (12, 2));
        // The user names the roof and takes the door out.
        let roof = e.scene.objects[0].id;
        e.scene.region_labels.insert((roof, 0), "left tower roof".into());
        e.scene.objects[1].mesh.selected_faces.clear();
        e
    };
    let mut e = start();
    let id = e.scene.add_comment_for_selection("Make it red", 0.3).unwrap().id;
    let ids: Vec<u64> = e.scene.objects.iter().map(|o| o.id).collect();
    let roof = place("Roof", "left tower roof", 6);
    assert_eq!(places(&mut e), [roof.clone()]);

    // Locating it selects the same places, not the whole box, and saving keeps all of it.
    e.scene.clear_all_selections();
    assert!(e.call("select_comment_region", json!({"comment_id": id})).ok);
    assert_eq!(selected(&e), [("Roof".to_string(), 6)]);
    assert!(e.scene.selection_volume.is_some());
    e.scene = serde_json::from_str(&serde_json::to_string(&e.scene).unwrap()).unwrap();
    e.scene.objects[2].visible = true;
    assert_eq!(places(&mut e), [roof.clone()], "a part that was hidden then is not new");

    // Something built in the box since belongs to it. A picked part that is hidden still counts.
    assert!(e.call("add_primitive", json!({"shape": "cube", "name": "Vase", "size": 0.5, "position": [1.5, 0.5, 0]})).ok);
    assert_eq!(places(&mut e), [roof.clone(), place("Vase", "", 6)]);
    e.scene.objects[0].visible = false;
    assert_eq!(places(&mut e), [roof, place("Vase", "", 6)]);
    e.scene.objects[0].visible = true;

    // A rebuilt part keeps its name, and the door stays out.
    e.scene.objects[0].mesh = Mesh::sphere(0.5, 8, 8).into();
    let rebuilt = places(&mut e);
    assert_eq!(rebuilt.iter().map(|p| (p.0.as_str(), p.1.as_str())).collect::<Vec<_>>(), [("Roof", "left tower roof"), ("Vase", "")]);

    // A part that leaves the box leaves the comment.
    assert!(e.call("transform_object", json!({"object_id": ids[0], "position": [40, 0, 0]})).ok);
    assert_eq!(places(&mut e), [place("Vase", "", 6)]);

    // Faces picked beyond the edge of the box stay picked.
    let mut e = start();
    e.scene.selection_volume = Some(SelectionVolume::new(Vec3::new(0.0, 0.5, 0.0), Vec3::new(0.8, 0.1, 0.8)));
    assert_eq!(e.scene.apply_volume_selection(), (1, 1));
    e.scene.objects[0].mesh.grow_selection();
    let grown = e.scene.objects[0].mesh.selected_faces.len();
    assert!(grown > 1);
    e.scene.add_comment_for_selection("Round this off", 0.3).unwrap();
    assert_eq!(places(&mut e), [place("Roof", "", grown)]);

    // With every part taken out, the box is about the space alone.
    let mut e = start();
    e.scene.clear_all_selections();
    let id = e.scene.add_comment_for_selection("Put a vase here", 0.3).unwrap().id;
    assert!(places(&mut e).is_empty());
    assert!(e.call("select_comment_region", json!({"comment_id": id})).ok);
    assert!(selected(&e).is_empty());

    // Attaching a comment to a box remembers the same.
    let mut e = start();
    let volume = e.scene.selection_volume.take();
    let id = e.scene.add_general_comment("Make it red").id;
    e.scene.selection_volume = volume;
    assert!(e.call("reattach_comment", json!({"comment_id": id})).ok);
    assert_eq!(places(&mut e), [place("Roof", "left tower roof", 6)]);

    // A comment from before this was stored keeps its places as they are.
    e.scene.comments[0].volume.as_mut().unwrap().left_out = None;
    assert!(!serde_json::to_string(&e.scene.comments[0]).unwrap().contains("left_out"));
    assert_eq!(places(&mut e), [place("Roof", "left tower roof", 6)]);
}

#[test]
fn an_argument_set_to_null_counts_as_left_out() {
    let mut e = Editor::new();
    e.scene.add_mesh_object("Second part", Mesh::cube(1.0), [0.5; 3]);
    let id = e.scene.add_general_comment("Make it taller").id;
    e.call("send_comments", json!({}));

    // Every part is checked, not only the one that happens to be selected.
    let r = e.call("check_mesh", json!({ "object_id": null, "name": null }));
    assert_eq!(r.data["parts"].as_array().unwrap().len(), 2, "{}", r.message);
    let everywhere = json!({ "mode": "box", "min": [-9, -9, -9], "max": [9, 9, 9], "object_id": null });
    assert_eq!(e.call("select_faces", everywhere).data["objects"].as_array().unwrap().len(), 2);
    let r = e.call("update_comment", json!({ "comment_id": id, "reply": "Working on it", "status": null }));
    assert!(r.ok, "{}", r.message);
    // The same inside a batch.
    let r = e.call("batch", json!({ "commands": [{ "tool": "check_mesh", "args": { "object_id": null } }] }));
    assert_eq!(r.data["results"][0]["data"]["parts"].as_array().unwrap().len(), 2, "{}", r.message);
}

#[test]
fn a_page_past_the_end_is_empty() {
    let mut e = Editor::new();
    let r = e.call("query_geometry", json!({ "offset": u64::MAX, "max_faces": u64::MAX }));
    assert!(r.ok && r.data["faces"].as_array().unwrap().is_empty(), "{}", r.message);
    assert_eq!(r.data["faces_truncated"], false);
}

#[test]
fn a_tool_that_crashes_answers_and_changes_nothing() {
    let mut e = Editor::new();
    e.scene.add_general_comment("Keep this");
    for (tool, args) in [
        ("crash_halfway", json!({})),
        ("batch", json!({ "commands": [{ "tool": "add_primitive", "args": { "shape": "cube" } }, { "tool": "crash_halfway" }] })),
    ] {
        let r = e.call(tool, args);
        assert!(!r.ok && r.message.contains("error in the app"), "{}", r.message);
        assert_eq!((e.scene.objects.len(), e.scene.comments.len()), (1, 1));
        assert!(e.history.undo_id().is_none());
    }
    assert!(e.call("add_primitive", json!({"shape": "cube"})).ok);
}

#[test]
fn set_material_handles_transparency_alpha_modes_and_hashes_them() {
    let mut e = Editor::new();
    let id = e.scene.objects[0].id;
    let h0 = crate::review::object_hash(&e.scene.objects[0]);

    // Lowering opacity automatically switches opaque -> blend.
    let r = e.call("set_material", json!({ "object_id": id, "opacity": 0.4 }));
    assert!(r.ok, "{}", r.message);
    assert_eq!(e.scene.objects[0].alpha_mode, crate::scene::AlphaMode::Blend);
    assert!((e.scene.objects[0].opacity - 0.4).abs() < 1e-4);
    let h1 = crate::review::object_hash(&e.scene.objects[0]);
    assert_ne!(h0, h1);

    // Restoring opacity = 1.0 switches blend -> opaque.
    let r = e.call("set_material", json!({ "object_id": id, "opacity": 1.0 }));
    assert!(r.ok, "{}", r.message);
    assert_eq!(e.scene.objects[0].alpha_mode, crate::scene::AlphaMode::Opaque);

    // Mask + alpha_cutoff + double_sided.
    let r = e.call(
        "set_material",
        json!({ "object_id": id, "alpha_mode": "mask", "alpha_cutoff": 0.3, "double_sided": true }),
    );
    assert!(r.ok, "{}", r.message);
    assert_eq!(e.scene.objects[0].alpha_mode, crate::scene::AlphaMode::Mask);
    assert!((e.scene.objects[0].alpha_cutoff - 0.3).abs() < 1e-4);
    assert!(e.scene.objects[0].double_sided);
    let h2 = crate::review::object_hash(&e.scene.objects[0]);
    assert_ne!(h0, h2);

    // Unknown alpha_mode is rejected.
    let bad = e.call("set_material", json!({ "object_id": id, "alpha_mode": "additive" }));
    assert!(!bad.ok);
}
