//! Parts that remember how they were made, so their sizes can be changed later without building
//! them again: a recipe (`PartRecipe`) makes the mesh, and a list of modifiers (`Modifier`)
//! works on it in order.
//!
//! The mesh of such a part is always what its recipe and modifiers give. `refresh` keeps it so:
//! it runs after every tool call and after every edit in the window, makes a part again when
//! something it depends on has changed (its size in the scene, the part a live boolean cuts
//! with), and lets go of the recipe when the mesh itself was edited, painted or sculpted.
use crate::agent_tools::{REAL_SIZE_OPS, array_args, deform_args, edit_mesh_op, merged_array};
use crate::history::UndoHistory;
use crate::ipc::{IpcResponse, resolve_object_index};
use crate::mesh::Mesh;
use crate::modeling::{self, BooleanOp, axis_index};
use crate::scene::{Scene, SceneObject};
use crate::{generators, modeling_ops, script, tool_check, tool_effect};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

/// Makes the mesh of a part before its modifiers.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PartRecipe {
    /// The arguments of the tool `add_<kind>` that are about the shape.
    Generator { kind: String, params: Value },
    /// A mesh from elsewhere, such as an import or an edited part.
    BaseMesh { mesh: Box<Mesh> },
    /// A geometry script that makes one mesh, and its parameters.
    Script { code: String, params: Value },
}

/// The generators a recipe can use, with the tools whose arguments they take.
const GENERATORS: &[(&str, &str)] = &[
    ("primitive", "add_primitive"),
    ("extrude", "add_extrude"),
    ("lathe", "add_lathe"),
    ("sweep", "add_sweep"),
    ("loft", "add_loft"),
    ("sdf", "add_sdf_mesh"),
];

/// Arguments of those tools that belong to the part and not to its shape.
const NOT_SHAPE: &[&str] = &["name", "color", "position", "rotation_deg", "scale", "flat_shading"];

impl PartRecipe {
    /// The recipe of a part that the tool `add_<kind>` makes with `args`.
    pub fn of_call(kind: &str, args: &Value) -> Self {
        let given = args.as_object().into_iter().flatten();
        let params: Map<_, _> = given.filter(|(key, _)| !NOT_SHAPE.contains(&key.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
        Self::Generator { kind: kind.into(), params: params.into() }
    }

    /// The same recipe with other values. `null` takes one out.
    fn changed(&self, patch: &Map<String, Value>, replace: bool, code: Option<&str>) -> Option<Self> {
        let (Self::Generator { params, .. } | Self::Script { params, .. }) = self else { return None };
        let mut params = if replace { Map::new() } else { params.as_object().cloned().unwrap_or_default() };
        for (key, value) in patch {
            if value.is_null() { params.remove(key) } else { params.insert(key.clone(), value.clone()) };
        }
        let params = params.into();
        Some(match self {
            Self::Script { code: old, .. } => Self::Script { code: code.unwrap_or(old).into(), params },
            Self::Generator { kind, .. } => Self::Generator { kind: kind.clone(), params },
            Self::BaseMesh { .. } => return None,
        })
    }

    /// Refuses what the tool would refuse too.
    pub fn check(&self) -> Result<(), String> {
        let (kind, params) = match self {
            Self::Generator { kind, params } => (kind, params),
            Self::Script { code, params } => return script::check(code, params),
            Self::BaseMesh { .. } => return Ok(()),
        };
        let names = || GENERATORS.iter().map(|g| g.0).collect::<Vec<_>>().join(", ");
        let (_, tool) = GENERATORS.iter().find(|g| g.0 == kind).ok_or_else(|| format!("No recipe kind '{kind}'. Use {}", names()))?;
        if let Some(key) = NOT_SHAPE.iter().find(|key| !params[**key].is_null()) {
            return Err(format!("`{key}` is not part of the shape; it belongs to the part"));
        }
        tool_check::check_args(tool, params)?;
        tool_effect::check(tool, params, &Scene::empty())
    }

    pub fn mesh(&self) -> Result<Mesh, String> {
        match self {
            Self::BaseMesh { mesh } => Ok((**mesh).clone()),
            Self::Script { code, params } => script::mesh(code, params),
            Self::Generator { kind, params } => match kind.as_str() {
                "primitive" => generators::primitive(params),
                "extrude" => generators::extrude(params),
                "lathe" => generators::lathe(params),
                "sweep" => generators::sweep(params),
                "loft" => generators::loft(params),
                "sdf" => generators::sdf(params),
                other => Err(format!("No recipe kind '{other}'")),
            },
        }
    }

    /// For answers, without long lists. Scripts only when asked for.
    fn summary(&self, with_code: bool) -> Value {
        match self {
            Self::Script { code, params } if with_code => json!({ "kind": "script", "params": shortened(params), "code": code }),
            Self::Script { params, .. } => json!({ "kind": "script", "params": shortened(params) }),
            Self::Generator { kind, params } => json!({ "kind": kind, "params": shortened(params) }),
            Self::BaseMesh { mesh } => json!({ "kind": "mesh", "faces": mesh.faces.len() }),
        }
    }
}

/// A value with lists of many items replaced by their count.
fn shortened(value: &Value) -> Value {
    match value {
        Value::Array(items) if items.len() > 24 => json!(format!("{} items", items.len())),
        Value::Array(items) => items.iter().map(shortened).collect(),
        Value::Object(fields) => fields.iter().map(|(k, v)| (k.clone(), shortened(v))).collect::<Map<_, _>>().into(),
        other => other.clone(),
    }
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

/// One step on top of a recipe. It takes the options of a tool and does what that tool does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Modifier {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub enabled: bool,
    #[serde(flatten)]
    pub options: Map<String, Value>,
}

/// The modifiers: their name, the tool that does the same, and the options they take of it.
const MODIFIERS: &[(&str, &str, &[&str])] = &[
    ("bevel_edges", "edit_mesh", &["width", "segments", "angle_deg"]),
    ("solidify", "edit_mesh", &["thickness", "offset"]),
    ("bisect", "edit_mesh", &["plane_point", "plane_normal", "clear_inner", "clear_outer", "fill"]),
    ("smooth", "edit_mesh", &["strength", "iterations"]),
    ("subdivide_smooth", "edit_mesh", &["levels"]),
    ("decimate", "edit_mesh", &["ratio", "triangles"]),
    ("bend", "deform_object", &["axis", "toward", "angle_deg"]),
    ("twist", "deform_object", &["axis", "angle_deg"]),
    ("taper", "deform_object", &["axis", "factor"]),
    ("displace", "deform_object", &["amplitude", "frequency", "octaves", "seed"]),
    ("lattice", "deform_object", &["resolution", "points", "offsets"]),
    ("mirror", "mirror_object", &["axis"]),
    ("array", "array_object", &["count", "offset", "rotation_deg", "scale"]),
    ("boolean", "boolean", &["operation", "cutter_object_id"]),
];

/// The names of the modifiers, for the tool list.
pub fn modifier_kinds() -> Vec<&'static str> {
    MODIFIERS.iter().map(|m| m.0).collect()
}

/// What each modifier takes, for the tool list.
pub fn modifier_options() -> String {
    MODIFIERS.iter().map(|(kind, _, options)| format!("{kind}: {}", options.join(", "))).collect::<Vec<_>>().join(". ")
}

impl Modifier {
    /// Reads a modifier from a tool call and refuses what its tool would refuse.
    pub fn read(value: &Value) -> Result<Self, String> {
        let mut modifier: Self = serde_json::from_value(value.clone()).map_err(|e| format!("A modifier is an object with a `type`: {e}"))?;
        modifier.options.retain(|_, value| !value.is_null());
        let names = || modifier_kinds().join(", ");
        let kind = &modifier.kind;
        let (_, tool, options) = MODIFIERS.iter().find(|m| m.0 == kind).ok_or_else(|| format!("No modifier '{kind}'. Use {}", names()))?;
        if let Some(key) = modifier.options.keys().find(|key| !options.contains(&key.as_str())) {
            return Err(format!("{kind} has no `{key}`. It takes: {}", options.join(", ")));
        }
        let mut args = modifier.options.clone();
        match *tool {
            "edit_mesh" => drop(args.insert("operation".into(), json!(kind))),
            "deform_object" => drop(args.insert("mode".into(), json!(kind))),
            "array_object" => drop(args.entry("count").or_insert(json!(3))),
            "boolean" => {
                args.entry("operation").or_insert(json!("subtract"));
                let cutter = args.remove("cutter_object_id").ok_or("boolean needs `cutter_object_id`, the part to cut with")?;
                args.insert("tool_object_id".into(), cutter);
            }
            _ => {}
        }
        let args = Value::Object(args);
        let refused = |e: String| format!("{kind}: {}", e.replace("tool_object_id", "cutter_object_id"));
        tool_check::check_args(tool, &args).map_err(refused)?;
        tool_effect::check(tool, &args, &Scene::empty()).map_err(refused)?;
        Ok(modifier)
    }

