//! Brings the result of a command that ran on a copy of the scene back into the live one.
//!
//! While it ran the user could go on looking around, writing comments and saving. What the command
//! changed (compared with `base`, the scene it started from) wins; everything else stays as the
//! user has it now.
use crate::scene::{Scene, SpatialComment};

/// Merges `result` into `live`. Returns true when the command switched to another project, which
/// replaces the live scene as a whole.
pub fn merge(live: &mut Scene, base: &Scene, mut result: Scene) -> bool {
    if result.project_generation != base.project_generation {
        *live = result;
        return true;
    }

    let active = |scene: &Scene| scene.active_object().map(|o| o.id);
    let selected = if active(live) == active(base) { active(&result) } else { active(live) };
    let selection_changed = result.selection_volume != base.selection_volume
        || result.objects.iter().any(|obj| {
            match base.objects.iter().find(|b| b.id == obj.id) {
                Some(before) => obj.mesh.selected_faces != before.mesh.selected_faces,
                None => !obj.mesh.selected_faces.is_empty(),
            }
        })
        || base.objects.iter().any(|before| {
            !before.mesh.selected_faces.is_empty()
                && !result.objects.iter().any(|obj| obj.id == before.id)
        });
    for object in &mut result.objects {
        if let (Some(before), Some(now)) = (
            base.objects.iter().find(|o| o.id == object.id),
            live.objects.iter().find(|o| o.id == object.id),
        ) {
            object.visible = if object.visible == before.visible { now.visible } else { object.visible };
            object.locked = if object.locked == before.locked { now.locked } else { object.locked };
            // The user can save parts to the library meanwhile.
            object.library = if object.library == before.library { now.library.clone() } else { object.library.take() };
            if !selection_changed && object.mesh.topology_hash() == before.mesh.topology_hash() {
                object.mesh.selected_faces = now.mesh.selected_faces.clone();
            }
        }
    }
    let clicked = live.pending_anchor != base.pending_anchor;
    let before = std::mem::replace(&mut live.objects, result.objects);
    if clicked {
        live.carry_anchor(&before);
    } else {
        // The command has carried it already, or picked another place.
        live.pending_anchor = result.pending_anchor;
    }
    live.selected_object = selected.and_then(|id| live.objects.iter().position(|o| o.id == id));
    live.next_id = live.next_id.max(result.next_id);
    if selection_changed || result.region_labels != base.region_labels {
        live.region_labels = result.region_labels;
    } else {
        live.region_labels.retain(|(oid, _), _| {
            match (
                base.objects.iter().find(|o| o.id == *oid),
                live.objects.iter().find(|o| o.id == *oid),
            ) {
                (Some(before), Some(now)) => now.mesh.topology_hash() == before.mesh.topology_hash(),
                (None, Some(_)) => true,
                _ => false,
            }
        });
    }

    // Revisions cannot be reviewed while a command runs, so the user has not changed them.
    live.revisions = result.revisions;
    live.next_revision_id = live.next_revision_id.max(result.next_revision_id);
    live.next_comment_id = live.next_comment_id.max(result.next_comment_id);
    live.feedback_batch += result.feedback_batch.saturating_sub(base.feedback_batch);
    let remapped = merge_comments(&mut live.comments, &base.comments, result.comments, &mut live.next_comment_id);
    for (old_id, new_id) in remapped {
        if result.active_comment_id == Some(old_id) {
            result.active_comment_id = Some(new_id);
        }
        for revision in &mut live.revisions {
            if revision.comment_id == Some(old_id) {
                revision.comment_id = Some(new_id);
            }
            for cid in &mut revision.also_answers {
                if *cid == old_id {
                    *cid = new_id;
                }
            }
        }
    }

    macro_rules! take_changed {
        ($($field:ident),*) => {
            $(if result.$field != base.$field {
                live.$field = result.$field;
            })*
        };
    }
    take_changed!(
        project_name,
        project_path,
        library_asset,
        library_place,
        units,
        lighting,
        mode,
        selection_volume,
        active_comment_id,
        preview_revision
    );
    if live.active_comment_id.is_some_and(|id| live.comment(id).is_none()) {
        live.active_comment_id = None;
    }
    false
}

