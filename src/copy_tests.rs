//! Copies of a part: their names, and the labels on them.
use crate::comment_loop_tests::Editor;
use glam::Vec3;
use serde_json::{Value, json};

fn ok(e: &mut Editor, tool: &str, args: Value) -> Value {
    let r = e.call(tool, args);
    assert!(r.ok, "{tool}: {}", r.message);
    r.data
}

/// A cube of 2 m named 'Part' with a label in a corner of its right side.
fn labelled() -> (Editor, u64) {
    let mut e = Editor::new();
    let id = e.scene.objects[0].id;
    let label = json!({"object_id": id, "side": "right", "text": "EAST", "region": [0.1, 0.1, 0.6, 0.4], "layer": "Sign"});
    ok(&mut e, "set_texture", label);
    (e, id)
}

/// The middle of the label on part `idx` and the way it faces, in the scene. Checks that the
/// label lies on the part and that its text is not reversed.
fn label(e: &Editor, idx: usize, layer: usize) -> (Vec3, Vec3) {
    let part = &e.scene.objects[idx];
    let layer = &part.textures[layer];
    let (model, middle) = (part.transform.matrix(), layer.origin + (layer.u_axis + layer.v_axis) * 0.5);
    let facing = (0..part.mesh.faces.len()).any(|f| {
        let on_face = (part.mesh.face_center(f) - middle).dot(part.mesh.face_normal(f)).abs() < 1e-3;
        on_face && layer.uv(middle, part.mesh.face_normal(f)).is_some()
    });
    assert!(facing, "the label is not on the surface of '{}'", part.name);
    let normal = model.inverse().transpose().transform_vector3(layer.normal()).normalize();
    (model.transform_point3(middle), normal)
}

#[test]
fn labels_follow_mirrored_parts() {
    for (axis, flip) in [("x", Vec3::new(-1.0, 1.0, 1.0)), ("y", Vec3::new(1.0, -1.0, 1.0)), ("z", Vec3::new(1.0, 1.0, -1.0))] {
        for merge in [false, true] {
            let (mut e, id) = labelled();
            let (at, facing) = label(&e, 0, 0);
            ok(&mut e, "mirror_object", json!({"object_id": id, "axis": axis, "merge": merge}));
            let (copy, normal) = if merge { label(&e, 0, 1) } else { label(&e, 1, 0) };
            assert!(copy.distance(at * flip) < 1e-4 && normal.distance(facing * flip) < 1e-4, "{axis} {merge}: {copy}");
            assert_eq!(e.scene.objects[0].textures.len(), 1 + usize::from(merge));
        }
    }
    // A label the mirror leaves in place is not doubled.
    let (mut e, id) = labelled();
    ok(&mut e, "set_texture", json!({"object_id": id, "clear": true}));
    ok(&mut e, "set_texture", json!({"object_id": id, "side": "front", "text": "A"}));
    ok(&mut e, "mirror_object", json!({"object_id": id, "axis": "x"}));
    assert_eq!(e.scene.objects[0].textures.len(), 1);
}

#[test]
fn mirroring_says_when_the_halves_do_not_fit() {
    let mirror = |at: f32| {
        let mut e = Editor::new();
        let id = e.scene.objects[0].id;
        ok(&mut e, "edit_mesh", json!({"object_id": id, "operation": "select_all"}));
        ok(&mut e, "edit_mesh", json!({"object_id": id, "operation": "translate_selected", "delta": [0, at, 0]}));
        ok(&mut e, "mirror_object", json!({"object_id": id, "axis": "y"}))
    };
    // The cube is 2 m wide: in the middle, standing on the plane, and part of the way through it.
    let (centred, standing, sunk) = (mirror(0.0), mirror(1.0), mirror(0.5));
    assert_eq!((&centred["faces"], &standing["faces"], &sunk["faces"]), (&json!(6), &json!(10), &json!(12)));
    assert!(centred["warnings"][0].as_str().unwrap().contains("already symmetric across local Y = 0"));
    assert_eq!(standing["warnings"], json!([]));
    assert!(sunk["warnings"][0].as_str().unwrap().contains("4 faces reach across local Y = 0"));
}

