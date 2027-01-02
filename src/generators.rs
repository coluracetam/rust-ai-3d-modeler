//! Turns the arguments of `add_primitive`, `add_mesh`, `add_extrude`, `add_lathe`, `add_sweep`, `add_loft` and `add_sdf_mesh` into a mesh.
use crate::curves::{self, CurveMode};
use crate::ipc::parse_color;
use crate::mesh::Mesh;
use crate::modeling;
use crate::modeling_ops as ops;
use glam::{Vec2, Vec3};
use serde_json::Value;

fn number(args: &Value, key: &str, default: f32) -> f32 {
    args[key].as_f64().map_or(default, |v| v as f32)
}

fn count(args: &Value, key: &str, default: usize) -> usize {
    args[key].as_u64().map_or(default, |v| v as usize)
}

/// A list of points of `N` numbers each. A point with fewer is an error, not a point less.
fn points<const N: usize>(key: &str, value: &Value) -> Result<Vec<[f32; N]>, String> {
    let list = value.as_array().ok_or_else(|| format!("`{key}` must be a list of points"))?;
    let point = |p: &Value| {
        let p = p.as_array()?;
        let mut out = [0.0; N];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = p.get(i)?.as_f64()? as f32;
        }
        Some(out)
    };
    let read = |(i, p): (usize, &Value)| point(p).ok_or_else(|| format!("`{key}[{i}]` must be {N} numbers, got {p}"));
    list.iter().enumerate().map(read).collect()
}

fn points2(key: &str, value: &Value) -> Result<Vec<Vec2>, String> {
    Ok(points::<2>(key, value)?.into_iter().map(Vec2::from).collect())
}

fn points3(key: &str, value: &Value) -> Result<Vec<Vec3>, String> {
    Ok(points::<3>(key, value)?.into_iter().map(Vec3::from).collect())
}

/// The one of `keys` that is given, when there is exactly one.
fn only_one<'a>(tool: &str, args: &Value, keys: &[&'a str], needed: bool) -> Result<Option<&'a str>, String> {
    let given: Vec<&str> = keys.iter().copied().filter(|key| !args[key].is_null()).collect();
    let names = |keys: &[&str]| keys.iter().map(|key| format!("`{key}`")).collect::<Vec<_>>();
    match given[..] {
        [] if needed => Err(format!("{tool} needs one of {}", names(keys).join(", "))),
        [] => Ok(None),
        [key] => Ok(Some(key)),
        _ => Err(format!("Pass only one of {}", names(&given).join(" and "))),
    }
}

/// A closed outline: a parametric shape, path commands or a list of points.
fn outline(args: &Value, key: &str, curve: CurveMode, steps: usize) -> Result<Vec<Vec2>, String> {
    match key {
        "profile_shape" => curves::sample_2d_shape(&args[key]),
        "profile_commands" => curves::sample_path_commands_2d(&args[key], steps),
        _ => curves::sample_curve_2d(&points2(key, &args[key])?, curve, steps, true),
    }
}

pub fn primitive(args: &Value) -> Result<Mesh, String> {
    let size = number(args, "size", 1.8);
    let radius = number(args, "radius", size * 0.55);
    let steps = count(args, "subdivisions", 16);
    Ok(match args["shape"].as_str().unwrap_or("cube").to_lowercase().as_str() {
        "cube" | "box" => Mesh::cube(size),
        "sphere" | "uv_sphere" => Mesh::sphere(radius, steps.max(8), (steps * 2).max(12)),
        "cylinder" => Mesh::cylinder(radius, number(args, "height", 2.0), steps.max(8)),
        "plane" | "grid" => Mesh::plane(size, steps.max(1)),
        "torus" => Mesh::torus(radius, number(args, "minor_radius", radius * 0.35), steps.max(12), (steps / 2).max(8)),
        other => {
            return Err(format!(
                "Unknown primitive shape '{other}'. Supported: cube, sphere, cylinder, plane, torus, voxel_sphere"
            ));
        }
    })
}

