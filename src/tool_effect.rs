//! Refuses calls that would report success without doing what they ask: an edit of selected
//! faces with none selected, a face that does not exist, an option that needs another one.
//! `tool_check` has already checked the names and kinds of the arguments.
use crate::ipc::resolve_object_index;
use crate::mesh::Mesh;
use crate::scene::{Scene, SceneObject};
use glam::Vec3;
use serde_json::Value;

/// `set_material` options that only change how another one works, with the ones they need.
const DEPENDENT: &[(&str, &[&str])] = &[
    ("ao_strength", &["bake_ao"]),
    ("wear_strength", &["bake_ao"]),
    ("crevice_color", &["bake_ao"]),
    ("wear_color", &["bake_ao"]),
    ("gradient_blend", &["bottom_color", "top_color"]),
    ("top_coat_threshold", &["top_coat_color"]),
    ("top_coat_strength", &["top_coat_color"]),
];

/// Options of other tools that do nothing without one of these.
const MODIFYING: &[(&str, &str, &[&str])] = &[
    ("add_extrude", "bevel_segments", &["bevel_size"]),
    ("add_extrude", "curve", &["profile", "holes"]),
    ("add_lathe", "curve", &["profile"]),
    ("add_sweep", "profile_curve", &["profile"]),
    ("run_geometry_script", "clear_group", &["group"]),
];

/// Colours that are tints: they multiply the part's colour, and above 1 they lighten it.
const TINTS: &[&str] = &["wear_color", "crevice_color"];

