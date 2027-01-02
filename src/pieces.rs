//! `join_objects` makes one part out of several, `separate_object` makes several out of one.
use crate::history::UndoHistory;
use crate::ipc::{IpcResponse, missing_labels, resolve_object_index};
use crate::mesh::Mesh;
use crate::modeling;
use crate::modeling_ops::extract_submesh;
use crate::scene::{Scene, SceneObject};
use serde_json::{Value, json};
use std::collections::HashSet;

/// More loose pieces than this would flood the part list.
const MOST_PIECES: usize = 200;

/// The names of the material settings of `other` that differ from those of `part`. Its colour is
/// not among them: a joined part keeps that in its vertex colours.
fn lost_settings(part: &SceneObject, other: &SceneObject) -> Vec<&'static str> {
    let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
    let patterned = part.pattern != other.pattern
        || (part.pattern != Default::default()
            && (part.secondary_color != other.secondary_color || !near(part.texture_scale, other.texture_scale)));
    let glow = !near(part.emission_strength, other.emission_strength)
        || (part.emission_strength > 0.0 && part.emission_color != other.emission_color);
    let settings = [
        ("roughness", !near(part.roughness, other.roughness)),
        ("metallic", !near(part.metallic, other.metallic)),
        ("pattern", patterned),
        ("emission", glow),
        ("shading", part.flat_shading != other.flat_shading || !near(part.sharp_angle, other.sharp_angle)),
    ];
    settings.into_iter().filter(|(_, differs)| *differs).map(|(name, _)| name).collect()
}

/// Makes one part out of the parts named, which keeps the id, place and material of the first.
pub fn join(scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    if !crate::groups::given(args) {
        return Err("join_objects needs object_ids [first, second, ...] or a group".into());
    }
    let mut parts = crate::groups::parts(scene, args)?;
    let mut seen = HashSet::new();
    parts.retain(|&i| seen.insert(i));
    if parts.len() < 2 {
        return Err("join_objects needs at least 2 different parts".into());
    }
    let first = &scene.objects[parts[0]];
    let to_first = first.transform.inverse_matrix();
    // Vertex colours multiply the colour of the part, so parts of other colours need a white one.
    let tint = parts.iter().any(|&i| scene.objects[i].color != first.color);
    let mut joined = Mesh::new(Vec::new(), Vec::new());
    let mut labels = Vec::new();
    let mut lost: Vec<&str> = Vec::new();
    for &i in &parts {
        let part = &scene.objects[i];
        let place = to_first * part.transform.matrix();
        let mut piece = if i == parts[0] { part.mesh.clone() } else { modeling::transformed(&part.mesh, place) };
        piece.colors.resize(piece.positions.len(), [1.0; 3]);
        if tint {
            piece.colors.iter_mut().for_each(|c| *c = [0, 1, 2].map(|k| c[k] * part.color[k]));
        }
        modeling::join(&mut joined, &piece);
        if i != parts[0] {
            labels.extend(part.textures.iter().map(|layer| layer.moved(place)));
            lost.extend(lost_settings(first, part));
        }
    }
    joined.recalculate_normals();
    joined.bump_version();

    history.record("MCP: join_objects", scene);
    let id = scene.objects[parts[0]].id;
    let removed: Vec<u64> = parts[1..].iter().map(|&i| scene.objects[i].id).collect();
    let part = &mut scene.objects[parts[0]];
    part.mesh = joined;
    part.voxel_grid = None;
    if tint {
        part.color = [1.0; 3];
    }
    if let Some(name) = args["new_name"].as_str() {
        part.name = name.trim().to_string();
    }
    let mut warnings: Vec<String> = missing_labels(part.add_layers(labels)).into_iter().collect();
    if !lost.is_empty() {
        lost.sort_unstable();
        lost.dedup();
        warnings.push(format!("One part has one material: the joined parts now have the {} of the first", lost.join(", ")));
    }
    crate::links::before_join(scene, parts[0], &removed.iter().copied().collect());
    scene.objects.retain(|o| !removed.contains(&o.id));
    let idx = scene.objects.iter().position(|o| o.id == id).ok_or("The joined part is gone")?;
    scene.selected_object = Some(idx);
    let part = &scene.objects[idx];
    Ok(IpcResponse::success(
        format!("Joined {} parts into '{}' (object_id={id})", parts.len(), part.name),
        json!({
            "object_id": id,
            "name": part.name,
            "removed_ids": removed,
            "vertices": part.mesh.positions.len(),
            "faces": part.mesh.faces.len(),
            "warnings": warnings,
        }),
    ))
}

