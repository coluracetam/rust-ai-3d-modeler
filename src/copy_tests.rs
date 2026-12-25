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
