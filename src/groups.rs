//! Tools used on several parts at once: a whole `Group/…`, or the parts in `object_ids`. They move,
//! turn and grow as one body, and each call is one undo step.
use crate::agent_tools::{parts_bounds, round3};
use crate::history::UndoHistory;
use crate::ipc::{IpcResponse, parse_vec3, resolve_object_index};
use crate::library::parts_from_args;
use crate::scene::{Scene, Transform, split_number};
use glam::{DMat3, DQuat, DVec3, EulerRot, Vec3};
use serde_json::{Value, json};

/// Whether a call names several parts instead of one.
pub fn given(args: &Value) -> bool {
    !args["group"].is_null() || !args["object_ids"].is_null()
}

/// The parts a call is for: several, or the one it names, or the selected one.
pub fn parts(scene: &Scene, args: &Value) -> Result<Vec<usize>, String> {
    if given(args) {
        return parts_from_args(scene, args);
    }
    let one = resolve_object_index(scene, args).filter(|&i| i < scene.objects.len());
    one.map(|i| vec![i]).ok_or("No matching or active object found".into())
}

/// The group a call names, without a slash at its end.
fn group_arg(args: &Value) -> Option<&str> {
    args["group"].as_str().map(|group| group.trim().trim_end_matches('/').trim_end())
}

/// Refuses a call that names parts in two ways, or a group that does not exist.
pub fn check(scene: &Scene, args: &Value) -> Result<(), String> {
    if !args["object_id"].is_null() || !args["name"].is_null() {
        return Err("Name one part (object_id or name) or several (group or object_ids), not both".into());
    }
    if args["object_ids"].as_array().is_some_and(Vec::is_empty) {
        return Err("`object_ids` is empty".into());
    }
    if group_arg(args).is_some_and(str::is_empty) {
        return Err("`group` is empty".into());
    }
    parts_from_args(scene, args).map(drop)
}

/// What to call the parts in a message.
fn title(scene: &Scene, args: &Value, parts: &[usize]) -> String {
    let count = parts.len();
    match (group_arg(args), parts) {
        (Some(group), _) if args["object_ids"].is_null() => {
            // As the parts spell it, which can differ from the call in capitals.
            let depth = group.split('/').count();
            let group = scene.objects[parts[0]].name.split('/').take(depth).collect::<Vec<_>>().join("/");
            format!("'{group}' ({count} part{})", if count == 1 { "" } else { "s" })
        }
        (_, [part]) => format!("'{}'", scene.objects[*part].name),
        _ => format!("{count} parts"),
    }
}

fn ids(scene: &Scene, parts: &[usize]) -> Vec<u64> {
    parts.iter().map(|&i| scene.objects[i].id).collect()
}

/// Where the parts are, for the answer.
fn place(scene: &Scene, parts: &[usize]) -> Value {
    let mut data = json!({ "object_ids": ids(scene, parts) });
    if let Some((min, max)) = parts_bounds(scene, parts) {
        data["world_bounds_min"] = json!(round3(min));
        data["world_bounds_max"] = json!(round3(max));
    }
    data
}

/// The middle of the underside of the parts, where a library asset has its origin too.
fn base_centre(scene: &Scene, parts: &[usize]) -> Result<Vec3, String> {
    let (min, max) = parts_bounds(scene, parts).ok_or("These parts have no geometry")?;
    Ok(Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5))
}

/// `transform` after the space around it was stretched by `factor` and then turned by `turn_deg`,
/// both about the origin. `None` when that would skew the part, which a transform cannot hold.
pub fn turned(transform: &Transform, turn_deg: Vec3, factor: Vec3) -> Option<Transform> {
    let (placed, exact) = stretched(transform, turn_deg, factor);
    exact.then_some(placed)
}

