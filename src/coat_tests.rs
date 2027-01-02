//! Colours baked by `set_material`: edge wear, gradients and coats.
use crate::comment_loop_tests::Editor;
use crate::mesh::Mesh;
use crate::scene::SceneObject;
use glam::Vec3;
use serde_json::{Value, json};

const ROCK: [f32; 3] = [0.15, 0.2, 0.3];

/// A rock-coloured part, tipped onto its side, after `set_material` with `args`.
fn painted(mesh: Mesh, args: Value) -> SceneObject {
    let mut e = Editor::new();
    let part = &mut e.scene.objects[0];
    part.mesh = mesh;
    part.color = ROCK;
    part.transform.rotation_deg.x = 90.0;
    part.transform.scale = Vec3::new(1.0, 3.0, 1.0);
    let r = e.call("set_material", args);
    assert!(r.ok, "{}", r.message);
    e.scene.objects.remove(0)
}

/// The colour each vertex shows.
fn shown(part: &SceneObject) -> Vec<Vec3> {
    part.mesh.colors.iter().map(|c| Vec3::from(*c) * Vec3::from(part.color)).collect()
}

/// A box with points inside its faces.
fn fine_box() -> Mesh {
    let mut mesh = Mesh::cube(1.0);
    (0..3).for_each(|_| assert!(mesh.subdivide_or_loop_cut()));
    mesh.recalculate_normals();
    mesh
}

#[test]
fn a_coat_covers_what_faces_up_and_nothing_else() {
    let snow = Vec3::new(1.0, 1.0, 0.9);
    for mesh in [Mesh::cube(1.0), fine_box()] {
        let faces = mesh.faces.len();
        let part = painted(mesh, json!({"top_coat_color": snow.to_array(), "top_coat_strength": 1.0}));
        let colors = shown(&part);
        let normal_matrix = part.transform.matrix().inverse().transpose();
        let up = |f: usize| normal_matrix.transform_vector3(part.mesh.face_normal(f)).normalize().y;
        assert_eq!((0..faces).filter(|&f| up(f) > 0.99).count(), faces / 6);
        for f in 0..faces {
            let expected = if up(f) > 0.99 { snow } else { ROCK.into() };
            for &v in &part.mesh.faces[f] {
                assert!(colors[v].distance(expected) < 1e-3, "facing {}: {}", up(f), colors[v]);
            }
        }
        assert!(crate::modeling_ops::check_mesh(&part.mesh).watertight);
    }
}

#[test]
fn a_gradient_runs_upwards_and_keeps_the_end_without_a_colour() {
    let (red, blue) = (Vec3::new(0.9, 0.1, 0.1), Vec3::new(0.1, 0.2, 0.9));
    for (args, bottom, top) in [
        (json!({"bottom_color": red.to_array(), "top_color": blue.to_array(), "gradient_blend": 1.0}), red, blue),
        (json!({"top_color": blue.to_array(), "gradient_blend": 1.0}), ROCK.into(), blue),
        (json!({"bottom_color": red.to_array(), "gradient_blend": 1.0}), red, ROCK.into()),
    ] {
        let part = painted(fine_box(), args.clone());
        for (p, shown) in part.mesh.positions.iter().zip(shown(&part)) {
            // The box is 1 m high as it lies there.
            let height = part.transform.matrix().transform_point3(*p).y + 0.5;
            assert!(shown.distance(bottom.lerp(top, height)) < 1e-3, "{args} at {height}: {shown}");
        }
    }
}

#[test]
fn edge_wear_shows_on_hard_edges() {
    let wear = |mesh: Mesh, extra: &Value| {
        let mut args = json!({"bake_ao": true, "ao_strength": 0.0});
        args.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let part = painted(mesh, args);
        part.mesh.positions.iter().map(|p| p.abs()).zip(part.mesh.colors.iter().map(|c| c[0])).collect::<Vec<_>>()
    };
    // Painted sides have vertices of their own, which must not hide the edges between them.
    let mut two_tone = fine_box();
    let half = (0..two_tone.faces.len() / 2).collect();
    crate::modeling_ops::paint_faces(&mut two_tone, &half, [1.0; 3], 1.0);
    assert!(two_tone.positions.len() > fine_box().positions.len());
    for mesh in [fine_box(), two_tone] {
        for extra in [json!({}), json!({"wear_color": [1.32, 1.28, 1.22]})] {
            for (p, light) in wear(mesh.clone(), &extra) {
                let on_edge = p.to_array().iter().filter(|v| **v > 0.499).count() >= 2;
                assert!(if on_edge { light > 1.05 } else { (light - 1.0).abs() < 1e-3 }, "{p}: {light}");
            }
        }
    }
    // Only corners: there is nothing for the edges to stand out from.
    assert!(wear(Mesh::cube(1.0), &json!({})).iter().all(|(_, light)| (light - 1.0).abs() < 1e-3));
}

#[test]
fn hollows_and_undersides_are_darker() {
    // An L-shaped step, whose inner corner is a hollow.
    let profile = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.0], [1.0, 2.0], [0.0, 2.0]];
    let mut e = Editor::new();
    e.scene.objects.clear();
    assert!(e.call("add_extrude", json!({"profile": profile, "height": 1.0, "segments": 2, "color": [1, 1, 1]})).ok);
    assert!(e.call("set_material", json!({"bake_ao": true, "wear_strength": 0.0})).ok);
    let mesh = &e.scene.objects[0].mesh;
    let middle = (mesh.bounds().0.y + mesh.bounds().1.y) * 0.5;
    let light = |x: f32, z: f32| {
        let at = |p: &Vec3| (p.y - middle).abs() < 1e-3 && (p.x - x).abs() < 1e-3 && (p.z.abs() - z).abs() < 1e-3;
        let found: Vec<f32> = (0..mesh.positions.len()).filter(|&v| at(&mesh.positions[v])).map(|v| mesh.colors[v][0]).collect();
        assert!(!found.is_empty(), "no corner at {x} {z}");
        found.iter().sum::<f32>() / found.len() as f32
    };
    assert!(light(1.0, 1.0) < light(2.0, 1.0) - 0.05, "{} {}", light(1.0, 1.0), light(2.0, 1.0));
}