/// The mesh of `add_mesh`, what there is to say about it, and whether it was turned inside out.
pub fn polygons(args: &Value) -> Result<(Mesh, ops::MeshReport, bool), String> {
    let positions = points3("vertices", &args["vertices"])?;
    if positions.len() < 3 || positions.iter().any(|p| !p.is_finite()) {
        return Err("vertices needs at least 3 finite [x, y, z] entries".into());
    }
    if positions.len() > 2_000_000 {
        return Err("too many vertices (limit 2,000,000)".into());
    }
    let mut faces: Vec<Vec<usize>> = Vec::new();
    for (i, f) in args["faces"].as_array().map(|a| a.as_slice()).unwrap_or(&[]).iter().enumerate() {
        let Some(list) = f.as_array() else {
            return Err(format!("faces[{i}] must be a list of vertex indices"));
        };
        let face: Vec<usize> = list.iter().filter_map(|v| v.as_u64()).map(|v| v as usize).collect();
        if face.len() != list.len() || face.len() < 3 {
            return Err(format!("faces[{i}] needs at least 3 non-negative integer indices"));
        }
        if let Some(bad) = face.iter().find(|&&v| v >= positions.len()) {
            return Err(format!(
                "faces[{i}] uses vertex {bad}, but there are only {} vertices (indices start at 0)",
                positions.len()
            ));
        }
        faces.push(face);
    }
    if faces.is_empty() {
        return Err("faces must list at least one polygon".into());
    }
    let mut mesh = Mesh::new(positions, faces);
    if let Some(cols) = args.get("vertex_colors").and_then(|v| v.as_array()) {
        if cols.len() != mesh.positions.len() {
            return Err("vertex_colors must have one [r, g, b] per vertex".into());
        }
        mesh.colors = cols.iter().map(|c| parse_color(c, [1.0; 3])).collect();
    }
    let report = ops::check_mesh(&mesh);
    let winding_fixed = report.inside_out && args["fix_winding"].as_bool().unwrap_or(true);
    if winding_fixed {
        for f in &mut mesh.faces {
            f.reverse();
        }
    }
    mesh.recalculate_normals();
    Ok((mesh, report, winding_fixed))
}

pub fn extrude(args: &Value) -> Result<Mesh, String> {
    let curve = CurveMode::parse(args["curve"].as_str())?;
    let steps = count(args, "curve_steps", 8);
    let sources = ["profile", "profile_shape", "profile_commands"];
    let source = only_one("add_extrude", args, &sources, true)?.unwrap_or("profile");
    let outer = outline(args, source, curve, steps)?;
    let hole = |(i, hole): (usize, &Value)| {
        let hole = if hole.is_object() {
            curves::sample_2d_shape(hole)
        } else {
            curves::sample_curve_2d(&points2(&format!("holes[{i}]"), hole)?, curve, steps, true)
        };
        hole.map_err(|e| format!("Hole {}: {e}", i + 1))
    };
    let holes = args["holes"].as_array().into_iter().flatten().enumerate().map(hole).collect::<Result<Vec<_>, _>>()?;
    let twist = number(args, "twist_deg", 0.0);
    ops::extrude_with_holes(
        &outer,
        &holes,
        number(args, "height", 1.0),
        number(args, "top_scale", 1.0),
        twist,
        count(args, "segments", if twist.abs() > 1e-3 { 16 } else { 1 }),
        args["cap"].as_bool().unwrap_or(true),
        number(args, "bevel_size", 0.0),
        count(args, "bevel_segments", 1),
        [1.0; 3],
    )
}

pub fn lathe(args: &Value) -> Result<Mesh, String> {
    let steps = count(args, "curve_steps", 8);
    let profile = match only_one("add_lathe", args, &["profile", "profile_commands"], true)? {
        Some("profile_commands") => curves::sample_path_commands_2d(&args["profile_commands"], steps)?,
        _ => {
            let given = points2("profile", &args["profile"])?;
            let curve = CurveMode::parse(args["curve"].as_str())?;
            let ring = given.len() > 3 && given[0].distance(given[given.len() - 1]) < 1e-6;
            let mut curved = if ring && curve == CurveMode::CatmullRom {
                let mut around = curves::sample_curve_2d(&given[..given.len() - 1], curve, steps, true)?;
                around.extend(around.first().copied());
                around
            } else {
                curves::sample_curve_2d(&given, curve, steps, false)?
            };
            // A smooth curve through points near the axis can swing a little past it.
            if given.iter().all(|p| p.x >= -1e-6) {
                curved.iter_mut().for_each(|p| p.x = p.x.max(0.0));
            }
            curved
        }
    };
    modeling::lathe(
        &profile,
        count(args, "segments", 32),
        number(args, "angle_deg", 360.0),
        args["cap"].as_bool().unwrap_or(true),
        [1.0; 3],
    )
}

