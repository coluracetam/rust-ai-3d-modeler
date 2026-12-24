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
    for object in &mut result.objects {
        let find = |scene: &Scene| {
            let part = scene.objects.iter().find(|o| o.id == object.id);
            part.map(|o| (o.visible, o.locked))
        };
        if let (Some(before), Some(now)) = (find(base), find(live)) {
            object.visible = if object.visible == before.0 { now.0 } else { object.visible };
            object.locked = if object.locked == before.1 { now.1 } else { object.locked };
        }
    }
    live.objects = result.objects;
    live.selected_object = selected.and_then(|id| live.objects.iter().position(|o| o.id == id));
    live.next_id = live.next_id.max(result.next_id);

    // Revisions cannot be reviewed while a command runs, so the user has not changed them.
    live.revisions = result.revisions;
    live.next_revision_id = live.next_revision_id.max(result.next_revision_id);
    live.next_comment_id = live.next_comment_id.max(result.next_comment_id);
    live.feedback_batch += result.feedback_batch.saturating_sub(base.feedback_batch);
    merge_comments(&mut live.comments, &base.comments, result.comments, &mut live.next_comment_id);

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
        units,
        mode,
        selection_volume,
        active_comment_id,
        preview_revision
    );
    false
}

fn merge_comments(
    live: &mut Vec<SpatialComment>,
    base: &[SpatialComment],
    result: Vec<SpatialComment>,
    next_id: &mut u64,
) {
    let find = |id: u64| base.iter().find(|c| c.id == id);
    live.retain(|c| find(c.id).is_none() || result.iter().any(|r| r.id == c.id));
    for mut comment in result {
        let Some(before) = find(comment.id) else {
            // A new one. The user may have written another with the same number meanwhile.
            if live.iter().any(|c| c.id == comment.id) {
                comment.id = *next_id;
                *next_id += 1;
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
        // Both changed it: keep the user's version, with the command's replies and status.
        now.replies.extend(comment.replies.into_iter().skip(before.replies.len()));
        if comment.status != before.status {
            now.status = comment.status;
            now.resolved = comment.resolved;
        }
        if comment.agent_reply != before.agent_reply {
            now.agent_reply = comment.agent_reply;
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::camera::OrbitCamera;
    use crate::ipc::IpcRequest;
    use crate::mesh::Mesh;
    use crate::project;
    use crate::scene::{CommentStatus, Scene};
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

        // Undo in a later command goes back to the first project.
        for _ in 0..2 {
            assert!(run_in_window(&mut app, "batch", json!({"commands": [{"tool": "undo"}]})).ok);
        }
        assert_eq!(app.scene.project_path, Some(path("mine.spatial.json")));
        assert_eq!(app.scene.objects[0].name, "Review part");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