    /// Changes a mesh that is not part of a scene, at the size it has.
    pub fn apply_once(&self, mesh: &mut Mesh) -> Result<(), String> {
        let part = SceneObject::new_mesh(0, "", Mesh::default(), [1.0; 3]);
        self.apply(mesh, &part, &[])?;
        mesh.recalculate_normals();
        Ok(())
    }

    /// The part a live boolean works with.
    fn cutter(&self) -> Option<u64> {
        (self.kind == "boolean").then(|| self.options.get("cutter_object_id")?.as_u64())?
    }

    /// Returns whether it did anything; a cutter that is somewhere else does not.
    fn apply(&self, mesh: &mut Mesh, part: &SceneObject, objects: &[SceneObject]) -> Result<bool, String> {
        let args = &Value::Object(self.options.clone());
        let scale = part.transform.scale;
        let real_size = |mesh: &mut Mesh, edit: &dyn Fn(&mut Mesh) -> Result<(), String>| {
            modeling::stretch(mesh, scale.abs());
            let done = edit(mesh);
            modeling::stretch(mesh, scale.abs().recip());
            done
        };
        let edit = |mesh: &mut Mesh| match edit_mesh_op(&self.kind, mesh, args) {
            Some(done) => done.map(|_| ()),
            None => Err("this app has no such modifier".into()),
        };
        match self.kind.as_str() {
            "bend" | "twist" | "taper" | "displace" | "lattice" => {
                let (axis, deform) = deform_args(&self.kind, args)?;
                real_size(mesh, &|mesh| modeling_ops::deform(mesh, axis, deform.clone()).map(|_| ()))?;
            }
            "mirror" => {
                modeling::add_mirrored_half(mesh, axis_index(args["axis"].as_str().unwrap_or("x"))?);
            }
            "array" => {
                let (count, step) = array_args(args)?;
                *mesh = merged_array(mesh, scale, count, step)?.0;
            }
            "boolean" => {
                let id = self.cutter().ok_or("needs `cutter_object_id`")?;
                let cutter = objects.iter().find(|o| o.id == id).ok_or_else(|| format!("no part has id {id}"))?;
                let operation = BooleanOp::parse(args["operation"].as_str().unwrap_or("subtract"))?;
                let (place, cutter_place) = (part.transform.matrix(), cutter.transform.matrix());
                match modeling::boolean(mesh, place, &cutter.mesh, cutter_place, operation, cutter.color) {
                    Ok(cut) => *mesh = cut,
                    // It may be on its way somewhere else: the part is whole until it gets there.
                    Err(e) if e == modeling::NOTHING_TO_CUT => return Ok(false),
                    Err(e) => return Err(e),
                }
            }
            kind if REAL_SIZE_OPS.contains(&kind) => real_size(mesh, &edit)?,
            _ => edit(mesh)?,
        }
        if mesh.faces.is_empty() {
            return Err("leaves nothing of the part".into());
        }
        Ok(true)
    }
}

impl PartRecipe {
    /// A mesh it starts from, which has to be as sound as the mesh of a part.
    pub fn base_mesh(&self) -> Option<&Mesh> {
        match self {
            Self::BaseMesh { mesh } => Some(mesh),
            Self::Generator { .. } | Self::Script { .. } => None,
        }
    }
}

/// What the mesh of a part came out as, and from what, when it was made last.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Made {
    /// The part it was made for; a copy of that part has another id.
    part: u64,
    /// Everything outside the recipe that it depends on.
    inputs: u64,
    mesh: u64,
    /// Changes whenever one of these may have changed, and is quick to compare.
    #[serde(skip)]
    stamp: u64,
    /// What the recipe gave, to do only the modifiers again when something else has changed.
    #[serde(skip)]
    base: Option<Mesh>,
}

/// Sums numbers up in one. Written to project files, so it must not depend on the version of the
/// standard library as its hashers may.
struct Sum(u64);

impl Sum {
    fn add(&mut self, n: u64) {
        self.0 = (self.0 ^ n).wrapping_mul(0x0000_0100_0000_01b3);
        self.0 ^= self.0 >> 32;
    }

    fn floats<'a>(&mut self, values: impl IntoIterator<Item = &'a f32>) {
        values.into_iter().for_each(|v| self.add(v.to_bits().into()));
    }
}

impl Made {
    /// Whether there is nothing to remember, as for parts without a recipe.
    pub fn is_empty(&self) -> bool {
        self.part == 0
    }
}

fn mesh_hash(mesh: &Mesh) -> u64 {
    let mut sum = Sum(0xcbf2_9ce4_8422_2325);
    sum.add(mesh.positions.len() as u64);
    mesh.positions.iter().for_each(|p| sum.floats(p.as_ref()));
    sum.floats(mesh.colors.iter().flatten());
    for face in mesh.faces.iter() {
        sum.add(face.len() as u64);
        face.iter().for_each(|&v| sum.add(v as u64));
    }
    sum.0
}

