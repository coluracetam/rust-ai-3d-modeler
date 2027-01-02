//! Parts that belong together: a part can move with another one (`set_parent`), and linked copies share one
//! shape. Every part keeps its own place in the world, so the rest of the app reads it as always. `settle` runs
//! after every change, sees what is different from last time, and brings the others along.
use crate::groups;
use crate::history::UndoHistory;
use crate::ipc::{IpcResponse, parse_color, parse_vec3, resolve_object_index};
use crate::parametric;
use crate::scene::{Scene, SceneObject, Transform};
use glam::{DQuat, EulerRot, Vec3};
use serde_json::{Value, json};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

/// How a part was when `settle` last ran. What is different now was changed since.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    own: Option<(Transform, bool)>,
    /// The part it moves with, and how that one was.
    parent: Option<(u64, Transform, bool)>,
    /// The shape it had, for linked copies, or 0.
    shape: u64,
}

#[derive(Default)]
pub struct Settled {
    /// What an agent or the user should know.
    pub notes: Vec<String>,
    /// The parts that moved because another one did.
    pub moved: Vec<u64>,
    /// Why a part could only roughly follow the one it moves with.
    pub skewed: Option<String>,
}

/// Brings everything that depends on other parts up to date.
pub fn settle(scene: &mut Scene) -> Settled {
    let mut done = Settled::default();
    follow_all(scene, false, &mut done);
    share(scene);
    done.notes = parametric::refresh(scene);
    share(scene);
    done
}

/// Notes how the parts are before they are changed. In a project that was just opened nothing is known yet.
pub fn look(scene: &mut Scene) {
    follow_all(scene, false, &mut Settled::default());
    share(scene);
}

/// Takes parts along while another one is being dragged. What can only follow roughly waits for `settle`, so
/// that the small steps of a drag do not add up to something else.
pub fn follow_live(scene: &mut Scene) {
    follow_all(scene, true, &mut Settled::default());
}

// ------------------------------------------------------------------------------------------- parents

fn follow_all(scene: &mut Scene, live: bool, done: &mut Settled) {
    if scene.objects.iter().any(|o| o.parent_id.is_some()) {
        let mut seen = HashSet::new();
        for idx in 0..scene.objects.len() {
            follow(scene, idx, live, &mut seen, done);
        }
    }
}

fn follow(scene: &mut Scene, idx: usize, live: bool, seen: &mut HashSet<usize>, done: &mut Settled) {
    let Some(parent) = scene.objects[idx].parent_id else { return };
    if !seen.insert(idx) {
        return;
    }
    let Some(above) = scene.objects.iter().position(|o| o.id == parent) else {
        scene.objects[idx].parent_id = None;
        return;
    };
    // The parent may move with another part itself.
    follow(scene, above, live, seen, done);
    let (to, visible, name) = (scene.objects[above].transform.clone(), scene.objects[above].visible, scene.objects[above].name.clone());
    let part = &mut scene.objects[idx];
    if let (Some((own, shown)), Some((id, from, parent_shown))) = (&part.seen.own, &part.seen.parent)
        && *id == parent
    {
        // A part that was changed together with its parent is where it should be.
        if *from != to && *own == part.transform {
            let (placed, exact) = carried(&part.transform, from, &to);
            if !exact {
                if live {
                    return;
                }
                done.skewed.get_or_insert_with(|| format!("'{}' is turned against '{name}', which it moves with, so a different scale for each axis would skew it", part.name));
            }
            if placed != part.transform {
                part.transform = placed;
                done.moved.push(part.id);
            }
        }
        if *parent_shown != visible && *shown == part.visible {
            // What was hidden on its own, such as the cutter of a hole, stays hidden.
            if visible {
                part.visible |= part.hidden_with_parent;
            } else {
                part.hidden_with_parent = part.visible;
                part.visible = false;
            }
        }
    }
    part.hidden_with_parent &= !part.visible;
    part.seen.own = Some((part.transform.clone(), part.visible));
    part.seen.parent = Some((parent, to, visible));
}

/// `child` after its parent went from `from` to `to`, and whether it can be there exactly.
fn carried(child: &Transform, from: &Transform, to: &Transform) -> (Transform, bool) {
    // Where the parent's pivot was. A pivot that changed without moving the part moves nothing else.
    let old = if from.pivot == to.pivot { from.translation } else { from.matrix().transform_point3(to.pivot) };
    let moved = to.translation - old;
    if from.rotation_deg == to.rotation_deg && from.scale == to.scale {
        let rounding = from.pivot != to.pivot && moved.length() < 1e-5 * (1.0 + old.length());
        let translation = child.translation + if rounding { Vec3::ZERO } else { moved };
        return (Transform { translation, ..child.clone() }, true);
    }
    // As the parent sees it, and from there to the parent's new place.
    let mut seen = child.clone();
    seen.translation -= old;
    let (seen, _) = groups::stretched(&seen, undone(from.rotation_deg), Vec3::ONE);
    let (mut placed, exact) = groups::stretched(&seen, to.rotation_deg, to.scale / from.scale);
    placed.translation += to.translation;
    (placed, exact)
}

/// The turn that takes another one back.
fn undone(turn_deg: Vec3) -> Vec3 {
    if turn_deg.to_array().iter().filter(|deg| **deg != 0.0).count() <= 1 {
        return -turn_deg;
    }
    let r = turn_deg.as_dvec3() * (std::f64::consts::PI / 180.0);
    let (x, y, z) = DQuat::from_euler(EulerRot::XYZ, r.x, r.y, r.z).inverse().to_euler(EulerRot::XYZ);
    glam::DVec3::new(x, y, z).map(f64::to_degrees).as_vec3()
}

/// Call this before parts are removed: what moved with them goes on with what they moved with themselves.
pub fn before_removal(scene: &mut Scene, removed: &HashSet<u64>) {
    let parents: HashMap<u64, Option<u64>> = scene.objects.iter().map(|o| (o.id, o.parent_id)).collect();
    for part in &mut scene.objects {
        for _ in 0..parents.len() {
            match part.parent_id {
                Some(id) if removed.contains(&id) => part.parent_id = parents.get(&id).copied().flatten(),
                _ => break,
            }
        }
    }
}