pub fn check(tool: &str, args: &Value, scene: &Scene) -> Result<(), String> {
    check_colors(args)?;
    let given = |key: &str| !args[key].is_null() && args[key] != false;
    let part = resolve_object_index(scene, args).and_then(|i| scene.objects.get(i));
    for (_, key, needs) in MODIFYING.iter().filter(|(of, ..)| *of == tool) {
        if given(key) && !needs.iter().any(|need| given(need)) {
            return Err(format!("`{key}` does nothing without {}", needs.join(" or ")));
        }
    }
    match tool {
        "array_object" | "scatter_object" if given("instanced") && given("merge") => {
            return Err("`instanced` copies are parts of their own, so they cannot be merged. Pass one of the two".into());
        }
        "set_parent" if !args["keep_world_transform"].is_null() && args["parent_id"].is_null() => {
            return Err("`keep_world_transform` does nothing without parent_id".into());
        }
        "add_sweep" if given("scale_curve") && given("end_scale") => {
            return Err("Pass `scale_curve` or `end_scale`, not both: the last scale of the curve is the one at the end".into());
        }
        "deform_object" => {
            let mode = args["mode"].as_str().unwrap_or("").to_lowercase();
            if mode == "lattice" && !given("points") && !given("offsets") {
                return Err("lattice needs `points` (or `offsets`), the handles to move and how far".into());
            }
            if mode == "displace" && args["amplitude"].as_f64() == Some(0.0) {
                return Err("`amplitude` must not be 0".into());
            }
        }
        "transform_object" => {
            let changes = ["position", "translate_delta", "rotation_deg", "rotate_delta_deg", "scale", "new_name"];
            if args["visible"].is_null() && !changes.iter().any(|key| given(key)) {
                return Err(format!("Nothing to change. Pass one of: {}, visible", changes.join(", ")));
            }
            if args["new_name"].as_str().is_some_and(|name| name.trim().is_empty()) {
                return Err("`new_name` is empty".into());
            }
        }
        "set_material" | "texture_and_bake" => {
            let options = args.as_object().into_iter().flatten().filter(|(_, v)| !v.is_null());
            if !options.into_iter().any(|(key, _)| !["object_id", "name", "group", "object_ids"].contains(&key.as_str())) {
                return Err("Nothing to change. Pass a colour, a pattern or another option".into());
            }
            for (key, needs) in DEPENDENT {
                if given(key) && !needs.iter().any(|need| given(need)) {
                    return Err(format!("`{key}` does nothing without {}", needs.join(" or ")));
                }
            }
        }
        "edit_mesh" => {
            if let Some(part) = part {
                check_face_edit(args, part)?;
            }
        }
        "paint_faces" | "query_geometry" => {
            if let Some(part) = part {
                check_faces("faces", args, part)?;
            }
        }
        "select_faces" if matches!(args["mode"].as_str(), Some("indices" | "faces")) => {
            if args["faces"].is_null() {
                return Err("mode=indices needs `faces`, a list of face indices".into());
            }
            if let Some(part) = part {
                check_faces("faces", args, part)?;
            }
        }
        "array_object" => {
            let turn = vec3(&args["rotation_deg"]).unwrap_or(Vec3::ZERO);
            let size = args["scale"].as_f64().unwrap_or(1.0);
            if vec3(&args["offset"]) == Some(Vec3::ZERO) && turn == Vec3::ZERO && size == 1.0 {
                return Err("Every copy would be in the same place. Pass an `offset`, `rotation_deg` or `scale`".into());
            }
        }
        "join_objects" | "separate_object" if args["new_name"].as_str().is_some_and(|name| name.trim().is_empty()) => {
            return Err("`new_name` is empty".into());
        }
        "scatter_object" => {
            for key in ["count", "scale", "scale_min", "scale_max"] {
                above_zero(args, key)?;
            }
            let target = scene.objects.iter().find(|o| Some(o.id) == args["target_object_id"].as_u64());
            if let Some(target) = target.filter(|t| given("selected_only") && t.mesh.selected_faces.is_empty()) {
                return Err(format!("`selected_only` is set, but no faces of '{}' are selected", target.name));
            }
        }
        "sculpt_stroke" => {
            check_places(args, "point", "points", "on the surface")?;
            let still = vec3(&args["grab_delta"]).is_none_or(|delta| delta == Vec3::ZERO);
            if still && args["brush"].as_str().is_some_and(|b| b.eq_ignore_ascii_case("grab")) {
                return Err("The grab brush needs `grab_delta` [dx, dy, dz], the way to pull".into());
            }
        }
        "voxel_brush" => {
            check_places(args, "center", "centers", "of the brush")?;
            above_zero(args, "radius")?;
            if let Some(part) = part {
                check_reach(args, part)?;
            }
        }
        "set_texture" => {
            if let (Some(part), Some(layer), true) = (part, args["layer"].as_str(), given("clear")) {
                let layers: Vec<&str> = part.textures.iter().map(|t| t.name.as_str()).collect();
                if !layers.iter().any(|name| name.eq_ignore_ascii_case(layer)) {
                    let has = if layers.is_empty() { "none".into() } else { layers.join(", ") };
                    return Err(format!("'{}' has no texture layer '{layer}'. Its layers: {has}", part.name));
                }
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_face_edit(args: &Value, part: &SceneObject) -> Result<(), String> {
    let operation = args["operation"].as_str().unwrap_or("").to_lowercase();
    check_faces("select_faces", args, part)?;
    let needs = match operation.as_str() {
        "translate_selected" => Some("delta"),
        "scale_selected" => Some("scale"),
        "rotate_selected" => Some("rotation_deg"),
        _ => None,
    };
    if let Some(key) = needs.filter(|key| args[key].is_null()) {
        return Err(format!("{operation} needs `{key}`"));
    }
    if needs.is_some() || operation == "delete_selected" {
        let selected = match args["select_faces"].as_array() {
            Some(faces) => faces.len(),
            None if !args["select_faces_by_normal"].is_null() => 1,
            None => part.mesh.selected_faces.len(),
        };
        if selected == 0 {
            return Err(format!(
                "No faces of '{}' are selected. Pass `select_faces` or `select_faces_by_normal`, or select some first",
                part.name
            ));
        }
    }
    let given = |key: &str| args[key].as_bool() == Some(true);
    if operation == "bisect" && given("fill") && !given("clear_inner") && !given("clear_outer") {
        return Err("`fill` closes the side that stays, so it needs clear_inner or clear_outer".into());
    }
    if matches!(operation.as_str(), "extrude" | "extrude_faces") && args["distance"].as_f64() == Some(0.0) {
        return Err("`distance` must not be 0; use inset to add an edge loop without moving the face".into());
    }
    Ok(())
}

/// Refuses face numbers the part does not have.
fn check_faces(key: &str, args: &Value, part: &SceneObject) -> Result<(), String> {
    let count = part.mesh.faces.len();
    let missing = args[key].as_array().into_iter().flatten().find(|f| f.as_u64().is_none_or(|f| f >= count as u64));
    match missing {
        Some(face) if count == 0 => Err(format!("`{key}` has face {face}, but '{}' has no faces", part.name)),
        Some(face) => {
            Err(format!("`{key}` has face {face}, but the faces of '{}' go from 0 to {}", part.name, count - 1))
        }
        None => Ok(()),
    }
}

/// Refuses values such as `[255, 128, 0]`, which would be cut down to a different colour.
fn check_colors(args: &Value) -> Result<(), String> {
    for (key, value) in args.as_object().into_iter().flatten() {
        let colors = match value.as_array() {
            Some(list) if key == "vertex_colors" => list.as_slice(),
            Some(_) if (key == "background" || key.ends_with("color")) && !TINTS.contains(&key.as_str()) => {
                std::slice::from_ref(value)
            }
            _ => continue,
        };
        let numbers = colors.iter().filter_map(Value::as_array).flatten().filter_map(Value::as_f64);
        if let Some(wrong) = numbers.into_iter().find(|v| !(-0.001..=1.001).contains(v)) {
            let hint = if wrong > 1.0 { ". Divide values from 0 to 255 by 255" } else { "" };
            return Err(format!("The numbers in `{key}` go from 0 to 1, got {wrong}{hint}"));
        }
    }
    Ok(())
}

fn check_places(args: &Value, one: &str, many: &str, of: &str) -> Result<(), String> {
    let places = args[many].as_array();
    if places.is_some_and(|list| list.is_empty()) || (args[one].is_null() && places.is_none()) {
        return Err(format!("Pass `{one}` [x, y, z] {of} in the part's local space, or a non-empty list of `{many}`"));
    }
    Ok(())
}

fn above_zero(args: &Value, key: &str) -> Result<(), String> {
    match args[key].as_f64() {
        Some(value) if value <= 0.0 => Err(format!("`{key}` must be more than 0, got {value}")),
        _ => Ok(()),
    }
}

/// Refuses a voxel brush that takes away, smooths or paints where the part is not.
fn check_reach(args: &Value, part: &SceneObject) -> Result<(), String> {
    let adds = args["operation"].as_str().is_none_or(|op| op.to_lowercase().starts_with("add"));
    if adds || part.mesh.positions.is_empty() {
        return Ok(());
    }
    let mirror = args["symmetry_x"].as_bool().unwrap_or(false);
    let radius = args["radius"].as_f64().unwrap_or(0.5) as f32;
    let listed = args["centers"].as_array().into_iter().flatten();
    let centers: Vec<Vec3> = match args["centers"].is_null() {
        true => vec3(&args["center"]).into_iter().collect(),
        false => listed.filter_map(vec3).collect(),
    };
    let away = |center: &Vec3| distance_to_bounds(&part.mesh, *center);
    let mirrored = centers.iter().filter(|_| mirror).map(|c| Vec3::new(-c.x, c.y, c.z)).collect::<Vec<_>>();
    let closest = centers.iter().chain(&mirrored).map(away).fold(f32::MAX, f32::min);
    if closest <= radius {
        return Ok(());
    }
    Err(format!(
        "The brush does not reach '{}': its surface is at least {closest:.3} away and the radius is {radius}; centres are in the part's local space",
        part.name
    ))
}

/// The largest distance along an axis from `p` to the box around `mesh`, 0 inside it.
fn distance_to_bounds(mesh: &Mesh, p: Vec3) -> f32 {
    let (low, high) = mesh.bounds();
    (low - p).max(p - high).max(Vec3::ZERO).max_element()
}

fn vec3(value: &Value) -> Option<Vec3> {
    let list = value.as_array()?;
    let at = |i: usize| list.get(i).and_then(Value::as_f64).map(|v| v as f32);
    Some(Vec3::new(at(0)?, at(1)?, at(2)?))
}

#[cfg(test)]
mod tests {
    use crate::comment_loop_tests::Editor;
    use crate::mesh::Mesh;
    use serde_json::{Value, json};

    /// A cube with a ball two metres to its right, and the ball's id.
    fn cube_and_ball() -> (Editor, u64) {
        let mut e = Editor::new();
        let ball = e.scene.add_mesh_object("Ball", Mesh::sphere(1.0, 12, 16), [1.0; 3]);
        e.scene.objects[ball].transform.translation.x = 4.0;
        e.scene.selected_object = Some(0);
        let id = e.scene.objects[ball].id;
        (e, id)
    }

    fn edit(operation: &str, mut more: Value) -> Value {
        more["operation"] = json!(operation);
        more
    }

    #[test]
    fn calls_that_would_do_nothing_are_refused() {
        let ball = cube_and_ball().1;
        for (tool, args, wanted) in [
            ("transform_object", json!({}), "Nothing to change"),
            ("transform_object", json!({"new_name": " "}), "`new_name` is empty"),
            ("set_material", json!({"object_id": ball}), "Nothing to change"),
            ("set_material", json!({"wear_strength": 1}), "does nothing without bake_ao"),
            ("set_material", json!({"wear_strength": 1, "bake_ao": false}), "does nothing without bake_ao"),
            ("set_material", json!({"gradient_blend": 1}), "without bottom_color or top_color"),
            ("set_material", json!({"color": [255, 128, 0]}), "from 0 to 1, got 255. Divide values from 0 to 255"),
            ("paint_faces", json!({"color": [0, -1, 0], "faces": [0]}), "from 0 to 1, got -1"),
            ("paint_faces", json!({"color": [1, 0, 0], "faces": [0, 6]}), "has face 6, but the faces of 'Part' go from 0 to 5"),
            ("select_faces", json!({"mode": "indices", "faces": [99]}), "has face 99"),
            ("select_faces", json!({"mode": "indices"}), "needs `faces`"),
            ("query_geometry", json!({"faces": [99]}), "has face 99"),
            ("edit_mesh", edit("translate_selected", json!({"delta": [0, 1, 0]})), "No faces of 'Part' are selected"),
            ("edit_mesh", edit("rotate_selected", json!({"select_faces": [], "rotation_deg": [0, 9, 0]})), "No faces of"),
            ("edit_mesh", edit("delete_selected", json!({})), "No faces of 'Part' are selected"),
            ("edit_mesh", edit("translate_selected", json!({"select_faces": [0]})), "needs `delta`"),
            ("edit_mesh", edit("scale_selected", json!({"select_faces": [0]})), "needs `scale`"),
            ("edit_mesh", edit("extrude", json!({"select_faces": [0, 17]})), "has face 17"),
            ("edit_mesh", edit("extrude", json!({"select_faces": [0], "distance": 0})), "must not be 0"),
            ("array_object", json!({"count": 3, "offset": [0, 0, 0]}), "in the same place"),
            ("scatter_object", json!({"target_object_id": ball, "scale": 0}), "`scale` must be more than 0"),
            ("scatter_object", json!({"target_object_id": ball, "count": 0}), "`count` must be more than 0"),
            ("scatter_object", json!({"target_object_id": ball, "selected_only": true}), "no faces of 'Ball' are selected"),
            ("sculpt_stroke", json!({"brush": "draw"}), "Pass `point`"),
            ("sculpt_stroke", json!({"brush": "draw", "points": []}), "Pass `point`"),
            ("sculpt_stroke", json!({"brush": "draw", "point": [0, 1, 0], "points": []}), "Pass `point`"),
            ("sculpt_stroke", json!({"brush": "grab", "point": [1, 1, 1]}), "needs `grab_delta`"),
            ("voxel_brush", json!({"operation": "add_sphere"}), "Pass `center`"),
            ("voxel_brush", json!({"operation": "subtract_sphere", "center": [0, 0, 0], "centers": []}), "Pass `center`"),
            ("set_texture", json!({"text": "EXIT", "side": "front", "background": [255, 128, 0]}), "Divide values from 0 to 255 by 255"),
            ("voxel_brush", json!({"operation": "add_sphere", "center": [0, 0, 0], "radius": -1}), "`radius` must be more than 0"),
            ("voxel_brush", json!({"operation": "subtract_sphere", "center": [9, 0, 0]}), "at least 8.000 away and the radius is 0.5"),
            ("voxel_brush", json!({"operation": "subtract_sphere", "center": [0, 0, 0], "radius": 9}), "leave nothing of 'Part'"),
            ("set_texture", json!({"clear": true, "layer": "Sign"}), "no texture layer 'Sign'. Its layers: none"),
            ("boolean", json!({"tool_object_id": ball, "operation": "subtract"}), "nothing to cut"),
        ] {
            let (mut e, _) = cube_and_ball();
            let before = serde_json::to_string(&e.scene.objects).unwrap();
            let r = e.call(tool, args.clone());
            assert!(!r.ok && r.message.contains(wanted), "{tool} {args}: {}", r.message);
            assert_eq!(serde_json::to_string(&e.scene.objects).unwrap(), before, "{tool} {args}");
        }
    }

    #[test]
    fn calls_with_an_effect_still_run() {
        let ball = cube_and_ball().1;
        for (tool, args) in [
            ("transform_object", json!({"visible": false})),
            ("set_material", json!({"flat_shading": false})),
            ("set_material", json!({"bake_ao": true, "wear_color": [1.32, 1.28, 1.22]})),
            ("set_material", json!({"color": [1, 1.0005, 0]})),
            ("edit_mesh", edit("translate_selected", json!({"delta": [0, 1, 0], "select_faces_by_normal": [0, 1, 0]}))),
            ("array_object", json!({"count": 3})),
            ("array_object", json!({"count": 3, "offset": [0, 0, 0], "rotation_deg": [0, 30, 0]})),
            ("scatter_object", json!({"target_object_id": ball, "selected_only": false})),
            ("sculpt_stroke", json!({"brush": "draw", "points": [[1, 1, 1]]})),
            ("voxel_brush", json!({"operation": "add_sphere", "center": [1.2, 0, 0]})),
            ("voxel_brush", json!({"operation": "subtract_box", "center": [-1, 1, 1], "symmetry_x": true})),
            ("voxel_brush", json!({"operation": "paint_color", "centers": [[9, 0, 0], [1, 0, 0]]})),
            ("set_texture", json!({"clear": true})),
            ("set_texture", json!({"clear": true, "layer": "SIGN"})),
            ("query_geometry", json!({"faces": [0, 5]})),
        ] {
            let (mut e, _) = cube_and_ball();
            assert!(e.call("set_texture", json!({"text": "Exit", "side": "front", "layer": "Sign"})).ok);
            let r = e.call(tool, args.clone());
            assert!(r.ok, "{tool} {args}: {}", r.message);
        }
    }

    #[test]
    fn a_cut_that_misses_keeps_the_tool() {
        // The boxes around the parts overlap at this corner, the parts themselves do not.
        let (mut e, ball) = cube_and_ball();
        let subtract = json!({"tool_object_id": ball, "operation": "subtract"});
        e.scene.objects[1].transform.translation = glam::Vec3::splat(1.7);
        let r = e.call("boolean", subtract.clone());
        assert!(!r.ok && r.message.contains("nothing to cut"), "{}", r.message);
        assert_eq!(e.scene.objects.len(), 2);
        // A small hole in a large part, and one inside it, do cut.
        for (place, size) in [(1.0, 0.002), (0.0, 0.002), (1.0, 0.5)] {
            let (mut e, _) = cube_and_ball();
            e.scene.objects[1].transform.translation = glam::Vec3::new(place, 0.0, 0.0);
            e.scene.objects[1].transform.scale = glam::Vec3::splat(size);
            let r = e.call("boolean", subtract.clone());
            assert!(r.ok, "{place} {size}: {}", r.message);
            assert!(e.scene.objects[0].mesh.faces.len() > 6);
        }
    }
}
