//! The conversation between the user at the window and an agent that waits for them.
use crate::{
    camera::OrbitCamera,
    history::UndoHistory,
    ipc::{IpcRequest, IpcResponse, execute_ipc_command},
    mesh::Mesh,
    renderer::ViewportShading,
    scene::{CommentStatus, Scene},
    ui::UiState,
};
use serde_json::{Value, json};

/// A project with one part, and everything a command needs.
pub(crate) struct Editor {
    pub scene: Scene,
    pub ui: UiState,
    pub camera: OrbitCamera,
    pub history: UndoHistory,
}

impl Editor {
    pub fn new() -> Self {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Part", Mesh::cube(2.0), [0.6, 0.7, 0.8]);
        Self { scene, ui: UiState::default(), camera: OrbitCamera::default(), history: UndoHistory::default() }
    }

    pub fn call(&mut self, tool: &str, args: Value) -> IpcResponse {
        execute_ipc_command(
            &IpcRequest { tool: tool.into(), args },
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

/// What the agent gets from `wait_for_feedback`, or `None` when nothing woke it.
fn wait(e: &mut Editor, since: &mut u64) -> Option<Value> {
    let args = json!({"since_batch": *since, "timeout_seconds": 1});
    let r = crate::listen::wait_for_feedback(&args, |req| e.call(&req.tool, req.args.clone()));
    assert!(r.ok, "{}", r.message);
    *since = r.data["feedback_batch"].as_u64().unwrap();
    (r.data["woke"] == true).then_some(r.data)
}

fn ok(e: &mut Editor, tool: &str, args: Value) -> Value {
    let r = e.call(tool, args);
    assert!(r.ok, "{tool}: {}", r.message);
    r.data
}

/// An editor with these comments sent, and the batch the agent has seen.
fn with_comments(texts: &[&str]) -> (Editor, Vec<u64>, u64) {
    let mut e = Editor::new();
    let ids = texts.iter().map(|t| e.scene.add_general_comment(*t).id).collect();
    e.scene.comments.iter_mut().for_each(|c| c.draft = true);
    ok(&mut e, "send_comments", json!({}));
    let batch = e.scene.feedback_batch;
    (e, ids, batch)
}

fn statuses(scene: &Scene) -> Vec<CommentStatus> {
    scene.comments.iter().map(|c| c.status).collect()
}

#[test]
fn the_agent_hears_every_answer_and_verdict() {
    use CommentStatus::*;
    let (mut e, ids, mut seen) = with_comments(&["Taller", "Warmer"]);

    // It asks; only the user's answer wakes it.
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "How much taller?"}));
    assert_eq!(e.scene.feedback_batch, seen, "its own messages must not wake it");
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "Twice", "author": "You"}));
    let news = wait(&mut e, &mut seen).expect("a reply");
    assert_eq!(news["comments"][0]["awaits_agent"], true);
    assert_eq!(news["comments"][0]["replies"][1]["text"], "Twice");

    // Accepting the work wakes it for the next comment.
    let id = ok(&mut e, "begin_revision", json!({"label": "Taller", "comment_id": ids[0]}))["revision_id"].clone();
    e.scene.objects[0].transform.scale.y = 2.0;
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Twice as tall"}));
    assert_eq!(e.scene.feedback_batch, seen);
    ok(&mut e, "accept_revision", json!({"revision_id": id}));
    let news = wait(&mut e, &mut seen).expect("the verdict");
    assert_eq!(news["last_review"]["status"], "accepted");
    assert_eq!((&news["count"], &news["comments"][0]["id"]), (&json!(1), &json!(ids[1])));

    // So does a plain revert, which leaves no notes.
    let id = ok(&mut e, "begin_revision", json!({"label": "Warmer", "comment_id": ids[1]}))["revision_id"].clone();
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Warmer"}));
    ok(&mut e, "revert_revision", json!({"revision_id": id}));
    let news = wait(&mut e, &mut seen).expect("the verdict");
    assert_eq!(news["last_review"]["status"], "reverted");
    assert_eq!(news["last_review"]["change_request"], Value::Null);

    // Writing under a finished comment opens it again. Cancelled work is no news.
    assert_eq!(statuses(&e.scene), [Accepted, Open]);
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "A bit less", "author": "You"}));
    assert_eq!(statuses(&e.scene), [Open, Open]);
    assert_eq!(wait(&mut e, &mut seen).expect("a reopened comment")["count"], 2);
    ok(&mut e, "update_comment", json!({"comment_id": ids[1], "status": "accepted", "author": "You"}));
    assert_eq!(e.scene.feedback_batch, seen);
    ok(&mut e, "update_comment", json!({"comment_id": ids[1], "status": "open", "author": "You"}));
    assert!(wait(&mut e, &mut seen).is_some());
    let id = ok(&mut e, "begin_revision", json!({"label": "Again"}))["revision_id"].clone();
    ok(&mut e, "cancel_revision", json!({"revision_id": id}));
    assert_eq!(e.scene.feedback_batch, seen);
}