/// Call this before parts are joined to the one at `idx` and removed: what moved with them moves with the whole.
pub fn before_join(scene: &mut Scene, idx: usize, removed: &HashSet<u64>) {
    let whole = scene.objects[idx].id;
    let mut above = scene.objects[idx].parent_id;
    for _ in 0..scene.objects.len() {
        let Some(id) = above.filter(|id| removed.contains(id)) else { break };
        above = scene.objects.iter().find(|o| o.id == id).and_then(|o| o.parent_id);
    }
    for part in scene.objects.iter_mut().filter(|o| o.parent_id.is_some_and(|id| removed.contains(&id))) {
        part.parent_id = Some(whole);
    }
    // A part between the joined ones cannot be above and below the whole.
    scene.objects[idx].parent_id = None;
    let below = with_children(scene, whole);
    scene.objects[idx].parent_id = above.filter(|id| !below.contains(id));
}

/// The part and everything that moves with it.
pub fn with_children(scene: &Scene, id: u64) -> HashSet<u64> {
    let mut found = HashSet::from([id]);
    loop {
        let more = scene.objects.iter().filter(|o| o.parent_id.is_some_and(|p| found.contains(&p)) && !found.contains(&o.id));
        let more: Vec<u64> = more.map(|o| o.id).collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

// ------------------------------------------------------------------------------------- linked copies

/// The part that a part shares its shape with. All linked copies have the same one.
fn root(part: &SceneObject) -> u64 {
    part.instance_of.unwrap_or(part.id)
}

pub fn share_shape(a: &SceneObject, b: &SceneObject) -> bool {
    root(a) == root(b)
}

/// Changes with everything that linked copies share.
fn shape(part: &SceneObject) -> u64 {
    let mut hasher = DefaultHasher::new();
    (part.mesh.geometry_stamp(), part.mesh.colors.generation(), parametric::recipe_stamp(part)).hash(&mut hasher);
    hasher.finish().max(1)
}

/// Gives all linked copies the shape of the one that was changed.
fn share(scene: &mut Scene) {
    if scene.objects.iter().all(|o| o.instance_of.is_none()) {
        return;
    }
    let mut families: Vec<(u64, Vec<usize>)> = Vec::new();
    let mut known: HashMap<u64, usize> = HashMap::new();
    for (idx, part) in scene.objects.iter().enumerate() {
        let family = *known.entry(root(part)).or_insert_with(|| {
            families.push((root(part), Vec::new()));
            families.len() - 1
        });
        families[family].1.push(idx);
    }
    for (first, family) in families {
        // Without the first one, the next takes its place.
        let lead = family.iter().copied().find(|&i| scene.objects[i].id == first).unwrap_or(family[0]);
        let lead_id = scene.objects[lead].id;
        for &idx in &family {
            scene.objects[idx].instance_of = (idx != lead).then_some(lead_id);
        }
        if family.len() == 1 {
            scene.objects[lead].seen.shape = 0;
            continue;
        }
        let changed = family.iter().copied().find(|&i| {
            let part = &scene.objects[i];
            part.seen.shape != 0 && part.seen.shape != shape(part)
        });
        let from = changed.unwrap_or(lead);
        for &idx in &family {
            // Those that were not looked at yet, as in a project that was just opened, mostly have the shape already.
            let (source, part) = (&scene.objects[from], &scene.objects[idx]);
            let differs = changed.is_some() || (part.seen.shape == 0 && !same_shape(source, part));
            if idx != from && differs {
                let source = source.clone();
                let part = &mut scene.objects[idx];
                let same_faces = source.mesh.faces.len() == part.mesh.faces.len();
                let selected = same_faces.then(|| std::mem::take(&mut part.mesh.selected_faces));
                part.mesh = source.mesh.clone();
                part.mesh.clear_selection();
                part.mesh.selected_faces = selected.unwrap_or_default();
                part.mesh.bump_version();
                part.voxel_grid = source.voxel_grid.clone();
                parametric::copy_recipe(&source, part);
            }
            let part = &mut scene.objects[idx];
            parametric::made_for(part, lead_id);
            part.seen.shape = shape(part);
        }
    }
}

fn same_shape(a: &SceneObject, b: &SceneObject) -> bool {
    a.mesh.positions == b.mesh.positions
        && a.mesh.faces == b.mesh.faces
        && a.mesh.colors == b.mesh.colors
        && a.voxel_grid.is_some() == b.voxel_grid.is_some()
        && parametric::same_recipe(a, b)
}

/// Makes a copy share its shape with the part it was copied from.
pub fn link(scene: &mut Scene, of: usize, copy: usize) {
    scene.objects[copy].instance_of = Some(root(&scene.objects[of]));
    scene.objects[copy].seen.shape = 0;
}

/// Gives a linked copy a shape of its own.
pub fn unlink(scene: &mut Scene, idx: usize) -> Result<(), String> {
    let (id, name) = (scene.objects[idx].id, scene.objects[idx].name.clone());
    let others: Vec<usize> = (0..scene.objects.len()).filter(|&i| i != idx && share_shape(&scene.objects[i], &scene.objects[idx])).collect();
    let Some(&next) = others.first() else {
        return Err(format!("'{name}' shares its shape with no other part"));
    };
    if scene.objects[idx].instance_of.take().is_none() {
        let next_id = scene.objects[next].id;
        for other in others {
            scene.objects[other].instance_of = (other != next).then_some(next_id);
        }
        // Parts keep the cuts that were made where the first one stands.
        parametric::made_for(&mut scene.objects[idx], id);
    }
    scene.objects[idx].seen.shape = 0;
    Ok(())
}

// --------------------------------------------------------------------------------- copies of several

/// Gives copies of parts the links that the originals have among each other.
pub struct Relink<'a> {
    /// The new id of every part that was copied.
    ids: &'a HashMap<u64, u64>,
    /// Who leads the linked copies whose first part was not copied.
    leaders: HashMap<u64, u64>,
    /// Whether the copies are in the same scene, where they can go on moving with a part that was not copied.
    same_scene: bool,
}

impl<'a> Relink<'a> {
    pub fn new(ids: &'a HashMap<u64, u64>, same_scene: bool) -> Self {
        Self { ids, leaders: HashMap::new(), same_scene }
    }

    /// Links a copy of the part that had the id `old`, this parent, and shared its shape with `instance_of`.
    pub fn link(&mut self, copy: &mut SceneObject, old: u64, parent: Option<u64>, instance_of: Option<u64>) {
        copy.parent_id = parent.and_then(|id| self.ids.get(&id).copied().or(self.same_scene.then_some(id)));
        copy.instance_of = instance_of.filter(|first| *first != old).and_then(|first| {
            let leader = self.ids.get(&first).copied().unwrap_or_else(|| *self.leaders.entry(first).or_insert(copy.id));
            (leader != copy.id).then_some(leader)
        });
        copy.seen = Seen::default();
    }
}

/// Links copies of parts, given as (part, its copy), among each other as the originals are.
pub fn relink_copies(scene: &mut Scene, copies: &[(usize, usize)]) {
    let ids: HashMap<u64, u64> = copies.iter().map(|&(from, to)| (scene.objects[from].id, scene.objects[to].id)).collect();
    let mut relink = Relink::new(&ids, true);
    for &(from, to) in copies {
        let (old, parent, first) = (scene.objects[from].id, scene.objects[from].parent_id, scene.objects[from].instance_of);
        relink.link(&mut scene.objects[to], old, parent, first);
    }
}

// --------------------------------------------------------------------------------------------- tools

/// What `get_scene_info` says about the links of a part, and with `fully` also what hangs on it.
pub fn describe(scene: &Scene, idx: usize, fully: bool, facts: &mut Value) {
    let part = &scene.objects[idx];
    if let Some(parent) = part.parent_id {
        facts["parent_id"] = json!(parent);
    }
    if let Some(first) = part.instance_of {
        facts["instance_of"] = json!(first);
    }
    if part.transform.pivot != Vec3::ZERO {
        facts["pivot"] = json!(part.transform.pivot.to_array());
    }
    if !fully {
        return;
    }
    let list = |of: fn(&SceneObject) -> Option<u64>| {
        scene.objects.iter().filter(|o| of(o) == Some(part.id)).map(|o| o.id).collect::<Vec<_>>()
    };
    for (key, ids) in [("children", list(|o| o.parent_id)), ("instances", list(|o| o.instance_of))] {
        if !ids.is_empty() {
            facts[key] = json!(ids);
        }
    }
}

fn named(scene: &Scene, parts: &[usize]) -> String {
    match parts {
        [part] => format!("'{}'", scene.objects[*part].name),
        _ => format!("{} parts", parts.len()),
    }
}

/// The tools `set_parent`, `set_pivot`, `instantiate_object` and `make_unique`.
pub fn run(tool: &str, scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    if tool == "instantiate_object" {
        return instantiate(scene, history, args);
    }
    let mut parts = groups::parts(scene, args)?;
    let ids = |scene: &Scene, parts: &[usize]| parts.iter().map(|&i| scene.objects[i].id).collect::<Vec<_>>();
    match tool {
        "set_parent" => {
            let Some(parent) = args["parent_id"].as_u64() else {
                parts.retain(|&i| scene.objects[i].parent_id.is_some());
                if parts.is_empty() {
                    return Err("Nothing to detach: these parts move with no other. Pass `parent_id` to attach them to one".into());
                }
                history.record("MCP: set_parent", scene);
                for &i in &parts {
                    scene.objects[i].parent_id = None;
                }
                let what = named(scene, &parts);
                return Ok(IpcResponse::success(format!("Detached {what}"), json!({ "object_ids": ids(scene, &parts) })));
            };
            let above = scene.objects.iter().position(|o| o.id == parent).ok_or_else(|| format!("No part has id {parent}"))?;
            if groups::given(args) {
                // The parent can be one of the group.
                parts.retain(|&i| i != above);
            }
            if parts.is_empty() || parts.contains(&above) {
                return Err("A part cannot move with itself".into());
            }
            for &i in &parts {
                if with_children(scene, scene.objects[i].id).contains(&parent) {
                    return Err(format!("'{}' moves with '{}' already, so it cannot be the other way round", scene.objects[above].name, scene.objects[i].name));
                }
            }
            let relative = args["keep_world_transform"] == false;
            if !relative && parts.iter().all(|&i| scene.objects[i].parent_id == Some(parent)) {
                return Err(format!("{} already moves with '{}'", named(scene, &parts), scene.objects[above].name));
            }
            history.record("MCP: set_parent", scene);
            let place = scene.objects[above].transform.clone();
            for &i in &parts {
                let part = &mut scene.objects[i];
                if relative {
                    let (placed, exact) = carried(&part.transform, &Transform::default(), &place);
                    if !exact {
                        return Err(format!("'{}' is turned, so the scale of its new parent would skew it. Leave out keep_world_transform", part.name));
                    }
                    part.transform = placed;
                }
                part.parent_id = Some(parent);
                part.hidden_with_parent = false;
                part.seen = Seen { shape: part.seen.shape, ..Seen::default() };
            }
            let verb = if parts.len() == 1 { "moves" } else { "move" };
            Ok(IpcResponse::success(
                format!("{} {verb} with '{}' now", named(scene, &parts), scene.objects[above].name),
                json!({ "object_ids": ids(scene, &parts), "parent_id": parent }),
            ))
        }
        "set_pivot" => {
            let part = &scene.objects[parts[0]];
            let (low, high) = part.mesh.bounds();
            let middle = (low + high) * 0.5;
            let pivot = match (args["preset"].as_str(), args["pivot"].is_null()) {
                (Some(_), false) => return Err("Pass `pivot` or `preset`, not both".into()),
                (None, true) => return Err("Pass `pivot`, a point of the part in its own space, or a `preset`".into()),
                (None, false) => parse_vec3(&args["pivot"], Vec3::ZERO),
                (Some("center"), _) => middle,
                (Some("bottom_center"), _) => Vec3::new(middle.x, low.y, middle.z),
                (Some("top_center"), _) => Vec3::new(middle.x, high.y, middle.z),
                (Some("origin"), _) => Vec3::ZERO,
                (Some(other), _) => return Err(format!("Unknown preset '{other}'. Use center, bottom_center, top_center or origin")),
            };
            history.record("MCP: set_pivot", scene);
            let part = &mut scene.objects[parts[0]];
            if args["keep_world_position"] != false {
                part.transform.translation = part.transform.matrix().transform_point3(pivot);
            }
            part.transform.pivot = pivot;
            Ok(IpcResponse::success(
                format!("'{}' turns and scales about its new pivot, and its `position` is where that is", part.name),
                json!({ "object_id": part.id, "position": part.transform.translation.to_array(), "pivot": pivot.to_array() }),
            ))
        }
        _ => {
            history.record("MCP: make_unique", scene);
            for &i in &parts {
                unlink(scene, i)?;
            }
            let has = if parts.len() == 1 { "has a shape of its own" } else { "have shapes of their own" };
            Ok(IpcResponse::success(format!("{} {has} now", named(scene, &parts)), json!({ "object_ids": ids(scene, &parts) })))
        }
    }
}

fn instantiate(scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    let of = resolve_object_index(scene, args).filter(|&i| i < scene.objects.len());
    let of = of.ok_or("No matching or active object found (the part to copy)")?;
    let count = args["count"].as_u64().unwrap_or(1) as usize;
    let step = parse_vec3(&args["offset"], Vec3::new(0.6, 0.0, 0.6));
    if count > 1 && step == Vec3::ZERO {
        return Err("Every copy would be in the same place. Pass another `offset`".into());
    }
    let parent = args["parent_id"].as_u64();
    if let Some(id) = parent.filter(|id| !scene.objects.iter().any(|o| o.id == *id)) {
        return Err(format!("No part has id {id}"));
    }
    // Without `object_id`, the name says which part to copy.
    let name = args["name"].as_str().filter(|name| !args["object_id"].is_null() && !name.trim().is_empty());
    history.record("MCP: instantiate_object", scene);
    let start = args["position"].is_array().then(|| parse_vec3(&args["position"], Vec3::ZERO));
    let start = start.unwrap_or(scene.objects[of].transform.translation + step);
    let mut ids = Vec::new();
    for i in 0..count {
        let copy = scene.add_copy(of, Vec3::ZERO);
        link(scene, of, copy);
        let part = &mut scene.objects[copy];
        part.transform.translation = start + step * i as f32;
        part.transform.rotation_deg = parse_vec3(&args["rotation_deg"], part.transform.rotation_deg);
        part.transform.scale = parse_vec3(&args["scale"], part.transform.scale);
        if !args["color"].is_null() {
            part.color = parse_color(&args["color"], part.color);
        }
        part.parent_id = parent.or(part.parent_id);
        if let Some(name) = name {
            part.name = name.trim().to_string();
            scene.make_name_free(copy);
        }
        ids.push(scene.objects[copy].id);
    }
    scene.selected_object = scene.objects.iter().position(|o| Some(&o.id) == ids.last());
    let (copies, first) = (if count == 1 { "a linked copy".into() } else { format!("{count} linked copies") }, &scene.objects[of]);
    Ok(IpcResponse::success(
        format!("Made {copies} of '{}': a change to the shape of one changes them all", first.name),
        json!({ "object_id": ids[0], "object_ids": ids, "instance_of": root(first) }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comment_loop_tests::Editor;
    use crate::modeling::signed_volume;
    use glam::Mat4;

    fn ok(e: &mut Editor, tool: &str, args: Value) -> Value {
        let answer = e.call(tool, args.clone());
        assert!(answer.ok, "{tool} {args}: {}", answer.message);
        answer.data
    }

    #[track_caller]
    fn refused(e: &mut Editor, tool: &str, args: Value, why: &str) {
        let before: Vec<u64> = e.scene.objects.iter().map(crate::review::object_hash).collect();
        let answer = e.call(tool, args.clone());
        assert!(!answer.ok && answer.message.contains(why), "{tool} {args}: {}", answer.message);
        assert_eq!(before, e.scene.objects.iter().map(crate::review::object_hash).collect::<Vec<_>>());
    }

    /// A car with a wheel that has a cap, and a tree beside it. Their ids are 1 to 4.
    fn road() -> Editor {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        for (name, at, turn) in [
            ("Car/Body", [1.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
            ("Car/Wheel", [2.0, 0.5, 1.0], [90.0, 0.0, 30.0]),
            ("Car/Cap", [2.0, 0.5, 1.2], [90.0, 0.0, 0.0]),
            ("Tree", [9.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
        ] {
            ok(&mut e, "add_primitive", json!({"shape": "cube", "size": 1, "name": name, "position": at, "rotation_deg": turn}));
        }
        ok(&mut e, "set_parent", json!({"object_id": 2, "parent_id": 1}));
        ok(&mut e, "set_parent", json!({"object_id": 3, "parent_id": 2}));
        e
    }

    fn part(e: &Editor, id: u64) -> &SceneObject {
        e.scene.objects.iter().find(|o| o.id == id).unwrap()
    }

    fn at(e: &Editor, id: u64) -> [f32; 3] {
        part(e, id).transform.translation.to_array()
    }

    fn matrices(e: &Editor) -> Vec<Mat4> {
        e.scene.objects.iter().map(|o| o.transform.matrix()).collect()
    }

    #[track_caller]
    fn same(a: &[Mat4], b: &[Mat4]) {
        assert_eq!(a.len(), b.len());
        for (i, (a, b)) in a.iter().zip(b).enumerate() {
            assert!(a.abs_diff_eq(*b, 2e-4), "part {i}:\n{a}\ninstead of\n{b}");
        }
    }

    #[test]
    fn children_move_as_one_body_with_their_parent() {
        for change in [
            json!({"position": [4, 1, -2]}),
            json!({"rotation_deg": [0, 120, 0]}),
            json!({"rotation_deg": [30, 50, 70]}),
            json!({"scale": [2, 2, 2]}),
            json!({"position": [0, 3, 0], "rotation_deg": [10, 90, 0], "scale": [0.5, 0.5, 0.5]}),
        ] {
            let mut e = road();
            let before = matrices(&e);
            let mut args = change.clone();
            args["object_id"] = json!(1);
            let data = ok(&mut e, "transform_object", args);
            assert_eq!(data["also_moved"], json!([2, 3]));
            let after = matrices(&e);
            let whole = after[0] * before[0].inverse();
            same(&after, &[after[0], whole * before[1], whole * before[2], before[3]]);
            // One call is one step back, and the links hold after it.
            ok(&mut e, "undo", json!({}));
            same(&matrices(&e), &before);
            ok(&mut e, "redo", json!({}));
            same(&matrices(&e), &after);
            ok(&mut e, "transform_object", json!({"object_id": 1, "position": [1, 1, 0], "rotation_deg": [0, 0, 0], "scale": [1, 1, 1]}));
            same(&matrices(&e), &before);
        }
        // Turns of straight parts stay readable.
        let mut e = road();
        ok(&mut e, "transform_object", json!({"object_id": 2, "rotation_deg": [0, 0, 0]}));
        ok(&mut e, "transform_object", json!({"object_id": 1, "rotation_deg": [0, 120, 0]}));
        assert_eq!(part(&e, 2).transform.rotation_deg, Vec3::new(0.0, 120.0, 0.0));
        // Many small steps do not add up to an error.
        let mut e = road();
        let before = matrices(&e);
        for step in 1..=720 {
            ok(&mut e, "transform_object", json!({"object_id": 1, "rotation_deg": [step as f32 * 0.5, step, 0]}));
        }
        same(&matrices(&e), &before);
    }

    #[test]
    fn a_part_that_is_moved_itself_stays_there() {
        let mut e = road();
        ok(&mut e, "transform_object", json!({"object_id": 2, "position": [3, 0.5, 1]}));
        assert_eq!((at(&e, 1), at(&e, 2), at(&e, 3)), ([1.0, 1.0, 0.0], [3.0, 0.5, 1.0], [3.0, 0.5, 1.2]));
        // A whole group with a parent in it moves once.
        let data = ok(&mut e, "transform_object", json!({"group": "Car", "translate_delta": [0, 0, 5]}));
        assert!(data["also_moved"].is_null());
        assert_eq!((at(&e, 1), at(&e, 2), at(&e, 3)), ([1.0, 1.0, 5.0], [3.0, 0.5, 6.0], [3.0, 0.5, 6.2]));
        // In a batch every command counts on its own.
        ok(&mut e, "batch", json!({"commands": [
            {"tool": "transform_object", "args": {"object_id": 1, "translate_delta": [1, 0, 0]}},
            {"tool": "transform_object", "args": {"object_id": 2, "translate_delta": [0, 1, 0]}}
        ]}));
        assert_eq!((at(&e, 2), at(&e, 3)), ([4.0, 1.5, 6.0], [4.0, 1.5, 6.2]));
    }

    #[test]
    fn hiding_and_showing_a_parent_takes_the_others_along() {
        let mut e = road();
        ok(&mut e, "transform_object", json!({"object_id": 1, "visible": false}));
        assert_eq!(e.scene.objects.iter().map(|o| o.visible).collect::<Vec<_>>(), [false, false, false, true]);
        ok(&mut e, "transform_object", json!({"object_id": 1, "visible": true}));
        assert!(e.scene.objects.iter().all(|o| o.visible));
        // A part that was hidden on its own stays hidden, also in a project that was saved meanwhile.
        ok(&mut e, "transform_object", json!({"object_id": 3, "visible": false}));
        ok(&mut e, "transform_object", json!({"object_id": 1, "visible": false}));
        e.scene.objects = serde_json::from_value(json!(e.scene.objects)).unwrap();
        ok(&mut e, "transform_object", json!({"object_id": 1, "visible": true}));
        assert_eq!(e.scene.objects.iter().map(|o| o.visible).collect::<Vec<_>>(), [true, true, false, true]);
        // One that is shown while its parent is hidden has nothing to come back from.
        ok(&mut e, "transform_object", json!({"object_id": 1, "visible": false}));
        ok(&mut e, "transform_object", json!({"object_id": 2, "visible": true}));
        ok(&mut e, "transform_object", json!({"object_id": 2, "visible": false}));
        ok(&mut e, "transform_object", json!({"object_id": 1, "visible": true}));
        assert!(!part(&e, 2).visible);
    }

    #[test]
    fn a_stretch_that_would_skew_a_child_is_refused() {
        let mut e = road();
        ok(&mut e, "transform_object", json!({"object_id": 1, "scale": [2, 2, 2]}));
        refused(&mut e, "transform_object", json!({"object_id": 1, "scale": [2, 2, 3]}), "'Car/Wheel' is turned against 'Car/Body'");
        // Parts that are turned by quarters can follow.
        ok(&mut e, "transform_object", json!({"object_id": 2, "rotation_deg": [90, 0, 0]}));
        ok(&mut e, "transform_object", json!({"object_id": 1, "scale": [2, 4, 2]}));
        assert!(part(&e, 2).transform.scale.abs_diff_eq(Vec3::new(2.0, 2.0, 4.0), 1e-4), "{}", part(&e, 2).transform.scale);
    }

    #[test]
    fn links_that_make_no_sense_are_refused() {
        let mut e = road();
        refused(&mut e, "set_parent", json!({"object_id": 1, "parent_id": 1}), "cannot move with itself");
        refused(&mut e, "set_parent", json!({"object_id": 1, "parent_id": 3}), "'Car/Cap' moves with 'Car/Body' already");
        refused(&mut e, "set_parent", json!({"object_id": 2, "parent_id": 1}), "already moves with 'Car/Body'");
        refused(&mut e, "set_parent", json!({"object_id": 1, "parent_id": 77}), "No part has id 77");
        refused(&mut e, "set_parent", json!({"object_id": 4}), "Nothing to detach");
        refused(&mut e, "set_parent", json!({"object_id": 2, "parent_id": null, "keep_world_transform": false}), "`keep_world_transform` does nothing without parent_id");
        refused(&mut e, "instantiate_object", json!({"object_id": 2, "parent_id": 50}), "No part has id 50");
        refused(&mut e, "instantiate_object", json!({"object_id": 2, "count": 2, "offset": [0, 0, 0]}), "in the same place");
        refused(&mut e, "set_pivot", json!({"object_id": 2}), "Pass `pivot`");
        refused(&mut e, "set_pivot", json!({"object_id": 2, "pivot": [0, 0, 0], "preset": "center"}), "not both");
        refused(&mut e, "make_unique", json!({"object_id": 2}), "shares its shape with no other part");
        refused(&mut e, "array_object", json!({"object_id": 4, "count": 3, "instanced": true, "merge": true}), "`instanced` copies are parts of their own");
        refused(&mut e, "scatter_object", json!({"object_id": 4, "target_object_id": 1, "instanced": true, "merge": true}), "`instanced` copies are parts of their own");

        ok(&mut e, "set_parent", json!({"object_id": 2, "parent_id": null}));
        ok(&mut e, "transform_object", json!({"object_id": 1, "translate_delta": [1, 0, 0]}));
        assert_eq!(at(&e, 2), [2.0, 0.5, 1.0]);
        // A group can be tied to one of its own parts.
        let data = ok(&mut e, "set_parent", json!({"group": "Car", "parent_id": 1}));
        assert_eq!(data["object_ids"], json!([2, 3]));
        let facts = ok(&mut e, "get_scene_info", json!({}));
        assert_eq!((&facts["objects"][2]["parent_id"], &facts["objects"][0]["parent_id"]), (&json!(1), &Value::Null));
        assert_eq!(facts["objects"][0]["children"], json!([2, 3]));
    }

    #[test]
    fn a_place_can_count_from_the_parent() {
        let mut e = road();
        ok(&mut e, "transform_object", json!({"object_id": 1, "position": [5, 0, 0], "rotation_deg": [0, 90, 0], "scale": [2, 2, 2]}));
        ok(&mut e, "transform_object", json!({"object_id": 4, "position": [1, 0, 0]}));
        ok(&mut e, "set_parent", json!({"object_id": 4, "parent_id": 1, "keep_world_transform": false}));
        let tree = &part(&e, 4).transform;
        assert!(tree.translation.abs_diff_eq(Vec3::new(5.0, 0.0, -2.0), 1e-5) && tree.scale == Vec3::splat(2.0), "{tree:?}");
    }

    #[test]
    fn children_of_a_deleted_part_go_on_with_its_parent() {
        let mut e = road();
        let before = matrices(&e);
        ok(&mut e, "delete_object", json!({"object_id": 2}));
        assert_eq!(part(&e, 3).parent_id, Some(1));
        same(&matrices(&e), &[before[0], before[2], before[3]]);
        ok(&mut e, "delete_object", json!({"object_ids": [1]}));
        assert_eq!(part(&e, 3).parent_id, None);
        let mut e = road();
        assert_eq!(ok(&mut e, "delete_object", json!({"object_id": 1, "delete_children": true}))["deleted"], 3);
        assert_eq!(e.scene.objects.len(), 1);
        // What a part was joined to takes its children over.
        let mut e = road();
        ok(&mut e, "join_objects", json!({"object_ids": [1, 2]}));
        assert_eq!(part(&e, 3).parent_id, Some(1));
        // The other way round: the body moves with the wheel, and that with the cap.
        let turned_round = || {
            let mut e = road();
            ok(&mut e, "set_parent", json!({"object_ids": [2, 3]}));
            ok(&mut e, "set_parent", json!({"object_id": 2, "parent_id": 3}));
            ok(&mut e, "set_parent", json!({"object_id": 1, "parent_id": 2}));
            e
        };
        let mut e = turned_round();
        ok(&mut e, "join_objects", json!({"object_ids": [1, 2]}));
        assert_eq!(part(&e, 1).parent_id, Some(3));
        // The wheel is between the two: it moves with the whole, which moves with nothing then.
        let mut e = turned_round();
        ok(&mut e, "join_objects", json!({"object_ids": [1, 3]}));
        assert_eq!((part(&e, 1).parent_id, part(&e, 2).parent_id), (None, Some(1)));
    }

    #[test]
    fn taking_a_linked_copy_apart_leaves_the_others_whole() {
        let mut e = road();
        ok(&mut e, "array_object", json!({"object_id": 4, "count": 2, "offset": [0, 0, 3], "merge": true}));
        ok(&mut e, "instantiate_object", json!({"object_id": 4, "count": 2, "offset": [0, 5, 0]}));
        let whole = part(&e, 4).mesh.faces.len();
        // The first of them, which the others are tied to.
        let data = ok(&mut e, "separate_object", json!({"object_id": 4}));
        assert!(data["warnings"][0].as_str().unwrap().contains("linked copies are still whole"), "{data}");
        let faces: Vec<_> = e.scene.objects[3..].iter().map(|o| (o.mesh.faces.len(), o.instance_of)).collect();
        assert_eq!(faces, [(whole / 2, None), (whole, None), (whole, Some(5)), (whole / 2, None)]);
    }

    #[test]
    fn a_door_swings_about_its_hinge() {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        ok(&mut e, "add_primitive", json!({"shape": "cube", "size": 1, "name": "Door", "position": [0.5, 1, 0], "scale": [1, 2, 0.1]}));
        ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Knob", "size": 0.1, "position": [0.9, 1, 0.1]}));
        ok(&mut e, "set_parent", json!({"object_id": 2, "parent_id": 1}));
        let before = matrices(&e);
        let data = ok(&mut e, "set_pivot", json!({"object_id": 1, "pivot": [-0.5, 0, 0]}));
        assert_eq!((&data["position"], &data["pivot"]), (&json!([0.0, 1.0, 0.0]), &json!([-0.5, 0.0, 0.0])));
        same(&matrices(&e), &before);
        ok(&mut e, "transform_object", json!({"object_id": 1, "rotation_deg": [0, 90, 0]}));
        let (low, high) = crate::agent_tools::world_bounds(part(&e, 1)).unwrap();
        assert!(low.abs_diff_eq(Vec3::new(-0.05, 0.0, -1.0), 1e-5) && high.abs_diff_eq(Vec3::new(0.05, 2.0, 0.0), 1e-5), "{low} {high}");
        assert!(Vec3::from(at(&e, 2)).abs_diff_eq(Vec3::new(0.1, 1.0, -0.9), 1e-5), "{:?}", at(&e, 2));

        for (preset, y) in [("bottom_center", 0.0), ("center", 1.0), ("top_center", 2.0), ("origin", 1.0)] {
            let before = matrices(&e);
            let data = ok(&mut e, "set_pivot", json!({"object_id": 1, "preset": preset}));
            assert!((data["position"][1].as_f64().unwrap() - y).abs() < 1e-5, "{preset}: {data}");
            same(&matrices(&e), &before);
        }
        // Moving the pivot on purpose moves the part, and what moves with it.
        let (door, knob) = (at(&e, 1), at(&e, 2));
        ok(&mut e, "set_pivot", json!({"object_id": 1, "pivot": [0, -0.5, 0], "keep_world_position": false}));
        assert_eq!(at(&e, 1), door);
        assert!(Vec3::from(at(&e, 2)).abs_diff_eq(Vec3::from(knob) + Vec3::Y, 1e-5), "{:?}", at(&e, 2));
    }

    #[test]
    fn copies_in_an_array_turn_about_the_pivot() {
        // A petal beside the middle of the flower, as parts and as one.
        for merge in [false, true] {
            let mut e = Editor::new();
            e.scene = Scene::empty();
            ok(&mut e, "add_primitive", json!({"shape": "cube", "size": 1, "name": "Petal", "position": [2, 0, 0], "scale": [1, 0.2, 0.5]}));
            ok(&mut e, "set_pivot", json!({"object_id": 1, "pivot": [-2, 0, 0]}));
            ok(&mut e, "array_object", json!({"object_id": 1, "count": 4, "offset": [0, 0, 0], "rotation_deg": [0, 90, 0], "merge": merge}));
            let bounds: Vec<_> = e.scene.objects.iter().filter_map(crate::agent_tools::world_bounds).collect();
            let low = bounds.iter().fold(Vec3::INFINITY, |low, b| low.min(b.0));
            let high = bounds.iter().fold(Vec3::NEG_INFINITY, |high, b| high.max(b.1));
            assert!(low.abs_diff_eq(Vec3::new(-2.5, -0.1, -2.5), 1e-4) && high.abs_diff_eq(Vec3::new(2.5, 0.1, 2.5), 1e-4), "{merge}: {low} {high}");
        }
    }

    #[test]
    fn linked_copies_have_one_shape() {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        ok(&mut e, "add_extrude", json!({"name": "Post", "profile": [[0, 0], [1, 0], [1, 1], [0, 1]], "height": 1}));
        let row = ok(&mut e, "array_object", json!({"object_id": 1, "count": 3, "offset": [2, 0, 0], "instanced": true}));
        assert_eq!(row["object_ids"], json!([1, 2, 3]));
        ok(&mut e, "set_material", json!({"object_id": 3, "color": [1, 0, 0]}));
        let volumes = |e: &Editor| e.scene.objects.iter().map(|o| (signed_volume(&o.mesh) * 100.0).round() / 100.0).collect::<Vec<_>>();

        // Whichever is changed, all change. Places and colours stay.
        ok(&mut e, "update_part_recipe", json!({"object_id": 3, "params": {"height": 2}}));
        assert_eq!(volumes(&e), [2.0; 3]);
        ok(&mut e, "update_part_recipe", json!({"object_id": 1, "params": {"height": 3}}));
        assert_eq!(volumes(&e), [3.0; 3]);
        ok(&mut e, "add_modifier", json!({"object_id": 2, "modifier": {"type": "array", "count": 2, "offset": [0, 5, 0]}}));
        assert_eq!(volumes(&e), [6.0; 3]);
        ok(&mut e, "remove_modifier", json!({"object_id": 3, "index": 0}));
        assert_eq!(volumes(&e), [3.0; 3]);
        assert_eq!((at(&e, 3), part(&e, 3).color), ([4.0, 0.0, 0.0], [1.0, 0.0, 0.0]));
        let facts = ok(&mut e, "get_scene_info", json!({}))["objects"].clone();
        assert_eq!((&facts[0]["instances"], &facts[2]["instance_of"]), (&json!([2, 3]), &json!(1)));
        assert_eq!(facts[2]["recipe"]["params"]["height"], 3);

        let before = part(&e, 1).mesh.positions.clone();
        ok(&mut e, "edit_mesh", json!({"object_id": 2, "operation": "translate_selected", "select_faces": [0], "delta": [0, -1, 0]}));
        assert!(part(&e, 1).mesh.positions != before && [1, 3].iter().all(|id| part(&e, *id).mesh.positions == part(&e, 2).mesh.positions));
        assert!(e.scene.objects.iter().all(|o| o.recipe.is_none()), "the mesh is edited, so the recipe is gone for all");
        ok(&mut e, "undo", json!({}));
        assert_eq!(volumes(&e), [3.0; 3]);

        // Without the first, the others stay linked.
        ok(&mut e, "duplicate_object", json!({"object_id": 1}));
        assert!(part(&e, 4).instance_of.is_none());
        ok(&mut e, "delete_object", json!({"object_id": 1}));
        assert_eq!((part(&e, 2).instance_of, part(&e, 3).instance_of), (None, Some(2)));
        ok(&mut e, "update_part_recipe", json!({"object_id": 3, "params": {"height": 1}}));
        assert_eq!(volumes(&e), [1.0, 1.0, 3.0]);

        ok(&mut e, "instantiate_object", json!({"object_id": 3}));
        ok(&mut e, "make_unique", json!({"object_id": 2}));
        ok(&mut e, "update_part_recipe", json!({"object_id": 2, "params": {"height": 5}}));
        ok(&mut e, "update_part_recipe", json!({"object_id": 5, "params": {"height": 4}}));
        assert_eq!(volumes(&e), [5.0, 4.0, 3.0, 4.0]);
        ok(&mut e, "make_unique", json!({"object_id": 5}));
        assert!(e.scene.objects.iter().all(|o| o.instance_of.is_none()));
        refused(&mut e, "make_unique", json!({"object_id": 3}), "shares its shape with no other part");
    }

    #[test]
    fn live_cuts_of_linked_copies_follow_the_first() {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Wall", "size": 2}));
        ok(&mut e, "instantiate_object", json!({"object_id": 1, "offset": [5, 0, 0]}));
        ok(&mut e, "add_primitive", json!({"shape": "cube", "name": "Hole", "size": 1, "scale": [1, 1, 6]}));
        refused(&mut e, "add_modifier", json!({"object_id": 1, "modifier": {"type": "boolean", "cutter_object_id": 2}}), "cannot cut itself");
        ok(&mut e, "add_modifier", json!({"object_id": 1, "modifier": {"type": "boolean", "cutter_object_id": 3}}));
        let volumes = |e: &Editor| e.scene.objects[..2].iter().map(|o| (signed_volume(&o.mesh) * 100.0).round() / 100.0).collect::<Vec<_>>();
        assert_eq!(volumes(&e), [6.0, 6.0]);
        ok(&mut e, "transform_object", json!({"object_id": 3, "position": [1, 0, 0]}));
        assert_eq!(volumes(&e), [7.0, 7.0]);
        // Without the first one the cut stays as it is.
        ok(&mut e, "delete_object", json!({"object_id": 1}));
        assert_eq!(volumes(&e)[0], 7.0);
        ok(&mut e, "transform_object", json!({"object_id": 3, "position": [0, 0, 0]}));
        assert_eq!(volumes(&e)[0], 7.0);
    }

    #[test]
    fn scattered_copies_can_be_linked() {
        let mut e = road();
        ok(&mut e, "transform_object", json!({"object_id": 4, "scale": [0.1, 0.3, 0.1]}));
        ok(&mut e, "set_pivot", json!({"object_id": 4, "preset": "bottom_center"}));
        let data = ok(&mut e, "scatter_object", json!({"object_id": 4, "target_object_id": 1, "count": 5, "instanced": true, "min_normal_y": 0.5}));
        assert_eq!(data["object_ids"].as_array().unwrap().len(), 5);
        ok(&mut e, "edit_mesh", json!({"object_id": 4, "operation": "subdivide"}));
        for copy in &e.scene.objects[4..] {
            assert_eq!((copy.instance_of, copy.mesh.faces.len()), (Some(4), part(&e, 4).mesh.faces.len()));
            // They stand on the car with their pivot, which is the middle of their base.
            let (low, _) = crate::agent_tools::world_bounds(copy).unwrap();
            assert!((low.y - 1.5).abs() < 1e-3, "{low}");
        }
    }

    #[test]
    fn copies_of_a_group_are_linked_among_each_other() {
        let mut e = road();
        ok(&mut e, "instantiate_object", json!({"object_id": 2, "offset": [-2, 0, 0]}));
        let wheel = e.scene.objects.last().unwrap();
        assert_eq!((wheel.parent_id, wheel.instance_of), (Some(1), Some(2)));
        let links = |parts: &[SceneObject]| parts.iter().map(|o| (o.id, o.parent_id, o.instance_of)).collect::<Vec<_>>();
        let data = ok(&mut e, "duplicate_object", json!({"group": "Car"}));
        assert_eq!(data["group"], "Car 2");
        assert_eq!(links(&e.scene.objects[5..]), [(6, None, None), (7, Some(6), None), (8, Some(7), None), (9, Some(6), Some(7))]);
        // Without the body and the first wheel, each copy has the nearest it can have.
        ok(&mut e, "duplicate_object", json!({"object_ids": [3, 5]}));
        assert_eq!(links(&e.scene.objects[9..]), [(10, Some(2), None), (11, Some(1), None)]);

        let path = std::env::temp_dir().join(format!("links_{}.spatial.json", std::process::id()));
        crate::project::save(&path, &e.scene, &e.camera).unwrap();
        let before = links(&e.scene.objects);
        e.scene = crate::project::load(&path).unwrap().scene;
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(crate::project::backup_path(&path));
        assert_eq!(links(&e.scene.objects), before);
        ok(&mut e, "transform_object", json!({"object_id": 1, "translate_delta": [0, 0, 1]}));
        assert_eq!((at(&e, 2), at(&e, 5)), ([2.0, 0.5, 2.0], [0.0, 0.5, 2.0]));

        // An asset of the library has its own links and none to the scene it is from.
        let mut parts: Vec<SceneObject> = e.scene.objects[1..5].to_vec();
        let mut next = 100;
        parametric::renumber(&mut parts, || {
            next += 1;
            next
        });
        assert_eq!(links(&parts), [(101, None, None), (102, Some(101), None), (103, None, None), (104, None, Some(101))]);
    }

    #[test]
    fn instances_have_their_own_place_colour_and_parent() {
        let mut e = road();
        let data = ok(&mut e, "instantiate_object", json!({"object_id": 2, "name": "Spare", "count": 3, "position": [0, 0, 5], "offset": [0, 1, 0], "rotation_deg": [0, 0, 0], "scale": [2, 2, 2], "color": [0, 1, 0]}));
        assert_eq!((&data["object_ids"], &data["instance_of"]), (&json!([5, 6, 7]), &json!(2)));
        let spare = part(&e, 7);
        assert_eq!((spare.name.as_str(), spare.parent_id, spare.instance_of, spare.color), ("Spare 3", Some(1), Some(2), [0.0, 1.0, 0.0]));
        assert_eq!((at(&e, 7), spare.transform.rotation_deg, spare.transform.scale), ([0.0, 2.0, 5.0], Vec3::ZERO, Vec3::splat(2.0)));
        // A copy of a copy belongs to the same ones, and moves with what the original moves with.
        let data = ok(&mut e, "instantiate_object", json!({"name": "Car/Wheel"}));
        assert_eq!((data["instance_of"].as_u64(), part(&e, 8).parent_id), (Some(2), Some(1)));
        ok(&mut e, "instantiate_object", json!({"object_id": 7, "parent_id": 4}));
        assert_eq!((part(&e, 9).instance_of, part(&e, 9).parent_id), (Some(2), Some(4)));
        assert!(!e.call("instantiate_object", json!({"object_id": 2, "count": 257})).ok);
    }

    #[test]
    fn an_opened_project_is_left_as_it_is() {
        let mut e = road();
        ok(&mut e, "instantiate_object", json!({"object_id": 2, "count": 2}));
        ok(&mut e, "set_pivot", json!({"object_id": 1, "preset": "bottom_center"}));
        let places = matrices(&e);
        let path = std::env::temp_dir().join(format!("links_open_{}.spatial.json", std::process::id()));
        crate::project::save(&path, &e.scene, &e.camera).unwrap();
        e.scene = crate::project::load(&path).unwrap().scene;
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(crate::project::backup_path(&path));
        let stamps = |e: &Editor| e.scene.objects.iter().map(|o| (o.mesh.geometry_stamp(), o.mesh.version)).collect::<Vec<_>>();
        let before = stamps(&e);
        assert!(settle(&mut e.scene).moved.is_empty());
        assert_eq!(stamps(&e), before);
        same(&matrices(&e), &places);
        assert_eq!(part(&e, 1).transform.pivot, Vec3::new(0.0, -0.5, 0.0));
        ok(&mut e, "edit_mesh", json!({"object_id": 6, "operation": "subdivide"}));
        assert!([2, 5, 6].iter().all(|id| part(&e, *id).mesh.faces.len() == part(&e, 2).mesh.faces.len() && part(&e, *id).mesh.faces.len() > 6));
    }

    #[test]
    fn a_script_puts_linked_parts_where_it_says() {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        let code = "let x = param(\"x\", 0)\nemit(\"A\", cube(1), {position: [x, 0, 0]})\nemit(\"B\", cube(1), {position: [5, 0, 0]})";
        ok(&mut e, "run_geometry_script", json!({"code": code, "group": "G"}));
        ok(&mut e, "set_parent", json!({"object_id": 2, "parent_id": 1}));
        ok(&mut e, "run_geometry_script", json!({"code": code, "group": "G", "clear_group": true, "params": {"x": 1}}));
        assert_eq!((at(&e, 1), at(&e, 2), part(&e, 2).parent_id), ([1.0, 0.0, 0.0], [5.0, 0.0, 0.0], Some(1)));
        ok(&mut e, "transform_object", json!({"object_id": 1, "position": [2, 0, 0]}));
        assert_eq!(at(&e, 2), [6.0, 0.0, 0.0]);
    }

    #[test]
    fn a_revision_takes_linked_parts_back_too() {
        let mut e = road();
        let before = matrices(&e);
        ok(&mut e, "begin_revision", json!({"label": "Turn the car"}));
        ok(&mut e, "transform_object", json!({"object_id": 1, "rotation_deg": [0, 45, 0]}));
        let data = ok(&mut e, "finish_revision", json!({"summary": "Turned"}));
        let after = matrices(&e);
        let id = data["revision_id"].as_u64().or(data["id"].as_u64()).unwrap_or(1);
        ok(&mut e, "revert_revision", json!({"revision_id": id}));
        same(&matrices(&e), &before);
        ok(&mut e, "transform_object", json!({"object_id": 1, "rotation_deg": [0, 45, 0]}));
        same(&matrices(&e), &after);
    }
}
