//! A part stretched into shape by its scale is edited and measured like one modelled at that size.
use crate::comment_loop_tests::Editor;
use glam::{Mat4, Vec3};
use serde_json::{Value, json};

const BOARD: Vec3 = Vec3::new(0.6, 3.0, 0.2);

fn ok(e: &mut Editor, tool: &str, args: Value) -> Value {
    let r = e.call(tool, args);
    assert!(r.ok, "{tool}: {}", r.message);
    r.data
}

/// A board of 0.6 x 3 x 0.2 m whose mesh is `scale` times smaller than that, tilted and moved.
fn board(e: &mut Editor, scale: Vec3) -> u64 {
    let half = BOARD / scale * 0.5;
    let profile = [[-half.x, -half.z], [half.x, -half.z], [half.x, half.z], [-half.x, half.z]];
    let args = json!({"profile": profile, "height": BOARD.y / scale.y, "segments": 12});
    let id = ok(e, "add_extrude", args)["object_id"].as_u64().unwrap();
    let place = json!({
        "object_id": id, "position": [1, 2, 3], "rotation_deg": [20, 30, 40], "scale": scale.to_array(),
    });
    ok(e, "transform_object", place);
    id
}

/// The corners of every part in the scene, in world space.
fn corners(e: &Editor) -> Vec<Vec3> {
    let of = |o: &crate::scene::SceneObject| {
        let m: Mat4 = o.transform.matrix();
        o.mesh.faces.iter().flatten().map(|&v| m.transform_point3(o.mesh.positions[v])).collect::<Vec<_>>()
    };
    e.scene.objects.iter().flat_map(of).collect()
}

/// How far a corner in `a` is from the closest one in `b`, at most.
fn apart(a: &[Vec3], b: &[Vec3]) -> f32 {
    let closest = |p: &Vec3| b.iter().map(|q| p.distance(*q)).fold(f32::MAX, f32::min);
    a.iter().map(closest).fold(0.0, f32::max)
}

#[test]
fn stretched_parts_are_edited_like_parts_of_that_size() {
    let side = json!({"mode": "normal", "normal": [1, 0, 0], "min_dot": 0.9, "space": "local"});
    let edits = [
        ("array_object", json!({"count": 4, "rotation_deg": [0, 0, 40], "offset": [0.5, 0, 0], "scale": 0.9})),
        ("array_object", json!({"count": 4, "rotation_deg": [0, 25, 40], "offset": [0.5, 0, 1], "merge": true})),
        ("deform_object", json!({"mode": "bend", "angle_deg": 90, "toward": "x", "selected_only": false})),
        ("deform_object", json!({"mode": "twist", "angle_deg": 90, "selected_only": false})),
        ("deform_object", json!({"mode": "taper", "factor": 0.5, "selected_only": false})),
        ("edit_mesh", json!({"operation": "extrude", "distance": 0.2})),
        ("edit_mesh", json!({"operation": "inset", "depth": -0.05})),
        ("edit_mesh", json!({"operation": "bevel", "width": 0.03})),
        ("edit_mesh", json!({"operation": "translate_selected", "delta": [0.1, 0.2, 0.3]})),
        ("edit_mesh", json!({"operation": "rotate_selected", "rotation_deg": [0, 30, 0]})),
        ("edit_mesh", json!({"operation": "weld", "tolerance": 0.22})),
    ];
    for (tool, args) in edits {
        let after = |scale: Vec3| {
            let mut e = Editor::new();
            e.scene.objects.clear();
            let id = board(&mut e, scale);
            let mut pick = side.clone();
            pick["object_id"] = json!(id);
            ok(&mut e, "select_faces", pick);
            let before = corners(&e);
            ok(&mut e, tool, args.clone());
            let after = corners(&e);
            assert_ne!(before, after, "{tool} {args} did nothing");
            let faces = json!({"object_id": id, "scope": "object", "max_faces": 0});
            let area = ok(&mut e, "query_geometry", faces)["total_area"].as_f64().unwrap();
            let check = ok(&mut e, "check_mesh", json!({"object_id": id}));
            (after, area, check["parts"][0]["signed_volume"].as_f64().unwrap())
        };
        let (real, area, volume) = after(Vec3::ONE);
        for scale in [BOARD, Vec3::splat(0.1), Vec3::new(-0.6, 3.0, 0.2)] {
            // Turning goes the other way round in a mirrored part, so only sizes can be compared.
            let mirrored = scale.x < 0.0;
            let (stretched, stretched_area, stretched_volume) = after(scale);
            assert_eq!(stretched.len(), real.len(), "{tool} {args} at {scale}");
            let gap = apart(&real, &stretched).max(apart(&stretched, &real));
            assert!(mirrored || gap < 1e-3, "{tool} {args} at {scale}: {gap} m apart");
            assert!((area - stretched_area).abs() < 1e-3 * area, "{tool} {args} at {scale}: {area} {stretched_area}");
            assert!((volume - stretched_volume).abs() < 1e-3, "{tool} {args} at {scale}: {volume} {stretched_volume}");
        }
    }
}

#[test]
fn faces_are_found_by_the_direction_they_really_face() {
    let mut e = Editor::new();
    e.scene.objects.clear();
    let ball = ok(&mut e, "add_primitive", json!({"shape": "sphere", "size": 1}))["object_id"].clone();
    let flat = json!({"object_id": ball, "scale": [4, 0.5, 4], "rotation_deg": [0, 0, 30]});
    ok(&mut e, "transform_object", flat);
    ok(&mut e, "select_faces", json!({"object_id": ball, "mode": "normal", "normal": [0, 1, 0], "min_dot": 0.7}));
    let picked = e.scene.objects[0].mesh.selected_faces.clone();
    let found = ok(&mut e, "query_geometry", json!({"object_id": ball, "scope": "object", "max_faces": 2000}));
    for face in found["faces"].as_array().unwrap() {
        let (index, up) = (face["index"].as_u64().unwrap() as usize, face["normal"][1].as_f64().unwrap());
        assert!((up - 0.7).abs() < 1e-3 || picked.contains(&index) == (up > 0.7), "face {index} faces {up}");
    }
}