/// The place the user clicked, as the window keeps it for the next comment.
fn click(e: &mut Editor, part: usize, local: glam::Vec3) {
    let o = &e.scene.objects[part];
    let model = o.transform.matrix();
    let normal = model.transform_vector3(glam::Vec3::X).normalize();
    e.scene.pending_anchor = Some((o.id, model.transform_point3(local), local, normal));
    e.scene.selected_object = Some(part);
}

/// A comment on a part that the agent had turned since the click named the wrong side of it.
#[test]
fn the_clicked_place_stays_on_its_part() {
    use glam::Vec3;
    let near = |a: Vec3, b: Vec3| assert!(a.distance(b) < 1e-5, "{a} should be {b}");
    let mut e = Editor::new();
    click(&mut e, 0, Vec3::X);
    ok(&mut e, "transform_object", json!({"position": [5, 0, 0], "rotation_deg": [0, 90, 0], "scale": [2, 1, 1]}));
    // The side that faced +X faces -Z now, twice as far from the middle.
    let (_, world, local, normal) = e.scene.pending_anchor.unwrap();
    near(world, Vec3::new(5.0, 0.0, -2.0));
    near(local, Vec3::X);
    near(normal, Vec3::NEG_Z);
    e.scene.add_comment_for_selection("Round this side", 0.3).unwrap();
    let told = ok(&mut e, "get_comments", json!({}));
    let place = |key: &str| serde_json::from_value::<Vec3>(told["comments"][0]["targets"][0][key].clone()).unwrap();
    near(place("world_anchor"), Vec3::new(5.0, 0.0, -2.0));
    near(place("surface_normal"), Vec3::NEG_Z);

    // The steps of a batch carry it once each, and undo takes it back with the part.
    let turn = |deg: f32| json!({"object_id": 1, "rotate_delta_deg": [0, deg, 0]});
    let step = json!({"tool": "transform_object", "args": turn(45.0)});
    ok(&mut e, "batch", json!({"commands": [step, step]}));
    near(e.scene.pending_anchor.unwrap().3, Vec3::NEG_X);
    ok(&mut e, "transform_object", turn(90.0));
    near(e.scene.pending_anchor.unwrap().3, Vec3::Z);
    ok(&mut e, "undo", json!({}));
    near(e.scene.pending_anchor.unwrap().3, Vec3::NEG_X);
}

#[test]
fn the_clicked_place_goes_with_its_part() {
    use glam::Vec3;
    for (tool, args) in [("clear_scene", json!({})), ("delete_object", json!({"object_id": 1})), ("delete_object", json!({"object_ids": [1]}))] {
        let mut e = Editor::new();
        click(&mut e, 0, Vec3::X);
        ok(&mut e, tool, args);
        assert!(e.scene.pending_anchor.is_none(), "{tool}");
        ok(&mut e, "add_primitive", json!({"shape": "cube"}));
        let info = ok(&mut e, "get_scene_info", json!({}));
        assert_eq!(info["active_selection"]["pending_anchor"], Value::Null, "{tool}");
    }
    // Other parts can come and go.
    let mut e = Editor::new();
    click(&mut e, 0, Vec3::X);
    let other = ok(&mut e, "add_primitive", json!({"shape": "cube"}))["object_id"].clone();
    ok(&mut e, "delete_object", json!({ "object_id": other }));
    assert!(e.scene.pending_anchor.is_some());
}

/// The same for a command that ran in the background while the user clicked.
#[test]
fn a_background_command_moves_the_clicked_place_too() {
    use glam::Vec3;
    let base = Editor::new().scene;
    let mut live = Editor { scene: base.clone(), ..Editor::new() };
    click(&mut live, 0, Vec3::X);
    let mut worker = Editor { scene: base.clone(), ..Editor::new() };
    ok(&mut worker, "transform_object", json!({"object_id": 1, "position": [0, 3, 0], "rotation_deg": [0, 0, 90]}));
    assert!(!crate::live_merge::merge(&mut live.scene, &base, worker.scene));
    let (_, world, _, normal) = live.scene.pending_anchor.unwrap();
    assert!(world.distance(Vec3::new(0.0, 4.0, 0.0)) < 1e-5 && normal.distance(Vec3::Y) < 1e-5, "{world} {normal}");
}