pub fn sweep(args: &Value) -> Result<Mesh, String> {
    let steps = count(args, "curve_steps", 8);
    let closed = args["closed"].as_bool().unwrap_or(false);
    let curve = CurveMode::parse(args["curve"].as_str())?;
    let path = curves::sample_curve_3d(&points3("path", &args["path"])?, curve, steps, closed)?;
    let sources = ["profile", "profile_shape", "profile_commands"];
    let section = match only_one("add_sweep", args, &sources, false)? {
        Some(source) => outline(args, source, CurveMode::parse(args["profile_curve"].as_str())?, steps)?,
        None => modeling::circle_section(number(args, "radius", 0.1), count(args, "sides", 12)),
    };
    let scales = match &args["scale_curve"] {
        Value::Null => Vec::new(),
        list => points::<2>("scale_curve", list)?.into_iter().map(|[t, scale]| (t, scale)).collect(),
    };
    modeling::sweep_scaled(
        &path,
        &section,
        closed,
        args["cap"].as_bool().unwrap_or(true),
        number(args, "twist_deg", 0.0),
        number(args, "end_scale", 1.0),
        &scales,
        [1.0; 3],
    )
}

pub fn sdf(args: &Value) -> Result<Mesh, String> {
    crate::sdf::build(args).map(|built| built.mesh)
}

pub fn loft(args: &Value) -> Result<Mesh, String> {
    let curve = CurveMode::parse(args["curve"].as_str())?;
    let steps = count(args, "curve_steps", 6);
    let rings = args["sections"].as_array().into_iter().flatten().enumerate();
    let mut sections = rings
        .map(|(i, ring)| curves::sample_curve_3d(&points3(&format!("sections[{i}]"), ring)?, curve, steps, true))
        .collect::<Result<Vec<_>, _>>()?;
    let most = sections.iter().map(Vec::len).max().unwrap_or(0);
    let uneven = sections.iter().any(|s| s.len() != most);
    let wanted = args["resample_points"].as_u64().map(|n| n as usize);
    if let Some(target) = wanted.or(uneven.then_some(most)) {
        for section in &mut sections {
            *section = curves::resample_closed_ring_3d(section, target)?;
        }
    }
    ops::loft(
        &sections,
        args["cap"].as_bool().unwrap_or(true),
        args["closed"].as_bool().unwrap_or(false),
        [1.0; 3],
    )
}

#[cfg(test)]
mod tests {
    use crate::comment_loop_tests::Editor;
    use crate::mesh::Mesh;
    use crate::modeling_ops::check_mesh;
    use serde_json::{Value, json};
    use std::f32::consts::PI;

    fn solid(mesh: Mesh, what: &str) -> f32 {
        let report = check_mesh(&mesh);
        assert!(report.watertight && !report.inside_out && report.inconsistent_edges == 0, "{what}: {report:?}");
        report.signed_volume
    }

    fn close(a: f32, b: f32, what: &str) {
        assert!((a - b).abs() < 2e-3 * b.abs().max(0.1), "{what}: {a} instead of {b}");
    }

    #[test]
    fn walls_with_openings_have_the_volume_they_should() {
        let wall = json!({
            "profile": [[0, 0], [4, 0], [4, 3], [0, 3]], "height": 0.2,
            "holes": [
                {"type": "arch", "center": [1, 0.5], "width": 1, "height": 1.5, "arch_height": 0.5, "segments": 64},
                [[2.5, 1], [3.5, 1], [3.5, 2], [2.5, 2]]
            ]
        });
        let arch = 1.0 + PI * 0.5 * 0.5 * 0.5;
        close(solid(super::extrude(&wall).unwrap(), "wall"), (12.0 - arch - 1.0) * 0.2, "wall");

        let commands = json!([
            {"cmd": "move", "to": [0, 0]}, {"cmd": "line", "to": [2, 0]}, {"cmd": "line", "to": [2, 1]},
            {"cmd": "arc", "center": [1, 1], "radius": 1, "start_deg": 0, "end_deg": 180, "steps": 64},
            {"cmd": "line", "to": [0, 0]}
        ]);
        let window = super::extrude(&json!({"profile_commands": commands, "height": 1})).unwrap();
        close(solid(window, "commands"), 2.0 + PI * 0.5, "commands");
    }