fn target_changed(a: &SpatialComment, b: &SpatialComment) -> bool {
    a.is_general != b.is_general
        || a.object_id != b.object_id
        || a.object_name != b.object_name
        || a.world_anchor != b.world_anchor
        || a.local_anchor != b.local_anchor
        || a.surface_normal != b.surface_normal
        || a.selection_radius != b.selection_radius
        || a.selected_faces != b.selected_faces
        || a.local_bounds_min != b.local_bounds_min
        || a.local_bounds_max != b.local_bounds_max
        || a.targets != b.targets
        || a.volume != b.volume
}

fn merge_comments(
    live: &mut Vec<SpatialComment>,
    base: &[SpatialComment],
    result: Vec<SpatialComment>,
    next_id: &mut u64,
) -> Vec<(u64, u64)> {
    let mut remapped = Vec::new();
    let find = |id: u64| base.iter().find(|c| c.id == id);
    live.retain(|c| find(c.id).is_none() || result.iter().any(|r| r.id == c.id));
    for mut comment in result {
        let Some(before) = find(comment.id) else {
            // A new one. The user may have written another with the same number meanwhile.
            if live.iter().any(|c| c.id == comment.id) {
                let old_id = comment.id;
                comment.id = *next_id;
                *next_id += 1;
                remapped.push((old_id, comment.id));
            }
            live.push(comment);
            continue;
        };
        if comment == *before {
            continue;
        }
        // Without a live one the user deleted it while the command was running.
        let Some(now) = live.iter_mut().find(|c| c.id == comment.id) else {
            continue;
        };
        if *now == *before {
            *now = comment;
            continue;
        }
        // Both changed it: keep the user's version, with the command's replies spliced before any
        // concurrent user replies so chronological order and `awaits_agent()` remain accurate.
        let reattached = target_changed(&comment, before);
        let user_replied = now.replies.len() > before.replies.len();
        let insert_at = before.replies.len().min(now.replies.len());
        let added_replies: Vec<_> = comment.replies.into_iter().skip(before.replies.len()).collect();
        now.replies.splice(insert_at..insert_at, added_replies);
        if comment.status != before.status || comment.resolved != before.resolved {
            let premature_close = user_replied
                && comment.resolved
                && !before.resolved
                && comment.status != crate::scene::CommentStatus::ReadyForReview;
            if !premature_close {
                now.status = comment.status;
                now.resolved = comment.resolved;
            }
        }
        if comment.agent_reply != before.agent_reply {
            now.agent_reply = comment.agent_reply;
        }
        if comment.draft != before.draft {
            now.draft = comment.draft;
        }
        if comment.at != before.at {
            now.at = comment.at;
        }
        if reattached {
            now.is_general = comment.is_general;
            now.object_id = comment.object_id;
            now.object_name = comment.object_name;
            now.world_anchor = comment.world_anchor;
            now.local_anchor = comment.local_anchor;
            now.surface_normal = comment.surface_normal;
            now.selection_radius = comment.selection_radius;
            now.selected_faces = comment.selected_faces;
            now.local_bounds_min = comment.local_bounds_min;
            now.local_bounds_max = comment.local_bounds_max;
            now.targets = comment.targets;
            now.volume = comment.volume;
        }
    }
    remapped
}

#[cfg(test)]
mod tests {
    use crate::camera::OrbitCamera;
    use crate::ipc::IpcRequest;
    use crate::mesh::Mesh;
    use crate::project;
    use crate::scene::{CommentStatus, Scene};
    use glam::Vec3;
    use serde_json::{Value, json};

    fn scene() -> Scene {
        let mut s = Scene::empty();
        s.add_mesh_object("Review part", Mesh::cube(2.0), [0.6, 0.7, 0.8]);
        s.objects[0].mesh.selected_faces.insert(5);
        s
    }