#[test]
fn a_draft_stays_private_when_the_user_adds_to_it() {
    let (mut e, ids, seen) = with_comments(&["Taller"]);
    e.scene.comments[0].draft = true;
    ok(&mut e, "update_comment", json!({"comment_id": ids[0], "reply": "Or wider", "author": "You"}));
    assert_eq!(e.scene.feedback_batch, seen);
}

#[test]
fn one_revision_answers_several_comments() {
    use CommentStatus::*;
    let (mut e, ids, _) = with_comments(&["Taller", "Warmer", "Rounder", "Later"]);
    let bad = e.call("begin_revision", json!({"label": "All", "comment_ids": [ids[0], 99]}));
    assert!(!bad.ok && bad.message.contains("#99"), "{}", bad.message);
    assert_eq!(statuses(&e.scene), [Open; 4], "a refused call must not touch the others");

    let id = ok(&mut e, "begin_revision", json!({"label": "All", "comment_ids": [ids[0], ids[1], ids[1]]}))["revision_id"].clone();
    assert_eq!(statuses(&e.scene), [InProgress, InProgress, Open, Open]);
    e.scene.objects[0].transform.scale.y = 2.0;
    let replies = json!([{"comment_id": ids[1], "text": "Now oak"}, {"comment_id": ids[2], "text": "Came along"}]);
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Taller and oak", "replies": replies}));
    assert_eq!(statuses(&e.scene), [ReadyForReview, ReadyForReview, ReadyForReview, Open]);
    let said: Vec<_> = e.scene.comments.iter().map(|c| c.replies.last().map(|r| r.text.as_str())).collect();
    assert_eq!(said, [Some("Taller and oak"), Some("Now oak"), Some("Came along"), None]);
    assert_eq!(ok(&mut e, "get_revisions", json!({}))["revisions"][0]["comment_ids"], json!(ids[..3]));
    for tool in ["delete_comment", "resolve_comment"] {
        assert!(!e.call(tool, json!({"comment_id": ids[2]})).ok, "{tool} on a comment under review");
    }

    // The notes reach every thread, and the threads read in the order things were said.
    ok(&mut e, "request_changes", json!({"revision_id": id, "notes": "Too tall"}));
    assert_eq!(statuses(&e.scene), [Open; 4]);
    for c in &e.scene.comments[..3] {
        assert!(c.replies.len() == 2 && c.replies[1].by_user() && c.replies[1].text == "Too tall");
    }

    // Accepting closes them together, and undo and redo follow.
    let id = ok(&mut e, "begin_revision", json!({"label": "Second try", "comment_ids": ids[..3]}))["revision_id"].clone();
    e.scene.objects[0].transform.scale.y = 1.5;
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Half as much"}));
    ok(&mut e, "accept_revision", json!({"revision_id": id}));
    assert_eq!(statuses(&e.scene), [Accepted, Accepted, Accepted, Open]);
    ok(&mut e, "undo", json!({}));
    assert_eq!(statuses(&e.scene), [Open; 4]);
    ok(&mut e, "redo", json!({}));
    assert_eq!(statuses(&e.scene), [Accepted, Accepted, Accepted, Open]);
}

