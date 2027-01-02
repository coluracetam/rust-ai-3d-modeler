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

struct Editor {
    scene: Scene,
    camera: OrbitCamera,
    history: UndoHistory,
    ui: UiState,
}
impl Editor {
    fn new() -> Self {
        Self {
            scene: scene(),
            camera: OrbitCamera::default(),
            history: UndoHistory::default(),
            ui: UiState::default(),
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
            &mut ViewportShading::StudioLit,
            &mut false,
            &mut true,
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
    assert_eq!(e.scene.comments[0].replies.len(), 1);
    assert!(e.call("redo", json!({})).ok);
    assert_eq!(e.scene.comments[0].status, CommentStatus::Accepted);
    assert_eq!(e.scene.comments[0].replies.len(), 1);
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
        started: std::time::Instant::now(),
        selected_id: Some(app.scene.objects[0].id),
    });
    assert!(app.cancel_operation().ok);
    assert!(!reply_rx.recv().unwrap().ok);
    let mut changed = app.scene.clone();
    changed.objects.clear();
    assert!(
        tx.send(crate::BackgroundResult {
            response: crate::ipc::IpcResponse::success("Finished late", json!({})),
            scene: changed,
            history: UndoHistory::default()
        })
        .is_err()
    );
    app.poll_operation();
    assert_eq!(app.scene.objects[0].mesh.positions, before);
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
        started: std::time::Instant::now(),
        selected_id: app.scene.active_object().map(|object| object.id),
    });
    app.scene.objects[0].mesh.selected_faces.insert(0);
    assert!(!app.cancel_operation().ok);
    assert!(!crate::ipc::allowed_during_operation("export_model"));
    assert!(!crate::ipc::allowed_during_operation("library_export"));
    tx.send(crate::BackgroundResult {
        response: crate::ipc::IpcResponse::success("Exported model", json!({})),
        scene: snapshot,
        history: UndoHistory::default(),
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
    assert!(e.call("undo", json!({})).ok);
    assert_eq!(e.scene.project_name, "Chair study");
    assert_eq!(e.scene.objects.len(), 1);
    assert_eq!(e.scene.comments.len(), 1);
    assert_eq!(e.scene.saved_views.len(), 1);

    assert!(e.call("redo", json!({})).ok);
    assert_eq!(e.scene.project_name, "Fresh start");
    assert!(e.scene.objects.is_empty() && e.scene.comments.is_empty());

    // Unnamed new projects get the default title.
    assert!(e.call("new_project", json!({})).ok);
    assert_eq!(e.scene.project_name, "Untitled project");
}

#[test]
fn new_project_keeps_saved_file_and_undo_reopens_it() {
    let dir = std::env::temp_dir().join(format!("spatial-new-project-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("kept.spatial.json");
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
    let resp = crate::mcp::wait_for_feedback(&json!({}), |req| e.call(&req.tool, req.args.clone()));
    assert_eq!(resp.data["woke"], true);
    let resp = crate::mcp::wait_for_feedback(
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
    let resp = crate::mcp::wait_for_feedback(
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
    let cube = e.call("add_primitive", json!({"kind": "cube", "name": "Block", "size": 1.0}));
    let cid = cube.data["object_id"].as_u64().unwrap();
    let bev = e.call("edit_mesh", json!({"object_id": cid, "operation": "bevel_edges", "width": 0.08, "segments": 2, "angle_deg": 30.0}));
    assert!(bev.ok, "{}", bev.message);
    let bis = e.call("edit_mesh", json!({"object_id": cid, "operation": "bisect", "plane_point": [0, 0, 0], "plane_normal": [0, 1, 0], "clear_outer": true, "fill": true}));
    assert!(bis.ok, "{}", bis.message);
    assert!(e.call("check_mesh", json!({"object_id": cid})).data["parts"][0]["watertight"].as_bool().unwrap());

    let plane = e.call("add_primitive", json!({"kind": "plane", "name": "Plate", "size": 1.0}));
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
    let a = e.call("add_primitive", json!({"kind": "cube", "name": "JoinA", "position": [5, 0, 0], "color": [1, 0, 0]}));
    let b = e.call("add_primitive", json!({"kind": "cube", "name": "JoinB", "position": [8, 0, 0], "color": [0, 0, 1]}));
    let (aid, bid) = (a.data["object_id"].as_u64().unwrap(), b.data["object_id"].as_u64().unwrap());
    let joined = e.call("join_objects", json!({"object_ids": [aid, bid], "name": "Combined"}));
    assert!(joined.ok, "{}", joined.message);
    assert!(e.scene.objects.iter().all(|o| o.id != bid));

    let sep_loose = e.call("separate_object", json!({"object_id": aid, "mode": "loose"}));
    assert!(sep_loose.ok, "{}", sep_loose.message);
    assert_eq!(sep_loose.data["pieces"].as_u64().unwrap(), 2);

    assert!(e.call("select_faces", json!({"object_id": aid, "mode": "indices", "faces": [0]})).ok);
    let sep_sel = e.call("separate_object", json!({"object_id": aid, "mode": "selected", "name": "FaceOff"}));
    assert!(sep_sel.ok, "{}", sep_sel.message);

    // Ensure MCP tool schema table stays valid JSON and lists our new tools.
    let tools = crate::mcp::mcp_tool_definitions();
    let names: Vec<&str> = tools.as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"join_objects") && names.contains(&"separate_object"));
}

#[test]
fn non_destructive_recipes_and_modifier_stack_work_end_to_end() {
    let mut e = Editor::new();
    e.scene = Scene::empty();

    // 1) Create parametric extrusion and attach a modifier stack.
    let ext = e.call(
        "add_extrude",
        json!({
            "name": "Slats",
            "profile_shape": {"type": "rounded_rect", "width": 0.4, "height": 0.2, "radius": 0.04},
            "height": 1.0
        }),
    );
    assert!(ext.ok, "{}", ext.message);
    let sid = ext.data["object_id"].as_u64().unwrap();

    let set_m = e.call(
        "set_modifiers",
        json!({
            "object_id": sid,
            "modifiers": [
                {"type": "bevel_edges", "width": 0.02, "segments": 1, "angle_deg": 35.0},
                {"type": "array", "count": 4, "offset": [0.6, 0.0, 0.0]}
            ]
        }),
    );
    assert!(set_m.ok, "{}", set_m.message);
    assert_eq!(e.call("check_mesh", json!({"object_id": sid})).data["parts"][0]["connected_pieces"].as_u64().unwrap(), 4);

    // 2) Update base height non-destructively: modifiers stay intact and re-run!
    let upd = e.call("update_part_recipe", json!({"object_id": sid, "params": {"height": 2.0}}));
    assert!(upd.ok, "{}", upd.message);
    assert!((upd.data["world_bounds_max"][1].as_f64().unwrap() - 2.0).abs() < 0.05);
    assert_eq!(e.call("check_mesh", json!({"object_id": sid})).data["parts"][0]["connected_pieces"].as_u64().unwrap(), 4);

    // 3) Add and remove a modifier.
    let add_m = e.call("add_modifier", json!({"object_id": sid, "modifier": {"type": "taper", "axis": "y", "factor": 0.7}}));
    assert!(add_m.ok, "{}", add_m.message);
    assert_eq!(e.scene.objects[0].modifiers.len(), 3);
    let rem_m = e.call("remove_modifier", json!({"object_id": sid, "index": 2}));
    assert!(rem_m.ok, "{}", rem_m.message);
    assert_eq!(e.scene.objects[0].modifiers.len(), 2);

    // 4) Live Boolean modifier updates automatically when cutter moves.
    let base = e.call("add_primitive", json!({"shape": "cube", "name": "Wall", "size": 2.0, "position": [0, 0, -5]}));
    let cut = e.call("add_primitive", json!({"shape": "cube", "name": "WindowCut", "size": 0.8, "position": [0, 0, -5]}));
    let wid = base.data["object_id"].as_u64().unwrap();
    let cid = cut.data["object_id"].as_u64().unwrap();
    let bm = e.call("add_modifier", json!({"object_id": wid, "modifier": {"type": "boolean", "operation": "subtract", "cutter_object_id": cid}}));
    assert!(bm.ok, "{}", bm.message);
    let vol_cut = crate::modeling::signed_volume(&e.scene.objects.iter().find(|o| o.id == wid).unwrap().mesh);
    assert!(vol_cut < 7.6, "expected hole carved, vol={vol_cut}");

    // Move cutter far away: live boolean automatically restores full volume (~8.0)!
    assert!(e.call("transform_object", json!({"object_id": cid, "position": [10, 0, -5]})).ok);
    let vol_restored = crate::modeling::signed_volume(&e.scene.objects.iter().find(|o| o.id == wid).unwrap().mesh);
    assert!((vol_restored - 8.0).abs() < 0.05, "expected full cube volume, vol={vol_restored}");

    // 5) Project round-trip preserves recipe and modifiers, then apply_modifiers bakes them.
    let path = std::env::temp_dir().join("parametric_modifiers_roundtrip.spatial.json");
    project::save(&path, &e.scene, &e.camera).unwrap();
    let loaded = project::load(&path).unwrap();
    assert!(loaded.scene.objects.iter().find(|o| o.id == sid).unwrap().recipe.is_some());
    assert_eq!(loaded.scene.objects.iter().find(|o| o.id == sid).unwrap().modifiers.len(), 2);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(project::backup_path(&path));

    let app = e.call("apply_modifiers", json!({"object_id": sid}));
    assert!(app.ok, "{}", app.message);
    assert!(e.scene.objects.iter().find(|o| o.id == sid).unwrap().recipe.is_none());
    assert!(e.scene.objects.iter().find(|o| o.id == sid).unwrap().modifiers.is_empty());

    let tools = crate::mcp::mcp_tool_definitions();
    let names: Vec<&str> = tools.as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    for t in ["update_part_recipe", "set_modifiers", "add_modifier", "remove_modifier", "apply_modifiers"] {
        assert!(names.contains(&t), "missing schema for {t}");
    }
}

#[test]
fn procedural_geometry_script_and_parametric_re_evaluation() {
    let mut e = Editor::new();
    e.scene = Scene::empty();

    // 1) Multi-part procedural assembly with group + clear_group regeneration.
    let shelf_code = r#"
        let shelves = param("shelves", 4);
        let w = param("width", 1.2);
        let h = param("height", 1.8);
        let d = 0.35;
        emit("Side L", box(0.04, h, d).translate(-w * 0.5, h * 0.5, 0), { color: [0.5, 0.35, 0.2] });
        emit("Side R", box(0.04, h, d).translate(w * 0.5, h * 0.5, 0), { color: [0.5, 0.35, 0.2] });
        for i in 0..shelves {
            let y = 0.08 + i * ((h - 0.16) / (shelves - 1));
            emit("Board " + i, box(w, 0.03, d).translate(0, y, 0), { color: [0.58, 0.40, 0.24] });
        }
    "#;
    let run1 = e.call(
        "run_geometry_script",
        json!({"code": shelf_code, "params": {"shelves": 4}, "group": "Bookshelf"}),
    );
    assert!(run1.ok, "{}", run1.message);
    assert_eq!(e.scene.objects.len(), 6);
    assert!(e.scene.objects.iter().all(|o| o.name.starts_with("Bookshelf/")));

    // Re-run with clear_group: true and 6 shelves -> replaces old 6 parts with 8 parts cleanly!
    let run2 = e.call(
        "run_geometry_script",
        json!({"code": shelf_code, "params": {"shelves": 6}, "group": "Bookshelf", "clear_group": true}),
    );
    assert!(run2.ok, "{}", run2.message);
    assert_eq!(run2.data["removed_count"].as_u64().unwrap(), 6);
    assert_eq!(e.scene.objects.len(), 8);

    // 2) Single-part parametric script updated later via update_part_recipe + modifier stack!
    let gear_code = r#"
        let teeth = param("teeth", 8);
        let r = param("radius", 0.8);
        return extrude(gear_points(teeth, r, r * 0.78), 0.2, {
            holes: [circle_points(r * 0.25, 12)]
        });
    "#;
    let g = e.call(
        "run_geometry_script",
        json!({"code": gear_code, "params": {"teeth": 8, "radius": 0.8}, "name": "ParamGear", "parametric": true}),
    );
    assert!(g.ok, "{}", g.message);
    assert!(g.data["parametric"].as_bool().unwrap());
    let gid = g.data["object_id"].as_u64().unwrap();

    // Attach a non-destructive bevel modifier on top of the script recipe.
    let bm = e.call("add_modifier", json!({"object_id": gid, "modifier": {"type": "bevel_edges", "width": 0.015, "segments": 1, "angle_deg": 40}}));
    assert!(bm.ok, "{}", bm.message);
    let verts_8 = e.scene.objects.iter().find(|o| o.id == gid).unwrap().mesh.positions.len();

    // Update `teeth` from 8 -> 14 via update_part_recipe: script re-runs AND bevel re-applies!
    let upd = e.call("update_part_recipe", json!({"object_id": gid, "params": {"teeth": 14}}));
    assert!(upd.ok, "{}", upd.message);
    let verts_14 = e.scene.objects.iter().find(|o| o.id == gid).unwrap().mesh.positions.len();
    assert!(verts_14 > verts_8, "expected more vertices for 14 teeth ({verts_14} vs {verts_8})");

    // Project save/load round-trip preserves PartRecipe::Script.
    let path = std::env::temp_dir().join("script_recipe_roundtrip.spatial.json");
    project::save(&path, &e.scene, &e.camera).unwrap();
    let loaded = project::load(&path).unwrap();
    assert!(matches!(
        loaded.scene.objects.iter().find(|o| o.id == gid).unwrap().recipe,
        Some(crate::parametric::PartRecipe::Script { .. })
    ));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(project::backup_path(&path));

    let tools = crate::mcp::mcp_tool_definitions();
    let names: Vec<&str> = tools.as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names.contains(&"run_geometry_script"));
}