#[test]
fn labels_stay_on_scattered_and_joined_parts() {
    let (mut e, id) = labelled();
    ok(&mut e, "transform_object", json!({"object_id": id, "scale": [0.2, 0.4, -0.3], "rotation_deg": [0, 40, 0]}));
    let floor = ok(&mut e, "add_primitive", json!({"shape": "plane", "size": 9}))["object_id"].clone();
    let args = json!({"object_id": id, "target_object_id": floor, "count": 6, "merge": false, "scale_min": 0.5, "scale_max": 2});
    let separate = ok(&mut e, "scatter_object", args.clone());
    assert_eq!(separate["object_ids"].as_array().unwrap().len(), 6);
    (2..8).for_each(|idx| _ = label(&e, idx, 0));
    // The same places and shapes as one merged part.
    let mut merged_args = args;
    merged_args["merge"] = json!(true);
    let merged = ok(&mut e, "scatter_object", merged_args);
    assert!(merged["warnings"][0].as_str().unwrap().contains("texture layers"));
    let world = |idx: usize| {
        let part = &e.scene.objects[idx];
        let model = part.transform.matrix();
        part.mesh.positions.iter().map(|&p| model.transform_point3(p)).collect::<Vec<_>>()
    };
    let apart: Vec<Vec3> = (2..8).flat_map(world).collect();
    let together = world(8);
    assert_eq!(apart.len(), together.len());
    assert!(apart.iter().zip(&together).all(|(a, b)| a.distance(*b) < 1e-3));

    // Joined to another part, the label comes along.
    let (mut e, id) = labelled();
    let base = ok(&mut e, "add_primitive", json!({"shape": "cube", "size": 2, "position": [0, -5, 0], "rotation_deg": [0, 30, 0]}));
    let (at, facing) = label(&e, 0, 0);
    ok(&mut e, "boolean", json!({"object_id": base["object_id"], "tool_object_id": id, "operation": "union"}));
    let (joined, normal) = label(&e, 0, 0);
    assert!(joined.distance(at) < 1e-3 && normal.distance(facing) < 1e-3);
}