/// A batch left one step per command. Sixty of them filled the whole history, and the user could
/// not get back to the scene they had before.
#[test]
fn a_batch_is_one_undo_step() {
    let mut e = Editor::new();
    let parts = |e: &Editor| e.scene.objects.iter().map(|o| o.name.clone()).collect::<Vec<_>>();
    let add = |name: String| json!({"tool": "add_primitive", "args": {"shape": "cube", "name": name}});
    ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Mine"}));
    let many: Vec<Value> = (0..60).map(|i| add(format!("B{i}"))).collect();
    ok(&mut e, "batch", json!({ "commands": many }));
    assert_eq!(e.scene.objects.len(), 62);

    let undone = e.call("undo", json!({}));
    assert!(undone.message.contains("Batch of 60 commands"), "{}", undone.message);
    assert_eq!(parts(&e), ["Part", "Mine"]);
    ok(&mut e, "redo", json!({}));
    assert_eq!(e.scene.objects.len(), 62);
    ok(&mut e, "undo", json!({}));
    ok(&mut e, "undo", json!({}));
    assert_eq!(parts(&e), ["Part"], "the step before the batch is still there");
    assert!(!e.call("undo", json!({})).ok);

    // One change keeps its own name, and looking around is no step.
    ok(&mut e, "batch", json!({"commands": [add("Solo".into()), {"tool": "get_scene_info"}]}));
    assert!(e.call("undo", json!({})).message.contains("Add cube"));
    ok(&mut e, "batch", json!({"commands": [{"tool": "get_scene_info"}, {"tool": "clear_selection"}]}));
    assert!(!e.call("undo", json!({})).ok);
    // Going back inside a batch, then on: undo returns to the scene before the batch.
    ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Old"}));
    ok(&mut e, "batch", json!({"commands": [{"tool": "undo"}, add("New".into())]}));
    assert_eq!(parts(&e), ["Part", "New"]);
    ok(&mut e, "undo", json!({}));
    assert_eq!(parts(&e), ["Part", "Old"]);
    // Only going back leaves the way forward open.
    ok(&mut e, "batch", json!({"commands": [{"tool": "undo"}]}));
    ok(&mut e, "redo", json!({}));
    assert_eq!(parts(&e), ["Part", "Old"]);
}

#[test]
fn a_batch_in_a_revision_is_taken_back_with_the_revision() {
    let mut e = Editor::new();
    let add = |name: &str| json!({"tool": "add_primitive", "args": {"shape": "cube", "name": name}});
    let revision = ok(&mut e, "begin_revision", json!({"label": "More parts"}))["revision_id"].clone();
    let steps = e.history.undo_id();
    ok(&mut e, "batch", json!({"commands": [add("A"), add("B")]}));
    assert_eq!(e.history.undo_id(), steps, "no step of its own");
    ok(&mut e, "cancel_revision", json!({ "revision_id": revision }));
    assert_eq!(e.scene.objects.len(), 1);
}

#[test]
fn projects_from_before_still_open() {
    let (mut e, ids, _) = with_comments(&["Taller"]);
    let id = ok(&mut e, "begin_revision", json!({"label": "Taller", "comment_id": ids[0]}))["revision_id"].clone();
    ok(&mut e, "finish_revision", json!({"revision_id": id, "summary": "Done"}));
    let mut old = serde_json::to_value(&e.scene).unwrap();
    old["revisions"][0].as_object_mut().unwrap().remove("at");
    let comment = old["comments"][0].as_object_mut().unwrap();
    comment.remove("at");
    comment["replies"][0].as_object_mut().unwrap().remove("at");
    assert!(old["revisions"][0].get("also_answers").is_none(), "only written when it is needed");
    let mut scene: Scene = serde_json::from_value(old).unwrap();
    scene.validate().unwrap();
    assert!(scene.revisions[0].answers(ids[0]) && scene.comments[0].at == 0);
}

