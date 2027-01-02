//! Non-destructive parametric part recipes (`PartRecipe`) and stackable geometry modifiers
//! (`Modifier`), allowing agents to tweak dimensions, curve inputs, bevels, arrays, deformers,
//! and live booleans without deleting and rebuilding parts from scratch.
use crate::curves::{CurveMode, resample_closed_ring_3d, sample_2d_shape, sample_curve_2d, sample_curve_3d, sample_path_commands_2d};
use crate::mesh::Mesh;
use crate::modeling::{BooleanOp, axis_index};
use crate::modeling_ops::{self as ops, Deform};
use crate::scene::{Scene, SceneObject};
use glam::{Mat4, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// Declarative recipe that regenerates an object's base mesh before its modifier stack runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PartRecipe {
    /// Procedural generator (`primitive`, `extrude`, `lathe`, `sweep`, `loft`) with JSON parameters.
    Generator {
        kind: String,
        params: Value,
    },
    /// Captured base mesh for arbitrary/imported parts so modifiers can still be non-destructive.
    BaseMesh {
        mesh: Box<Mesh>,
    },
    /// Embedded procedural geometry script with named JSON parameters (re-run on `update_part_recipe`).
    Script {
        code: String,
        #[serde(default)]
        params: Value,
    },
}

fn default_true() -> bool { true }
fn default_bevel_width() -> f32 { 0.03 }
fn default_one_usize() -> usize { 1 }
fn default_bevel_angle() -> f32 { 30.0 }
fn default_thickness() -> f32 { 0.05 }
fn default_axis_x() -> String { "x".into() }
fn default_axis_y() -> String { "y".into() }
fn default_array_count() -> usize { 3 }
fn default_array_offset() -> [f32; 3] { [1.0, 0.0, 0.0] }
fn default_one_f32() -> f32 { 1.0 }
fn default_half_f32() -> f32 { 0.5 }
fn default_two_usize() -> usize { 2 }
fn default_three_usize() -> usize { 3 }
fn default_angle_45() -> f32 { 45.0 }
fn default_amp() -> f32 { 0.1 }
fn default_freq() -> f32 { 2.0 }
fn default_seed() -> u64 { 1 }
fn default_lattice_res() -> [usize; 3] { [2, 2, 2] }
fn default_up() -> [f32; 3] { [0.0, 1.0, 0.0] }
fn default_subtract() -> String { "subtract".into() }

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LatticePointDelta {
    pub ijk: [usize; 3],
    pub delta: [f32; 3],
}