/// `turned` as near as a transform can get, and whether that is exact.
pub fn stretched(transform: &Transform, turn_deg: Vec3, factor: Vec3) -> (Transform, bool) {
    let quat = |deg: Vec3| {
        let r = deg.as_dvec3() * (std::f64::consts::PI / 180.0);
        DQuat::from_euler(EulerRot::XYZ, r.x, r.y, r.z)
    };
    let own = quat(transform.rotation_deg);

    // The stretch as the part sees it, along its own axes.
    let axes = DMat3::from_quat(own);
    let local = axes.transpose() * DMat3::from_diagonal(factor.as_dvec3()) * axes;
    let along = DVec3::new(local.x_axis.x, local.y_axis.y, local.z_axis.z);
    let skew = (local - DMat3::from_diagonal(along)).to_cols_array().iter().fold(0.0f64, |a, b| a.max(b.abs()));
    let exact = skew <= 1e-5 * factor.abs().max_element() as f64;

    // Turning about one axis only often adds to one of the angles. Doing just that keeps them round.
    let old = transform.rotation_deg;
    let adds = match (turn_deg.x != 0.0, turn_deg.y != 0.0, turn_deg.z != 0.0) {
        (_, false, false) => true,
        (false, true, false) => old.x == 0.0,
        (false, false, true) => old.x == 0.0 && old.y == 0.0,
        _ => old == Vec3::ZERO,
    };
    let rotation_deg = if adds {
        old + turn_deg
    } else {
        let (x, y, z) = (quat(turn_deg) * own).to_euler(EulerRot::XYZ);
        DVec3::new(x, y, z).map(f64::to_degrees).as_vec3()
    };
    let moved = quat(turn_deg) * (transform.translation.as_dvec3() * factor.as_dvec3());
    let scale = (transform.scale.as_dvec3() * along).as_vec3();
    (Transform { translation: moved.as_vec3(), rotation_deg, scale, pivot: transform.pivot }, exact)
}

/// `transform_object` for several parts.
pub fn transform(scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    let parts = parts_from_args(scene, args)?;
    if !args["rotation_deg"].is_null() {
        return Err("Several parts have no common rotation to set. Use rotate_delta_deg to turn them together".into());
    }
    let factor = parse_vec3(&args["scale"], Vec3::ONE);
    if factor.min_element() <= 0.0 {
        return Err(format!("`scale` makes several parts larger or smaller by a factor, which must be more than 0, got {factor}"));
    }
    let what = title(scene, args, &parts);
    history.record("MCP: Transform parts", scene);

    let moves = ["position", "translate_delta", "rotate_delta_deg", "scale", "pivot"];
    if moves.iter().any(|key| !args[key].is_null()) {
        let pivot = match args["pivot"].is_null() {
            true => base_centre(scene, &parts)?,
            false => parse_vec3(&args["pivot"], Vec3::ZERO),
        };
        let goal = parse_vec3(&args["position"], pivot) + parse_vec3(&args["translate_delta"], Vec3::ZERO);
        let turn = parse_vec3(&args["rotate_delta_deg"], Vec3::ZERO);
        for &i in &parts {
            let obj = &mut scene.objects[i];
            let mut around = obj.transform.clone();
            around.translation -= pivot;
            let Some(mut to) = turned(&around, turn, factor) else {
                return Err(format!(
                    "'{}' is turned, so a different scale for each axis would skew it. Use the same number three times",
                    obj.name
                ));
            };
            to.translation += goal;
            // A part that only moves keeps its exact place on the other axes.
            if turn == Vec3::ZERO && factor == Vec3::ONE {
                to.translation = obj.transform.translation + (goal - pivot);
            }
            obj.transform = to;
        }
    }
    if let Some(visible) = args["visible"].as_bool() {
        for &i in &parts {
            scene.objects[i].visible = visible;
        }
    }
    let mut message = format!("Updated transform for {what}");
    if let Some(name) = args["new_name"].as_str() {
        rename(scene, args, &parts, name)?;
        message = format!("{message}, now {}", title(scene, &json!({ "group": name }), &parts));
    }
    Ok(IpcResponse::success(message, place(scene, &parts)))
}

/// `name` with the first `depth` steps of its path replaced by `group`.
fn regrouped(name: &str, depth: usize, group: &str) -> String {
    match name.splitn(depth + 1, '/').nth(depth) {
        Some(rest) => format!("{group}/{rest}"),
        None => group.to_string(),
    }
}

