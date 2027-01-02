//! Game-ready binary glTF 2.0 (`.glb`) export for Godot and Blender: named nodes, PBR
//! materials, vertex colours, flat or smooth normals, optional merging by material and
//! Godot collision hints. `bake_texture` swaps vertex colours for a low-poly mesh with UVs
//! and one embedded colour texture (see `crate::bake`).
//!
//! Colours are written as they are: the viewport treats part and vertex colours as linear
//! values, which is what glTF expects for `baseColorFactor` and `COLOR_0`.
use crate::scene::{ProceduralPattern, SceneObject};
use glam::{Mat4, Vec3};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

/// Collision geometry for Godot, written as extra nodes whose name suffix tells Godot's
/// importer to turn them into a `StaticBody3D` (`-convcolonly` convex, `-colonly` exact).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum Collision {
    #[default]
    None,
    /// One box around the whole model.
    Box,
    /// One convex hull around the whole model (Godot computes the hull).
    Convex,
    /// One box per part, following each part's position and rotation.
    PartBoxes,
    /// The exact triangles. Static geometry only.
    Mesh,
}

impl Collision {
    pub const ALL: [Collision; 5] =
        [Collision::None, Collision::Box, Collision::Convex, Collision::PartBoxes, Collision::Mesh];

    pub fn from_name(name: &str) -> Result<Self, String> {
        match name.trim().to_lowercase().as_str() {
            "" | "none" | "off" => Ok(Collision::None),
            "box" => Ok(Collision::Box),
            "convex" | "hull" => Ok(Collision::Convex),
            "part_boxes" | "boxes" => Ok(Collision::PartBoxes),
            "mesh" | "trimesh" | "exact" => Ok(Collision::Mesh),
            other => Err(format!(
                "Unknown collision '{other}'. Use none, box, convex, part_boxes or mesh."
            )),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Collision::None => "none",
            Collision::Box => "box",
            Collision::Convex => "convex",
            Collision::PartBoxes => "part_boxes",
            Collision::Mesh => "mesh",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Collision::None => "No collision",
            Collision::Box => "One box",
            Collision::Convex => "Convex hull",
            Collision::PartBoxes => "Box per part",
            Collision::Mesh => "Exact mesh",
        }
    }
}

#[derive(Clone, Debug)]
pub struct GltfOptions {
    /// Name of the root node (the scene root in Godot, the parent empty in Blender).
    pub root_name: String,
    /// Join parts that share a material into one mesh: far fewer draw calls in a game.
    /// Off keeps every part as its own named node, which is easier to edit in Blender.
    pub merge: bool,
    pub collision: Collision,
    /// Uniform scale applied to everything (the app works in metres, like Godot).
    pub scale: f32,
    /// Move the model so the centre of its base sits at the origin.
    pub center_base: bool,
    /// Triangle budget for the whole model. Dense parts are simplified to fit; `None`
    /// exports every triangle.
    pub max_triangles: Option<usize>,
    /// Write for Godot's importer: mark the single root (`GODOT_single_root`) and lead every
    /// vertex-coloured mesh with one flat triangle (see `Writer::mesh_primitives`).
    pub godot: bool,
    /// Bake the colours into one texture of at most this many pixels a side: parts are simplified
    /// by edge collapse, unwrapped and written with `TEXCOORD_0` instead of `COLOR_0`, so
    /// painted detail survives a small triangle budget (see `crate::bake`).
    pub bake_texture: Option<u32>,
    /// Also bake tangent-space normal and ORM (occlusion/roughness/metallic) maps alongside albedo.
    pub bake_pbr: bool,
    /// Number of additional simplified LOD levels (`0..=3`) to embed.
    pub lods: u32,
}

impl GltfOptions {
    /// Options from tool arguments (`merge`, `collision`, `scale`, `origin`), starting from
    /// `self` so each caller keeps its own defaults.
    pub fn with_args(mut self, args: &Value) -> Result<Self, String> {
        if let Some(merge) = args["merge"].as_bool() {
            self.merge = merge;
        }
        if let Some(collision) = args["collision"].as_str() {
            self.collision = Collision::from_name(collision)?;
        }
        if let Some(scale) = args["scale"].as_f64() {
            self.scale = scale as f32;
        }
        match args["origin"].as_str().map(|s| s.trim().to_lowercase()) {
            None => {}
            Some(o) if o == "keep" || o == "scene" => self.center_base = false,
            Some(o) if o == "base" || o == "base_center" => self.center_base = true,
            Some(o) => return Err(format!("Unknown origin '{o}'. Use keep or base.")),
        }
        if let Some(budget) = args["max_triangles"].as_u64() {
            self.max_triangles = (budget > 0).then_some(budget as usize);
        }
        match args["target"].as_str().map(|s| s.trim().to_lowercase()) {
            None => {}
            Some(t) if t == "godot" => self.godot = true,
            Some(t) if t == "blender" || t == "generic" => self.godot = false,
            Some(t) => return Err(format!("Unknown target '{t}'. Use godot or blender.")),
        }
        self.bake_texture = parse_bake_texture(args, self.bake_texture)?;
        if let Some(pbr) = args["bake_pbr"].as_bool() {
            self.bake_pbr = pbr;
            if pbr && self.bake_texture.is_none() {
                self.bake_texture = Some(crate::bake::DEFAULT_SIZE);
            }
        }
        if let Some(lods) = args["lods"].as_u64() {
            if lods > 3 {
                return Err("'lods' must be between 0 and 3".into());
            }
            self.lods = lods as u32;
        }
        if let Some(name) = args["root_name"].as_str().map(str::trim).filter(|n| !n.is_empty()) {
            self.root_name = name.to_string();
        }
        Ok(self)
    }
}

pub fn parse_bake_texture(args: &Value, default: Option<u32>) -> Result<Option<u32>, String> {
    let read_size = |value: &Value| {
        value.as_u64().and_then(|size| u32::try_from(size).ok())
            .ok_or("The texture size must be a nonnegative integer")
    };
    let size = || {
        if args["texture_size"].is_null() {
            Ok(None)
        } else {
            read_size(&args["texture_size"]).map(Some)
        }
    };
    let requested = match &args["bake_texture"] {
        Value::Bool(false) => None,
        Value::Bool(true) => size()?.or(default).or(Some(crate::bake::DEFAULT_SIZE)),
        Value::Number(_) => Some(read_size(&args["bake_texture"])?).filter(|&n| n > 0),
        Value::Null if default.is_some() => size()?.or(default),
        Value::Null => None,
        _ => return Err("'bake_texture' must be true, false or a texture size".into()),
    };
    Ok(requested)
}