/// Splits a part into its loose pieces, or splits off its selected faces. The new parts keep the
/// place and material of the part.
pub fn separate(scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    let idx = resolve_object_index(scene, args).filter(|&i| i < scene.objects.len());
    let idx = idx.ok_or("No matching or active object found")?;
    let part = &scene.objects[idx];
    let count = part.mesh.faces.len();
    let pieces: Vec<HashSet<usize>> = match args["mode"].as_str().unwrap_or("loose").to_lowercase().as_str() {
        "loose" => {
            let mut all = part.mesh.clone();
            all.selected_faces = (0..count).collect();
            all.selected_components().into_iter().map(|faces| faces.into_iter().collect()).collect()
        }
        "selected" => {
            let selected = &part.mesh.selected_faces;
            if selected.is_empty() {
                return Err(format!("No faces of '{}' are selected; select the ones to split off first", part.name));
            }
            if selected.len() >= count {
                return Err(format!("All faces of '{}' are selected; select only the ones to split off", part.name));
            }
            vec![(0..count).filter(|face| !selected.contains(face)).collect(), selected.iter().copied().collect()]
        }
        other => return Err(format!("Unknown mode '{other}'. Use loose or selected")),
    };
    if pieces.len() < 2 {
        return Err(format!("'{}' is one connected piece. To split it, select faces and use mode: selected", part.name));
    }
    if pieces.len() > MOST_PIECES {
        return Err(format!(
            "'{}' has {} loose pieces, more than the {MOST_PIECES} that can become parts. If its faces only lie side by side, weld them first",
            part.name,
            pieces.len()
        ));
    }
    let source = part.clone();
    let id = source.id;
    history.record("MCP: separate_object", scene);
    // Its linked copies stay whole.
    let was_linked = crate::links::unlink(scene, idx).is_ok();
    let base = args["new_name"].as_str().map_or(source.name.as_str(), str::trim);
    let mut created = Vec::new();
    for (i, faces) in pieces.iter().enumerate() {
        let mesh = extract_submesh(&source.mesh, faces);
        if i == 0 {
            let part = &mut scene.objects[idx];
            part.mesh = mesh;
            part.voxel_grid = None;
            continue;
        }
        let mut piece = source.clone();
        piece.id = scene.alloc_id();
        piece.name = base.to_string();
        piece.mesh = mesh;
        piece.voxel_grid = None;
        // Only the part it was split from is still the asset from the library.
        piece.library = None;
        piece.recipe = None;
        piece.modifiers.clear();
        piece.instance_of = None;
        piece.seen = Default::default();
        scene.objects.push(piece);
        let new = scene.objects.len() - 1;
        scene.make_name_free(new);
        let piece = &scene.objects[new];
        created.push(json!({"object_id": piece.id, "name": piece.name, "faces": piece.mesh.faces.len()}));
    }
    scene.selected_object = Some(idx);
    let left = scene.objects[idx].mesh.faces.len();
    Ok(IpcResponse::success(
        format!("Separated '{}' into {} parts", source.name, pieces.len()),
        json!({"object_id": id, "faces": left, "created": created, "warnings": if was_linked {
            vec![format!("'{}' has a shape of its own now; its linked copies are still whole", source.name)]
        } else {
            Vec::new()
        }}),
    ))
}

#[cfg(test)]
mod tests {
    use crate::comment_loop_tests::Editor;
    use crate::scene::{Scene, SceneObject};
    use glam::Vec3;
    use serde_json::{Value, json};

    fn editor() -> Editor {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        e
    }

    fn add(e: &mut Editor, args: Value) -> u64 {
        let made = e.call("add_primitive", args);
        assert!(made.ok, "{}", made.message);
        made.data["object_id"].as_u64().unwrap()
    }