fn rename(scene: &mut Scene, args: &Value, parts: &[usize], new_name: &str) -> Result<(), String> {
    let Some(group) = group_arg(args).filter(|_| args["object_ids"].is_null()) else {
        return Err("`new_name` renames a group. Pass `group`, or rename the parts one by one".into());
    };
    let new_name = new_name.trim().trim_end_matches('/').trim_end();
    if new_name.is_empty() {
        return Err("`new_name` is empty".into());
    }
    let depth = group.split('/').count();
    for &i in parts {
        let name = regrouped(&scene.objects[i].name, depth, new_name);
        let taken = scene.objects.iter().enumerate().any(|(other, o)| {
            !parts.contains(&other) && o.name.to_lowercase() == name.to_lowercase()
        });
        if taken {
            return Err(format!("There is another part named '{name}' already"));
        }
        scene.objects[i].name = name;
    }
    Ok(())
}

/// `duplicate_object` for several parts. A copy of the group 'Chair' is the group 'Chair 2'.
pub fn duplicate(scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    let parts = parts_from_args(scene, args)?;
    let what = title(scene, args, &parts);
    let offset = match args["offset"].is_null() {
        false => parse_vec3(&args["offset"], Vec3::ZERO),
        // Beside the original, however large it is.
        true => {
            let (min, max) = parts_bounds(scene, &parts).ok_or("These parts have no geometry")?;
            Vec3::X * (max.x - min.x).max(0.01) * 1.1
        }
    };
    let group = group_arg(args).filter(|_| args["object_ids"].is_null()).map(|group| {
        let depth = group.split('/').count();
        let own: Vec<&str> = scene.objects[parts[0]].name.split('/').take(depth).collect();
        let own = own.join("/");
        (depth, crate::library::unique_group(scene, split_number(&own).0))
    });
    history.record("MCP: Duplicate parts", scene);
    let mut copies = Vec::with_capacity(parts.len());
    for &i in &parts {
        let copy = scene.add_copy(i, offset);
        if let Some((depth, group)) = &group {
            scene.objects[copy].name = regrouped(&scene.objects[i].name, *depth, group);
        }
        scene.objects[copy].mesh.selected_faces.clear();
        copies.push(copy);
    }
    let pairs: Vec<(usize, usize)> = parts.iter().copied().zip(copies.iter().copied()).collect();
    crate::library::relink_copies(scene, &pairs);
    crate::links::relink_copies(scene, &pairs);
    crate::parametric::relink_copies(scene, &pairs);
    scene.selected_object = copies.first().copied();
    let mut data = place(scene, &copies);
    let mut message = format!("Duplicated {what}");
    if let Some((_, group)) = group {
        message = format!("{message} as '{group}'");
        data["group"] = json!(group);
    }
    Ok(IpcResponse::success(message, data))
}

/// Moves the parts together, for `align_object`.
pub fn shift(scene: &mut Scene, args: &Value, parts: &[usize], delta: Vec3) -> IpcResponse {
    for &i in parts {
        scene.objects[i].transform.translation += delta;
    }
    let mut data = place(scene, parts);
    data["moved_by"] = json!(round3(delta));
    let what = title(scene, args, parts);
    IpcResponse::success(format!("Moved {what} by [{:.3}, {:.3}, {:.3}]", delta.x, delta.y, delta.z), data)
}