/// Non-destructive modifier evaluated sequentially on top of a `PartRecipe`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Modifier {
    BevelEdges {
        #[serde(default = "default_bevel_width")]
        width: f32,
        #[serde(default = "default_one_usize")]
        segments: usize,
        #[serde(default = "default_bevel_angle")]
        angle_deg: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Solidify {
        #[serde(default = "default_thickness")]
        thickness: f32,
        #[serde(default)]
        offset: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Mirror {
        #[serde(default = "default_axis_x")]
        axis: String,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Array {
        #[serde(default = "default_array_count")]
        count: usize,
        #[serde(default = "default_array_offset")]
        offset: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default = "default_one_f32")]
        scale: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    SubdivideSmooth {
        #[serde(default = "default_one_usize")]
        levels: usize,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Smooth {
        #[serde(default = "default_half_f32")]
        strength: f32,
        #[serde(default = "default_two_usize")]
        iterations: usize,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Bend {
        #[serde(default = "default_axis_y")]
        axis: String,
        #[serde(default)]
        toward: Option<String>,
        #[serde(default = "default_angle_45")]
        angle_deg: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Twist {
        #[serde(default = "default_axis_y")]
        axis: String,
        #[serde(default = "default_angle_45")]
        angle_deg: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Taper {
        #[serde(default = "default_axis_y")]
        axis: String,
        #[serde(default = "default_half_f32")]
        factor: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Displace {
        #[serde(default = "default_amp")]
        amplitude: f32,
        #[serde(default = "default_freq")]
        frequency: f32,
        #[serde(default = "default_three_usize")]
        octaves: usize,
        #[serde(default = "default_seed")]
        seed: u64,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Lattice {
        #[serde(default = "default_lattice_res")]
        resolution: [usize; 3],
        #[serde(default)]
        offsets: Vec<[f32; 3]>,
        #[serde(default)]
        points: Vec<LatticePointDelta>,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Bisect {
        #[serde(default)]
        plane_point: [f32; 3],
        #[serde(default = "default_up")]
        plane_normal: [f32; 3],
        #[serde(default)]
        clear_inner: bool,
        #[serde(default)]
        clear_outer: bool,
        #[serde(default = "default_true")]
        fill: bool,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Decimate {
        #[serde(default = "default_half_f32")]
        ratio: f32,
        #[serde(default = "default_true")]
        enabled: bool,
    },
    Boolean {
        #[serde(default = "default_subtract")]
        operation: String,
        cutter_object_id: u64,
        #[serde(default = "default_true")]
        enabled: bool,
    },
}

impl Modifier {
    pub fn references_object(&self, id: u64) -> bool {
        matches!(self, Modifier::Boolean { cutter_object_id, enabled: true, .. } if *cutter_object_id == id)
    }
}

fn f32_arg(args: &Value, key: &str, default: f32) -> f32 {
    args.get(key).and_then(|v| v.as_f64()).map(|v| v as f32).unwrap_or(default)
}

fn usize_arg(args: &Value, key: &str, default: usize) -> usize {
    args.get(key).and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(default)
}

fn bool_arg(args: &Value, key: &str, default: bool) -> bool {
    args.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

fn points2(v: &Value) -> Vec<Vec2> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|p| {
                    let p = p.as_array()?;
                    Some(Vec2::new(p.first()?.as_f64()? as f32, p.get(1)?.as_f64()? as f32))
                })
                .collect()
        })
        .unwrap_or_default()
}

fn points3(v: &Value) -> Vec<Vec3> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|p| crate::ipc::parse_vec3(p, Vec3::NAN))
                .collect()
        })
        .unwrap_or_default()
}

/// Evaluate a `PartRecipe` into a base `Mesh`.
pub fn generate_base_mesh(recipe: &PartRecipe) -> Result<Mesh, String> {
    match recipe {
        PartRecipe::BaseMesh { mesh } => Ok((**mesh).clone()),
        PartRecipe::Script { code, params } => crate::script::eval_single_mesh_script(code, params),
        PartRecipe::Generator { kind, params } => match kind.trim().to_lowercase().as_str() {
            "primitive" => {
                let prim = params
                    .get("shape")
                    .or_else(|| params.get("kind"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("cube")
                    .trim()
                    .to_lowercase();
                let size = f32_arg(params, "size", 1.8);
                let radius = f32_arg(params, "radius", size * 0.55);
                let height = f32_arg(params, "height", 2.0);
                let subdivisions = usize_arg(params, "subdivisions", 16);
                let mesh = match prim.as_str() {
                    "cube" | "box" => {
                        let mut m = Mesh::cube(size);
                        let cuts = params
                            .get("cuts")
                            .and_then(|v| v.as_u64())
                            .map(|n| n as usize)
                            .unwrap_or(0)
                            .min(4);
                        for _ in 0..cuts {
                            m.subdivide_or_loop_cut();
                        }
                        m
                    }
                    "sphere" | "uv_sphere" => {
                        let rings = params
                            .get("rings")
                            .and_then(|v| v.as_u64())
                            .map(|n| n as usize)
                            .unwrap_or_else(|| subdivisions.max(8))
                            .clamp(4, 96);
                        let sectors = params
                            .get("segments")
                            .and_then(|v| v.as_u64())
                            .map(|n| n as usize)
                            .unwrap_or_else(|| (subdivisions * 2).max(12))
                            .clamp(6, 128);
                        Mesh::sphere(radius, rings, sectors)
                    }
                    "cylinder" => {
                        let segs = params
                            .get("segments")
                            .and_then(|v| v.as_u64())
                            .map(|n| n as usize)
                            .unwrap_or_else(|| subdivisions.max(8))
                            .clamp(3, 128);
                        Mesh::cylinder(radius, height, segs)
                    }
                    "plane" | "grid" => Mesh::plane(size, subdivisions.clamp(1, 64)),
                    "torus" => {
                        let major = f32_arg(params, "major_radius", radius);
                        let minor = f32_arg(params, "minor_radius", major * 0.35);
                        let maj_s = params
                            .get("major_segments")
                            .and_then(|v| v.as_u64())
                            .map(|n| n as usize)
                            .unwrap_or_else(|| subdivisions.max(12))
                            .clamp(6, 128);
                        let min_s = params
                            .get("minor_segments")
                            .and_then(|v| v.as_u64())
                            .map(|n| n as usize)
                            .unwrap_or_else(|| (subdivisions / 2).max(8))
                            .clamp(3, 64);
                        Mesh::torus(major, minor, maj_s, min_s)
                    }
                    other => {
                        return Err(format!(
                            "Unknown primitive recipe shape '{other}'. Use cube, sphere, cylinder, plane or torus."
                        ));
                    }
                };
                Ok(mesh)
            }
            "extrude" => {
                let curve_mode = CurveMode::parse(params.get("curve").and_then(|v| v.as_str()))?;
                let curve_steps = usize_arg(params, "curve_steps", 8);
                let outer = if params.get("profile_shape").is_some_and(|v| v.is_object()) {
                    sample_2d_shape(&params["profile_shape"])?
                } else if let Some(cmds) = params.get("profile_commands").and_then(|v| v.as_array()) {
                    sample_path_commands_2d(cmds, curve_steps)?
                } else {
                    sample_curve_2d(&points2(&params["profile"]), curve_mode, curve_steps, true)?
                };
                let mut holes: Vec<Vec<Vec2>> = Vec::new();
                if let Some(arr) = params.get("holes").and_then(|v| v.as_array()) {
                    for h in arr {
                        let ring = if h.is_object() {
                            sample_2d_shape(h)?
                        } else {
                            sample_curve_2d(&points2(h), curve_mode, curve_steps, true)?
                        };
                        holes.push(ring);
                    }
                }
                let twist_deg = f32_arg(params, "twist_deg", 0.0);
                ops::extrude_profile_ex(
                    &outer,
                    &holes,
                    f32_arg(params, "height", 1.0),
                    f32_arg(params, "top_scale", 1.0),
                    twist_deg,
                    usize_arg(params, "segments", if twist_deg.abs() > 1e-3 { 16 } else { 1 }),
                    bool_arg(params, "cap", true),
                    f32_arg(params, "bevel_size", 0.0),
                    usize_arg(params, "bevel_segments", 1),
                    [1.0; 3],
                )
            }
            "lathe" => {
                let curve_mode = CurveMode::parse(params.get("curve").and_then(|v| v.as_str()))?;
                let curve_steps = usize_arg(params, "curve_steps", 8);
                let profile = if let Some(cmds) = params.get("profile_commands").and_then(|v| v.as_array()) {
                    sample_path_commands_2d(cmds, curve_steps)?
                } else {
                    sample_curve_2d(&points2(&params["profile"]), curve_mode, curve_steps, false)?
                };
                crate::modeling::lathe(
                    &profile,
                    usize_arg(params, "segments", 32),
                    f32_arg(params, "angle_deg", 360.0),
                    bool_arg(params, "cap", true),
                    [1.0; 3],
                )
            }
            "sweep" => {
                let curve_mode = CurveMode::parse(params.get("curve").and_then(|v| v.as_str()))?;
                let curve_steps = usize_arg(params, "curve_steps", 8);
                let closed = bool_arg(params, "closed", false);
                let path = sample_curve_3d(&points3(&params["path"]), curve_mode, curve_steps, closed)?;
                let section = if params.get("profile_shape").is_some_and(|v| v.is_object()) {
                    sample_2d_shape(&params["profile_shape"])?
                } else if let Some(cmds) = params.get("profile_commands").and_then(|v| v.as_array()) {
                    sample_path_commands_2d(cmds, curve_steps)?
                } else if params["profile"].is_array() {
                    let prof_mode = CurveMode::parse(params.get("profile_curve").and_then(|v| v.as_str()))?;
                    sample_curve_2d(&points2(&params["profile"]), prof_mode, curve_steps, true)?
                } else {
                    crate::modeling::circle_section(
                        f32_arg(params, "radius", 0.1),
                        usize_arg(params, "sides", 12),
                    )
                };
                let scale_curve: Vec<(f32, f32)> = params
                    .get("scale_curve")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|p| {
                                let a = p.as_array()?;
                                Some((a.first()?.as_f64()? as f32, a.get(1)?.as_f64()? as f32))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                crate::modeling::sweep_ex(
                    &path,
                    &section,
                    closed,
                    bool_arg(params, "cap", true),
                    f32_arg(params, "twist_deg", 0.0),
                    f32_arg(params, "end_scale", 1.0),
                    &scale_curve,
                    [1.0; 3],
                )
            }
            "loft" => {
                let curve_mode = CurveMode::parse(params.get("curve").and_then(|v| v.as_str()))?;
                let curve_steps = usize_arg(params, "curve_steps", 6);
                let mut sections: Vec<Vec<Vec3>> = params["sections"]
                    .as_array()
                    .map(|a| a.iter().map(points3).collect())
                    .unwrap_or_default();
                if curve_mode != CurveMode::Polyline {
                    for s in &mut sections {
                        *s = sample_curve_3d(s, curve_mode, curve_steps, true)?;
                    }
                }
                let resample = params.get("resample_points").and_then(|v| v.as_u64()).map(|n| n as usize);
                let unequal = sections.len() >= 2 && sections.iter().any(|s| s.len() != sections[0].len());
                if let Some(target) = resample.or_else(|| unequal.then(|| sections.iter().map(|s| s.len()).max().unwrap_or(8))) {
                    for s in &mut sections {
                        *s = resample_closed_ring_3d(s, target)?;
                    }
                }
                ops::loft(
                    &sections,
                    bool_arg(params, "cap", true),
                    bool_arg(params, "closed", false),
                    [1.0; 3],
                )
            }
            other => Err(format!("Unknown recipe generator kind '{other}'")),
        },
    }
}

/// Apply one modifier to `mesh` in-place. `self_id` and `self_world` are used for live `Boolean` modifiers.
pub fn apply_modifier(
    mesh: &mut Mesh,
    modifier: &Modifier,
    self_id: u64,
    self_world: Mat4,
    objects: &[SceneObject],
) -> Result<(), String> {
    match modifier {
        Modifier::BevelEdges {
            width,
            segments,
            angle_deg,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            ops::bevel_edges(mesh, *width, *segments, *angle_deg, false)?;
        }
        Modifier::Solidify {
            thickness,
            offset,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            ops::solidify(mesh, *thickness, *offset, false)?;
        }
        Modifier::Mirror { axis, enabled } => {
            if !*enabled {
                return Ok(());
            }
            let ax = axis_index(axis)?;
            let reflected = crate::modeling::mirrored(mesh, ax);
            crate::modeling::append(mesh, &reflected);
            ops::weld(mesh, 1e-4);
        }
        Modifier::Array {
            count,
            offset,
            rotation_deg,
            scale,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            let n = (*count).clamp(1, 128);
            if n <= 1 {
                return Ok(());
            }
            let off = Vec3::from_array(*offset);
            let rot = Vec3::from_array(*rotation_deg);
            if !off.is_finite() || !rot.is_finite() || !(*scale > 0.0 && scale.is_finite()) {
                return Err("Array modifier offset, rotation_deg and scale must be finite".into());
            }
            let step = crate::modeling::array_step(off, rot, *scale);
            let base = mesh.clone();
            let mut m = Mat4::IDENTITY;
            for _ in 1..n {
                m = step * m;
                crate::modeling::append(mesh, &crate::modeling::transformed(&base, m));
            }
        }
        Modifier::SubdivideSmooth { levels, enabled } => {
            if !*enabled {
                return Ok(());
            }
            ops::subdivide_smooth(mesh, *levels)?;
        }
        Modifier::Smooth {
            strength,
            iterations,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            ops::smooth_vertices(mesh, *strength, *iterations);
        }
        Modifier::Bend {
            axis,
            toward,
            angle_deg,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            let ax = axis_index(axis)?;
            let tw = match toward {
                Some(s) => axis_index(s)?,
                None => (ax + 1) % 3,
            };
            ops::deform(mesh, ax, Deform::Bend { angle_deg: *angle_deg, toward: tw })?;
        }
        Modifier::Twist {
            axis,
            angle_deg,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            let ax = axis_index(axis)?;
            ops::deform(mesh, ax, Deform::Twist { angle_deg: *angle_deg })?;
        }
        Modifier::Taper {
            axis,
            factor,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            let ax = axis_index(axis)?;
            ops::deform(mesh, ax, Deform::Taper { factor: *factor })?;
        }
        Modifier::Displace {
            amplitude,
            frequency,
            octaves,
            seed,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            ops::deform(
                mesh,
                1,
                Deform::Displace {
                    amplitude: *amplitude,
                    frequency: *frequency,
                    octaves: *octaves,
                    seed: *seed,
                },
            )?;
        }
        Modifier::Lattice {
            resolution,
            offsets,
            points,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            let [nx, ny, nz] = *resolution;
            if !(2..=5).contains(&nx) || !(2..=5).contains(&ny) || !(2..=5).contains(&nz) {
                return Err("Lattice resolution entries must be between 2 and 5".into());
            }
            let total = nx * ny * nz;
            let mut deltas = if !offsets.is_empty() {
                if offsets.len() != total {
                    return Err(format!("Lattice offsets needs {total} entries, got {}", offsets.len()));
                }
                offsets.iter().map(|&a| Vec3::from_array(a)).collect()
            } else {
                vec![Vec3::ZERO; total]
            };
            for pt in points {
                let [i, j, k] = pt.ijk;
                if i >= nx || j >= ny || k >= nz {
                    return Err(format!("Lattice point ijk={:?} out of range for {:?}", pt.ijk, resolution));
                }
                deltas[i + nx * (j + ny * k)] = Vec3::from_array(pt.delta);
            }
            ops::deform(mesh, 1, Deform::Lattice { res: *resolution, deltas })?;
        }
        Modifier::Bisect {
            plane_point,
            plane_normal,
            clear_inner,
            clear_outer,
            fill,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            ops::bisect_mesh(
                mesh,
                Vec3::from_array(*plane_point),
                Vec3::from_array(*plane_normal),
                *clear_inner,
                *clear_outer,
                *fill,
            )?;
        }
        Modifier::Decimate { ratio, enabled } => {
            if !*enabled {
                return Ok(());
            }
            ops::decimate(mesh, *ratio);
        }
        Modifier::Boolean {
            operation,
            cutter_object_id,
            enabled,
        } => {
            if !*enabled {
                return Ok(());
            }
            if *cutter_object_id == self_id {
                return Err("Boolean modifier cannot reference its own object".into());
            }
            let Some(cutter) = objects.iter().find(|o| o.id == *cutter_object_id) else {
                return Err(format!("Boolean modifier cutter object #{cutter_object_id} not found"));
            };
            let op = BooleanOp::parse(operation)?;
            *mesh = crate::modeling::boolean(
                mesh,
                self_world,
                &cutter.mesh,
                cutter.transform.matrix(),
                op,
                cutter.color,
            )?;
        }
    }
    Ok(())
}

/// Re-evaluate an object's `recipe` + `modifiers` into its live `mesh`.
pub fn evaluate_object(scene: &mut Scene, idx: usize) -> Result<(), String> {
    let obj = &scene.objects[idx];
    let Some(recipe) = obj.recipe.clone() else {
        return Err("Object has no parametric recipe to evaluate".into());
    };
    let modifiers = obj.modifiers.clone();
    let self_id = obj.id;
    let self_world = obj.transform.matrix();

    let mut mesh = generate_base_mesh(&recipe)?;
    for m in &modifiers {
        apply_modifier(&mut mesh, m, self_id, self_world, &scene.objects)?;
    }
    mesh.recalculate_normals();
    mesh.bump_version();

    let obj = &mut scene.objects[idx];
    obj.mesh = mesh;
    obj.voxel_grid = None;
    Ok(())
}

/// Re-evaluate any objects whose modifier stack references `changed_id` (e.g. a live Boolean cutter).
pub fn refresh_dependents(scene: &mut Scene, changed_id: u64) {
    let deps: Vec<usize> = scene
        .objects
        .iter()
        .enumerate()
        .filter(|(_, o)| o.recipe.is_some() && o.modifiers.iter().any(|m| m.references_object(changed_id)))
        .map(|(i, _)| i)
        .collect();
    for idx in deps {
        let _ = evaluate_object(scene, idx);
    }
}

/// Merge keys from `patch` into `base` (shallow object merge; null removes a key).
pub fn merge_params(base: &Value, patch: &Value) -> Value {
    let mut map: Map<String, Value> = base.as_object().cloned().unwrap_or_default();
    if let Some(p) = patch.as_object() {
        for (k, v) in p {
            if v.is_null() {
                map.remove(k);
            } else {
                map.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(map)
}

/// Keep only the geometry-relevant keys from a generator tool call for storing as a `PartRecipe`.
pub fn generator_recipe(kind: &str, args: &Value) -> PartRecipe {
    let mut map = Map::new();
    if let Some(obj) = args.as_object() {
        for (k, v) in obj {
            if !matches!(
                k.as_str(),
                "name" | "color" | "position" | "rotation_deg" | "scale" | "flat_shading"
            ) {
                map.insert(k.clone(), v.clone());
            }
        }
    }
    PartRecipe::Generator {
        kind: kind.to_string(),
        params: Value::Object(map),
    }
}

/// Compact JSON summary of a `PartRecipe` for `get_scene_info`.
pub fn recipe_summary(recipe: &PartRecipe) -> Value {
    match recipe {
        PartRecipe::Generator { kind, params } => json!({ "type": "generator", "kind": kind, "params": params }),
        PartRecipe::BaseMesh { mesh } => json!({ "type": "base_mesh", "vertices": mesh.positions.len(), "faces": mesh.faces.len() }),
        PartRecipe::Script { code, params } => json!({ "type": "script", "code": code, "params": params }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modeling_ops::check_mesh;

    #[test]
    fn parametric_recipe_and_modifier_stack_evaluate_cleanly() {
        let mut scene = Scene::empty();
        let recipe = PartRecipe::Generator {
            kind: "extrude".into(),
            params: json!({
                "profile_shape": {"type": "rounded_rect", "width": 2.0, "height": 1.0, "radius": 0.15},
                "height": 0.5
            }),
        };
        let mesh = generate_base_mesh(&recipe).unwrap();
        let idx = scene.add_mesh_object("Panel", mesh, [0.8, 0.8, 0.8]);
        scene.objects[idx].recipe = Some(recipe);
        scene.objects[idx].modifiers = vec![
            Modifier::BevelEdges {
                width: 0.04,
                segments: 2,
                angle_deg: 35.0,
                enabled: true,
            },
            Modifier::Array {
                count: 3,
                offset: [2.5, 0.0, 0.0],
                rotation_deg: [0.0, 0.0, 0.0],
                scale: 1.0,
                enabled: true,
            },
        ];
        evaluate_object(&mut scene, idx).unwrap();
        let r = check_mesh(&scene.objects[idx].mesh);
        assert!(r.watertight && !r.inside_out && r.components == 3, "{r:?}");

        // Tweak array count to 2 non-destructively!
        if let Modifier::Array { count, .. } = &mut scene.objects[idx].modifiers[1] {
            *count = 2;
        }
        evaluate_object(&mut scene, idx).unwrap();
        assert_eq!(check_mesh(&scene.objects[idx].mesh).components, 2);
    }
}