/// A number for everything outside the recipe that the mesh of a part depends on, with `of_mesh`
/// standing for the mesh of a cutter.
fn inputs(part: &SceneObject, objects: &[SceneObject], of_mesh: impl Fn(&Mesh) -> u64) -> u64 {
    let mut sum = Sum(0xcbf2_9ce4_8422_2325);
    for modifier in part.modifiers.iter().filter(|m| m.enabled) {
        sum.floats(part.transform.scale.as_ref());
        let Some(id) = modifier.cutter() else { continue };
        sum.add(id);
        if let Some(cutter) = objects.iter().find(|o| o.id == id) {
            sum.floats(&part.transform.matrix().to_cols_array());
            sum.floats(&cutter.transform.matrix().to_cols_array());
            sum.floats(&cutter.color);
            sum.add(of_mesh(&cutter.mesh));
        }
    }
    sum.0
}

fn stamp(part: &SceneObject, objects: &[SceneObject]) -> u64 {
    let of_mesh = |mesh: &Mesh| {
        let mut hasher = DefaultHasher::new();
        (mesh.geometry_stamp(), mesh.colors.generation()).hash(&mut hasher);
        hasher.finish()
    };
    let mut hasher = DefaultHasher::new();
    (part.id, of_mesh(&part.mesh), inputs(part, objects, of_mesh)).hash(&mut hasher);
    // 0 stands for never.
    hasher.finish().max(1)
}

/// Notes that the mesh of a part is what its recipe and modifiers give.
fn note_made(scene: &mut Scene, idx: usize) {
    let base = scene.objects[idx].made.base.take();
    let part = &scene.objects[idx];
    let made = Made {
        part: part.id,
        inputs: inputs(part, &scene.objects, mesh_hash),
        mesh: mesh_hash(&part.mesh),
        stamp: stamp(part, &scene.objects),
        base,
    };
    scene.objects[idx].made = made;
}

/// Gives a part that was just made by the tool `add_<kind>` its recipe.
pub fn remember(scene: &mut Scene, idx: usize, kind: &str, args: &Value) {
    scene.objects[idx].recipe = Some(PartRecipe::of_call(kind, args));
    note_made(scene, idx);
}

/// `remember` for a part that is made by a script.
pub fn remember_script(scene: &mut Scene, idx: usize, code: &str, params: &Value) {
    scene.objects[idx].recipe = Some(PartRecipe::Script { code: code.into(), params: params.clone() });
    note_made(scene, idx);
}

/// Leaves only the mesh.
fn let_go(part: &mut SceneObject) {
    part.recipe = None;
    part.modifiers.clear();
    part.made = Made::default();
}

struct Built {
    mesh: Mesh,
    /// What the recipe gave before the modifiers.
    base: Mesh,
    /// The modifiers that did nothing.
    idle: Vec<usize>,
}

/// The mesh that the recipe and modifiers of a part give.
fn make(part: &SceneObject, objects: &[SceneObject]) -> Result<Built, String> {
    let build = || {
        let recipe = part.recipe.as_ref().ok_or("The part has no recipe")?;
        let base = part.made.base.clone().map_or_else(|| recipe.mesh(), Ok)?;
        let (mut mesh, mut idle) = (base.clone(), Vec::new());
        for (i, modifier) in part.modifiers.iter().enumerate().filter(|(_, m)| m.enabled) {
            let done = modifier.apply(&mut mesh, part, objects);
            if !done.map_err(|e| format!("Modifier {i} ({}): {e}", modifier.kind))? {
                idle.push(i);
            }
        }
        mesh.clear_selection();
        mesh.recalculate_normals();
        mesh.bump_version();
        Ok(Built { mesh, base, idle })
    };
    // This also runs outside tool calls, where a mistake would close the window.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(build))
        .unwrap_or_else(|_| Err("An error in the app stopped it. Try other values".into()))
}

/// Brings every part with a recipe up to date. Returns what an agent or the user should know.
pub fn refresh(scene: &mut Scene) -> Vec<String> {
    let (mut notes, mut copies) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    for idx in 0..scene.objects.len() {
        refresh_part(scene, idx, &mut seen, &mut notes, &mut copies);
    }
    if let Some(first) = copies.first() {
        notes.push(match copies.len() - 1 {
            0 => format!("'{first}' is a copy without the part it was cut with, so its modifiers are applied now"),
            more => format!("'{first}' and {more} more are copies without the part they were cut with, so their modifiers are applied now"),
        });
    }
    notes
}

fn refresh_part(
    scene: &mut Scene,
    idx: usize,
    seen: &mut HashSet<usize>,
    notes: &mut Vec<String>,
    copies: &mut Vec<String>,
) {
    // The first of several linked copies is made, and the others get its shape (see `links`).
    if scene.objects[idx].recipe.is_none() || scene.objects[idx].instance_of.is_some() || !seen.insert(idx) {
        return;
    }
    // What it cuts with comes first.
    let cutters: Vec<u64> = scene.objects[idx].modifiers.iter().filter(|m| m.enabled).filter_map(Modifier::cutter).collect();
    for id in &cutters {
        if let Some(cutter) = scene.objects.iter().position(|o| o.id == *id) {
            refresh_part(scene, cutter, seen, notes, copies);
        }
    }
    let part = &scene.objects[idx];
    if part.made.stamp == stamp(part, &scene.objects) {
        return;
    }
    let (name, count) = (part.name.clone(), part.modifiers.len());
    let mut finish = |scene: &mut Scene, why: &str| {
        let_go(&mut scene.objects[idx]);
        if count > 0 {
            let what = if count == 1 { "its modifier is".into() } else { format!("its {count} modifiers are") };
            notes.push(format!("'{name}' keeps its shape and {what} applied now: {why}"));
        }
    };
    if part.made.part != 0 {
        if mesh_hash(&part.mesh) != part.made.mesh {
            return finish(scene, "its mesh was changed after them");
        }
        if part.made.part != part.id && part.modifiers.iter().any(|m| m.cutter().is_some()) {
            copies.push(name);
            return let_go(&mut scene.objects[idx]);
        }
        if cutters.iter().any(|id| scene.objects.iter().all(|o| o.id != *id)) {
            return finish(scene, "the part it was cut with is gone");
        }
        if inputs(part, &scene.objects, mesh_hash) != part.made.inputs {
            match make(part, &scene.objects) {
                Ok(built) => {
                    let part = &mut scene.objects[idx];
                    part.mesh = built.mesh;
                    part.made.base = Some(built.base);
                    part.voxel_grid = None;
                }
                Err(e) => notes.push(format!("'{name}' keeps the shape it had, because it could not be made again. {e}")),
            }
        }
    }
    note_made(scene, idx);
}

/// Gives all these parts new ids. Links and live booleans among them go on with the new ones; a part that is
/// cut by something else keeps its shape only.
pub fn renumber(parts: &mut [SceneObject], mut new_id: impl FnMut() -> u64) {
    // Parts that were just imported may all have the same id.
    let new: Vec<u64> = parts.iter().map(|_| new_id()).collect();
    let ids: HashMap<u64, u64> = parts.iter().map(|part| part.id).zip(new.iter().copied()).collect();
    let mut relink = crate::links::Relink::new(&ids, false);
    for (part, id) in parts.iter_mut().zip(new) {
        let old = std::mem::replace(&mut part.id, id);
        let (parent, first) = (part.parent_id, part.instance_of);
        relink.link(part, old, parent, first);
        follow(part, old, &ids);
    }
}