/// The answer once held every marked face several times over, with a hash for each: 130 KB for one
/// comment on a sphere, which is more than most agents can read.
#[test]
fn a_comment_on_a_dense_part_stays_short() {
    let mut e = Editor::new();
    let ball = e.scene.add_mesh_object("Ball", Mesh::sphere(1.0, 48, 48), [0.5; 3]);
    let id = e.scene.objects[ball].id;
    let mark = |e: &mut Editor, faces: std::ops::Range<usize>, text: &str| {
        e.scene.clear_all_selections();
        e.scene.selected_object = Some(ball);
        e.scene.objects[ball].mesh.selected_faces = faces.collect();
        e.scene.add_comment_for_selection(text, 0.3).unwrap().id
    };
    let large = mark(&mut e, 0..1800, "Make this rougher");
    let small = mark(&mut e, 2000..2100, "And this darker");

    let comments = ok(&mut e, "get_comments", json!({}));
    let info = ok(&mut e, "get_scene_info", json!({}));
    let focused = ok(&mut e, "select_comment_region", json!({ "comment_id": large }));
    for (what, answer) in [("get_comments", &comments), ("get_scene_info", &info), ("select_comment_region", &focused)] {
        let text = crate::mcp_content::compact(answer.clone());
        assert!(text.len() < 8_000, "{what}: {} bytes", text.len());
        assert!(!text.contains("face_signatures") && !text.contains("topology_hash"), "{what}");
    }

    let place = |id: u64| &comments["comments"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()["targets"][0];
    assert_eq!(place(small)["selected_faces"].as_array().unwrap().len(), 100);
    assert_eq!(place(small)["selected_faces_left_out"], Value::Null);
    assert_eq!(place(large)["selected_faces_count"], 1800);
    assert_eq!(place(large)["selected_faces"], Value::Null);

    // What the answer says instead is true: the region is selected, and its faces can be listed.
    assert!(place(large)["selected_faces_left_out"].as_str().unwrap().contains("query_geometry"));
    assert_eq!(e.scene.objects[ball].mesh.selected_faces, (0..1800).collect());
    let listed = ok(&mut e, "query_geometry", json!({ "object_id": id, "max_faces": 2000 }));
    assert_eq!(listed["faces"].as_array().unwrap().len(), 1800);
}

#[test]
fn a_scene_with_many_parts_stays_readable() {
    let mut e = Editor::new();
    let add = |from: usize, to: usize| {
        let part = |i: usize| json!({"tool": "add_primitive", "args": {
            "shape": "cube", "size": 0.5, "name": format!("Row {}/Block {i}", i / 30), "position": [i % 30, 0.25, i / 30],
        }});
        json!({ "commands": (from..to).map(part).collect::<Vec<_>>() })
    };
    let size = |answer: &Value| crate::mcp_content::compact(answer.clone()).len();
    ok(&mut e, "clear_scene", json!({}));

    // Up to 40 parts come with everything.
    ok(&mut e, "batch", add(0, 40));
    let few = ok(&mut e, "get_scene_info", json!({}));
    assert_eq!(few["objects"].as_array().unwrap().len(), 40);
    assert!(few["objects"][39]["roughness"].is_number() && few["objects_note"].is_null(), "{few}");
    assert_eq!(ok(&mut e, "check_mesh", json!({}))["parts"].as_array().unwrap().len(), 40);

    // With more, all of them are named, with where they are.
    ok(&mut e, "batch", add(40, 120));
    let many = ok(&mut e, "get_scene_info", json!({}));
    let parts = many["objects"].as_array().unwrap();
    assert_eq!((parts.len(), &many["object_count"], &many["objects_left_out"]), (120, &json!(120), &Value::Null));
    assert_eq!((&parts[31]["name"], &parts[31]["world_bounds_max"]), (&json!("Row 1/Block 31"), &json!([1.25, 0.5, 1.25])));
    assert!(parts[31]["roughness"].is_null() && many["objects_note"].as_str().unwrap().contains("group"), "{many}");

    // Naming the parts brings the details back.
    let row = ok(&mut e, "get_scene_info", json!({ "group": "Row 1" }));
    assert_eq!(row["objects"].as_array().unwrap().len(), 30);
    assert_eq!((&row["objects"][1]["id"], &row["objects"][1]["position"]), (&parts[31]["id"], &json!([1.0, 0.25, 1.0])));
    assert_eq!((&row["object_count"], &row["objects_note"]), (&json!(120), &Value::Null));
    let two = ok(&mut e, "get_scene_info", json!({ "object_ids": [parts[3]["id"], parts[99]["id"]] }));
    assert_eq!(two["objects"].as_array().unwrap().len(), 2);
    assert!(!e.call("get_scene_info", json!({ "group": "Tower" })).ok);

    // A very large scene is summed up by group, and the answer stops growing.
    for from in [120, 320, 520] {
        ok(&mut e, "batch", add(from, from + 200));
    }
    let large = ok(&mut e, "get_scene_info", json!({}));
    assert_eq!(large["objects"].as_array().unwrap().len(), 200);
    assert_eq!(large["objects_left_out"], "520 more. Pass offset 200 to go on, or a group");
    let last = ok(&mut e, "get_scene_info", json!({ "offset": 600 }));
    assert_eq!((last["objects"].as_array().unwrap().len(), &last["objects_left_out"]), (120, &Value::Null));
    assert_eq!(last["objects"][119]["name"], "Row 23/Block 719");
    assert_eq!(large["groups"].as_array().unwrap().len(), 24);
    assert_eq!(large["groups"][23], json!({
        "group": "Row 23", "parts": 30, "triangles": 360,
        "world_bounds_min": [-0.25, 0.0, 22.75], "world_bounds_max": [29.25, 0.5, 23.25],
    }));
    assert!(large["groups_left_out"].is_null());
    assert!(size(&large) < 40_000, "{} characters", size(&large));

    // Checking the meshes lists the parts with something to fix, and counts the others.
    let id = large["objects"][7]["id"].clone();
    ok(&mut e, "select_faces", json!({ "object_id": id, "mode": "indices", "faces": [0] }));
    ok(&mut e, "edit_mesh", json!({ "object_id": id, "operation": "delete_selected" }));
    let checked = ok(&mut e, "check_mesh", json!({}));
    let listed = checked["parts"].as_array().unwrap();
    assert_eq!((listed.len(), &listed[0]["object_id"], &checked["parts_with_issues"]), (1, &id, &json!(1)), "{listed:?}");
    assert_eq!(checked["parts_left_out"], "719 without issues");
    assert!(size(&checked) < 20_000, "{} characters", size(&checked));

    // When more of them have something to fix than an answer holds, the rest can be asked for.
    let broken: Vec<Value> = last["objects"].as_array().unwrap()[..99].iter().map(|o| o["id"].clone()).collect();
    for ids in broken.chunks(50) {
        let open = ids.iter().flat_map(|id| {
            [
                json!({"tool": "select_faces", "args": {"object_id": id, "mode": "indices", "faces": [0]}}),
                json!({"tool": "edit_mesh", "args": {"object_id": id, "operation": "delete_selected"}}),
            ]
        });
        ok(&mut e, "batch", json!({ "commands": open.collect::<Vec<_>>() }));
    }
    let mut found = Vec::new();
    for (offset, listed, left_out) in [
        (0, 40, "60 with issues and 620 without. Pass offset 40 to go on"),
        (40, 40, "20 with issues and 620 without. Pass offset 80 to go on"),
        (80, 20, "620 without issues"),
        (500, 0, "620 without issues"),
    ] {
        let page = ok(&mut e, "check_mesh", json!({ "offset": offset }));
        let parts = page["parts"].as_array().unwrap();
        assert_eq!((parts.len(), &page["parts_left_out"], &page["parts_with_issues"]), (listed, &json!(left_out), &json!(100)));
        found.extend(parts.iter().map(|p| p["object_id"].clone()));
    }
    assert_eq!(found, [vec![id.clone()], broken].concat());
    // One part is checked whatever the offset.
    let one = ok(&mut e, "check_mesh", json!({ "object_id": id, "offset": 40 }));
    assert_eq!(one["parts"].as_array().unwrap().len(), 1);

    // An answer that does not sum up every group says so.
    ok(&mut e, "clear_scene", json!({}));
    for from in [0, 105] {
        let part = |i: usize| json!({"tool": "add_primitive", "args": {"shape": "cube", "name": format!("Tent {}/Part {i}", i / 2)}});
        ok(&mut e, "batch", json!({ "commands": (from..from + 105).map(part).collect::<Vec<_>>() }));
    }
    let tents = ok(&mut e, "get_scene_info", json!({}));
    assert_eq!(tents["groups"].as_array().unwrap().len(), 100);
    assert_eq!(tents["groups_left_out"], "5 more. Their parts are listed with the next offsets");
}

#[test]
fn moving_the_camera_answers_with_the_camera_only() {
    let mut e = Editor::new();
    let view = ok(&mut e, "set_camera_and_viewport", json!({ "yaw_deg": 90, "distance": 7.5, "shading": "clay" }));
    assert_eq!((&view["camera"]["yaw_deg"], &view["camera"]["distance"]), (&json!(90.0), &json!(7.5)));
    assert_eq!(view["objects"], Value::Null);
    // It is the same description as in the whole scene.
    assert_eq!(ok(&mut e, "get_scene_info", json!({}))["camera"], view["camera"]);
}

#[test]
fn the_revision_in_progress_needs_no_id() {
    let mut e = Editor::new();
    for (tool, args) in [("finish_revision", json!({"summary": "Done"})), ("cancel_revision", json!({}))] {
        let none = e.call(tool, args.clone());
        assert!(!none.ok && none.message.contains("No revision is in progress"), "{}", none.message);
        let id = ok(&mut e, "begin_revision", json!({"label": "Taller"}))["revision_id"].clone();
        assert_eq!(ok(&mut e, tool, args)["revision_id"], id);
        if tool == "finish_revision" {
            // The user's verdict is about one that is named.
            let vague = e.call("accept_revision", json!({}));
            assert!(!vague.ok && vague.message.contains("needs `revision_id`"), "{}", vague.message);
            let wrong = e.call("accept_revision", json!({"revision_id": 99}));
            assert!(!wrong.ok && wrong.message.contains("No revision has the id 99"), "{}", wrong.message);
            ok(&mut e, "accept_revision", json!({ "revision_id": id }));
        }
    }
}