#[test]
fn copies_have_names_of_their_own() {
    let mut e = Editor::new();
    let id = e.scene.objects[0].id;
    ok(&mut e, "transform_object", json!({"object_id": id, "new_name": "Chair/Leg 1"}));
    for (tool, args) in [
        ("array_object", json!({"object_id": id, "count": 3})),
        ("array_object", json!({"object_id": id, "count": 2, "offset": [0, 0, 3]})),
        ("duplicate_object", json!({"object_id": id})),
        ("duplicate_object", json!({"object_id": id})),
        ("mirror_object", json!({"object_id": id, "merge": false})),
        ("mirror_object", json!({"object_id": id, "merge": false})),
        ("add_primitive", json!({"shape": "cube"})),
        ("add_primitive", json!({"shape": "cube"})),
    ] {
        ok(&mut e, tool, args);
    }
    let names: Vec<&str> = e.scene.objects.iter().map(|o| o.name.as_str()).collect();
    assert_eq!(names, [
        "Chair/Leg 1", "Chair/Leg 2", "Chair/Leg 3", "Chair/Leg 4", "Chair/Leg 1 Copy", "Chair/Leg 1 Copy 2",
        "Chair/Leg 1 (mirror)", "Chair/Leg 1 (mirror) 2", "Cube", "Cube 2",
    ]);
    // A copy of a copy counts on, and a name that was asked for is kept.
    ok(&mut e, "duplicate_object", json!({"name": "Chair/Leg 1 Copy"}));
    assert_eq!(e.scene.objects.last().unwrap().name, "Chair/Leg 1 Copy 3");
    assert_eq!(ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Cube"}))["name"], "Cube");
}

#[test]
fn merged_array_mirror_and_join_match_separate_copies() {
    let world = |obj: &crate::scene::SceneObject| {
        let model = obj.transform.matrix();
        obj.mesh.positions.iter().map(|&p| model.transform_point3(p)).collect::<Vec<_>>()
    };

    // Stretched, rotated part with painted faces and an active selection.
    let setup = || {
        let mut e = Editor::new();
        let id = e.scene.objects[0].id;
        ok(&mut e, "transform_object", json!({"object_id": id, "scale": [0.5, 2.0, 0.3], "rotation_deg": [0, 25, 0], "position": [1, 0, -2]}));
        ok(&mut e, "paint_faces", json!({"object_id": id, "faces": [0, 1], "color": [0.2, 0.6, 0.9]}));
        ok(&mut e, "select_faces", json!({"object_id": id, "mode": "indices", "faces": [2]}));
        (e, id)
    };

    let (mut separate, sid) = setup();
    let (mut merged, mid) = setup();
    let args = json!({"count": 5, "offset": [1.2, 0.3, 0.0], "rotation_deg": [0, 30, 10], "scale": 0.9});
    let mut s_args = args.clone();
    s_args["object_id"] = json!(sid);
    s_args["merge"] = json!(false);
    let mut m_args = args;
    m_args["object_id"] = json!(mid);
    m_args["merge"] = json!(true);
    ok(&mut separate, "array_object", s_args);
    ok(&mut merged, "array_object", m_args);

    let apart: Vec<Vec3> = separate.scene.objects.iter().flat_map(world).collect();
    let together = world(&merged.scene.objects[0]);
    assert_eq!(apart.len(), together.len());
    assert!(apart.iter().zip(&together).all(|(a, b)| a.distance(*b) < 1e-4));
    let apart_colors: Vec<[f32; 3]> = separate.scene.objects.iter().flat_map(|o| o.mesh.colors.iter().copied()).collect();
    assert_eq!(apart_colors, *merged.scene.objects[0].mesh.colors);
    assert_eq!(merged.scene.objects[0].mesh.selected_faces.iter().copied().collect::<Vec<_>>(), [2]);
    let report = crate::modeling_ops::check_mesh(&merged.scene.objects[0].mesh);
    assert!(report.watertight && !report.inside_out && report.inconsistent_edges == 0 && report.components == 5);

    // Merged mirror keeps copy-0 selection, colors, and outward winding.
    let mut e = Editor::new();
    let id = e.scene.objects[0].id;
    ok(&mut e, "edit_mesh", json!({"object_id": id, "operation": "select_all"}));
    ok(&mut e, "edit_mesh", json!({"object_id": id, "operation": "translate_selected", "delta": [3, 0, 0]}));
    ok(&mut e, "paint_faces", json!({"object_id": id, "faces": [0], "color": [0.9, 0.3, 0.2]}));
    ok(&mut e, "select_faces", json!({"object_id": id, "mode": "indices", "faces": [1]}));
    ok(&mut e, "mirror_object", json!({"object_id": id, "axis": "x", "merge": true}));
    let mirrored = &e.scene.objects[0].mesh;
    assert_eq!(mirrored.selected_faces.iter().copied().collect::<Vec<_>>(), [1]);
    let report = crate::modeling_ops::check_mesh(mirrored);
    assert!(report.watertight && !report.inside_out && report.inconsistent_edges == 0 && report.components == 2);

    // io::join tints each part by its colour and flips negatively scaled parts outward.
    let mut a = crate::scene::SceneObject::new_mesh(1, "A", crate::mesh::Mesh::cube(1.0), [0.8, 0.2, 0.1]);
    a.transform.translation = Vec3::new(-2.0, 0.0, 0.0);
    let mut b = crate::scene::SceneObject::new_mesh(2, "B", crate::mesh::Mesh::cube(1.0), [0.1, 0.4, 0.9]);
    b.transform.translation = Vec3::new(2.0, 0.0, 0.0);
    b.transform.scale = Vec3::new(-1.0, 1.0, 1.0);
    let joined = crate::io::join(&[a.clone(), b.clone()]);
    let report = crate::modeling_ops::check_mesh(&joined.mesh);
    assert!(report.watertight && !report.inside_out && report.inconsistent_edges == 0 && report.components == 2);
    let n = a.mesh.positions.len();
    assert!(joined.mesh.colors[..n].iter().all(|c| *c == [0.8, 0.2, 0.1]));
    assert!(joined.mesh.colors[n..].iter().all(|c| *c == [0.1, 0.4, 0.9]));
}

#[test]
fn agent_tool_colors_drafts_voxels_scatter_and_selectors() {
    let mut e = Editor::new();

    // 1. add_lathe and add_sweep must keep white vertex colors so obj.color is not squared.
    let lathe_id = ok(
        &mut e,
        "add_lathe",
        json!({"name": "Vase", "profile": [[0.4, 0.0], [0.5, 1.0]], "color": [0.8, 0.2, 0.0]}),
    )["object_id"]
        .as_u64()
        .unwrap();
    let sweep_id = ok(
        &mut e,
        "add_sweep",
        json!({"name": "Pipe", "path": [[0, 0, 0], [0, 1, 0]], "radius": 0.2, "color": [0.2, 0.6, 0.8]}),
    )["object_id"]
        .as_u64()
        .unwrap();
    for (id, expected) in [(lathe_id, [0.8, 0.2, 0.0]), (sweep_id, [0.2, 0.6, 0.8])] {
        let obj = e.scene.objects.iter().find(|o| o.id == id).unwrap();
        assert_eq!(obj.color, expected);
        assert!(obj.mesh.colors.iter().all(|c| *c == [1.0, 1.0, 1.0]));
    }

    // 2. get_scene_info excludes unsent drafts.
    let draft_id = e.scene.add_general_comment("Private draft").id;
    e.scene.comments.iter_mut().find(|c| c.id == draft_id).unwrap().draft = true;
    let info = ok(&mut e, "get_scene_info", json!({}));
    assert_eq!(info["unresolved_comments_count"], 0);

    // 3. get_feedback_state wakes on a user reply to an InProgress comment.
    let sent_id = e.scene.add_general_comment("Adjust vase").id;
    e.scene.set_comment_status(sent_id, crate::scene::CommentStatus::InProgress).unwrap();
    e.scene.comments.iter_mut().find(|c| c.id == sent_id).unwrap().answer("How tall?");
    let fb_waiting = ok(&mut e, "get_feedback_state", json!({}));
    assert_eq!(fb_waiting["open_comments"], 0);
    e.scene.add_reply(sent_id, "You", "Make it 2m tall").unwrap();
    let fb_replied = ok(&mut e, "get_feedback_state", json!({}));
    assert_eq!(fb_replied["open_comments"], 1);

    // 4. edit_mesh pure selection ops preserve voxel_grid on voxel parts.
    let voxel_id = ok(&mut e, "add_primitive", json!({"shape": "voxel_sphere", "name": "Clay"}))["object_id"]
        .as_u64()
        .unwrap();
    assert!(e.scene.objects.iter().find(|o| o.id == voxel_id).unwrap().voxel_grid.is_some());
    ok(&mut e, "edit_mesh", json!({"object_id": voxel_id, "operation": "invert_selection"}));
    ok(&mut e, "edit_mesh", json!({"object_id": voxel_id, "operation": "grow_selection"}));
    ok(&mut e, "edit_mesh", json!({"object_id": voxel_id, "operation": "shrink_selection"}));
    assert!(
        e.scene.objects.iter().find(|o| o.id == voxel_id).unwrap().voxel_grid.is_some(),
        "pure selection ops must not destroy voxel_grid"
    );

    // 5. scatter_object called by source `name` creates "<name> Scatter" without duplicate names.
    let pebble_id = ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Pebble", "size": 0.1}))["object_id"]
        .as_u64()
        .unwrap();
    let ground_id = ok(&mut e, "add_primitive", json!({"shape": "plane", "name": "Ground", "size": 4.0}))["object_id"]
        .as_u64()
        .unwrap();
    let scattered = ok(
        &mut e,
        "scatter_object",
        json!({"name": "Pebble", "target_object_id": ground_id, "count": 4}),
    );
    let scatter_id = scattered["object_ids"][0].as_u64().unwrap();
    let scatter_name = &e.scene.objects.iter().find(|o| o.id == scatter_id).unwrap().name;
    assert_eq!(scatter_name, "Pebble Scatter");
    // Follow-up lookup by original name must stay unambiguous.
    assert!(e.call("set_material", json!({"name": "Pebble", "color": [0.4, 0.4, 0.4]})).ok);
    assert_ne!(pebble_id, scatter_id);

    // 6. check_mesh checks a specifically named hidden part instead of returning 0 parts.
    e.scene.objects.iter_mut().find(|o| o.id == pebble_id).unwrap().visible = false;
    let check = ok(&mut e, "check_mesh", json!({"object_id": pebble_id}));
    assert_eq!(check["parts"].as_array().unwrap().len(), 1);

    // 7. export_model rejects empty object_ids and lone all: false.
    assert!(!e.call("export_model", json!({"path": "/tmp/should_not_exist.glb", "object_ids": []})).ok);
    assert!(!e.call("export_model", json!({"path": "/tmp/should_not_exist.glb", "all": false})).ok);

    // 8. texture_and_bake is treated as a geometry tool (refused while a revision awaits review).
    assert!(crate::ipc::is_geometry_tool("texture_and_bake"));
}

/// Arrays the part in the scene and returns its mesh with what the tool said.
fn arrayed(e: &mut Editor, args: Value) -> (crate::mesh::Mesh, Value) {
    let id = e.scene.objects[0].id;
    let mut call = json!({"object_id": id, "merge": true});
    call.as_object_mut().unwrap().extend(args.as_object().unwrap().clone());
    let said = ok(e, "array_object", call);
    (e.scene.objects[0].mesh.clone(), said)
}

fn solid(mesh: &crate::mesh::Mesh, volume: f32) {
    let report = crate::modeling_ops::check_mesh(mesh);
    assert!(report.watertight && report.inconsistent_edges == 0 && report.components == 1, "{report:?}");
    assert!((report.signed_volume / volume - 1.0).abs() < 1e-3, "{} instead of {volume}", report.signed_volume);
}

#[test]
fn copies_that_touch_become_one_solid() {
    let cube = |size: f32| {
        let mut e = Editor::new();
        e.scene.objects.truncate(1);
        e.scene.objects[0].mesh = crate::mesh::Mesh::cube(size);
        e
    };
    // A row, and that row again as a floor, from 1 cm to 100 m and also on a stretched, turned part.
    for size in [0.01, 1.0, 100.0] {
        for stretch in [1.0, 3.0] {
            let mut e = cube(size);
            let id = e.scene.objects[0].id;
            ok(&mut e, "transform_object", json!({"object_id": id, "scale": [stretch, 1, 1], "rotation_deg": [10, 40, 5], "position": [2, 1, 0]}));
            let (row, said) = arrayed(&mut e, json!({"count": 5, "offset": [size * stretch, 0, 0]}));
            assert_eq!((row.faces.len(), &said["inner_walls_removed"]), (5 * 6 - 8, &json!(8)));
            solid(&row, 5.0 * size.powi(3));
            let (floor, _) = arrayed(&mut e, json!({"count": 3, "offset": [0, 0, size]}));
            assert_eq!(floor.faces.len(), 2 * 15 + 2 * 5 + 2 * 3);
            solid(&floor, 15.0 * size.powi(3));
        }
    }
    // Slices of a ring close it, the last one against the first.
    let mut e = cube(1.0);
    let slice = json!({"profile": [[0.5, 0], [1, 0], [1, 1], [0.5, 1], [0.5, 0]], "segments": 8, "angle_deg": 30});
    let made = ok(&mut e, "add_lathe", slice)["object_id"].as_u64().unwrap();
    e.scene.objects.retain(|o| o.id == made);
    let one = crate::modeling::signed_volume(&e.scene.objects[0].mesh);
    let (ring, _) = arrayed(&mut e, json!({"count": 12, "offset": [0, 0, 0], "rotation_deg": [0, 30, 0]}));
    solid(&ring, 12.0 * one);

    // Colours and the selection of the first copy stay on their faces. Its wall is face `gone`.
    let mut e = cube(1.0);
    let id = e.scene.objects[0].id;
    let facing = |mesh: &crate::mesh::Mesh, n: Vec3| (0..mesh.faces.len()).find(|&f| mesh.face_normal(f).dot(n) > 0.9).unwrap();
    let (gone, top) = (facing(&e.scene.objects[0].mesh, Vec3::X), facing(&e.scene.objects[0].mesh, Vec3::Y));
    ok(&mut e, "paint_faces", json!({"object_id": id, "faces": [top], "color": [0.2, 0.6, 0.9]}));
    ok(&mut e, "select_faces", json!({"object_id": id, "mode": "indices", "faces": [gone, top]}));
    let paint = e.scene.objects[0].mesh.colors[e.scene.objects[0].mesh.faces[top][0]];
    let (row, _) = arrayed(&mut e, json!({"count": 2, "offset": [1, 0, 0]}));
    let selected: Vec<usize> = row.selected_faces.iter().copied().collect();
    assert_eq!(selected.len(), 1);
    assert!(row.face_normal(selected[0]).y > 0.9 && row.face_center(selected[0]).x < 0.5);
    let painted = (0..row.faces.len()).filter(|&f| row.faces[f].iter().all(|&v| row.colors[v] == paint));
    assert!(painted.clone().all(|f| row.face_normal(f).y > 0.9) && painted.count() == 2);
}

#[test]
fn copies_that_do_not_close_a_solid_keep_every_face() {
    use crate::mesh::Mesh;
    let count = |mesh: Mesh, args: Value| {
        let mut e = Editor::new();
        e.scene.objects.truncate(1);
        let faces = mesh.faces.len();
        e.scene.objects[0].mesh = mesh;
        let (joined, said) = arrayed(&mut e, args);
        assert!(said["inner_walls_removed"].is_null(), "{said}");
        assert_eq!(joined.faces.len(), 2 * faces);
    };
    // A gap, half a wall against half a wall, one copy inside the other, and one in the same place.
    count(Mesh::cube(1.0), json!({"count": 2, "offset": [1.001, 0, 0]}));
    count(Mesh::cube(1.0), json!({"count": 2, "offset": [1, 0.5, 0]}));
    count(Mesh::cube(1.0), json!({"count": 2, "offset": [0, 0, 0], "scale": 0.5}));
    count(Mesh::cube(1.0), json!({"count": 2, "offset": [0, 0, 0], "rotation_deg": [0, 90, 0]}));
    // A sheet turned over onto itself has two sides.
    count(Mesh::plane(1.0, 2), json!({"count": 2, "offset": [0, 0, 0], "rotation_deg": [180, 0, 0]}));
}

#[test]
#[ignore = "measurement"]
fn merged_copy_cost() {
    use crate::mesh::Mesh;
    use crate::scene::SceneObject;
    let time = |label: &str, work: &mut dyn FnMut()| {
        let start = std::time::Instant::now();
        work();
        println!("{label}: {:?}", start.elapsed());
    };

    {
        let mut e = Editor::new();
        let id = ok(&mut e, "add_primitive", json!({"shape": "sphere", "subdivisions": 32}))["object_id"].clone();
        time("array 128x merged (2048-face sphere)", &mut || {
            ok(&mut e, "array_object", json!({"object_id": id, "count": 128, "offset": [3, 0, 0], "rotation_deg": [0, 5, 0], "merge": true}));
        });
    }

    {
        let mut e = Editor::new();
        let id = ok(&mut e, "add_primitive", json!({"shape": "cube", "size": 1}))["object_id"].clone();
        for _ in 0..5 {
            ok(&mut e, "edit_mesh", json!({"object_id": id, "operation": "subdivide"}));
        }
        time("array 128x merged, touching (6144-face box)", &mut || {
            ok(&mut e, "array_object", json!({"object_id": id, "count": 128, "offset": [1, 0, 0], "merge": true}));
        });
    }

    {
        let mut e = Editor::new();
        let floor = ok(&mut e, "add_primitive", json!({"shape": "plane", "size": 50}))["object_id"].clone();
        let ball = ok(&mut e, "add_primitive", json!({"shape": "sphere", "subdivisions": 12}))["object_id"].clone();
        time("scatter 2000x merged (288-face sphere)", &mut || {
            ok(&mut e, "scatter_object", json!({"object_id": ball, "target_object_id": floor, "count": 2000, "merge": true}));
        });
    }

    let parts: Vec<SceneObject> = (0..300)
        .map(|i| {
            let mut o = SceneObject::new_mesh(i as u64 + 1, format!("P{i}"), Mesh::sphere(0.5, 16, 12), [0.7, 0.5, 0.4]);
            o.transform.translation = Vec3::new(i as f32, 0.0, 0.0);
            o
        })
        .collect();
    time("io::join 300 parts (192 faces each)", &mut || {
        let joined = crate::io::join(&parts);
        assert_eq!(joined.mesh.faces.len(), 300 * 192);
    });
}