/// Lets copies of parts, given as (part, its copy), cut each other as the originals do.
pub fn relink_copies(scene: &mut Scene, copies: &[(usize, usize)]) {
    let ids: HashMap<u64, u64> = copies.iter().map(|&(from, to)| (scene.objects[from].id, scene.objects[to].id)).collect();
    for &(from, to) in copies {
        let old = scene.objects[from].id;
        follow(&mut scene.objects[to], old, &ids);
    }
}

/// Points the live booleans of a part that had the id `old` to the new ids of their cutters.
fn follow(part: &mut SceneObject, old: u64, ids: &HashMap<u64, u64>) {
    if part.modifiers.iter().filter_map(Modifier::cutter).any(|id| !ids.contains_key(&id)) {
        return let_go(part);
    }
    for modifier in &mut part.modifiers {
        if let Some(id) = modifier.cutter() {
            modifier.options.insert("cutter_object_id".into(), json!(ids[&id]));
        }
    }
    if part.made.part == old {
        part.made.part = part.id;
    }
}

/// The parts that other parts are cut with.
pub fn cutters(parts: &[SceneObject]) -> HashSet<u64> {
    parts.iter().flat_map(|part| part.modifiers.iter().filter_map(Modifier::cutter)).collect()
}

/// For telling two versions of a part apart.
pub fn hash_recipe(part: &SceneObject, hasher: &mut impl Hasher) {
    hash_recipe_with(part, hasher, |mesh| mesh_hash(mesh));
}

fn hash_recipe_with<T: Hash>(part: &SceneObject, hasher: &mut impl Hasher, of_mesh: impl Fn(&Mesh) -> T) {
    match &part.recipe {
        Some(PartRecipe::Generator { kind, params }) => (kind, params.to_string()).hash(hasher),
        Some(PartRecipe::Script { code, params }) => (code, params.to_string()).hash(hasher),
        Some(PartRecipe::BaseMesh { mesh }) => of_mesh(mesh).hash(hasher),
        None => {}
    }
    for modifier in &part.modifiers {
        (&modifier.kind, modifier.enabled, Value::Object(modifier.options.clone()).to_string()).hash(hasher);
    }
}

/// Changes with the recipe and the modifiers of a part, and is quick to compare.
pub fn recipe_stamp(part: &SceneObject) -> u64 {
    let mut hasher = DefaultHasher::new();
    hash_recipe_with(part, &mut hasher, |mesh| mesh.geometry_stamp());
    hasher.finish()
}

pub fn same_recipe(a: &SceneObject, b: &SceneObject) -> bool {
    let hash = |part| {
        let mut hasher = DefaultHasher::new();
        hash_recipe(part, &mut hasher);
        hasher.finish()
    };
    hash(a) == hash(b)
}

/// Gives a linked copy the recipe of the one that was changed.
pub fn copy_recipe(from: &SceneObject, to: &mut SceneObject) {
    to.recipe = from.recipe.clone();
    to.modifiers = from.modifiers.clone();
    to.made = from.made.clone();
}

/// Notes which part the mesh was made for. Linked copies are all made for the first of them, and one that gets
/// a shape of its own is a copy like any other: what it is cut with stays with the first.
pub fn made_for(part: &mut SceneObject, id: u64) {
    if part.made.part != 0 {
        part.made.part = id;
    }
}

/// What `get_scene_info` says about how a part is made. The code of a script is only in what it says
/// about a single part.
pub fn describe(part: &SceneObject, facts: &mut Value, with_code: bool) {
    if let Some(recipe) = &part.recipe {
        facts["recipe"] = recipe.summary(with_code);
    }
    if !part.modifiers.is_empty() {
        facts["modifiers"] = shortened(&json!(part.modifiers));
    }
}

/// Refuses modifiers that cut with a part that is not there, or with one that depends on the part.
fn check_cutters(scene: &Scene, id: u64, modifiers: &[Modifier]) -> Result<(), String> {
    let mut next: Vec<u64> = modifiers.iter().filter_map(Modifier::cutter).collect();
    let mut seen = HashSet::new();
    while let Some(cutter) = next.pop() {
        let find = |id: u64| scene.objects.iter().find(|o| o.id == id);
        let Some(part) = find(cutter) else {
            return Err(format!("boolean: no part has id {cutter}"));
        };
        // A linked copy has the same shape, so a cut would change what it is cut with.
        if cutter == id || find(id).is_some_and(|own| crate::links::share_shape(own, part)) {
            return Err("boolean: a part cannot cut itself, also not through linked copies or the parts it cuts with".into());
        }
        if seen.insert(cutter) {
            next.extend(part.modifiers.iter().filter_map(Modifier::cutter));
        }
    }
    Ok(())
}