impl Default for GltfOptions {
    fn default() -> Self {
        Self {
            root_name: "Model".into(),
            merge: false,
            collision: Collision::None,
            scale: 1.0,
            center_base: false,
            max_triangles: None,
            godot: false,
            bake_texture: None,
            bake_pbr: false,
            lods: 0,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct ExportReport {
    pub parts: usize,
    pub meshes: usize,
    pub materials: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub collision_shapes: usize,
    /// Triangles before simplifying to the budget (equal to `triangles` when nothing was cut).
    pub source_triangles: usize,
    /// World-space size of the exported model, after scaling.
    pub size: [f32; 3],
    /// Baked textures embedded in the file (0 or 1) and their side in pixels.
    pub textures: usize,
    pub texture_size: u32,
    /// Size of the embedded PNG.
    pub texture_bytes: usize,
    /// Texture pixels per metre on painted surfaces (0 when nothing is painted).
    pub texels_per_metre: f32,
    /// Additional LOD levels exported: `(level, triangle_count)`.
    pub lod_levels: Vec<(u32, usize)>,
    pub warnings: Vec<String>,
}

impl ExportReport {
    pub fn to_json(&self) -> Value {
        let mut out = json!({
            "parts": self.parts,
            "meshes": self.meshes,
            "materials": self.materials,
            "vertices": self.vertices,
            "triangles": self.triangles,
            "collision_shapes": self.collision_shapes,
            "source_triangles": self.source_triangles,
            "size": self.size,
            "textures": self.textures,
            "texture_size": self.texture_size,
            "texture_bytes": self.texture_bytes,
            "texels_per_metre": self.texels_per_metre,
            "warnings": self.warnings,
        });
        if !self.lod_levels.is_empty() {
            out["lod_levels"] = json!(
                self.lod_levels
                    .iter()
                    .map(|&(level, triangles)| json!({ "level": level, "triangles": triangles }))
                    .collect::<Vec<_>>()
            );
        }
        out
    }
}

/// Triangles of one part (or one merged group) ready to be written.
#[derive(Default)]
struct Geometry {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[f32; 3]>,
    /// Atlas coordinates; only baked geometry has them (and then no colours).
    uvs: Vec<[f32; 2]>,
    /// Per-vertex tangents (w = bitangent sign) when normal maps are baked.
    tangents: Vec<[f32; 4]>,
    indices: Vec<u32>,
}

impl Geometry {
    /// Adds `other`, moving it by `matrix`.
    fn append(&mut self, other: &Geometry, matrix: Mat4) {
        let base = self.positions.len() as u32;
        let normal_matrix = matrix.inverse().transpose();
        let flip = matrix.determinant() < 0.0;
        self.positions
            .extend(other.positions.iter().map(|&p| matrix.transform_point3(p.into()).to_array()));
        self.normals.extend(other.normals.iter().map(|&n| {
            normal_matrix.transform_vector3(n.into()).try_normalize().unwrap_or(Vec3::Y).to_array()
        }));
        self.colors.extend_from_slice(&other.colors);
        self.uvs.extend_from_slice(&other.uvs);
        self.tangents.extend(other.tangents.iter().map(|&t| {
            let v = matrix.transform_vector3(Vec3::new(t[0], t[1], t[2])).try_normalize().unwrap_or(Vec3::X);
            [v.x, v.y, v.z, if flip { -t[3] } else { t[3] }]
        }));
        for tri in other.indices.chunks_exact(3) {
            // A mirrored part needs its triangles turned to stay outward-facing.
            let tri = if flip { [tri[0], tri[2], tri[1]] } else { [tri[0], tri[1], tri[2]] };
            self.indices.extend(tri.iter().map(|i| base + i));
        }
    }

    fn uniform_color(&self) -> Option<[f32; 3]> {
        let first = *self.colors.first()?;
        self.colors
            .iter()
            .all(|c| (0..3).all(|i| (c[i] - first[i]).abs() < 1e-4))
            .then_some(first)
    }
}

/// A part's triangles in its local space, with the colours the viewport shows (vertex
/// colour times part colour) and normals (smooth, with sharp edges, or flat).
fn part_geometry(obj: &SceneObject) -> Geometry {
    let mesh = &obj.mesh;
    let mut out = Geometry::default();
    let color = |vi: usize| {
        let vc = mesh.colors.get(vi).copied().unwrap_or([1.0; 3]);
        [0, 1, 2].map(|i| (vc[i] * obj.color[i]).clamp(0.0, 1.0))
    };
    // Faces share a vertex where they agree on its normal; only the ones a face uses are
    // written. `remap` holds the first one written for a vertex, `more` those with other normals.
    let normals = obj.smoothing().map(|angle| mesh.corner_normals(angle));
    let mut remap: Vec<u32> = vec![u32::MAX; if normals.is_some() { mesh.positions.len() } else { 0 }];
    let mut more: HashMap<(usize, [u32; 3]), u32> = HashMap::new();
    let mut next_slot = 0;
    for (fi, face) in mesh.faces.iter().enumerate() {
        let slot = next_slot;
        next_slot += face.len();
        if face.len() < 3 || face.iter().any(|&v| v >= mesh.positions.len()) {
            continue;
        }
        let face_normal = mesh.face_normal(fi).try_normalize().unwrap_or(Vec3::Y);
        let corners: Vec<u32> = face
            .iter()
            .enumerate()
            .map(|(corner, &vi)| {
                let smooth = normals.as_ref().map(|n| n[slot + corner].try_normalize().unwrap_or(face_normal));
                let normal = smooth.unwrap_or(face_normal).to_array();
                let index = out.positions.len() as u32;
                if smooth.is_some() {
                    if remap[vi] == u32::MAX {
                        remap[vi] = index;
                    } else if out.normals[remap[vi] as usize] == normal {
                        return remap[vi];
                    } else {
                        let shared = *more.entry((vi, normal.map(f32::to_bits))).or_insert(index);
                        if shared != index {
                            return shared;
                        }
                    }
                }
                out.positions.push(mesh.positions[vi].to_array());
                out.normals.push(normal);
                out.colors.push(color(vi));
                index
            })
            .collect();
        for triangle in mesh.face_triangles(face) {
            out.indices.extend(triangle.map(|c| corners[c]));
        }
    }
    out
}

fn box_geometry(min: Vec3, max: Vec3) -> Geometry {
    let corner = |i: usize| {
        [
            if i & 1 == 0 { min.x } else { max.x },
            if i & 2 == 0 { min.y } else { max.y },
            if i & 4 == 0 { min.z } else { max.z },
        ]
    };
    Geometry {
        positions: (0..8).map(corner).collect(),
        indices: vec![
            0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4, 6, 1, 3, 5, 3, 7, 5,
        ],
        ..Default::default()
    }
}

fn bounds(points: impl Iterator<Item = Vec3>) -> Option<(Vec3, Vec3)> {
    points.fold(None, |acc: Option<(Vec3, Vec3)>, p| match acc {
        Some((min, max)) => Some((min.min(p), max.max(p))),
        None => Some((p, p)),
    })
}

/// Material properties that decide whether two parts can share a material.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MaterialKey {
    roughness: i32,
    metallic: i32,
    emission: [i32; 3],
    /// `None` = the colour comes from the vertices or the baked texture.
    color: Option<[i32; 3]>,
    /// The base colour is the baked atlas.
    textured: bool,
    /// Normal + ORM maps are baked, so roughness/metallic come from the atlas.
    pbr_maps: bool,
}

fn quantize(v: f32) -> i32 {
    (v * 1000.0).round() as i32
}

impl MaterialKey {
    /// `step` rounds roughness and metallic: merged exports use a coarse step so parts that
    /// look the same share one material (one draw call) instead of dozens.
    fn of(obj: &SceneObject, color: Option<[f32; 3]>, step: f32) -> Self {
        let strength = obj.emission_strength.max(0.0);
        let rounded = |v: f32| quantize((v.clamp(0.0, 1.0) / step).round() * step);
        Self {
            roughness: rounded(obj.roughness),
            metallic: rounded(obj.metallic),
            emission: obj.emission_color.map(|c| quantize(c.max(0.0) * strength)),
            color: color.map(|c| c.map(quantize)),
            textured: false,
            pbr_maps: false,
        }
    }

    fn with_bake(self, textured: bool, pbr_maps: bool) -> Self {
        if pbr_maps {
            Self { roughness: 1000, metallic: 1000, textured: true, pbr_maps: true, ..self }
        } else {
            Self { textured, pbr_maps: false, ..self }
        }
    }
}

#[derive(Default)]
struct Writer {
    bin: Vec<u8>,
    views: Vec<Value>,
    accessors: Vec<Value>,
    materials: Vec<Value>,
    material_index: HashMap<MaterialKey, usize>,
    meshes: Vec<Value>,
    nodes: Vec<Value>,
    emissive_strength: bool,
    report: ExportReport,
}

impl Writer {
    /// `target` 0 is a view that is not vertex data (the embedded image).
    fn view(&mut self, bytes: &[u8], target: u32) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let mut view = json!({
            "buffer": 0,
            "byteOffset": self.bin.len(),
            "byteLength": bytes.len(),
        });
        if target != 0 {
            view["target"] = json!(target);
        }
        self.views.push(view);
        self.bin.extend_from_slice(bytes);
        self.views.len() - 1
    }

    fn vec3_accessor(&mut self, data: &[[f32; 3]], with_bounds: bool) -> usize {
        let view = self.view(bytemuck::cast_slice(data), 34962);
        let mut accessor = json!({
            "bufferView": view,
            "componentType": 5126,
            "count": data.len(),
            "type": "VEC3",
        });
        if with_bounds {
            let (min, max) = bounds(data.iter().map(|&p| p.into())).unwrap_or_default();
            accessor["min"] = json!(min.to_array());
            accessor["max"] = json!(max.to_array());
        }
        self.accessors.push(accessor);
        self.accessors.len() - 1
    }

    fn index_accessor(&mut self, indices: &[u32]) -> usize {
        // glTF reserves the largest value of each index type for primitive restart.
        // Check the actual references: a mesh can have many more indices than vertices.
        let (view, component) = if indices.iter().all(|&i| i < u16::MAX as u32) {
            let short: Vec<u16> = indices.iter().map(|&i| (i as u16).to_le()).collect();
            (self.view(bytemuck::cast_slice(&short), 34963), 5123)
        } else {
            (self.view(bytemuck::cast_slice(indices), 34963), 5125)
        };
        self.accessors.push(json!({
            "bufferView": view,
            "componentType": component,
            "count": indices.len(),
            "type": "SCALAR",
        }));
        self.accessors.len() - 1
    }

    fn material(&mut self, key: MaterialKey) -> usize {
        if let Some(&index) = self.material_index.get(&key) {
            return index;
        }
        let unq = |v: i32| v as f32 / 1000.0;
        let color = key.color.map_or([1.0; 3], |c| c.map(unq));
        let mut material = json!({
            "name": format!("Material {}", self.materials.len() + 1),
            "pbrMetallicRoughness": {
                "baseColorFactor": [color[0], color[1], color[2], 1.0],
                "metallicFactor": unq(key.metallic),
                "roughnessFactor": unq(key.roughness),
            },
        });
        if key.textured {
            material["pbrMetallicRoughness"]["baseColorTexture"] = json!({ "index": 0 });
        }
        if key.pbr_maps {
            material["normalTexture"] = json!({ "index": 1 });
            material["occlusionTexture"] = json!({ "index": 2 });
            material["pbrMetallicRoughness"]["metallicRoughnessTexture"] = json!({ "index": 2 });
            material["pbrMetallicRoughness"]["metallicFactor"] = json!(1.0);
            material["pbrMetallicRoughness"]["roughnessFactor"] = json!(1.0);
        }
        let emission = key.emission.map(unq);
        let peak = emission.iter().copied().fold(0.0_f32, f32::max);
        if peak > 0.0 {
            // glTF caps emissiveFactor at 1; brighter glows use the strength extension.
            let strength = peak.max(1.0);
            material["emissiveFactor"] = json!(emission.map(|c| c / strength));
            if strength > 1.0 {
                material["extensions"] = json!({ "KHR_materials_emissive_strength": { "emissiveStrength": strength } });
                self.emissive_strength = true;
            }
        }
        self.materials.push(material);
        self.material_index.insert(key, self.materials.len() - 1);
        self.materials.len() - 1
    }

    /// Writes a mesh's primitives from (material, geometry, has vertex colours) groups.
    ///
    /// Godot 4's importer only turns on "vertex colour as albedo" for a surface when an
    /// EARLIER surface of the same mesh had `COLOR_0`, so the first coloured surface would
    /// import white. For Godot the mesh therefore starts with one triangle taken from that
    /// surface, written with white vertex colours and its real colour in the material: it
    /// looks right whether or not the importer enables vertex colours for it, and every
    /// surface after it gets them.
    fn mesh_primitives(&mut self, groups: &[(MaterialKey, &Geometry, bool)], godot: bool) -> Vec<Value> {
        let mut primitives = Vec::new();
        let lead = groups.iter().position(|(_, g, colored)| godot && *colored && g.indices.len() >= 3);
        if let Some(index) = lead {
            let (key, geometry, _) = &groups[index];
            let corners = [0, 1, 2].map(|i| geometry.indices[i] as usize);
            let mut average = [0.0_f32; 3];
            for &corner in &corners {
                for (sum, value) in average.iter_mut().zip(geometry.colors[corner]) {
                    *sum += value / 3.0;
                }
            }
            let triangle = Geometry {
                positions: corners.map(|c| geometry.positions[c]).to_vec(),
                normals: corners.map(|c| geometry.normals[c]).to_vec(),
                colors: vec![[1.0; 3]; 3],
                uvs: Vec::new(),
                tangents: Vec::new(),
                indices: vec![0, 1, 2],
            };
            let material = self.material(MaterialKey { color: Some(average.map(quantize)), ..*key });
            primitives.push(self.primitive(&triangle, &triangle.indices, Some((material, true))));
        }
        for (i, (key, geometry, colored)) in groups.iter().enumerate() {
            let indices = if lead == Some(i) { &geometry.indices[3..] } else { &geometry.indices[..] };
            if indices.is_empty() {
                continue;
            }
            let material = self.material(*key);
            primitives.push(self.primitive(geometry, indices, Some((material, *colored))));
        }
        primitives
    }

    /// Writes one primitive. `material` is `None` for collision shapes.
    fn primitive(&mut self, geometry: &Geometry, indices: &[u32], material: Option<(usize, bool)>) -> Value {
        let position = self.vec3_accessor(&geometry.positions, true);
        let mut attributes = json!({ "POSITION": position });
        let mut primitive = json!({ "mode": 4 });
        if let Some((material, vertex_colors)) = material {
            attributes["NORMAL"] = json!(self.vec3_accessor(&geometry.normals, false));
            if vertex_colors {
                attributes["COLOR_0"] = json!(self.vec3_accessor(&geometry.colors, false));
            }
            if !geometry.uvs.is_empty() {
                let view = self.view(bytemuck::cast_slice(&geometry.uvs), 34962);
                self.accessors.push(json!({
                    "bufferView": view,
                    "componentType": 5126,
                    "count": geometry.uvs.len(),
                    "type": "VEC2",
                }));
                attributes["TEXCOORD_0"] = json!(self.accessors.len() - 1);
            }
            if !geometry.tangents.is_empty() {
                let view = self.view(bytemuck::cast_slice(&geometry.tangents), 34962);
                self.accessors.push(json!({
                    "bufferView": view,
                    "componentType": 5126,
                    "count": geometry.tangents.len(),
                    "type": "VEC4",
                }));
                attributes["TANGENT"] = json!(self.accessors.len() - 1);
            }
            primitive["material"] = json!(material);
            self.report.vertices += geometry.positions.len();
            self.report.triangles += indices.len() / 3;
        }
        primitive["indices"] = json!(self.index_accessor(indices));
        primitive["attributes"] = attributes;
        primitive
    }

    fn mesh(&mut self, name: &str, primitives: Vec<Value>) -> usize {
        self.meshes.push(json!({ "name": name, "primitives": primitives }));
        self.meshes.len() - 1
    }

    fn node(&mut self, node: Value) -> usize {
        self.nodes.push(node);
        self.nodes.len() - 1
    }

    fn collision_node(&mut self, name: &str, geometry: &Geometry, matrix: Option<Mat4>) -> usize {
        let primitive = self.primitive(geometry, &geometry.indices, None);
        let mesh = self.mesh(name, vec![primitive]);
        let mut node = json!({ "name": name, "mesh": mesh });
        if let Some(matrix) = matrix {
            set_transform(&mut node, matrix);
        }
        self.report.collision_shapes += 1;
        self.node(node)
    }
}

fn set_transform(node: &mut Value, matrix: Mat4) {
    let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
    node["translation"] = json!(translation.to_array());
    node["rotation"] = json!(rotation.normalize().to_array());
    node["scale"] = json!(scale.to_array());
}

/// Builds the `.glb` bytes for `objects`.
pub fn build_glb(objects: &[&SceneObject], options: &GltfOptions) -> Result<(Vec<u8>, ExportReport), String> {
    if !options.scale.is_finite() || options.scale <= 0.0 {
        return Err("The export scale must be above 0".into());
    }
    let triangles = |obj: &SceneObject| -> usize {
        obj.mesh.faces.iter().map(|f| f.len().saturating_sub(2)).sum()
    };
    let source_triangles: usize = objects.iter().map(|o| triangles(o)).sum();
    // Fit the triangle budget by simplifying the dense parts; small parts are left alone
    // because it would change their shape for a handful of triangles.
    const KEEP_BELOW: usize = 300;
    let mut simplified: Vec<SceneObject> = Vec::new();
    // Baking simplifies by edge collapse itself and keeps the colours in a texture.
    let keep_collision = matches!(options.collision, Collision::Mesh | Collision::PartBoxes);
    let bake_size = options.bake_texture.or(options.bake_pbr.then_some(crate::bake::DEFAULT_SIZE));
    let mut baked = match bake_size {
        Some(size) => Some(crate::bake::bake_with_options(
            objects,
            options.max_triangles,
            size,
            options.merge,
            keep_collision,
            options.bake_pbr,
            options.lods,
        )?),
        None => None,
    };
    let budget = options.max_triangles.filter(|&b| b < source_triangles && baked.is_none());
    if let Some(budget) = budget {
        let small: usize = objects.iter().map(|o| triangles(o)).filter(|&t| t < KEEP_BELOW).sum();
        let dense = (source_triangles - small).max(1);
        let ratio = (budget.saturating_sub(small) as f32 / dense as f32).clamp(0.02, 1.0);
        simplified = objects
            .iter()
            .map(|obj| {
                let mut copy = (*obj).clone();
                if triangles(obj) >= KEEP_BELOW {
                    crate::modeling_ops::decimate(&mut copy.mesh, (triangles(obj) as f32 * ratio) as usize);
                }
                copy
            })
            .collect();
    }
    let objects: Vec<&SceneObject> =
        if simplified.is_empty() { objects.to_vec() } else { simplified.iter().collect() };
    let geometry = |part: crate::bake::BakedPart| Geometry {
        positions: part.positions,
        normals: part.normals,
        colors: Vec::new(),
        uvs: part.uvs,
        tangents: part.tangents,
        indices: part.indices,
    };
    let baked_geometry = |parts: Vec<crate::bake::BakedPart>| {
        objects.iter().copied().zip(parts.into_iter().map(geometry))
    };
    let parts: Vec<_> = match &mut baked {
        Some(baked) => baked_geometry(std::mem::take(&mut baked.parts))
            .filter(|(_, part)| !part.indices.is_empty())
            .collect(),
        None => objects.iter().map(|obj| (*obj, part_geometry(obj)))
            .filter(|(_, part)| !part.indices.is_empty())
            .collect(),
    };
    let collision_parts: Vec<_> = baked.as_mut().map_or_else(Vec::new, |baked| {
        baked_geometry(std::mem::take(&mut baked.collision_parts))
            .filter(|(_, part)| !part.indices.is_empty())
            .collect()
    });
    if parts.is_empty() {
        return Err("There is no geometry to export".into());
    }

    // World placement of every part: scale, then (optionally) the base centre at the origin.
    let scale = Mat4::from_scale(Vec3::splat(options.scale));
    let world_points = |placement: Mat4| {
        parts.iter().flat_map(move |(obj, geometry)| {
            let matrix = placement * obj.transform.matrix();
            geometry.positions.iter().map(move |&p| matrix.transform_point3(p.into()))
        })
    };
    let mut placement = scale;
    if options.center_base {
        let (min, max) = bounds(world_points(scale)).unwrap();
        let base = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
        placement = Mat4::from_translation(-base) * scale;
    }
    let (min, max) = bounds(world_points(placement)).unwrap();

    let pbr_maps = baked.as_ref().is_some_and(|b| b.normal_png.is_some() && b.orm_png.is_some());
    let tex_count = baked.as_ref().map_or(0, |b| 1 + b.normal_png.is_some() as usize + b.orm_png.is_some() as usize);
    let tex_bytes = baked.as_ref().map_or(0, |b| {
        b.png.len()
            + b.normal_png.as_ref().map_or(0, Vec::len)
            + b.orm_png.as_ref().map_or(0, Vec::len)
    });
    let mut w = Writer {
        report: ExportReport {
            parts: parts.len(),
            source_triangles,
            size: (max - min).to_array(),
            textures: tex_count,
            texture_size: baked.as_ref().map_or(0, |b| b.size),
            texture_bytes: tex_bytes,
            texels_per_metre: baked.as_ref().map_or(0.0, |b| b.texels_per_unit * b.painted as u8 as f32 / options.scale),
            ..Default::default()
        },
        ..Default::default()
    };
    let textured = baked.is_some();
    if let Some(baked) = baked.as_ref().filter(|b| b.detail < 0.75) {
        w.report.warnings.push(format!(
            "The {} px texture holds about {:.0}% of the resolution the painted detail has; use a larger texture_size or export the model in smaller pieces for sharper detail.",
            baked.size,
            baked.detail * 100.0
        ));
    }
    let layered = parts.iter().filter(|(obj, _)| !obj.textures.is_empty()).count();
    if layered > 0 && !textured {
        w.report.warnings.push(format!(
            "{layered} part(s) carry image layers (titles, labels). They are only exported with bake_texture: true; without it those parts keep their plain colour."
        ));
    }
    let patterned = parts.iter().filter(|(obj, _)| obj.pattern != ProceduralPattern::None).count();
    if patterned > 0 && !textured {
        w.report.warnings.push(format!(
            "{patterned} part(s) lost their procedural pattern. Use bake_texture: true to keep patterns such as bricks and wood grain."
        ));
    }

    // The root is a plain node so Godot gets a Node3D with the meshes and bodies under it.
    // It is node 0, which is where `GODOT_single_root` expects the scene root.
    w.nodes.push(Value::Null);
    let mut children: Vec<usize> = Vec::new();
    let mut lod0_node: Option<usize> = None;
    if options.merge {
        // One mesh; parts that share a material become one primitive (one draw call).
        let mut groups: Vec<(MaterialKey, Geometry)> = Vec::new();
        for (obj, geometry) in &parts {
            let key = MaterialKey::of(obj, None, 0.1).with_bake(textured, pbr_maps);
            let index = groups.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
                groups.push((key, Geometry::default()));
                groups.len() - 1
            });
            groups[index].1.append(geometry, placement * obj.transform.matrix());
        }
        let groups: Vec<(MaterialKey, &Geometry, bool)> =
            groups.iter().map(|(key, geometry)| (*key, geometry, !textured)).collect();
        let primitives = w.mesh_primitives(&groups, options.godot);
        let mesh = w.mesh(&options.root_name, primitives);
        let node = w.node(json!({ "name": format!("{} Mesh", options.root_name), "mesh": mesh }));
        lod0_node = Some(node);
        children.push(node);
    } else {
        // Every part keeps its name and transform; "Group/Part" names become a parent node.
        let mut group_nodes: Vec<(String, Vec<usize>)> = Vec::new();
        for (obj, geometry) in &parts {
            let matrix = placement * obj.transform.matrix();
            let uniform = if textured { None } else { geometry.uniform_color() };
            let key = MaterialKey::of(obj, uniform, 0.001).with_bake(textured, pbr_maps);
            let colored = uniform.is_none() && !textured;
            let (group, name) = match obj.name.split_once('/') {
                Some((group, name)) if !group.trim().is_empty() && !name.trim().is_empty() => {
                    (Some(group.trim()), name.trim())
                }
                _ => (None, obj.name.trim()),
            };
            let name = if name.is_empty() { "Part" } else { name };
            // Mirrored parts are baked: engines disagree on negative node scales.
            let node = if matrix.determinant() < 0.0 {
                let mut flipped = Geometry::default();
                flipped.append(geometry, matrix);
                let primitives = w.mesh_primitives(&[(key, &flipped, colored)], options.godot);
                let mesh = w.mesh(name, primitives);
                w.node(json!({ "name": name, "mesh": mesh }))
            } else {
                let primitives = w.mesh_primitives(&[(key, geometry, colored)], options.godot);
                let mesh = w.mesh(name, primitives);
                let mut node = json!({ "name": name, "mesh": mesh });
                set_transform(&mut node, matrix);
                w.node(node)
            };
            match group {
                Some(group) => match group_nodes.iter_mut().find(|(g, _)| g == group) {
                    Some((_, list)) => list.push(node),
                    None => group_nodes.push((group.to_string(), vec![node])),
                },
                None => children.push(node),
            }
        }
        for (group, list) in group_nodes {
            children.push(w.node(json!({ "name": group, "children": list })));
        }
    }
    // Emit optional simplified LOD levels (1..=3) sharing materials and textures.
    let mut has_msft_lod = false;
    let mut lod_node_ids = Vec::new();
    let lod_count = options.lods.min(3);
    for level in 1..=lod_count {
        let factor = 0.5_f32.powi(level as i32);
        let owned_objs: Vec<SceneObject>;
        let lod_parts: Vec<(&SceneObject, Geometry)> = match &mut baked {
            Some(b) => match b.lod_parts.get_mut((level - 1) as usize) {
                Some(list) => baked_geometry(std::mem::take(list))
                    .filter(|(_, g)| !g.indices.is_empty())
                    .collect(),
                None => Vec::new(),
            },
            None => {
                owned_objs = objects
                    .iter()
                    .map(|obj| {
                        let mut copy = (*obj).clone();
                        let t = triangles(obj);
                        if t >= 48 {
                            let target = ((t as f32) * factor).round().max(12.0) as usize;
                            if target < t {
                                crate::modeling_ops::decimate(&mut copy.mesh, target);
                            }
                        }
                        copy
                    })
                    .collect();
                owned_objs
                    .iter()
                    .map(|o| (o, part_geometry(o)))
                    .filter(|(_, g)| !g.indices.is_empty())
                    .collect()
            }
        };
        if lod_parts.is_empty() {
            continue;
        }
        let tris_before = w.report.triangles;
        let verts_before = w.report.vertices;
        let mut lod_tris = 0usize;
        if options.merge {
            let mut groups: Vec<(MaterialKey, Geometry)> = Vec::new();
            for (obj, geometry) in &lod_parts {
                let key = MaterialKey::of(obj, None, 0.1).with_bake(textured, pbr_maps);
                let index = groups.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
                    groups.push((key, Geometry::default()));
                    groups.len() - 1
                });
                groups[index].1.append(geometry, placement * obj.transform.matrix());
            }
            lod_tris = groups.iter().map(|(_, g)| g.indices.len() / 3).sum();
            let groups: Vec<(MaterialKey, &Geometry, bool)> =
                groups.iter().map(|(key, geometry)| (*key, geometry, !textured)).collect();
            let primitives = w.mesh_primitives(&groups, options.godot);
            let mesh = w.mesh(&format!("{} LOD{level}", options.root_name), primitives);
            let node = w.node(json!({ "name": format!("{} Mesh_lod{level}", options.root_name), "mesh": mesh }));
            lod_node_ids.push(node);
            children.push(node);
        } else {
            let mut level_nodes = Vec::new();
            for (obj, geometry) in &lod_parts {
                let matrix = placement * obj.transform.matrix();
                let uniform = if textured { None } else { geometry.uniform_color() };
                let key = MaterialKey::of(obj, uniform, 0.001).with_bake(textured, pbr_maps);
                let colored = uniform.is_none() && !textured;
                let base_name = obj.name.rsplit('/').next().unwrap_or("Part").trim();
                let name = format!("{base_name}_lod{level}");
                lod_tris += geometry.indices.len() / 3;
                let node = if matrix.determinant() < 0.0 {
                    let mut flipped = Geometry::default();
                    flipped.append(geometry, matrix);
                    let primitives = w.mesh_primitives(&[(key, &flipped, colored)], options.godot);
                    let mesh = w.mesh(&name, primitives);
                    w.node(json!({ "name": name, "mesh": mesh }))
                } else {
                    let primitives = w.mesh_primitives(&[(key, geometry, colored)], options.godot);
                    let mesh = w.mesh(&name, primitives);
                    let mut node = json!({ "name": name, "mesh": mesh });
                    set_transform(&mut node, matrix);
                    w.node(node)
                };
                level_nodes.push(node);
            }
            children.push(w.node(json!({ "name": format!("LOD{level}"), "children": level_nodes })));
        }
        // Keep report.triangles/vertices equal to LOD0; report LODs separately.
        w.report.triangles = tris_before;
        w.report.vertices = verts_before;
        w.report.lod_levels.push((level, lod_tris));
    }
    if let (Some(lod0), false) = (lod0_node, lod_node_ids.is_empty()) {
        w.nodes[lod0]["extensions"] = json!({ "MSFT_lod": { "ids": lod_node_ids } });
        has_msft_lod = true;
    }
    w.report.meshes = w.meshes.len();

    let collision_parts = if collision_parts.is_empty() { &parts } else { &collision_parts };
    match options.collision {
        Collision::None => {}
        Collision::Box => {
            children.push(w.collision_node("Collision-convcolonly", &box_geometry(min, max), None));
        }
        Collision::Convex | Collision::Mesh => {
            let mut all = Geometry::default();
            for (obj, geometry) in collision_parts {
                all.append(geometry, placement * obj.transform.matrix());
            }
            all.normals.clear();
            all.colors.clear();
            all.uvs.clear();
            let name = if options.collision == Collision::Convex {
                "Collision-convcolonly"
            } else {
                "Collision-colonly"
            };
            children.push(w.collision_node(name, &all, None));
        }
        Collision::PartBoxes => {
            let mut boxes = Vec::new();
            for (obj, geometry) in collision_parts {
                let (min, max) = bounds(geometry.positions.iter().map(|&p| p.into())).unwrap();
                let name = obj.name.rsplit('/').next().unwrap_or("Part").trim();
                let matrix = placement * obj.transform.matrix();
                let box_geo = box_geometry(min, max);
                if matrix.determinant() < 0.0 {
                    let mut baked = Geometry::default();
                    baked.append(&box_geo, matrix);
                    boxes.push(w.collision_node(&format!("{name}-convcolonly"), &baked, None));
                } else {
                    boxes.push(w.collision_node(
                        &format!("{name}-convcolonly"),
                        &box_geo,
                        Some(matrix),
                    ));
                }
            }
            children.push(w.node(json!({ "name": "Collision", "children": boxes })));
        }
    }

    w.nodes[0] = json!({ "name": options.root_name, "children": children });
    w.report.materials = w.materials.len();
    if w.report.triangles > 300_000 {
        w.report.warnings.push(format!(
            "{} triangles is heavy for a game asset; set a triangle budget (max_triangles) to simplify it.",
            w.report.triangles
        ));
    }
    if let Some(budget) = options.max_triangles {
        if w.report.triangles > budget.saturating_add(budget / 4) {
            w.report.warnings.push(format!(
                "Simplified from {source_triangles} to {} triangles; that is as far as the parts simplify, so the {budget} budget was not reached.",
                w.report.triangles
            ));
        }
    }

    let image_views: Option<(usize, Option<usize>, Option<usize>)> = baked.as_ref().map(|baked| {
        let color_view = w.view(&baked.png, 0);
        let normal_view = baked.normal_png.as_ref().map(|png| w.view(png, 0));
        let orm_view = baked.orm_png.as_ref().map(|png| w.view(png, 0));
        (color_view, normal_view, orm_view)
    });
    while w.bin.len() % 4 != 0 {
        w.bin.push(0);
    }
    let mut document = json!({
        "asset": { "version": "2.0", "generator": "Anima Engine" },
        "scene": 0,
        "scenes": [{ "name": options.root_name, "nodes": [0] }],
        "nodes": w.nodes,
        "meshes": w.meshes,
        "materials": w.materials,
        "buffers": [{ "byteLength": w.bin.len() }],
        "bufferViews": w.views,
        "accessors": w.accessors,
    });
    if let Some((color_view, normal_view, orm_view)) = image_views {
        // glTF base colour is sRGB; normal and ORM maps are linear.
        let mut images = vec![json!({ "name": format!("{} colour", options.root_name), "bufferView": color_view, "mimeType": "image/png" })];
        let mut textures = vec![json!({ "sampler": 0, "source": 0 })];
        if let Some(view) = normal_view {
            let idx = images.len();
            images.push(json!({ "name": format!("{} normal", options.root_name), "bufferView": view, "mimeType": "image/png" }));
            textures.push(json!({ "sampler": 0, "source": idx }));
        }
        if let Some(view) = orm_view {
            let idx = images.len();
            images.push(json!({ "name": format!("{} orm", options.root_name), "bufferView": view, "mimeType": "image/png" }));
            textures.push(json!({ "sampler": 0, "source": idx }));
        }
        document["images"] = json!(images);
        document["samplers"] = json!([{ "magFilter": 9729, "minFilter": 9987, "wrapS": 33071, "wrapT": 33071 }]);
        document["textures"] = json!(textures);
    }
    let mut extensions = Vec::new();
    if w.emissive_strength {
        extensions.push("KHR_materials_emissive_strength");
    }
    if has_msft_lod {
        extensions.push("MSFT_lod");
    }
    if options.godot {
        // Use our root as the scene root instead of wrapping it in another node.
        extensions.push("GODOT_single_root");
    }
    if !extensions.is_empty() {
        document["extensionsUsed"] = json!(extensions);
    }
    let mut json_bytes =
        serde_json::to_vec(&document).map_err(|e| format!("Failed to serialize glTF JSON: {e}"))?;
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    let total = 12 + 8 + json_bytes.len() + 8 + w.bin.len();
    if total > u32::MAX as usize {
        return Err("The model is too large for one .glb file (4 GB limit)".into());
    }
    let mut glb = Vec::with_capacity(total);
    glb.extend_from_slice(&0x46546C67u32.to_le_bytes()); // "glTF"
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total as u32).to_le_bytes());
    glb.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes()); // "JSON"
    glb.extend_from_slice(&json_bytes);
    glb.extend_from_slice(&(w.bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E4942u32.to_le_bytes()); // "BIN\0"
    glb.extend_from_slice(&w.bin);
    Ok((glb, w.report))
}