/// The answer of `set_material` for several parts.
pub fn painted(scene: &Scene, args: &Value, parts: &[usize]) -> IpcResponse {
    let what = title(scene, args, parts);
    IpcResponse::success(format!("Updated material & texturing for {what}"), json!({ "object_ids": ids(scene, parts) }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comment_loop_tests::Editor;
    use crate::mesh::Mesh;
    use glam::Quat;

    /// A chair of three parts, one of them turned about two axes and stretched, and a table beside it.
    fn room() -> Editor {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        for (name, at, turn, scale) in [
            ("Chair/Seat", [2.0, 0.5, 1.0], [0.0, 0.0, 0.0], [1.0, 0.1, 1.0]),
            ("Chair/Back", [2.0, 1.0, 0.5], [-10.0, 25.0, 0.0], [1.0, 1.0, 0.1]),
            ("Chair/Leg 1", [1.6, 0.25, 0.6], [0.0, 0.0, 0.0], [0.1, 0.5, 0.1]),
            ("Table/Top", [6.0, 1.0, 0.0], [0.0, 0.0, 0.0], [2.0, 0.1, 1.0]),
            ("Table/Leg", [6.0, 0.475, 0.0], [0.0, 0.0, 0.0], [0.2, 0.95, 0.2]),
        ] {
            let i = e.scene.add_mesh_object(name, Mesh::cube(1.0), [0.5; 3]);
            let to = &mut e.scene.objects[i].transform;
            (to.translation, to.rotation_deg, to.scale) = (at.into(), turn.into(), scale.into());
        }
        e
    }

    fn ok(e: &mut Editor, tool: &str, args: Value) -> IpcResponse {
        let r = e.call(tool, args);
        assert!(r.ok, "{tool}: {}", r.message);
        r
    }

    fn corners(scene: &Scene, group: &str) -> Vec<Vec3> {
        let parts = parts_from_args(scene, &json!({ "group": group })).unwrap();
        let world = |i: usize| {
            let o = &scene.objects[i];
            let model = o.transform.matrix();
            o.mesh.positions.iter().map(|&p| model.transform_point3(p)).collect::<Vec<_>>()
        };
        parts.into_iter().flat_map(world).collect()
    }

    fn assert_moved(before: &[Vec3], after: &[Vec3], how: impl Fn(Vec3) -> Vec3) {
        assert_eq!(before.len(), after.len());
        for (&from, &to) in before.iter().zip(after) {
            assert!(how(from).distance(to) < 1e-4, "{from} should go to {}, went to {to}", how(from));
        }
    }

    fn names(scene: &Scene) -> Vec<&str> {
        scene.objects.iter().map(|o| o.name.as_str()).collect()
    }

    #[test]
    fn a_group_moves_as_one_body() {
        let half = |deg: [f32; 3]| Quat::from_euler(EulerRot::XYZ, deg[0].to_radians(), deg[1].to_radians(), deg[2].to_radians());
        for turn in [[0.0, 90.0, 0.0], [0.0, 37.0, 0.0], [90.0, 0.0, 0.0], [0.0, 0.0, -45.0], [20.0, 80.0, 130.0]] {
            let mut e = room();
            let (before, table) = (corners(&e.scene, "Chair"), corners(&e.scene, "Table"));
            let pivot = Vec3::new(1.0, 0.0, 3.0);
            ok(&mut e, "transform_object", json!({
                "group": "chair", "pivot": pivot.to_array(), "rotate_delta_deg": turn, "scale": [2, 2, 2], "translate_delta": [0, 1, 0],
            }));
            let how = |p: Vec3| pivot + half(turn) * ((p - pivot) * 2.0) + Vec3::Y;
            assert_moved(&before, &corners(&e.scene, "Chair"), how);
            assert_eq!(corners(&e.scene, "Table"), table, "other parts stay");
            // One call is one step back.
            ok(&mut e, "undo", json!({}));
            assert_eq!(corners(&e.scene, "Chair"), before);
        }
        // A quarter turn stays a round number for parts that stand straight.
        let mut e = room();
        ok(&mut e, "transform_object", json!({"group": "Chair", "rotate_delta_deg": [0, 90, 0]}));
        assert_eq!(e.scene.objects[0].transform.rotation_deg, Vec3::new(0.0, 90.0, 0.0));
    }

    #[test]
    fn a_group_is_placed_by_the_centre_of_its_base() {
        let mut e = room();
        let answer = ok(&mut e, "transform_object", json!({"group": "Table", "position": [0, 0, 0]})).data;
        assert_eq!(answer["world_bounds_min"], json!([-1.0f32, 0.0f32, -0.5f32]));
        assert_eq!(answer["world_bounds_max"], json!([1.0f32, round3(Vec3::splat(1.05))[0], 0.5f32]));

        // Wider without getting taller, which needs no skew while the parts stand straight.
        let before = corners(&e.scene, "Table");
        ok(&mut e, "transform_object", json!({"group": "Table", "scale": [1.5, 1, 1]}));
        assert_moved(&before, &corners(&e.scene, "Table"), |p| p * Vec3::new(1.5, 1.0, 1.0));
        // The chair's back is turned.
        let r = e.call("transform_object", json!({"group": "Chair", "scale": [1.5, 1, 1]}));
        assert!(!r.ok && r.message.contains("'Chair/Back' is turned"), "{}", r.message);
        // A part on its side takes the stretch along the axis that lies there now.
        ok(&mut e, "transform_object", json!({"group": "Table", "rotate_delta_deg": [0, 0, 90]}));
        let before = corners(&e.scene, "Table");
        ok(&mut e, "transform_object", json!({"group": "Table", "pivot": [0, 0, 0], "scale": [1, 3, 1]}));
        assert_moved(&before, &corners(&e.scene, "Table"), |p| p * Vec3::new(1.0, 3.0, 1.0));
    }

    #[test]
    fn a_copied_group_is_a_group_of_its_own() {
        let mut e = room();
        let before = corners(&e.scene, "Chair");
        e.scene.objects[0].mesh.selected_faces.insert(2);
        let answer = ok(&mut e, "duplicate_object", json!({"group": "chair", "offset": [0, 0, 5]})).data;
        assert_eq!(answer["group"], "Chair 2");
        assert_eq!(names(&e.scene)[5..], ["Chair 2/Seat", "Chair 2/Back", "Chair 2/Leg 1"]);
        assert_moved(&before, &corners(&e.scene, "Chair 2"), |p| p + Vec3::Z * 5.0);
        assert!(e.scene.objects[5].mesh.selected_faces.is_empty(), "nobody selected the copy");
        // A copy of the copy counts on, and by itself it stands clear of the original.
        let third = ok(&mut e, "duplicate_object", json!({"group": "Chair 2"})).data;
        assert_eq!(third["group"], "Chair 3");
        let right = |group: &str| corners(&e.scene, group).iter().fold(f32::MIN, |a, p| a.max(p.x));
        let left = |group: &str| corners(&e.scene, group).iter().fold(f32::MAX, |a, p| a.min(p.x));
        assert!(left("Chair 3") > right("Chair 2"));
        let ids: std::collections::HashSet<u64> = e.scene.objects.iter().map(|o| o.id).collect();
        assert_eq!(ids.len(), e.scene.objects.len());

        // Parts picked by id keep the naming of single copies.
        let pair = ids_of(&e.scene, &["Table/Top", "Table/Leg"]);
        ok(&mut e, "duplicate_object", json!({"object_ids": pair}));
        assert_eq!(names(&e.scene)[11..], ["Table/Top Copy", "Table/Leg Copy"]);
        // One part takes an offset too.
        ok(&mut e, "duplicate_object", json!({"name": "Table/Top", "offset": [0, 2, 0]}));
        assert_eq!(e.scene.objects.last().unwrap().transform.translation, Vec3::new(6.0, 3.0, 0.0));
    }

    fn ids_of(scene: &Scene, names: &[&str]) -> Vec<u64> {
        names.iter().map(|n| scene.objects.iter().find(|o| o.name == *n).unwrap().id).collect()
    }

    #[test]
    fn groups_line_up_with_groups() {
        let mut e = room();
        let before = corners(&e.scene, "Chair");
        ok(&mut e, "align_object", json!({"group": "Chair", "target_group": "Table", "y": "after", "x": "center", "z": "center"}));
        let bounds = |e: &Editor, group: &str| {
            parts_bounds(&e.scene, &parts_from_args(&e.scene, &json!({ "group": group })).unwrap()).unwrap()
        };
        let (chair, table) = (bounds(&e, "Chair"), bounds(&e, "Table"));
        assert!((chair.0.y - table.1.y).abs() < 1e-5, "it stands on the table");
        assert!(((chair.0.x + chair.1.x) - (table.0.x + table.1.x)).abs() < 1e-5);
        let by = corners(&e.scene, "Chair")[0] - before[0];
        assert_moved(&before, &corners(&e.scene, "Chair"), |p| p + by);
        ok(&mut e, "align_object", json!({"group": "Chair", "y": "ground"}));
        assert!(bounds(&e, "Chair").0.y.abs() < 1e-5);
    }

    #[test]
    fn a_group_is_painted_renamed_and_hidden_in_one_step() {
        let mut e = room();
        ok(&mut e, "set_material", json!({"group": "Chair", "color": [1, 0, 0], "bake_ao": true}));
        let red = e.scene.objects.iter().filter(|o| o.color == [1.0, 0.0, 0.0]).count();
        assert_eq!(red, 3);
        ok(&mut e, "undo", json!({}));
        assert!(e.scene.objects.iter().all(|o| o.color == [0.5; 3]));

        ok(&mut e, "transform_object", json!({"group": "Chair", "new_name": "Armchair", "visible": false}));
        assert_eq!(names(&e.scene), ["Armchair/Seat", "Armchair/Back", "Armchair/Leg 1", "Table/Top", "Table/Leg"]);
        assert_eq!(e.scene.objects.iter().filter(|o| !o.visible).count(), 3);
    }

    #[test]
    fn a_picture_can_show_one_group() {
        let e = room();
        let frame = |args: Value| crate::agent_tools::frame_bounds(&e.scene, &args).unwrap();
        let chair = parts_bounds(&e.scene, &[0, 1, 2]);
        assert_eq!(frame(json!({"group": "Chair", "frame": "object"})), chair);
        assert_eq!(frame(json!({"group": "Chair"})), chair);
        assert_eq!(frame(json!({"name": "Chair/Seat"})), parts_bounds(&e.scene, &[0]));
        assert_eq!(frame(json!({})), None);
    }

    #[test]
    fn unclear_calls_are_refused_and_change_nothing() {
        let mut e = room();
        let id = e.scene.objects[0].id;
        let before = format!("{:?}", e.scene.objects.iter().map(|o| (&o.name, &o.transform, o.color)).collect::<Vec<_>>());
        for (tool, args, says) in [
            ("transform_object", json!({"name": "Chair", "translate_delta": [1, 0, 0]}), "'Chair' is a group"),
            ("transform_object", json!({"group": "Sofa", "translate_delta": [1, 0, 0]}), "No parts in group"),
            ("transform_object", json!({"group": " / ", "translate_delta": [1, 0, 0]}), "`group` is empty"),
            ("transform_object", json!({"object_ids": [], "translate_delta": [1, 0, 0]}), "`object_ids` is empty"),
            ("transform_object", json!({"object_ids": [id, 999], "translate_delta": [1, 0, 0]}), "No part with id 999"),
            ("transform_object", json!({"group": "Chair", "object_id": id, "visible": false}), "not both"),
            ("transform_object", json!({"group": "Chair", "rotation_deg": [0, 90, 0]}), "rotate_delta_deg"),
            ("transform_object", json!({"group": "Chair", "scale": [1, 0, 1]}), "more than 0"),
            ("transform_object", json!({"object_ids": [id], "new_name": "X"}), "renames a group"),
            ("transform_object", json!({"group": "Chair"}), "Nothing to change"),
            ("transform_object", json!({"object_id": id, "pivot": [0, 0, 0], "rotate_delta_deg": [0, 9, 0]}), "object_ids: [id]"),
            ("set_material", json!({"group": "Chair"}), "Nothing to change"),
            ("set_material", json!({"group": "Chair", "pattern": "plaid"}), "plaid"),
            ("align_object", json!({"group": "Chair", "target_group": "Chair", "y": "after"}), "would move too"),
            ("delete_object", json!({"group": "Chair", "object_id": id}), "not both"),
        ] {
            let r = e.call(tool, args.clone());
            assert!(!r.ok && r.message.contains(says), "{tool} {args}: {}", r.message);
        }
        // A name that another part has already.
        e.scene.objects[4].name = "Stool/Seat".into();
        let r = e.call("transform_object", json!({"group": "Chair", "new_name": "Stool"}));
        assert!(!r.ok && r.message.contains("'Stool/Seat'"), "{}", r.message);
        e.scene.objects[4].name = "Table/Leg".into();
        let after = format!("{:?}", e.scene.objects.iter().map(|o| (&o.name, &o.transform, o.color)).collect::<Vec<_>>());
        assert_eq!(after, before);
    }
}