/// The tools `update_part_recipe`, `set_modifiers`, `add_modifier`, `remove_modifier` and
/// `apply_modifiers`.
pub fn run(tool: &str, scene: &mut Scene, history: &mut UndoHistory, args: &Value) -> Result<IpcResponse, String> {
    let idx = resolve_object_index(scene, args).filter(|&i| i < scene.objects.len());
    let idx = idx.ok_or("No matching or active object found")?;
    let mut part = scene.objects[idx].clone();
    let how = |part: &SceneObject| {
        let recipe = part.recipe.as_ref().filter(|r| r.base_mesh().is_none());
        (recipe.map(|r| json!(r)), part.modifiers.clone())
    };
    let before = how(&part);
    if part.recipe.is_none() && matches!(tool, "set_modifiers" | "add_modifier") {
        let mut mesh = part.mesh.clone();
        mesh.clear_selection();
        part.recipe = Some(PartRecipe::BaseMesh { mesh: Box::new(mesh) });
    }
    let done = match tool {
        "update_part_recipe" => {
            let none = Map::new();
            let (patch, code) = (args["params"].as_object().unwrap_or(&none), args["code"].as_str());
            let now = part.recipe.take();
            let recipe = match (args["kind"].as_str(), now) {
                (Some("script"), Some(script @ PartRecipe::Script { .. })) => Some(script),
                (Some("script"), _) if code.is_none() => return Err("kind: script needs `code`".into()),
                (Some("script"), _) => Some(PartRecipe::Script { code: String::new(), params: json!({}) }),
                (Some(kind), Some(PartRecipe::Generator { kind: now, params })) if kind == now => {
                    Some(PartRecipe::Generator { kind: now, params })
                }
                (Some(kind), _) => Some(PartRecipe::Generator { kind: kind.into(), params: json!({}) }),
                (None, now) => now,
            };
            if code.is_some() && !matches!(recipe, Some(PartRecipe::Script { .. })) {
                return Err("`code` is for parts that a script makes. Pass kind: script to make this one with it".into());
            }
            let recipe = recipe.and_then(|recipe| recipe.changed(patch, args["replace"] == true, code)).ok_or_else(|| {
                format!("'{}' has no recipe, because it was not made by a generator or its mesh was edited since. Pass `kind` and all `params` to make it anew", part.name)
            })?;
            recipe.check()?;
            part.recipe = Some(recipe);
            part.made.base = None;
            "Changed the recipe of"
        }
        "set_modifiers" => {
            let list = args["modifiers"].as_array().ok_or("set_modifiers needs `modifiers`, a list")?;
            let read = |(i, m): (usize, &Value)| Modifier::read(m).map_err(|e| format!("Modifier {i}: {e}"));
            part.modifiers = list.iter().enumerate().map(read).collect::<Result<_, _>>()?;
            "Set the modifiers of"
        }
        "add_modifier" => {
            let modifier = Modifier::read(&args["modifier"])?;
            let end = part.modifiers.len();
            let at = args["index"].as_u64().map_or(end, |i| i as usize);
            if at > end {
                return Err(format!("`index` can be 0 to {end} here, got {at}"));
            }
            part.modifiers.insert(at, modifier);
            "Added a modifier to"
        }
        "remove_modifier" => {
            let count = part.modifiers.len();
            let at = args["index"].as_u64().ok_or("remove_modifier needs `index`")? as usize;
            if at >= count {
                return Err(match count {
                    0 => format!("'{}' has no modifiers", part.name),
                    _ => format!("'{}' has the modifiers 0 to {}, got {at}", part.name, count - 1),
                });
            }
            part.modifiers.remove(at);
            "Removed a modifier of"
        }
        "apply_modifiers" => {
            if part.recipe.is_none() {
                return Err(format!("'{}' has no recipe or modifiers to apply", part.name));
            }
            history.record("MCP: apply_modifiers", scene);
            let_go(&mut scene.objects[idx]);
            return Ok(IpcResponse::success(
                format!("'{}' is a plain mesh now", part.name),
                json!({"object_id": part.id, "applied_modifiers": part.modifiers.len(), "faces": part.mesh.faces.len()}),
            ));
        }
        other => return Err(format!("Unknown tool '{other}'")),
    };
    if how(&part) == before {
        return Err(format!("Nothing would change: '{}' is made this way already", part.name));
    }
    check_cutters(scene, part.id, &part.modifiers)?;
    let Built { mesh, base, idle } = make(&part, &scene.objects)?;
    part.mesh = mesh;
    part.made.base = Some(base);
    part.voxel_grid = None;
    history.record(format!("MCP: {tool}"), scene);
    scene.objects[idx] = part;
    note_made(scene, idx);
    let part = &mut scene.objects[idx];
    if part.modifiers.is_empty() && part.recipe.as_ref().is_some_and(|r| r.base_mesh().is_some()) {
        // Back to the mesh it was before its first modifier.
        let_go(part);
    }
    let part = &scene.objects[idx];
    let mut data = json!({
        "object_id": part.id,
        "vertices": part.mesh.positions.len(),
        "faces": part.mesh.faces.len(),
    });
    if let Some((low, high)) = crate::agent_tools::world_bounds(part) {
        data["world_bounds_min"] = json!(crate::agent_tools::round3(low));
        data["world_bounds_max"] = json!(crate::agent_tools::round3(high));
    }
    describe(part, &mut data, false);
    if !idle.is_empty() {
        let cutters: Vec<u64> = idle.iter().filter_map(|&i| part.modifiers.get(i)?.cutter()).collect();
        data["warnings"] = json!([format!(
            "The part is not cut by {cutters:?} where that is now. It will be once they overlap; measure tells how far apart they are"
        )]);
    }
    Ok(IpcResponse::success(format!("{done} '{}'", part.name), data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comment_loop_tests::Editor;
    use crate::modeling::signed_volume;
    use crate::project;

    fn editor() -> Editor {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        e
    }

    fn done(e: &mut Editor, tool: &str, args: Value) -> Value {
        let answer = e.call(tool, args.clone());
        assert!(answer.ok, "{tool} {args}: {}", answer.message);
        answer.data
    }

    fn add(e: &mut Editor, tool: &str, args: Value) -> u64 {
        done(e, tool, args)["object_id"].as_u64().unwrap()
    }

    fn part(e: &Editor, id: u64) -> &SceneObject {
        e.scene.objects.iter().find(|o| o.id == id).unwrap()
    }

    /// The volume of a closed part at its size in the scene.
    fn volume(e: &Editor, id: u64) -> f32 {
        let part = part(e, id);
        let report = modeling_ops::check_mesh(&part.mesh);
        assert!(report.watertight && report.inconsistent_edges == 0, "'{}': {report:?}", part.name);
        signed_volume(&part.mesh).abs() * part.transform.scale.abs().element_product()
    }

    #[track_caller]
    fn close(a: f32, b: f32) {
        assert!((a - b).abs() < 2e-3 * b.abs().max(0.1), "{a} instead of {b}");
    }

    /// A block of 2 m with a hole of 1 x 1 m that goes through it along Z.
    fn block_with_hole(e: &mut Editor) -> (u64, u64) {
        let block = add(e, "add_primitive", json!({"shape": "cube", "size": 2, "name": "House/Wall"}));
        let cutter = add(e, "add_primitive", json!({"shape": "cube", "size": 1, "scale": [1, 1, 6], "name": "House/Window"}));
        done(e, "add_modifier", json!({"object_id": block, "modifier": {"type": "boolean", "cutter_object_id": cutter}}));
        close(volume(e, block), 6.0);
        (block, cutter)
    }

    #[test]
    fn a_recipe_changes_under_its_modifiers() {
        let mut e = editor();
        let shape = json!({"type": "rounded_rect", "width": 0.4, "height": 0.2, "radius": 0.04});
        let id = add(&mut e, "add_extrude", json!({"profile_shape": shape, "height": 1, "color": [1, 0, 0], "position": [1, 0, 0]}));
        let set = json!({"object_id": id, "modifiers": [
            {"type": "bevel_edges", "width": 0.02, "angle_deg": 35},
            {"type": "array", "count": 4, "offset": [0.6, 0, 0]}
        ]});
        let set = done(&mut e, "set_modifiers", set);
        assert_eq!(set["modifiers"][1]["count"], 4);
        let pieces = |e: &mut Editor| done(e, "check_mesh", json!({"object_id": id}))["parts"][0]["connected_pieces"].clone();
        assert_eq!(pieces(&mut e), 4);

        let taller = done(&mut e, "update_part_recipe", json!({"object_id": id, "params": {"height": 2}}));
        assert_eq!(taller["world_bounds_max"][1], 2.0);
        assert_eq!(taller["recipe"]["params"]["profile_shape"]["width"], 0.4);
        assert!(taller["recipe"]["params"]["color"].is_null());
        assert_eq!(pieces(&mut e), 4);
        done(&mut e, "add_modifier", json!({"object_id": id, "index": 0, "modifier": {"type": "taper", "factor": 0.8}}));
        let info = done(&mut e, "get_scene_info", json!({}));
        assert_eq!(info["objects"][0]["modifiers"][0]["type"], "taper");
        done(&mut e, "remove_modifier", json!({"object_id": id, "index": 2}));
        assert_eq!(pieces(&mut e), 1);
        for _ in 0..2 {
            done(&mut e, "undo", json!({}));
        }
        assert_eq!((part(&e, id).modifiers.len(), pieces(&mut e)), (2, json!(4)));

        let other = json!({"object_id": id, "kind": "primitive", "params": {"shape": "cube", "size": 1}});
        done(&mut e, "update_part_recipe", other);
        done(&mut e, "set_modifiers", json!({"object_id": id, "modifiers": []}));
        close(volume(&e, id), 1.0);
        let applied = done(&mut e, "apply_modifiers", json!({"object_id": id}));
        assert_eq!(applied["applied_modifiers"], 0);
        let said = e.call("apply_modifiers", json!({"object_id": id})).message;
        assert!(said.contains("no recipe or modifiers to apply"), "{said}");
        let said = e.call("update_part_recipe", json!({"object_id": id, "params": {"size": 2}})).message;
        assert!(said.contains("has no recipe"), "{said}");
    }

    #[test]
    fn a_modifier_does_what_its_tool_does() {
        for (kind, options) in [
            ("bevel_edges", json!({"width": 0.1, "segments": 2})),
            ("solidify", json!({"thickness": 0.1, "offset": 1})),
            ("bisect", json!({"plane_point": [0.3, 0.5, 0], "plane_normal": [1, 1, 0], "clear_outer": true})),
            ("smooth", json!({"strength": 0.7})),
            ("subdivide_smooth", json!({})),
            ("decimate", json!({"triangles": 6})),
            ("bend", json!({"axis": "x", "toward": "y", "angle_deg": 30})),
            ("twist", json!({})),
            ("taper", json!({"factor": 0.2})),
            ("displace", json!({"amplitude": 0.2, "seed": 7})),
            ("lattice", json!({"points": [{"ijk": [0, 1, 0], "delta": [0.5, 0, 0]}]})),
            ("mirror", json!({"axis": "x"})),
            ("array", json!({"offset": [0.5, 0, 2], "rotation_deg": [0, 30, 0]})),
        ] {
            let made = |modifier: bool| {
                let mut e = editor();
                // Half a wedge, stretched, and turned by where it is.
                let wedge = json!([[0, 0], [1, 0], [0, 1]]);
                let id = add(&mut e, "add_extrude", json!({"profile": wedge, "height": 1, "scale": [1, 3, 0.5], "rotation_deg": [0, 40, 0]}));
                let mut args = options.clone();
                if modifier {
                    args["type"] = json!(kind);
                    done(&mut e, "add_modifier", json!({"object_id": id, "modifier": args}));
                } else {
                    let (_, tool, _) = MODIFIERS.iter().find(|m| m.0 == kind).unwrap();
                    args["object_id"] = json!(id);
                    match *tool {
                        "edit_mesh" => args["operation"] = json!(kind),
                        "deform_object" => args["mode"] = json!(kind),
                        "array_object" => (args["merge"], args["count"]) = (json!(true), json!(3)),
                        _ => {}
                    }
                    done(&mut e, tool, args);
                }
                part(&e, id).clone()
            };
            let (live, once) = (made(true), made(false));
            assert!(live.recipe.is_some() && once.recipe.is_none(), "{kind}");
            let plain = Mesh::default();
            assert_ne!(mesh_hash(&live.mesh), mesh_hash(&plain));
            assert_eq!(live.mesh.faces, once.mesh.faces, "{kind}");
            let apart = live.mesh.positions.iter().zip(once.mesh.positions.iter()).map(|(a, b)| a.distance(*b)).fold(0.0, f32::max);
            assert!(apart < 1e-5, "{kind}: {apart}");
        }
    }

    #[test]
    fn a_live_hole_follows_what_cuts_it() {
        let mut e = editor();
        let (wall, window) = block_with_hole(&mut e);
        // Half out, then out, then back.
        done(&mut e, "transform_object", json!({"object_id": window, "position": [1, 0, 0]}));
        close(volume(&e, wall), 7.0);
        done(&mut e, "transform_object", json!({"object_ids": [window], "translate_delta": [4, 0, 0]}));
        close(volume(&e, wall), 8.0);
        done(&mut e, "align_object", json!({"object_id": window, "target_object_id": wall, "x": "center"}));
        close(volume(&e, wall), 6.0);
        done(&mut e, "transform_object", json!({"object_id": wall, "position": [0.75, 0, 0]}));
        close(volume(&e, wall), 8.0 - 0.75 * 2.0);
        // Both together change nothing.
        done(&mut e, "transform_object", json!({"group": "House", "translate_delta": [5, 1, 2], "rotate_delta_deg": [0, 50, 0]}));
        close(volume(&e, wall), 6.5);
        done(&mut e, "undo", json!({}));
        done(&mut e, "undo", json!({}));
        close(volume(&e, wall), 6.0);
        // Another shape, by its recipe and by hand.
        done(&mut e, "update_part_recipe", json!({"object_id": window, "params": {"size": 0.5}}));
        close(volume(&e, wall), 7.5);
        done(&mut e, "edit_mesh", json!({"object_id": window, "operation": "scale_selected", "select_faces": [0, 1, 2, 3, 4, 5], "scale": [2, 2, 2]}));
        assert!(part(&e, window).recipe.is_none());
        close(volume(&e, wall), 6.0);
        // And through another live hole: a pillar stays in the window.
        let pillar = add(&mut e, "add_primitive", json!({"shape": "cube", "size": 0.5, "scale": [1, 4, 8]}));
        done(&mut e, "add_modifier", json!({"object_id": window, "modifier": {"type": "boolean", "cutter_object_id": pillar}}));
        close(volume(&e, wall), 7.0);
        done(&mut e, "transform_object", json!({"object_id": pillar, "scale": [0.5, 4, 8]}));
        close(volume(&e, wall), 6.5);
        for cutter in [wall, window, pillar] {
            let refused = e.call("add_modifier", json!({"object_id": pillar, "modifier": {"type": "boolean", "cutter_object_id": cutter}}));
            assert!(!refused.ok && refused.message.contains("cannot cut itself"), "{}", refused.message);
        }

        // Without the window the hole stays as it was.
        let gone = done(&mut e, "delete_object", json!({"object_id": window}));
        assert!(gone["warnings"][0].as_str().unwrap().contains("the part it was cut with is gone"), "{gone}");
        assert!(part(&e, wall).recipe.is_none());
        close(volume(&e, wall), 6.5);
        done(&mut e, "undo", json!({}));
        done(&mut e, "transform_object", json!({"object_id": window, "position": [9, 0, 0]}));
        close(volume(&e, wall), 8.0);
    }

    #[test]
    fn an_edited_mesh_is_never_replaced_by_its_recipe() {
        for (tool, args) in [
            ("edit_mesh", json!({"operation": "extrude", "select_faces_by_normal": [0, 1, 0], "distance": 0.5})),
            ("deform_object", json!({"mode": "taper"})),
            ("sculpt_stroke", json!({"brush": "inflate", "point": [1, 1, 1], "radius": 1.5, "strength": 1})),
            ("voxel_brush", json!({"operation": "subtract_sphere", "center": [1, 1, 1], "radius": 0.5})),
            ("voxel_remesh", json!({"resolution": 16})),
            ("paint_faces", json!({"faces": [0], "color": [1, 0, 0]})),
            ("set_material", json!({"bake_ao": true})),
            ("mirror_object", json!({"axis": "x"})),
            ("array_object", json!({"count": 2, "offset": [3, 0, 0], "merge": true})),
        ] {
            let mut e = editor();
            let id = add(&mut e, "add_primitive", json!({"shape": "cube", "size": 2}));
            done(&mut e, "add_modifier", json!({"object_id": id, "modifier": {"type": "bisect", "plane_normal": [1, 0, 0], "clear_inner": true}}));
            let mut args = args;
            args["object_id"] = json!(id);
            let answer = done(&mut e, tool, args);
            assert!(answer["warnings"].to_string().contains("its modifier is applied now"), "{tool}: {answer}");
            let edited = mesh_hash(&part(&e, id).mesh);
            assert!(part(&e, id).recipe.is_none() && part(&e, id).modifiers.is_empty(), "{tool}");
            done(&mut e, "transform_object", json!({"object_id": id, "scale": [1, 2, 1]}));
            assert_eq!(mesh_hash(&part(&e, id).mesh), edited, "{tool}");
        }
        // What only changes the look or the place leaves it alone.
        let mut e = editor();
        let id = add(&mut e, "add_primitive", json!({"shape": "cube", "size": 2}));
        for (tool, args) in [
            ("set_material", json!({"color": [1, 0, 0], "pattern": "bricks"})),
            ("transform_object", json!({"scale": [1, 2, 1], "new_name": "Box"})),
            ("select_faces", json!({"mode": "all"})),
            ("set_texture", json!({"text": "A", "side": "front"})),
        ] {
            let mut args = args;
            args["object_id"] = json!(id);
            assert!(done(&mut e, tool, args)["warnings"].as_array().is_none_or(Vec::is_empty));
            assert!(part(&e, id).recipe.is_some(), "{tool}");
        }
        // The parts of a part are parts of their own.
        done(&mut e, "add_modifier", json!({"object_id": id, "modifier": {"type": "array", "offset": [3, 0, 0]}}));
        done(&mut e, "separate_object", json!({"object_id": id}));
        assert!(e.scene.objects.len() == 3 && e.scene.objects.iter().all(|o| o.recipe.is_none() && o.modifiers.is_empty()));
    }

    #[test]
    fn a_bevel_keeps_its_width_when_the_part_is_stretched() {
        let mut e = editor();
        let id = add(&mut e, "add_primitive", json!({"shape": "cube", "size": 1}));
        done(&mut e, "add_modifier", json!({"object_id": id, "modifier": {"type": "bevel_edges", "width": 0.1}}));
        done(&mut e, "transform_object", json!({"object_id": id, "scale": [4, 1, 2]}));
        let part = part(&e, id);
        let size = part.transform.scale;
        let near = |v: f32, edge: f32| (v.abs() - edge).abs() < 1e-4;
        for p in part.mesh.positions.iter().map(|p| *p * size) {
            let half = size * 0.5;
            assert!([0, 1, 2].iter().all(|&i| near(p[i], half[i]) || near(p[i], half[i] - 0.1)), "{p}");
        }

        // Too wide for the part as it is now: it keeps its shape and says so.
        let before = mesh_hash(&part.mesh);
        let thin = done(&mut e, "transform_object", json!({"object_id": id, "scale": [4, 0.1, 2]}));
        assert!(thin["warnings"][0].as_str().unwrap().contains("could not be made again. Modifier 0 (bevel_edges)"), "{thin}");
        assert_eq!(mesh_hash(&self::part(&e, id).mesh), before);
        let quiet = done(&mut e, "transform_object", json!({"object_id": id, "position": [1, 0, 0]}));
        assert!(quiet["warnings"].is_null(), "{quiet}");
        done(&mut e, "transform_object", json!({"object_id": id, "scale": [1, 1, 1]}));
        assert_ne!(mesh_hash(&self::part(&e, id).mesh), before);
    }

    #[test]
    fn copies_have_holes_of_their_own() {
        let mut e = editor();
        let (wall, window) = block_with_hole(&mut e);
        // A copy of the wall alone keeps the hole, wherever it is.
        let alone = done(&mut e, "duplicate_object", json!({"object_id": wall}));
        assert!(alone["warnings"][0].as_str().unwrap().contains("is a copy without the part it was cut with"), "{alone}");
        let copy = e.scene.objects.last().unwrap().id;
        close(volume(&e, copy), 6.0);
        done(&mut e, "delete_object", json!({"object_id": copy}));

        // A copy of both is cut by its own window.
        let both = done(&mut e, "duplicate_object", json!({"group": "House"}));
        assert!(both["warnings"].is_null(), "{both}");
        let ids: Vec<u64> = both["object_ids"].as_array().unwrap().iter().map(|id| id.as_u64().unwrap()).collect();
        done(&mut e, "transform_object", json!({"object_id": ids[1], "translate_delta": [0, 9, 0]}));
        close(volume(&e, ids[0]), 8.0);
        close(volume(&e, wall), 6.0);
        done(&mut e, "transform_object", json!({"object_id": window, "translate_delta": [0, 9, 0]}));
        close(volume(&e, wall), 8.0);
        done(&mut e, "undo", json!({}));

        // So is an asset; the window stays hidden.
        done(&mut e, "transform_object", json!({"object_id": window, "visible": false}));
        let pick = |id: u64| e.scene.objects.iter().position(|o| o.id == id).unwrap();
        let parts = [pick(wall), pick(window)].map(|i| e.scene.objects[i].clone()).to_vec();
        let mut ids = 1..;
        let mut saved = parts.clone();
        renumber(&mut saved, || ids.next().unwrap());
        let mut scene = Scene::empty();
        let other = scene.add_mesh_object("Other", Mesh::cube(3.0), [1.0; 3]);
        scene.objects[other].transform.translation.x = 50.0;
        let added = crate::library::add_parts(&mut scene, "House", saved);
        assert!(refresh(&mut scene).is_empty());
        scene.objects[added[1]].transform.translation.y = 9.0;
        assert!(refresh(&mut scene).is_empty());
        close(signed_volume(&scene.objects[added[0]].mesh), 8.0);

        // Alone, the wall is not cut by whatever has the number of the window there.
        let mut scene = Scene::empty();
        scene.next_id = window;
        scene.add_mesh_object("Other", Mesh::cube(3.0), [1.0; 3]);
        assert_eq!(scene.objects[0].id, window);
        let added = crate::library::add_parts(&mut scene, "Wall", parts[..1].to_vec());
        refresh(&mut scene);
        close(signed_volume(&scene.objects[added[0]].mesh), 6.0);
    }

    #[test]
    fn saved_parts_can_still_be_changed() {
        let mut e = editor();
        let (wall, window) = block_with_hole(&mut e);
        let ball = add(&mut e, "add_primitive", json!({"shape": "sphere", "position": [9, 0, 0]}));
        done(&mut e, "paint_faces", json!({"object_id": ball, "faces": [0, 1, 2], "color": [1, 0, 0]}));
        done(&mut e, "add_modifier", json!({"object_id": ball, "modifier": {"type": "mirror", "axis": "x", "enabled": false}}));
        let path = std::env::temp_dir().join(format!("parametric_{}.spatial.json", std::process::id()));
        project::save(&path, &e.scene, &e.camera).unwrap();
        let loaded = project::load(&path).unwrap().scene;
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(project::backup_path(&path));
        let hashes = |scene: &Scene| scene.objects.iter().map(crate::review::object_hash).collect::<Vec<_>>();
        assert_eq!(hashes(&loaded), hashes(&e.scene));
        e.scene = loaded;
        assert!(refresh(&mut e.scene).is_empty());
        assert!(e.scene.objects.iter().all(|o| o.recipe.is_some()));
        done(&mut e, "transform_object", json!({"object_id": window, "position": [9, 0, 0]}));
        close(volume(&e, wall), 8.0);
    }

    #[test]
    fn a_hole_can_be_set_up_before_its_cutter_is_in_place() {
        let mut e = editor();
        let wall = add(&mut e, "add_primitive", json!({"shape": "cube", "size": 2}));
        let window = add(&mut e, "add_primitive", json!({"shape": "cube", "size": 1, "scale": [1, 1, 6], "position": [9, 0, 0]}));
        let hole = json!({"type": "boolean", "cutter_object_id": window});
        let set = done(&mut e, "add_modifier", json!({"object_id": wall, "modifier": hole}));
        assert!(set["warnings"][0].as_str().unwrap().contains("not cut by [2]"), "{set}");
        close(volume(&e, wall), 8.0);
        let moved = done(&mut e, "transform_object", json!({"object_id": window, "position": [0, 0, 0]}));
        assert!(moved["warnings"].is_null(), "{moved}");
        close(volume(&e, wall), 6.0);

        // Many copies of it are one warning, and they all keep the hole.
        let row = done(&mut e, "array_object", json!({"object_id": wall, "count": 4, "offset": [5, 0, 0]}));
        assert_eq!(row["warnings"].as_array().unwrap().len(), 1, "{row}");
        assert!(row["warnings"][0].as_str().unwrap().contains("and 2 more are copies"), "{row}");
        for id in row["object_ids"].as_array().unwrap() {
            close(volume(&e, id.as_u64().unwrap()), 6.0);
        }
    }

    #[test]
    fn a_plain_part_gets_its_mesh_back_without_modifiers() {
        let mut e = editor();
        let corners = json!([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]]);
        let id = add(&mut e, "add_mesh", json!({"vertices": corners, "faces": [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]]}));
        let before = part(&e, id).mesh.clone();
        done(&mut e, "add_modifier", json!({"object_id": id, "modifier": {"type": "subdivide_smooth", "levels": 2}}));
        assert!(part(&e, id).mesh.faces.len() > 40);
        // A broken mesh to start from is as bad as a broken part.
        let mut broken = e.scene.clone();
        if let Some(PartRecipe::BaseMesh { mesh }) = &mut broken.objects[0].recipe {
            mesh.faces.push(vec![0, 1, 99]);
        }
        assert!(broken.validate().unwrap_err().contains("Invalid mesh"));
        done(&mut e, "set_modifiers", json!({"object_id": id, "modifiers": []}));
        let part = part(&e, id);
        assert_eq!((&part.mesh.positions, &part.mesh.faces), (&before.positions, &before.faces));
        assert!(part.recipe.is_none() && part.made.is_empty());
    }

    #[test]
    fn modifiers_and_recipes_that_make_no_sense_are_refused() {
        let mut e = editor();
        let id = add(&mut e, "add_primitive", json!({"shape": "cube", "size": 1, "name": "Box"}));
        let before = serde_json::to_string(&e.scene.objects).unwrap();
        for (modifier, wanted) in [
            (json!({"type": "bevel"}), "No modifier 'bevel'. Use bevel_edges"),
            (json!({"width": 0.1}), "needs `type`"),
            (json!({"type": "bevel_edges", "widht": 0.1}), "bevel_edges has no `widht`. It takes: width, segments, angle_deg"),
            (json!({"type": "bevel_edges", "width": "wide"}), "`width` must be a number"),
            (json!({"type": "bevel_edges", "width": 3}), "fits here"),
            (json!({"type": "solidify", "thickness": 0}), "`thickness` must be more than 0"),
            (json!({"type": "array", "offset": [0, 0, 0]}), "same place"),
            (json!({"type": "lattice"}), "lattice needs `points`"),
            (json!({"type": "boolean"}), "needs `cutter_object_id`"),
            (json!({"type": "boolean", "cutter_object_id": 99}), "no part has id 99"),
            (json!({"type": "boolean", "cutter_object_id": "Box"}), "`cutter_object_id` must be a whole number"),
            (json!({"type": "bisect", "plane_point": [0, 9, 0], "clear_inner": true}), "everything on that side"),
            (json!({"type": "mirror", "axis": "w"}), "axis"),
            (json!({"type": "mirror", "enabled": "no"}), "true or false"),
        ] {
            let answer = e.call("add_modifier", json!({"object_id": id, "modifier": modifier}));
            assert!(!answer.ok && answer.message.contains(wanted), "{modifier}: {}", answer.message);
            let answer = e.call("set_modifiers", json!({"object_id": id, "modifiers": [modifier]}));
            assert!(!answer.ok && answer.message.contains(wanted), "{modifier}: {}", answer.message);
        }
        for (args, wanted) in [
            (json!({"params": {"sise": 2}}), "add_primitive has no argument `sise`; did you mean `size`?"),
            (json!({"params": {"color": [1, 0, 0]}}), "`color` is not part of the shape"),
            (json!({"params": {"shape": "blob"}}), "Unknown primitive shape 'blob'"),
            (json!({"params": {"shape": null}}), "needs `shape`"),
            (json!({"kind": "lathe", "params": {"segments": 8}}), "needs one of `profile`"),
            (json!({"kind": "blob", "params": {}}), "No recipe kind 'blob'"),
        ] {
            let mut args = args;
            args["object_id"] = json!(id);
            let answer = e.call("update_part_recipe", args.clone());
            assert!(!answer.ok && answer.message.contains(wanted), "{args}: {}", answer.message);
        }
        for (tool, args, wanted) in [
            ("set_modifiers", json!({"modifiers": []}), "Nothing would change"),
            ("update_part_recipe", json!({"params": {}}), "Nothing would change"),
            ("update_part_recipe", json!({"params": {"size": 1}}), "Nothing would change"),
            ("remove_modifier", json!({"index": 0}), "'Box' has no modifiers"),
            ("add_modifier", json!({"index": 3, "modifier": {"type": "mirror"}}), "`index` can be 0 to 0"),
        ] {
            let answer = e.call(tool, args);
            assert!(!answer.ok && answer.message.contains(wanted), "{tool}: {}", answer.message);
        }
        assert_eq!(serde_json::to_string(&e.scene.objects).unwrap(), before);
    }
}