pub fn export_glb(objects: &[&SceneObject], path: &Path, options: &GltfOptions) -> Result<ExportReport, String> {
    let (glb, report) = build_glb(objects, options)?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    // Written in one step so an engine watching the folder never imports half a file.
    crate::project::atomic_write(path, &glb, false)?;
    Ok(report)
}

/// The Godot project a path belongs to, and the path's `res://` address in it.
pub fn godot_resource_path(path: &Path) -> Option<(std::path::PathBuf, String)> {
    let absolute = std::path::absolute(path).ok()?;
    let project = absolute.ancestors().skip(1).find(|dir| dir.join("project.godot").is_file())?;
    let relative = absolute.strip_prefix(project).ok()?;
    let relative: Vec<String> =
        relative.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    Some((project.to_path_buf(), format!("res://{}", relative.join("/"))))
}

/// File and folder names the way Godot projects spell them: `Oak bookshelf` -> `oak_bookshelf`.
pub fn snake_case(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let out = out.trim_end_matches('_').to_string();
    if out.is_empty() { "asset".into() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use crate::scene::Scene;

    fn document(glb: &[u8]) -> Value {
        assert_eq!(&glb[0..4], b"glTF");
        assert_eq!(u32::from_le_bytes(glb[8..12].try_into().unwrap()) as usize, glb.len());
        let len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        serde_json::from_slice(&glb[20..20 + len]).unwrap()
    }

    fn shelf() -> Scene {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Shelf/Frame", Mesh::cube(1.0), [0.6, 0.4, 0.2]);
        scene.add_mesh_object("Shelf/Board", Mesh::cube(0.5), [0.5, 0.3, 0.2]);
        scene.add_mesh_object("Lamp", Mesh::cube(0.25), [0.9, 0.9, 0.6]);
        scene.objects[0].flat_shading = true;
        scene.objects[1].transform.translation = Vec3::new(0.0, 2.0, 0.0);
        scene.objects[2].transform.translation = Vec3::new(3.0, 0.0, 0.0);
        scene.objects[2].roughness = 0.2;
        scene.objects[2].emission_strength = 4.0;
        scene
    }

    #[test]
    fn index_width_follows_the_largest_reference_in_each_primitive() {
        let mut w = Writer::default();
        let short = w.index_accessor(&[0, 65534, 1]);
        let wide = w.index_accessor(&[65535, 2, 0]);
        assert_eq!(w.accessors[short]["componentType"], 5123);
        assert_eq!(w.views[0]["byteLength"], 6);
        assert_eq!(&w.bin[..6], &[0, 0, 254, 255, 1, 0]);
        // Padding belongs to neither view. A 32-bit index must start on a word boundary.
        assert_eq!(w.accessors[wide]["componentType"], 5125);
        assert_eq!(w.views[1]["byteOffset"], 8);
        assert_eq!(w.views[1]["byteLength"], 12);
        assert_eq!(&w.bin[8..], &[255, 255, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0]);

        let many = w.index_accessor(&[0, 1, 2].repeat(22_000));
        assert_eq!(w.accessors[many]["componentType"], 5123);
        assert_eq!(w.accessors[many]["count"], 66_000);
        assert_eq!(w.views[2]["byteLength"], 132_000);
    }

    /// Vertices are only repeated where a sharp edge needs two normals.
    #[test]
    fn sharp_edges_are_exported_and_gentle_ones_stay_shared() {
        let part = |mesh: Mesh, angle: f32| {
            let mut scene = Scene::empty();
            scene.add_mesh_object("Part", mesh, [0.5; 3]);
            scene.objects[0].sharp_angle = angle;
            part_geometry(&scene.objects[0])
        };
        let cube = part(Mesh::cube(1.0), 40.0);
        assert_eq!(cube.positions.len(), 24);
        assert!(cube.normals.iter().all(|n| n.iter().filter(|v| v.abs() == 1.0).count() == 1));
        assert_eq!(part(Mesh::cube(1.0), 180.0).positions.len(), 8);
        let ball = Mesh::sphere(1.0, 24, 32);
        let used: std::collections::HashSet<usize> = ball.faces.iter().flatten().copied().collect();
        let smooth = part(ball, 40.0);
        assert!(smooth.positions.len() <= used.len(), "{} from {}", smooth.positions.len(), used.len());
        assert!(smooth.positions.iter().zip(&smooth.normals).all(|(p, n)| Vec3::from(*p).distance(Vec3::from(*n)) < 0.05));
    }

    #[test]
    fn separate_parts_keep_names_groups_and_materials() {
        let scene = shelf();
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let (glb, report) = build_glb(&parts, &GltfOptions::default()).unwrap();
        let doc = document(&glb);
        let names: Vec<&str> = doc["nodes"].as_array().unwrap().iter().map(|n| n["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Model", "Frame", "Board", "Lamp", "Shelf"]);
        assert_eq!(doc["nodes"][4]["children"], json!([1, 2]));
        assert_eq!(doc["nodes"][0]["children"], json!([3, 4]));
        assert_eq!(doc["scenes"][0]["nodes"], json!([0]));
        assert_eq!(doc["nodes"][2]["translation"], json!([0.0, 2.0, 0.0]));
        assert_eq!((report.parts, report.meshes, report.materials, report.triangles), (3, 3, 3, 36));
        // Flat shading unshares vertices (4 per quad).
        assert_eq!(doc["accessors"][0]["count"], 24);
        // Uniform parts carry their colour in the material, not per vertex.
        assert!(doc["meshes"][0]["primitives"][0]["attributes"]["COLOR_0"].is_null());
        let lamp = &doc["materials"][2];
        let strength = lamp["extensions"]["KHR_materials_emissive_strength"]["emissiveStrength"].as_f64().unwrap();
        assert!((strength - 3.6).abs() < 1e-5);
        assert_eq!(doc["extensionsUsed"], json!(["KHR_materials_emissive_strength"]));
    }

    #[test]
    fn merged_export_joins_parts_by_material_and_adds_collision() {
        let mut scene = shelf();
        scene.objects[2].emission_strength = 0.0;
        scene.objects[2].roughness = scene.objects[0].roughness;
        // A mirrored part must stay outward-facing once baked.
        scene.objects[1].transform.scale = Vec3::new(-1.0, 1.0, 1.0);
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let options = GltfOptions {
            root_name: "Oak shelf".into(),
            merge: true,
            collision: Collision::Box,
            scale: 2.0,
            center_base: true,
            max_triangles: None,
            godot: false,
            bake_texture: None,
            bake_pbr: false,
            lods: 0,
        };
        let (glb, report) = build_glb(&parts, &options).unwrap();
        let doc = document(&glb);
        assert_eq!((report.meshes, report.materials, report.collision_shapes), (1, 1, 1));
        let primitives = doc["meshes"][0]["primitives"].as_array().unwrap();
        assert_eq!(primitives.len(), 1);
        assert!(primitives[0]["attributes"]["COLOR_0"].is_u64());
        assert_eq!(doc["nodes"][2]["name"], "Collision-convcolonly");
        assert_eq!(doc["nodes"][0]["name"], "Oak shelf");
        assert!(doc["extensionsUsed"].is_null());

        // For Godot the mesh leads with one flat triangle so every real surface gets its
        // vertex colours, and the root is marked as the scene root.
        let (godot_glb, godot) = build_glb(&parts, &GltfOptions { godot: true, ..options.clone() }).unwrap();
        let godot_doc = document(&godot_glb);
        let leading = godot_doc["meshes"][0]["primitives"].as_array().unwrap();
        assert_eq!(leading.len(), 2);
        let count =
            |p: &Value| godot_doc["accessors"][p["indices"].as_u64().unwrap() as usize]["count"].as_u64().unwrap();
        assert_eq!((count(&leading[0]), count(&leading[1])), (3, 36 * 3 - 3));
        assert_eq!(godot.triangles, report.triangles);
        assert_eq!(godot_doc["extensionsUsed"], json!(["GODOT_single_root"]));
        // Scaled by 2 with the base centre at the origin.
        let position = &doc["accessors"][primitives[0]["attributes"]["POSITION"].as_u64().unwrap() as usize];
        assert_eq!(position["min"][1], 0.0);
        let (min_x, max_x) = (position["min"][0].as_f64().unwrap(), position["max"][0].as_f64().unwrap());
        assert!((min_x + max_x).abs() < 1e-5);
        assert!((report.size[0] - (max_x - min_x) as f32).abs() < 1e-5);

        for collision in [Collision::Convex, Collision::Mesh, Collision::PartBoxes] {
            let (glb, report) = build_glb(&parts, &GltfOptions { collision, ..options.clone() }).unwrap();
            let names: Vec<String> = document(&glb)["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .map(|n| n["name"].as_str().unwrap().to_string())
                .collect();
            match collision {
                Collision::Convex => assert!(names.contains(&"Collision-convcolonly".to_string())),
                Collision::Mesh => assert!(names.contains(&"Collision-colonly".to_string())),
                _ => {
                    assert_eq!(report.collision_shapes, 3);
                    assert!(names.contains(&"Frame-convcolonly".to_string()));
                }
            }
        }
    }

    #[test]
    fn triangle_budget_simplifies_dense_parts_only() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Ball", Mesh::sphere(1.0, 48, 32), [0.8, 0.2, 0.2]);
        scene.add_mesh_object("Crate", Mesh::cube(1.0), [0.5, 0.4, 0.3]);
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let (_, full) = build_glb(&parts, &GltfOptions::default()).unwrap();
        assert_eq!(full.triangles, full.source_triangles);
        let options = GltfOptions { max_triangles: Some(full.triangles / 4), ..Default::default() };
        let (glb, cut) = build_glb(&parts, &options).unwrap();
        assert_eq!(cut.source_triangles, full.triangles);
        assert!(cut.triangles < full.triangles / 2, "{} of {}", cut.triangles, full.triangles);
        // The cube is far below the per-part floor and keeps all 12 triangles.
        let doc = document(&glb);
        let cube = &doc["meshes"][1]["primitives"][0];
        assert_eq!(doc["accessors"][cube["indices"].as_u64().unwrap() as usize]["count"], 36);
        let (_, oversized_budget) = build_glb(&parts, &GltfOptions {
            max_triangles: Some(usize::MAX),
            ..Default::default()
        }).unwrap();
        assert_eq!(oversized_budget.triangles, full.triangles);
    }

    /// The binary chunk and a reader for float accessors.
    fn floats(glb: &[u8], doc: &Value, accessor: u64, width: usize) -> Vec<Vec<f32>> {
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let bin = &glb[20 + json_len + 8..];
        let accessor = &doc["accessors"][accessor as usize];
        let view = &doc["bufferViews"][accessor["bufferView"].as_u64().unwrap() as usize];
        let start = view["byteOffset"].as_u64().unwrap() as usize;
        (0..accessor["count"].as_u64().unwrap() as usize)
            .map(|i| {
                (0..width)
                    .map(|k| {
                        let at = start + (i * width + k) * 4;
                        f32::from_le_bytes(bin[at..at + 4].try_into().unwrap())
                    })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn baked_export_has_uvs_a_texture_and_a_textured_material() {
        let scene = crate::bake::tests::striped_block();
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let options = GltfOptions {
            merge: true,
            godot: true,
            max_triangles: Some(100),
            bake_texture: Some(256),
            ..Default::default()
        };
        let (glb, report) = build_glb(&parts, &options).unwrap();
        let doc = document(&glb);
        assert!(report.source_triangles > 2000);
        // The block is painted coarsely, so the texture comes out smaller than allowed.
        assert_eq!((report.triangles, report.textures, report.texture_size), (12, 1, 128));
        let size = report.texture_size;
        assert!(report.texture_bytes > 0 && report.texels_per_metre > 20.0);

        // One textured primitive: UVs instead of vertex colours and no Godot lead triangle.
        let primitives = doc["meshes"][0]["primitives"].as_array().unwrap();
        assert_eq!(primitives.len(), 1);
        let attributes = &primitives[0]["attributes"];
        assert!(attributes["COLOR_0"].is_null() && attributes["TEXCOORD_0"].is_u64());
        let material = &doc["materials"][0]["pbrMetallicRoughness"];
        assert_eq!(material["baseColorTexture"]["index"], 0);
        assert_eq!(material["baseColorFactor"], json!([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(doc["textures"], json!([{ "sampler": 0, "source": 0 }]));
        assert_eq!(doc["samplers"][0]["wrapS"], 33071);
        assert_eq!(doc["images"][0]["mimeType"], "image/png");

        // The embedded image is a PNG of the requested size.
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let bin = &glb[20 + json_len + 8..];
        let view = &doc["bufferViews"][doc["images"][0]["bufferView"].as_u64().unwrap() as usize];
        assert!(view["target"].is_null());
        let start = view["byteOffset"].as_u64().unwrap() as usize;
        let png = &bin[start..start + view["byteLength"].as_u64().unwrap() as usize];
        let image = image::load_from_memory(png).unwrap().to_rgb8();
        assert_eq!((image.width(), image.height()), (size, size));

        // Looking a surface point up through its triangle's UVs gives the painted colour,
        // sRGB-encoded.
        let positions = floats(&glb, &doc, attributes["POSITION"].as_u64().unwrap(), 3);
        let uvs = floats(&glb, &doc, attributes["TEXCOORD_0"].as_u64().unwrap(), 2);
        assert_eq!(positions.len(), uvs.len());
        assert_eq!(positions.len(), 24, "four corners per side: hard edges and chart seams");
        let indices = &doc["accessors"][primitives[0]["indices"].as_u64().unwrap() as usize];
        assert_eq!(indices["componentType"], 5123);
        let count = indices["count"].as_u64().unwrap();
        let index_view = &doc["bufferViews"][indices["bufferView"].as_u64().unwrap() as usize];
        let at = index_view["byteOffset"].as_u64().unwrap() as usize;
        let texel = |point: Vec3| {
            for t in 0..count as usize / 3 {
                let corner = |k: usize| {
                    let i = at + (t * 3 + k) * 2;
                    u16::from_le_bytes(bin[i..i + 2].try_into().unwrap()) as usize
                };
                let [a, b, c] = [0, 1, 2].map(|k| Vec3::from_slice(&positions[corner(k)]));
                let normal = (b - a).cross(c - a);
                let p = point - a;
                if p.dot(normal).abs() > 1e-4 {
                    continue;
                }
                let (v0, v1) = (b - a, c - a);
                let (d00, d01, d11) = (v0.dot(v0), v0.dot(v1), v1.dot(v1));
                let (d20, d21) = (p.dot(v0), p.dot(v1));
                let denom = d00 * d11 - d01 * d01;
                let (v, w) = ((d11 * d20 - d01 * d21) / denom, (d00 * d21 - d01 * d20) / denom);
                if v < 0.0 || w < 0.0 || v + w > 1.0 {
                    continue;
                }
                let uv = |k: usize| glam::Vec2::from_slice(&uvs[corner(k)]);
                let uv = uv(0) * (1.0 - v - w) + uv(1) * v + uv(2) * w;
                return image.get_pixel((uv.x * size as f32) as u32, (uv.y * size as f32) as u32).0;
            }
            panic!("no triangle holds {point}");
        };
        assert_eq!(texel(Vec3::new(0.5, -0.4, 0.1)), [255, 0, 0]);
        assert_eq!(texel(Vec3::new(0.5, -0.15, -0.2)), [0, 0, 255]);
        // Linear 0.8 is 231 in sRGB.
        assert_eq!(texel(Vec3::new(-0.5, 0.2, 0.3)), [231, 231, 231]);

        // Unmerged parts keep their own node and material and share the texture.
        let mut two = scene.clone();
        let copy = two.objects[0].clone();
        two.objects.push(copy);
        two.objects[1].name = "Shiny".into();
        two.objects[1].roughness = 0.1;
        two.objects[1].transform.translation = Vec3::new(2.0, 0.0, 0.0);
        let parts: Vec<&SceneObject> = two.objects.iter().collect();
        let (glb, report) = build_glb(&parts, &GltfOptions { bake_texture: Some(128), ..Default::default() }).unwrap();
        let doc = document(&glb);
        assert_eq!((report.meshes, report.materials, report.textures, report.triangles), (2, 2, 1, 24));
        assert_eq!(doc["images"].as_array().unwrap().len(), 1);
        for material in doc["materials"].as_array().unwrap() {
            assert_eq!(material["pbrMetallicRoughness"]["baseColorTexture"]["index"], 0);
        }
        assert!(doc["meshes"][1]["primitives"][0]["attributes"]["TEXCOORD_0"].is_u64());
    }

    fn embedded_png<'a>(glb: &'a [u8], doc: &Value) -> &'a [u8] {
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let bin = &glb[20 + json_len + 8..];
        let view = &doc["bufferViews"][doc["images"][0]["bufferView"].as_u64().unwrap() as usize];
        let start = view["byteOffset"].as_u64().unwrap() as usize;
        &bin[start..start + view["byteLength"].as_u64().unwrap() as usize]
    }

    #[test]
    fn procedural_patterns_reach_the_embedded_png_without_extra_triangles() {
        let mut scene = Scene::empty();
        for &pattern in ProceduralPattern::all() {
            if pattern == ProceduralPattern::None {
                continue;
            }
            let i = scene.add_mesh_object(pattern.label(), Mesh::plane(1.0, 1), [0.85, 0.35, 0.1]);
            let part = &mut scene.objects[i];
            part.pattern = pattern;
            part.secondary_color = [0.02, 0.04, 0.1];
            part.transform.translation.x = i as f32 * 1.5;
        }
        let parts: Vec<_> = scene.objects.iter().collect();
        let (_, plain) = build_glb(&parts, &GltfOptions::default()).unwrap();
        assert!(plain.warnings.iter().any(|w| w.contains("procedural pattern") && w.contains("bake_texture")));

        let options = GltfOptions { bake_texture: Some(512), ..Default::default() };
        let (glb, report) = build_glb(&parts, &options).unwrap();
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);
        assert_eq!(report.triangles, 2 * parts.len());
        let doc = document(&glb);
        let png = embedded_png(&glb, &doc);
        if let Ok(path) = std::env::var("PATTERN_PREVIEW") {
            std::fs::write(path, png).unwrap();
        }
        let image = image::load_from_memory(png).unwrap().to_rgb8();
        for (i, part) in parts.iter().enumerate() {
            let attrs = &doc["meshes"][i]["primitives"][0]["attributes"];
            let uvs = floats(&glb, &doc, attrs["TEXCOORD_0"].as_u64().unwrap(), 2);
            let range = |axis: usize| {
                let pixels = uvs.iter().map(|uv| (uv[axis] * report.texture_size as f32).round() as u32);
                pixels.clone().min().unwrap()..pixels.max().unwrap()
            };
            let (xs, ys) = (range(0), range(1));
            assert!(xs.len() >= 100 && ys.len() >= 100, "{}", part.name);
            let red = ys.flat_map(|y| xs.clone().map(move |x| (x, y))).map(|(x, y)| image.get_pixel(x, y)[0]);
            assert!(red.clone().max().unwrap() - red.min().unwrap() > 80, "{}", part.name);
        }
    }

    /// A 12-triangle book whose title is an image layer: the bake keeps the title, and an
    /// unbaked export says that it cannot.
    #[test]
    fn image_layers_are_baked_into_the_exported_texture() {
        use crate::texture::{TextStyle, TextureLayer, render_text};
        let mut scene = Scene::empty();
        scene.add_mesh_object("Book", Mesh::cube(1.0), [0.1, 0.1, 0.1]);
        let book = &mut scene.objects[0];
        book.flat_shading = true;
        book.transform.scale = Vec3::new(0.04, 0.24, 0.16);
        // Yellow letters on blue, covering the whole spine (+Z side), reading down it.
        let style = TextStyle { color: [1.0, 0.9, 0.0], background: Some([0.0, 0.0, 1.0]), bold: true, padding: 0.1 };
        book.textures.push(TextureLayer {
            name: "Title".into(),
            image: std::sync::Arc::new(render_text("DUNE", 384, 64, &style).unwrap()),
            origin: Vec3::new(0.5, 0.5, 0.5),
            u_axis: Vec3::NEG_Y,
            v_axis: Vec3::NEG_X,
            depth: 0.05,
            opacity: 1.0,
        });
        book.textures[0].validate().unwrap();
        assert_eq!(book.textures[0].normal(), Vec3::Z);
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();

        let (_, plain) = build_glb(&parts, &GltfOptions::default()).unwrap();
        assert!(plain.warnings.iter().any(|w| w.contains("image layers")), "{:?}", plain.warnings);

        let options = GltfOptions { merge: true, bake_texture: Some(1024), ..Default::default() };
        let (glb, report) = build_glb(&parts, &options).unwrap();
        assert_eq!((report.triangles, report.textures), (12, 1));
        assert!(!report.warnings.iter().any(|w| w.contains("image layers")));
        let doc = document(&glb);
        let png = embedded_png(&glb, &doc);
        if let Ok(path) = std::env::var("BAKE_PREVIEW") {
            std::fs::write(path, png).unwrap();
        }
        let image = image::load_from_memory(png).unwrap().to_rgb8();
        let count = |test: fn(&image::Rgb<u8>) -> bool| image.pixels().filter(|p| test(p)).count();
        let blue = count(|p| p[2] > 200 && p[0] < 60 && p[1] < 60);
        let yellow = count(|p| p[0] > 200 && p[1] > 180 && p[2] < 80);
        // The spine is mostly blue with clearly resolved yellow letters, at the image's own
        // resolution although the mesh has only two triangles there.
        assert!(blue > 2000 && yellow > 300, "blue {blue}, yellow {yellow}");
        assert!(report.texels_per_metre > 1000.0, "{} texels per metre", report.texels_per_metre);
    }

    #[test]
    fn baked_mesh_collision_keeps_faces_hidden_from_the_camera() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Cube 1", crate::mesh::Mesh::cube(1.0), [1.0; 3]);
        scene.add_mesh_object("Cube 2", crate::mesh::Mesh::cube(1.0), [0.5; 3]);
        scene.objects[1].transform.translation = Vec3::X;
        let parts: Vec<_> = scene.objects.iter().collect();
        let options = GltfOptions {
            merge: true,
            collision: Collision::Mesh,
            bake_texture: Some(64),
            ..Default::default()
        };
        let (glb, report) = build_glb(&parts, &options).unwrap();
        let doc = document(&glb);
        let collision = &doc["meshes"][1]["primitives"][0];
        let indices = collision["indices"].as_u64().unwrap() as usize;
        assert_eq!(report.triangles, 20);
        assert_eq!(doc["accessors"][indices]["count"], 72);
        assert_eq!(doc["accessors"][indices]["componentType"], 5123);
        assert!(collision["attributes"]["TEXCOORD_0"].is_null());
    }

    #[test]
    fn bake_arguments() {
        let with = |args: Value| GltfOptions::default().with_args(&args).map(|o| o.bake_texture);
        assert_eq!(with(json!({})), Ok(None));
        assert_eq!(with(json!({ "bake_texture": true })), Ok(Some(2048)));
        assert_eq!(with(json!({ "bake_texture": true, "texture_size": 1024 })), Ok(Some(1024)));
        assert_eq!(with(json!({ "bake_texture": 4096 })), Ok(Some(4096)));
        assert_eq!(with(json!({ "bake_texture": 0, "texture_size": 1024 })), Ok(None));
        assert_eq!(with(json!({ "bake_texture": false })), Ok(None));
        assert!(with(json!({ "bake_texture": "yes" })).is_err());
        assert!(with(json!({ "bake_texture": 4294967296_u64 })).is_err());
        assert!(with(json!({ "bake_texture": true, "texture_size": -1024 })).is_err());
        let scene = shelf();
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let error = build_glb(&parts, &GltfOptions { bake_texture: Some(7), ..Default::default() }).unwrap_err();
        assert!(error.contains("texture size"), "{error}");
    }

    /// Measures a bake of a real project: `BAKE_SCENE=<project or scene json> cargo test
    /// --release bake_a_real_scene -- --ignored --nocapture`. `BAKE_OUT` is the folder for
    /// the `.glb` (default: the temp folder); `BAKE_TRIANGLES` (0 = no budget), `BAKE_SIZE`
    /// and `BAKE_MERGE` (0 keeps parts separate) are the options.
    #[test]
    #[ignore]
    fn bake_a_real_scene() {
        let Ok(path) = std::env::var("BAKE_SCENE") else { return };
        let number = |name: &str, default: usize| {
            std::env::var(name).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
        };
        let out = std::env::var("BAKE_OUT").map(std::path::PathBuf::from).unwrap_or_else(|_| std::env::temp_dir());
        let scene = crate::project::load(Path::new(&path)).unwrap().scene;
        let parts: Vec<&SceneObject> = scene.objects.iter().filter(|o| o.visible).collect();
        let options = GltfOptions {
            root_name: "Baked".into(),
            merge: number("BAKE_MERGE", 1) == 1,
            godot: true,
            max_triangles: Some(number("BAKE_TRIANGLES", 20_000)).filter(|&n| n > 0),
            bake_texture: Some(number("BAKE_SIZE", 4096) as u32),
            ..Default::default()
        };
        let start = std::time::Instant::now();
        let (glb, report) = build_glb(&parts, &options).unwrap();
        println!(
            "{} parts, {} -> {} triangles, {} vertices, {} px texture ({} bytes, {:.0} px/m), file {} bytes, {:.2} s",
            report.parts, report.source_triangles, report.triangles, report.vertices, report.texture_size,
            report.texture_bytes, report.texels_per_metre, glb.len(), start.elapsed().as_secs_f32()
        );
        println!("{:?}", report.warnings);
        std::fs::write(out.join("baked.glb"), glb).unwrap();
    }

    #[test]
    fn importer_rejects_accessors_larger_than_their_view() {
        let scene = shelf();
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let (glb, _) = build_glb(&parts, &GltfOptions::default()).unwrap();
        let mut doc = document(&glb);
        doc["accessors"][0]["count"] = json!(u64::MAX);
        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let bin_chunk = &glb[20 + json_len..];
        let mut json = serde_json::to_vec(&doc).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut invalid = glb[..20].to_vec();
        invalid[8..12].copy_from_slice(&((20 + json.len() + bin_chunk.len()) as u32).to_le_bytes());
        invalid[12..16].copy_from_slice(&(json.len() as u32).to_le_bytes());
        invalid.extend_from_slice(&json);
        invalid.extend_from_slice(bin_chunk);

        let path = std::env::temp_dir().join(format!("rust-modeler-invalid-{}.glb", std::process::id()));
        std::fs::write(&path, invalid).unwrap();
        let result = crate::io::import_file(&path);
        let _ = std::fs::remove_file(path);
        let Err(error) = result else { panic!("Invalid GLB should fail to import") };
        assert!(error.contains("accessor reads past its buffer view"), "{error}");
    }

    #[test]
    fn names_and_godot_paths() {
        assert_eq!(snake_case("Oak bookshelf (v2)"), "oak_bookshelf_v2");
        assert_eq!(snake_case("  "), "asset");
        assert!(Collision::from_name("hull").is_ok() && Collision::from_name("sphere").is_err());
        let project = std::env::temp_dir().join(format!("rust_modeler_godot_{}", std::process::id()));
        std::fs::create_dir_all(project.join("assets")).unwrap();
        std::fs::write(project.join("project.godot"), "").unwrap();
        let (root, res) = godot_resource_path(&project.join("assets/furniture/chair.glb")).unwrap();
        assert_eq!(root, project);
        assert_eq!(res, "res://assets/furniture/chair.glb");
        let _ = std::fs::remove_dir_all(&project);
    }

    #[test]
    fn part_boxes_collision_bakes_mirrored_parts_without_negative_node_scale() {
        let mut mirrored = SceneObject::new_mesh(1, "Wing", Mesh::cube(1.0), [0.8; 3]);
        mirrored.transform.scale = Vec3::new(-1.0, 2.0, 1.0);
        mirrored.transform.translation = Vec3::new(3.0, 0.0, 0.0);
        let options = GltfOptions {
            collision: Collision::PartBoxes,
            ..Default::default()
        };
        let (glb, report) = build_glb(&[&mirrored], &options).unwrap();
        assert_eq!(report.collision_shapes, 1);
        let doc = document(&glb);
        let col_node = doc["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["name"].as_str() == Some("Wing-convcolonly"))
            .expect("Wing-convcolonly node");
        assert!(col_node.get("scale").is_none(), "mirrored collision box should be baked without negative scale: {col_node}");
    }

    #[test]
    fn bake_pbr_embeds_normal_and_orm_textures_and_merges_different_roughness_into_one_material() {
        let mut wall = SceneObject::new_mesh(1, "Wall", Mesh::cube(1.0), [0.75, 0.32, 0.24]);
        wall.roughness = 0.9;
        wall.metallic = 0.0;
        wall.pattern = ProceduralPattern::Bricks;
        wall.secondary_color = [0.55, 0.52, 0.48];
        wall.texture_scale = 2.0;

        let mut trim = SceneObject::new_mesh(2, "Trim", Mesh::cube(0.3), [0.9, 0.75, 0.35]);
        trim.transform.translation = Vec3::new(0.0, 0.65, 0.0);
        trim.roughness = 0.15;
        trim.metallic = 0.95;

        let options = GltfOptions {
            merge: true,
            bake_texture: Some(256),
            bake_pbr: true,
            ..Default::default()
        };
        let (glb, report) = build_glb(&[&wall, &trim], &options).unwrap();
        assert_eq!(report.textures, 3);
        assert_eq!(report.materials, 1, "merged PBR bake should collapse differing roughness/metallic into one material");

        let doc = document(&glb);
        assert_eq!(doc["images"].as_array().unwrap().len(), 3);
        assert_eq!(doc["textures"].as_array().unwrap().len(), 3);
        let mat = &doc["materials"][0];
        assert_eq!(mat["pbrMetallicRoughness"]["baseColorTexture"]["index"], 0);
        assert_eq!(mat["normalTexture"]["index"], 1);
        assert_eq!(mat["occlusionTexture"]["index"], 2);
        assert_eq!(mat["pbrMetallicRoughness"]["metallicRoughnessTexture"]["index"], 2);
        assert!(doc["meshes"][0]["primitives"][0]["attributes"]["TANGENT"].is_number());

        let json_len = u32::from_le_bytes(glb[12..16].try_into().unwrap()) as usize;
        let bin = &glb[20 + json_len + 8..];
        let image_bytes = |idx: usize| {
            let view_idx = doc["images"][idx]["bufferView"].as_u64().unwrap() as usize;
            let view = &doc["bufferViews"][view_idx];
            let start = view["byteOffset"].as_u64().unwrap_or(0) as usize;
            let len = view["byteLength"].as_u64().unwrap() as usize;
            &bin[start..start + len]
        };

        let normal_img = image::load_from_memory(image_bytes(1)).unwrap().to_rgb8();
        let non_flat_normals = normal_img
            .pixels()
            .filter(|p| (p[0] as i32 - 128).abs() > 8 || (p[1] as i32 - 128).abs() > 8)
            .count();
        assert!(non_flat_normals > 20, "expected brick bump relief in normal map, found {non_flat_normals}");

        let orm_img = image::load_from_memory(image_bytes(2)).unwrap().to_rgb8();
        let has_rough_dielectric = orm_img.pixels().any(|p| p[1] > 200 && p[2] < 20);
        let has_shiny_metal = orm_img.pixels().any(|p| p[1] < 60 && p[2] > 210);
        assert!(has_rough_dielectric, "expected rough dielectric pixels in ORM map");
        assert!(has_shiny_metal, "expected shiny metallic pixels in ORM map");
    }

    #[test]
    fn export_lods_generates_decreasing_triangle_levels() {
        let sphere = SceneObject::new_mesh(1, "Sphere", Mesh::sphere(1.0, 16, 24), [0.7, 0.7, 0.8]);

        // Unbaked LODs.
        let (glb, report) = build_glb(
            &[&sphere],
            &GltfOptions { merge: true, lods: 2, ..Default::default() },
        )
        .unwrap();
        assert_eq!(report.lod_levels.len(), 2);
        let (l1, l2) = (report.lod_levels[0].1, report.lod_levels[1].1);
        assert!(l1 < report.triangles, "expected LOD1 ({l1}) < LOD0 ({})", report.triangles);
        assert!(l2 <= l1, "expected LOD2 ({l2}) <= LOD1 ({l1})");
        let doc = document(&glb);
        assert!(doc["extensionsUsed"].as_array().unwrap().iter().any(|e| e == "MSFT_lod"));
        assert!(doc["nodes"].as_array().unwrap().iter().any(|n| n["name"] == "Model Mesh_lod1"));
        assert!(doc["nodes"].as_array().unwrap().iter().any(|n| n["name"] == "Model Mesh_lod2"));

        // Baked LODs.
        let (baked_glb, baked_report) = build_glb(
            &[&sphere],
            &GltfOptions { merge: true, bake_texture: Some(256), lods: 2, ..Default::default() },
        )
        .unwrap();
        assert_eq!(baked_report.lod_levels.len(), 2);
        assert!(baked_report.lod_levels[0].1 < baked_report.triangles);
        assert!(baked_report.lod_levels[1].1 <= baked_report.lod_levels[0].1);
        let baked_doc = document(&baked_glb);
        assert!(baked_doc["extensionsUsed"].as_array().unwrap().iter().any(|e| e == "MSFT_lod"));
    }
}