    /// Runs a command the way the window does for long ones: on a copy, merged back when it is done.
    fn run_in_window(app: &mut crate::ModelerApp, tool: &str, args: Value) -> crate::ipc::IpcResponse {
        run_while(app, tool, args, |_| {})
    }

    /// As `run_in_window`, with something the user does while the command is running.
    fn run_while(
        app: &mut crate::ModelerApp,
        tool: &str,
        args: Value,
        user: impl FnOnce(&mut crate::ModelerApp),
    ) -> crate::ipc::IpcResponse {
        let (reply_tx, reply) = std::sync::mpsc::channel();
        let request = IpcRequest { tool: tool.into(), args };
        app.background = Some(crate::BackgroundOperation::start(
            crate::IpcEvent { request, reply_tx },
            &app.scene,
            &app.camera,
            &app.history,
            &mut app.ui_state,
            None,
        ));
        user(app);
        while app.background.is_some() {
            app.poll_operation();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        reply.recv().unwrap()
    }

    fn window(scene: Scene) -> crate::ModelerApp {
        let mut app = crate::ModelerApp::with_scene(scene);
        app.saver = crate::autosave::SceneSaver::new(|_, _| Ok(()));
        app
    }

    #[test]
    fn a_batch_in_the_window_keeps_its_revision_replies_and_view() {
        let mut app = window(scene());
        let comment = app.scene.add_comment_for_selection("Add a knob", 0.3).unwrap().id;
        let done = run_in_window(&mut app, "batch", json!({"commands": [
            {"tool": "begin_revision", "args": {"label": "Knob", "comment_id": comment}},
            {"tool": "add_primitive", "args": {"shape": "sphere", "name": "Knob"}},
            {"tool": "update_comment", "args": {"comment_id": comment, "reply": "Added a knob"}},
            {"tool": "transform_object", "args": {"name": "Review part", "visible": false}},
            {"tool": "set_camera_and_viewport", "args": {"yaw_deg": 90, "mode": "sculpt"}},
        ]}));
        assert!(done.ok, "{}", done.message);
        let revision = done.data["results"][0]["data"]["revision_id"].as_u64().unwrap();
        assert_eq!(app.scene.revisions.iter().map(|r| r.id).collect::<Vec<_>>(), [revision]);
        assert_eq!(app.scene.comments[0].replies[0].text, "Added a knob");
        assert_eq!(app.scene.comments[0].status, CommentStatus::InProgress);
        assert!(!app.scene.objects[0].visible);
        assert_eq!(app.scene.mode, crate::scene::InteractionMode::Sculpt);
        assert!((app.camera.yaw.to_degrees() - 90.0).abs() < 1e-3);
    }

    #[test]
    fn a_command_in_the_window_leaves_what_the_user_did_meanwhile() {
        let mut app = window(scene());
        let id = app.scene.objects[0].id;
        let first = app.scene.add_comment_for_selection("Make it taller", 0.3).unwrap().id;
        let second = app.scene.add_general_comment("Too dark").id;
        let reply = |id: u64, text: &str| json!({"tool": "update_comment", "args": {"comment_id": id, "reply": text}});
        let commands = json!([
            {"tool": "add_primitive", "args": {"shape": "cube", "name": "Lid"}},
            reply(first, "Raised it"),
            reply(second, "Brightened it"),
            {"tool": "add_comment", "args": {"comment": "From the agent", "is_general": true}},
        ]);
        let mut written = 0;
        let done = run_while(&mut app, "batch", json!({"commands": commands}), |app| {
            app.scene.objects[0].visible = false;
            app.scene.project_name = "Lantern".into();
            app.scene.comments[0].comment = "Make it much taller".into();
            app.scene.comments.retain(|c| c.id != second);
            written = app.scene.add_general_comment("And wider").id;
            app.camera.yaw = 1.0;
        });
        assert!(done.ok, "{}", done.message);
        assert_eq!(app.scene.objects.len(), 2);
        assert!(!app.scene.objects.iter().find(|o| o.id == id).unwrap().visible);
        assert_eq!((app.scene.project_name.as_str(), app.camera.yaw), ("Lantern", 1.0));

        let comments: Vec<_> = app.scene.comments.iter().map(|c| (c.id, c.comment.as_str(), c.replies.len())).collect();
        assert_eq!(comments[0], (first, "Make it much taller", 1));
        assert_eq!(comments[1], (written, "And wider", 0));
        // It got the number the user's new comment has too, so it moves on.
        assert_eq!(comments[2], (written + 1, "From the agent", 0));
        assert_eq!(comments.len(), 3);
        assert_eq!(app.scene.add_general_comment("Next").id, written + 2);
    }

    /// The user clicked the +X side of the part, a little off its middle, with no faces selected.
    fn click_side(app: &mut crate::ModelerApp) {
        let o = &mut app.scene.objects[0];
        o.mesh.clear_selection();
        let (local, model) = (Vec3::new(1.0, 0.25, 0.5), o.transform.matrix());
        app.scene.pending_anchor = Some((o.id, model.transform_point3(local), local, model.transform_vector3(Vec3::X).normalize()));
    }

    /// Where the user's next comment on the part would point, and the side it names.
    fn next_comment(app: &mut crate::ModelerApp) -> (Vec3, Vec3) {
        let target = &app.scene.add_comment_for_selection("Round this side", 0.3).unwrap().targets[0];
        (target.world_anchor, target.surface_normal)
    }

    #[track_caller]
    fn assert_near((at, facing): (Vec3, Vec3), (place, side): (Vec3, Vec3)) {
        assert!(at.distance(place) < 1e-4 && facing.distance(side) < 1e-4, "{at} facing {facing}, not {place} facing {side}");
    }

    /// Long commands reset the place to the middle of the part, facing up.
    #[test]
    fn a_command_in_the_window_leaves_the_clicked_place() {
        let clicked = (Vec3::new(1.0, 0.25, 0.5), Vec3::X);
        let turned = (Vec3::new(0.5, 3.25, -1.0), Vec3::NEG_Z);
        let turn = json!({"tool": "transform_object", "args": {"name": "Review part", "position": [0, 3, 0], "rotation_deg": [0, 90, 0]}});
        for (tool, args, place) in [
            ("set_material", json!({"name": "Review part", "color": [1, 0, 0]}), clicked),
            ("check_mesh", json!({}), clicked),
            ("batch", json!({"commands": [turn, {"tool": "set_material", "args": {"name": "Review part", "color": [1, 0, 0]}}]}), turned),
        ] {
            // Before the command, and while it runs.
            let mut app = window(scene());
            click_side(&mut app);
            assert!(run_in_window(&mut app, tool, args.clone()).ok);
            assert_near(next_comment(&mut app), place);
            let mut app = window(scene());
            assert!(run_while(&mut app, tool, args, click_side).ok);
            assert_near(next_comment(&mut app), place);
        }
    }

    /// The part got another shape, so the place goes to the surface that is there now.
    #[test]
    fn the_clicked_place_follows_the_surface() {
        let cut = |app: &mut crate::ModelerApp| {
            app.scene.add_mesh_object("Cutter", Mesh::cube(2.0), [0.5; 3]);
            app.scene.objects[1].transform.translation.x = 1.6;
            app.scene.selected_object = Some(0);
        };
        let args = json!({"object_id": 1, "tool_object_id": 2, "operation": "subtract"});
        let place = (Vec3::new(0.6, 0.25, 0.5), Vec3::X);
        let mut app = window(scene());
        cut(&mut app);
        click_side(&mut app);
        assert!(run_in_window(&mut app, "boolean", args.clone()).ok);
        assert_near(next_comment(&mut app), place);
        let mut app = window(scene());
        cut(&mut app);
        assert!(run_while(&mut app, "boolean", args.clone(), click_side).ok);
        assert_near(next_comment(&mut app), place);

        // A part picked as a whole keeps the place in its middle.
        let mut app = window(scene());
        cut(&mut app);
        app.scene.objects[0].mesh.clear_selection();
        app.scene.pending_anchor = Some((1, Vec3::ZERO, Vec3::ZERO, Vec3::Y));
        assert!(run_in_window(&mut app, "boolean", args).ok);
        assert_near(next_comment(&mut app), (Vec3::new(-0.2, 0.0, 0.0), Vec3::Y));
    }

    /// Selected faces say where the place is, also when the command selected them.
    #[test]
    fn the_place_stays_in_the_middle_of_the_selected_faces() {
        let mut app = window(scene());
        crate::ui::update_pending_anchor_from_selection(&mut app.scene);
        let middle = |app: &crate::ModelerApp| {
            let o = &app.scene.objects[0];
            let (center, ..) = o.mesh.selected_faces_bounds_and_normal().unwrap();
            assert_eq!(app.scene.pending_anchor.map(|a| (a.0, a.2)), Some((o.id, center)));
            center
        };
        let before = middle(&app);
        let done = run_in_window(&mut app, "batch", json!({"commands": [
            {"tool": "select_faces", "args": {"object_id": 1, "mode": "indices", "faces": [0]}},
        ]}));
        assert!(done.ok, "{}", done.message);
        assert_ne!(middle(&app), before);

        // And it goes with its part.
        assert!(run_in_window(&mut app, "batch", json!({"commands": [{"tool": "delete_object", "args": {"object_id": 1}}]})).ok);
        assert_eq!(app.scene.pending_anchor, None);
    }

    #[test]
    fn only_what_the_agent_was_given_counts_as_read() {
        let mut app = window(scene());
        for text in ["Make it taller", "Too dark", "Add a knob"] {
            app.scene.add_general_comment(text);
        }
        app.scene.comments[2].draft = true;
        let read = |app: &crate::ModelerApp| -> Vec<bool> {
            app.scene.comments.iter().map(|c| app.ui_state.agent.has_read(c)).collect()
        };
        // The agent's own comment gets the number of the one the user writes meanwhile.
        let commands = json!([
            {"tool": "add_comment", "args": {"comment": "From the agent", "is_general": true}},
            {"tool": "get_comments", "args": {}},
        ]);
        let done = run_while(&mut app, "batch", json!({ "commands": commands }), |app| {
            app.scene.add_reply(2, "You", "Much too dark").unwrap();
            app.scene.comments[2].draft = false;
            app.scene.add_general_comment("And wider");
        });
        assert!(done.ok, "{}", done.message);
        let given = done.data["results"][1]["data"].to_string();
        assert!(given.contains("Too dark") && !given.contains("Much too dark") && !given.contains("And wider"));
        assert_eq!(app.scene.comments.len(), 5);
        assert_eq!(read(&app)[..4], [true, false, false, false]);

        // What it reads in the window meanwhile is newer than what the running command was given.
        let commands = json!({ "commands": [{"tool": "get_comments", "args": {}}] });
        run_while(&mut app, "batch", commands, |app| {
            app.scene.add_reply(1, "You", "Twice as tall").unwrap();
            app.ui_state.agent.read_comments(&app.scene);
        });
        assert_eq!(read(&app), [true; 5]);
    }

    #[test]
    fn comments_of_a_project_a_batch_opens_are_read_only_when_it_asks_for_them() {
        let folder = std::env::temp_dir().join(format!("rust_modeler_batch_read_{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let mut other = Scene::empty();
        other.add_general_comment("Elsewhere");
        project::save(std::path::Path::new(&path("other.spatial.json")), &other, &OrbitCamera::default()).unwrap();
        let open = json!({"tool": "open_project", "args": {"path": path("other.spatial.json")}});
        let get = json!({"tool": "get_comments", "args": {}});
        for (commands, read) in [([&get, &open], false), ([&open, &get], true)] {
            let mut app = window(scene());
            app.scene.project_path = Some(path("mine.spatial.json"));
            app.scene.add_general_comment("Here");
            let done = run_in_window(&mut app, "batch", json!({ "commands": commands }));
            assert!(done.ok, "{}", done.message);
            assert_eq!(app.scene.comments[0].comment, "Elsewhere");
            assert_eq!(app.ui_state.agent.has_read(&app.scene.comments[0]), read);
        }
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_project_saved_in_a_batch_stays_tied_to_its_asset() {
        let tied = |scene: &Scene| (scene.library_asset.clone(), scene.objects[0].library.as_ref().map(|l| l.asset.clone()));
        let base = scene();
        let mut saved = base.clone();
        crate::library::tie_project(&mut saved, "an asset");
        assert_eq!(tied(&saved), (Some("an asset".into()), Some("an asset".into())));
        let mut live = base.clone();
        assert!(!super::merge(&mut live, &base, saved.clone()));
        assert_eq!(tied(&live), tied(&saved));
        // One that saved nothing leaves what the user saved meanwhile.
        assert!(!super::merge(&mut live, &base, base.clone()));
        assert_eq!(tied(&live), tied(&saved));
    }

    #[test]
    fn a_batch_in_the_window_can_switch_projects() {
        let folder = std::env::temp_dir().join(format!("rust_modeler_batch_{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = |name: &str| folder.join(name).to_string_lossy().into_owned();
        let mut other = Scene::empty();
        other.project_name = "Other".into();
        other.add_mesh_object("Other part", Mesh::cube(1.0), [0.5; 3]);
        project::save(std::path::Path::new(&path("other.spatial.json")), &other, &OrbitCamera::default()).unwrap();

        let mut app = window(scene());
        app.scene.project_path = Some(path("mine.spatial.json"));
        app.ui_state.comment_draft = "About my project".into();
        app.camera.aspect = 2.0;
        app.camera.target = Vec3::new(18.0, 2.0, -6.0);
        let original_view = app.camera.clone();
        let done = run_in_window(&mut app, "batch", json!({"commands": [
            {"tool": "open_project", "args": {"path": path("other.spatial.json")}},
            {"tool": "add_primitive", "args": {"shape": "cube", "name": "Added"}},
        ]}));
        assert!(done.ok, "{}", done.message);
        // Never the parts of one project under the path of the other.
        assert_eq!(app.scene.project_path, Some(path("other.spatial.json")));
        assert_eq!(app.scene.project_name, "Other");
        let names: Vec<_> = app.scene.objects.iter().map(|o| o.name.as_str()).collect();
        assert_eq!(names, ["Other part", "Added"]);
        assert_eq!((app.ui_state.comment_draft.as_str(), app.camera.aspect), ("", 2.0));

        // The batch was one step: undo in a later command goes back to the first project.
        assert!(run_in_window(&mut app, "batch", json!({"commands": [{"tool": "undo"}]})).ok);
        assert_eq!(app.scene.project_path, Some(path("mine.spatial.json")));
        assert_eq!(app.scene.objects[0].name, "Review part");
        assert_eq!(app.camera, original_view);
        assert!(run_in_window(&mut app, "batch", json!({"commands": [{"tool": "redo"}]})).ok);
        assert_eq!(app.camera, OrbitCamera { aspect: 2.0, ..Default::default() });
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn concurrent_face_selection_reattachment_and_remapped_revision_ids_survive_merge() {
        // 1. User selects faces while a background command adds another part without touching selections.
        let mut base = scene();
        base.objects[0].mesh.selected_faces.clear();
        let mut live = base.clone();
        live.objects[0].mesh.selected_faces.insert(2);
        live.objects[0].mesh.selected_faces.insert(4);
        let mut result = base.clone();
        result.add_mesh_object("Extra", Mesh::cube(1.0), [0.5; 3]);
        assert!(!super::merge(&mut live, &base, result));
        assert_eq!(live.objects[0].mesh.selected_faces, [2, 4].into_iter().collect());

        // When the background command explicitly changes selection, the command's selection wins.
        let mut live2 = base.clone();
        live2.objects[0].mesh.selected_faces.insert(2);
        let mut result2 = base.clone();
        result2.objects[0].mesh.selected_faces.insert(0);
        assert!(!super::merge(&mut live2, &base, result2));
        assert_eq!(live2.objects[0].mesh.selected_faces, [0].into_iter().collect());

        // 2. User edits comment text while background command reattaches the same comment to face 0.
        let mut base = scene();
        let cid = base.add_comment_for_selection("Original note", 0.3).unwrap().id;
        let mut live = base.clone();
        live.comments[0].comment = "Edited by user".into();
        let mut result = base.clone();
        result.objects[0].mesh.selected_faces = [0].into_iter().collect();
        result.reattach_comment(cid, 0.3).unwrap();
        assert!(!super::merge(&mut live, &base, result));
        assert_eq!(live.comments[0].comment, "Edited by user");
        assert_eq!(live.comments[0].selected_faces, vec![0]);

        // 3. Background batch adds a comment + revision while user also creates a comment with the same ID.
        let base = scene();
        let mut live = base.clone();
        let user_cid = live.add_general_comment("User comment").id;
        let mut result = base.clone();
        let agent_cid = result.add_general_comment("Agent comment").id;
        assert_eq!(user_cid, agent_cid);
        result.active_comment_id = Some(agent_cid);
        let rev_id = result.begin_revision("Linked".into(), vec![agent_cid]).unwrap();
        assert!(!super::merge(&mut live, &base, result));
        let moved_id = live.comments.iter().find(|c| c.comment == "Agent comment").unwrap().id;
        assert_ne!(moved_id, user_cid);
        assert_eq!(live.active_comment_id, Some(moved_id));
        let rev = live.revisions.iter().find(|r| r.id == rev_id).unwrap();
        assert_eq!(rev.comment_ids().collect::<Vec<_>>(), vec![moved_id]);

        // 4. Deleting a comment in live while background tries to focus it clears dangling active_comment_id.
        let mut base = scene();
        let cid = base.add_general_comment("Will be deleted").id;
        let mut live = base.clone();
        live.comments.clear();
        let mut result = base.clone();
        result.active_comment_id = Some(cid);
        assert!(!super::merge(&mut live, &base, result));
        assert_eq!(live.active_comment_id, None);

        // 5. Concurrent user reply stays AFTER the background agent's reply so `awaits_agent()` stays true,
        //    and a concurrent resolve does not close over the user's new reply.
        let mut base = scene();
        let cid = base.add_general_comment("Check height").id;
        let mut live = base.clone();
        live.add_reply(cid, "You", "Actually make it 2m").unwrap();
        let mut result = base.clone();
        result.add_reply(cid, "Agent", "Raised to 1.5m").unwrap();
        result.comments[0].resolved = true;
        result.comments[0].status = CommentStatus::Accepted;
        assert!(!super::merge(&mut live, &base, result));
        let replies: Vec<(&str, &str)> = live.comments[0]
            .replies
            .iter()
            .map(|r| (r.author.as_str(), r.text.as_str()))
            .collect();
        assert_eq!(replies, [("Agent", "Raised to 1.5m"), ("You", "Actually make it 2m")]);
        assert!(live.comments[0].awaits_agent());
        assert!(!live.comments[0].resolved);

        // 6. Stale region labels are cleared when selection changes or part topology changes.
        let mut base = scene();
        let oid = base.objects[0].id;
        base.region_labels.insert((oid, 5), "north wall".into());
        let mut live = base.clone();
        let mut result = base.clone();
        result.clear_all_selections();
        assert!(!super::merge(&mut live, &base, result));
        assert!(live.region_labels.is_empty());

        // Topology change without selection change also prunes stale labels for that part.
        let mut live2 = base.clone();
        let mut result2 = base.clone();
        result2.objects[0].mesh.faces.pop();
        assert!(!super::merge(&mut live2, &base, result2));
        assert!(live2.region_labels.is_empty());
    }
}