    #[test]
    fn smooth_profiles_and_paths_stay_closed() {
        // The curve would swing past the axis between the first two points.
        let vase = json!({"profile": [[0, 0], [0.02, 0], [0.6, 0.1], [0.3, 0.8], [0, 1]], "curve": "catmull_rom"});
        let vase = super::lathe(&vase).unwrap();
        assert!(vase.positions.iter().all(|p| p.x.hypot(p.z) < 1.0));
        solid(vase, "vase");
        let tyre = json!({"profile": [[1, 0], [1.3, 0.3], [1, 0.6], [0.7, 0.3], [1, 0]], "curve": "catmull_rom"});
        solid(super::lathe(&tyre).unwrap(), "tyre");
        let star = json!({"type": "star", "outer_radius": 0.2, "inner_radius": 0.08});
        let cable = json!({"path": [[0, 0, 0], [0, 1, 0], [1, 2, 0], [2, 2, 1]], "curve": "catmull_rom", "profile_shape": star});
        solid(super::sweep(&cable).unwrap(), "cable");
        let ring = json!({"path": [[1, 0, 0], [0, 0, 1], [-1, 0, 0], [0, 0, -1]], "curve": "catmull_rom", "closed": true});
        solid(super::sweep(&ring).unwrap(), "ring");
        let uneven = json!({"sections": [[[-1, 0, -1], [1, 0, -1], [1, 0, 1], [-1, 0, 1]], [[0.8, 1, 0], [0.4, 1, 0.7], [-0.4, 1, 0.7], [-0.8, 1, 0], [-0.4, 1, -0.7], [0.4, 1, -0.7]]]});
        solid(super::loft(&uneven).unwrap(), "loft");
    }

    #[test]
    fn the_scale_curve_holds_at_its_shares_of_the_path() {
        // Two points only: the spindle needs sections of its own at every scale.
        let spindle = |curve: Value| {
            super::sweep(&json!({"path": [[0, 0, 0], [0, 4, 0]], "radius": 1, "sides": 64, "scale_curve": curve}))
        };
        let round = 64.0 / 2.0 * (2.0 * PI / 64.0).sin();
        // Two cones on their bases.
        let volume = solid(spindle(json!([[0, 0], [0.5, 1], [1, 0]])).unwrap(), "spindle");
        close(volume, round * 4.0 / 3.0, "spindle");
        // A rod with a thin middle, and keys in any order.
        let waist = spindle(json!([[1, 1], [0, 1], [0.25, 0.5], [0.75, 0.5]])).unwrap();
        let radius = |mesh: &Mesh, y: f32| mesh.positions.iter().filter(|p| (p.y - y).abs() < 1e-3).map(|p| p.x.hypot(p.z)).fold(0.0, f32::max);
        for (y, r) in [(0.0, 1.0), (1.0, 0.5), (3.0, 0.5), (4.0, 1.0)] {
            close(radius(&waist, y), r, "waist");
        }
        for (curve, wanted) in [
            (json!([[0, 1], [2, 1]]), "the first number goes from 0 to 1"),
            (json!([[0, 1], [0.5, 0], [1, 1]]), "only the two ends"),
            (json!([[0, 1], [0.5, -1]]), "the second is 0 or more"),
        ] {
            let said = spindle(curve).map(|_| ()).unwrap_err();
            assert!(said.contains(wanted), "{said}");
        }
    }

    #[test]
    fn calls_that_cannot_mean_what_they_say_are_refused() {
        let mut e = Editor::new();
        let square = json!([[0, 0], [1, 0], [1, 1], [0, 1]]);
        for (tool, args, wanted) in [
            ("add_extrude", json!({"height": 1}), "needs one of `profile`"),
            ("add_extrude", json!({"height": 1, "profile": square, "profile_shape": {"type": "circle"}}), "Pass only one of"),
            ("add_extrude", json!({"height": 1, "profile": square, "bevel_segments": 3}), "does nothing without bevel_size"),
            ("add_extrude", json!({"height": 1, "profile_shape": {"type": "circle"}, "curve": "bezier"}), "does nothing without profile or holes"),
            ("add_extrude", json!({"height": 1, "profile_shape": {"type": "circle", "sides": 5}}), "circle has no `sides`"),
            ("add_extrude", json!({"height": 1, "profile_shape": {"type": "circle", "raduis": 5}}), "did you mean `radius`"),
            ("add_extrude", json!({"height": 1, "profile_shape": {"type": "blob"}}), "Unknown shape type 'blob'"),
            ("add_extrude", json!({"height": 1, "profile": square, "holes": [{"type": "circle", "radius": 0.1, "size": 2}]}), "Hole 1: circle has no `size`"),
            ("add_extrude", json!({"height": 1, "profile": square, "holes": [[[0.2, 0.2], [0.4], [0.3, 0.4]]]}), "`holes[0][1]` must be 2 numbers"),
            ("add_lathe", json!({"segments": 12}), "needs one of `profile`"),
            ("add_sweep", json!({"path": [[0, 0, 0], [1, 0, 0]], "scale_curve": [[0, 1], [1, 2]], "end_scale": 2}), "not both"),
        ] {
            let parts = e.scene.objects.len();
            let answer = e.call(tool, args.clone());
            assert!(!answer.ok && answer.message.contains(wanted), "{args}: {}", answer.message);
            assert_eq!(e.scene.objects.len(), parts);
        }
    }
}