    /// Every corner of the parts in the scene with the colour it shows there.
    fn look(scene: &Scene) -> Vec<[i32; 6]> {
        let corners = |part: &SceneObject| {
            let place = part.transform.matrix();
            let corner = |v: usize| {
                let (p, c) = (place.transform_point3(part.mesh.positions[v]), part.mesh.colors[v]);
                let c = Vec3::from(c) * Vec3::from(part.color);
                [p.x, p.y, p.z, c.x, c.y, c.z].map(|v| (v * 1000.0).round() as i32)
            };
            (0..part.mesh.positions.len()).map(corner).collect::<Vec<_>>()
        };
        let mut all: Vec<_> = scene.objects.iter().flat_map(corners).collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    #[test]
    fn joined_parts_look_as_before_and_come_apart_again() {
        let mut e = editor();
        let red = add(&mut e, json!({"shape": "cube", "name": "Cart/Body", "position": [1, 2, 3], "rotation_deg": [0, 30, 0], "color": [0.8, 0.1, 0.1]}));
        let blue = add(&mut e, json!({"shape": "cylinder", "name": "Cart/Wheel", "position": [4, 0, 0], "color": [0.1, 0.1, 0.8]}));
        let gray = add(&mut e, json!({"shape": "cube", "name": "Cart/Seat", "position": [-4, 0, 0], "color": [0.5, 0.5, 0.5]}));
        // Mirrored and stretched, so that its faces have to be turned round.
        assert!(e.call("transform_object", json!({"object_id": gray, "scale": [-1, 2, 0.5]})).ok);
        assert!(e.call("set_texture", json!({"object_id": blue, "text": "7", "side": "top"})).ok);
        assert!(e.call("set_material", json!({"object_id": blue, "metallic": 0.9})).ok);
        let before = look(&e.scene);

        let joined = e.call("join_objects", json!({"object_ids": [red, blue, gray, blue]}));
        assert!(joined.ok, "{}", joined.message);
        assert_eq!(joined.data["removed_ids"], json!([blue, gray]));
        assert!(joined.data["warnings"][0].as_str().unwrap().contains("the metallic of the first"), "{}", joined.data);
        assert_eq!(e.scene.objects.len(), 1);
        assert_eq!(e.scene.objects[0].name, "Cart/Body");
        assert!(look(&e.scene) == before);
        let health = e.call("check_mesh", json!({"object_id": red})).data["parts"][0].clone();
        assert!(health["watertight"] == true && health["inside_out"] != true, "{health}");
        let label = &e.scene.objects[0].textures[0];
        let middle = e.scene.objects[0].transform.matrix().transform_point3(label.origin + (label.u_axis + label.v_axis) * 0.5);
        assert!((middle.x - 4.0).abs() < 1e-3 && middle.z.abs() < 1e-3, "{middle}");

        let apart = e.call("separate_object", json!({"object_id": red, "new_name": "Cart/Piece"}));
        assert!(apart.ok, "{}", apart.message);
        let names: Vec<&str> = e.scene.objects.iter().map(|o| &o.name[..]).collect();
        assert_eq!(names, ["Cart/Body", "Cart/Piece", "Cart/Piece 2"]);
        assert!(look(&e.scene) == before);

        for _ in 0..2 {
            assert!(e.call("undo", json!({})).ok);
        }
        assert_eq!(e.scene.objects.len(), 3);
        assert!(look(&e.scene) == before);

        // A whole group at once, without a colour to keep apart.
        let same = json!({"group": "Cart", "color": [0.2, 0.4, 0.6]});
        assert!(e.call("set_material", same).ok);
        let joined = e.call("join_objects", json!({"group": "Cart", "new_name": "Cart"}));
        assert!(joined.ok, "{}", joined.message);
        assert_eq!((e.scene.objects.len(), &e.scene.objects[0].name[..]), (1, "Cart"));
        assert_eq!(e.scene.objects[0].color, [0.2, 0.4, 0.6]);
    }

    #[test]
    fn nothing_to_join_or_separate_is_an_error() {
        let mut e = editor();
        let id = add(&mut e, json!({"shape": "cube", "name": "Box"}));
        for (tool, args, wanted) in [
            ("join_objects", json!({}), "needs object_ids"),
            ("join_objects", json!({"object_ids": [id, id]}), "at least 2 different parts"),
            ("join_objects", json!({"object_ids": [id, 99]}), "99"),
            ("join_objects", json!({"object_ids": [id, id], "new_name": " "}), "`new_name` is empty"),
            ("separate_object", json!({"object_id": id}), "one connected piece"),
            ("separate_object", json!({"object_id": id, "mode": "selected"}), "No faces of 'Box' are selected"),
            ("separate_object", json!({"object_id": id, "mode": "halves"}), "Use loose or selected"),
        ] {
            let undo = e.history.undo_id();
            let answer = e.call(tool, args);
            assert!(!answer.ok && answer.message.contains(wanted), "{tool}: {}", answer.message);
            assert_eq!(e.history.undo_id(), undo, "{tool}");
        }
        assert!(e.call("select_faces", json!({"object_id": id, "mode": "all"})).ok);
        let all = e.call("separate_object", json!({"object_id": id, "mode": "selected"}));
        assert!(all.message.contains("All faces of 'Box' are selected"), "{}", all.message);
    }
}
