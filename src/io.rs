use crate::gltf::GltfOptions;
use crate::mesh::Mesh;
use crate::scene::{ProceduralPattern, SceneObject, Transform};
use glam::{Affine2, EulerRot, Mat4, Vec2, Vec3};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

// =============================================================================
// WAVEFRONT OBJ AND STL EXPORT
// =============================================================================

/// What an `.obj` or `.stl` export wrote.
#[derive(Clone, Debug, Default)]
pub struct PlainExport {
    pub parts: usize,
    pub triangles: usize,
    /// Size of the exported model, after scaling.
    pub size: [f32; 3],
    pub warnings: Vec<String>,
}

/// Writes `objects` as `.obj` or `.stl`, whichever `path` ends in. Of the options only `scale`
/// and `center_base` apply; the rest belong to `.glb`.
pub fn export_plain(objects: &[&SceneObject], path: &Path, options: &GltfOptions) -> Result<PlainExport, String> {
    if !(options.scale.is_finite() && options.scale > 0.0) {
        return Err("Scale must be a positive number".into());
    }
    let corners = |placement: Mat4| {
        objects.iter().flat_map(move |obj| {
            let matrix = placement * obj.transform.matrix();
            obj.mesh.faces.iter().filter(|f| f.len() >= 3).flatten()
                .map(move |&vi| matrix.transform_point3(obj.mesh.positions[vi]))
        })
    };
    let bounds = |placement: Mat4| {
        corners(placement).fold(None, |b: Option<(Vec3, Vec3)>, p| {
            Some(b.map_or((p, p), |(min, max)| (min.min(p), max.max(p))))
        })
    };
    let mut placement = Mat4::from_scale(Vec3::splat(options.scale));
    let (min, max) = bounds(placement).ok_or("There is no geometry to export")?;
    if options.center_base {
        let base = Vec3::new((min.x + max.x) * 0.5, min.y, (min.z + max.z) * 0.5);
        placement = Mat4::from_translation(-base) * placement;
    }

    let stl = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("stl"));
    let bytes = if stl { stl_bytes(objects, placement)? } else { obj_text(objects, placement).into_bytes() };
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {e}", parent.display()))?;
    }
    crate::project::atomic_write(path, &bytes, false)?;

    let mut warnings = Vec::new();
    let count = |lost: fn(&SceneObject) -> bool| objects.iter().filter(|o| lost(o)).count();
    let (layered, patterned) =
        (count(|o| !o.textures.is_empty()), count(|o| o.pattern != ProceduralPattern::None));
    if !stl && layered + patterned > 0 {
        warnings.push(format!(
            "OBJ keeps part and painted colours only. {layered} part(s) lose image layers and {patterned} part(s) lose a procedural pattern. A .glb with bake_texture keeps both."
        ));
    }
    Ok(PlainExport {
        parts: objects.iter().filter(|o| o.mesh.faces.iter().any(|f| f.len() >= 3)).count(),
        triangles: objects.iter().flat_map(|o| o.mesh.faces.iter()).map(|f| f.len().saturating_sub(2)).sum(),
        size: (max - min).to_array(),
        warnings,
    })
}

/// Every part as an `o` block with its colours as the viewport shows them (vertex colour times
/// part colour) after each vertex, and its normals.
fn obj_text(objects: &[&SceneObject], placement: Mat4) -> String {
    let mut out = String::from("# Exported by Anima Engine\n");
    let mut v_offset = 1usize;
    let mut vn_offset = 1usize;

    for obj in objects {
        let name = obj.name.split_whitespace().collect::<Vec<_>>().join("_");
        out.push_str(&format!("\no {name}\n"));
        let model = placement * obj.transform.matrix();
        let normal_mat = model.inverse().transpose();
        // A mirrored part needs its faces turned to stay outward-facing.
        let mirrored = model.determinant() < 0.0;

        let color = |i: usize| {
            let c = obj.mesh.colors.get(i).copied().unwrap_or([1.0; 3]);
            [0, 1, 2].map(|k| (c[k] * obj.color[k]).clamp(0.0, 1.0))
        };
        let colored = (0..obj.mesh.positions.len())
            .any(|i| color(i).iter().any(|c| (c - 1.0).abs() > 1e-4));
        for (i, &p) in obj.mesh.positions.iter().enumerate() {
            let wp = model.transform_point3(p);
            out.push_str(&format!("v {:.6} {:.6} {:.6}", wp.x, wp.y, wp.z));
            if colored {
                let [r, g, b] = color(i);
                out.push_str(&format!(" {r:.4} {g:.4} {b:.4}"));
            }
            out.push('\n');
        }

        // Normals as shown: per corner, each different one written once.
        let corner_normals = obj.smoothing().map(|angle| obj.mesh.corner_normals(angle));
        let mut written: HashMap<[u32; 3], usize> = HashMap::new();
        let mut faces = String::new();
        let mut next_slot = 0;
        for (fi, face) in obj.mesh.faces.iter().enumerate() {
            let slot = next_slot;
            next_slot += face.len();
            if face.len() < 3 {
                continue;
            }
            faces.push('f');
            // Most programs split a face from its first corner, so begin where the app does.
            let start = obj.mesh.bent_fan_start(face).unwrap_or(0);
            for step in 0..face.len() {
                let step = if mirrored { face.len() - step } else { step };
                let corner = (start + step) % face.len();
                let n = corner_normals.as_ref().map_or_else(|| obj.mesh.face_normal(fi), |n| n[slot + corner]);
                let normal = *written.entry(n.to_array().map(f32::to_bits)).or_insert_with(|| {
                    let wn = normal_mat.transform_vector3(n).normalize_or_zero();
                    out.push_str(&format!("vn {:.6} {:.6} {:.6}\n", wn.x, wn.y, wn.z));
                    vn_offset += 1;
                    vn_offset - 1
                });
                faces.push_str(&format!(" {}//{}", face[corner] + v_offset, normal));
            }
            faces.push('\n');
        }
        out.push_str(&faces);

        v_offset += obj.mesh.positions.len();
    }

    out
}

fn stl_bytes(objects: &[&SceneObject], placement: Mat4) -> Result<Vec<u8>, String> {
    let mut out = vec![0u8; 84];
    let title = b"Binary STL exported by Anima Engine";
    out[..title.len()].copy_from_slice(title);
    let mut count = 0u32;
    for obj in objects {
        let model = placement * obj.transform.matrix();
        let mirrored = model.determinant() < 0.0;
        for face in obj.mesh.faces.iter().filter(|f| f.len() >= 3) {
            for corners in obj.mesh.face_triangles(face) {
                let [p0, mut p1, mut p2] = corners.map(|c| model.transform_point3(obj.mesh.positions[face[c]]));
                if mirrored {
                    std::mem::swap(&mut p1, &mut p2);
                }
                let n = (p1 - p0).cross(p2 - p0).normalize_or_zero();
                for value in [n, p0, p1, p2].iter().flat_map(|v| v.to_array()) {
                    out.extend_from_slice(&value.to_le_bytes());
                }
                out.extend_from_slice(&0u16.to_le_bytes());
                count = count.checked_add(1).ok_or("Too many triangles for an STL file")?;
            }
        }
    }
    out[80..84].copy_from_slice(&count.to_le_bytes());
    Ok(out)
}

// =============================================================================
// IMPORT
// =============================================================================

/// The parts of a file. Their ids are 0 and their names are as in the file; `library::add_parts`
/// gives both their place in a scene.
#[derive(Default)]
pub struct Import {
    pub parts: Vec<SceneObject>,
    pub warnings: Vec<String>,
}

/// Files with more parts than this come in as one: a list of thousands helps nobody.
const MAX_PARTS: usize = 400;
/// What a part gets when its file says nothing about colour.
const PLAIN_COLOR: [f32; 3] = [0.80, 0.82, 0.85];

/// Reads a `.obj`, `.stl` or `.glb` file.
pub fn import_file(path: &Path) -> Result<Import, String> {
    let data = fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let mut import = match ext.as_str() {
        "obj" => import_obj(&String::from_utf8_lossy(&data), path.parent()),
        "stl" => import_stl(&data),
        "glb" | "gltf" => import_glb(&data),
        _ => Err("only .glb, .obj and .stl files can be imported".into()),
    }
    .map_err(|e| format!("Could not import {}: {e}", path.display()))?;
    if import.parts.len() > MAX_PARTS {
        import.warnings.push(format!("The file has {} parts, so they were joined into one.", import.parts.len()));
        import.parts = vec![join(&import.parts)];
    }
    Ok(import)
}

/// All parts as one, with their colours on its vertices.
pub fn join(parts: &[SceneObject]) -> SceneObject {
    let verts: usize = parts.iter().map(|p| p.mesh.positions.len()).sum();
    let faces: usize = parts.iter().map(|p| p.mesh.faces.len()).sum();
    let mut positions = Vec::with_capacity(verts);
    let mut colors = Vec::with_capacity(verts);
    let mut out_faces = Vec::with_capacity(faces);
    for part in parts {
        crate::modeling::join_transformed_into(
            &mut positions,
            &mut colors,
            &mut out_faces,
            &part.mesh,
            part.transform.matrix(),
            Some(part.color),
        );
    }
    let mesh = crate::modeling::mesh_from_parts(positions, colors, out_faces);
    SceneObject::new_mesh(0, "", mesh, [1.0; 3])
}

/// How a material looks apart from its colour. Values the file leaves out are `None`.
#[derive(Clone, Copy, Default, PartialEq)]
struct Finish {
    roughness: Option<f32>,
    metallic: Option<f32>,
    /// Emission colour (up to 1) and strength.
    glow: Option<([f32; 3], f32)>,
}

#[derive(Clone, Default)]
struct Material {
    name: String,
    color: Option<[f32; 3]>,
    finish: Finish,
    /// Its colour comes from an image that could not be sampled.
    image: bool,
    /// The PNG inside the file that gives its colour.
    base_texture: Option<GlbTexture>,
}

/// A PNG inside a `.glb` that gives a material its colour. A part has one colour per corner, so the
/// picture is only read there; `loses_detail` tells when that is not enough.
#[derive(Clone)]
struct GlbTexture {
    image: std::sync::Arc<image::RgbaImage>,
    tex_coord: usize,
    /// Moves, turns and scales the texture coordinates (`KHR_texture_transform`).
    place: Affine2,
    wrap_s: u64,
    wrap_t: u64,
}

impl GlbTexture {
    fn wrap(coord: f32, mode: u64) -> f32 {
        match mode {
            33071 => coord.clamp(0.0, 1.0), // CLAMP_TO_EDGE
            33648 => {
                // MIRRORED_REPEAT
                let m = coord.rem_euclid(2.0);
                if m > 1.0 { 2.0 - m } else { m }
            }
            _ => coord.rem_euclid(1.0), // REPEAT
        }
    }

    /// The linear colour at a texture coordinate of the file, blended between texels.
    fn sample(&self, coord: Vec2) -> [f32; 3] {
        static LINEAR: std::sync::LazyLock<[f32; 256]> =
            std::sync::LazyLock::new(|| std::array::from_fn(|i| crate::texture::srgb_to_linear(i as u8)));
        let (w, h) = self.image.dimensions();
        if w == 0 || h == 0 {
            return [1.0; 3];
        }
        let coord = self.place.transform_point2(coord);
        let u = Self::wrap(coord.x, self.wrap_s);
        let v = Self::wrap(coord.y, self.wrap_t);
        let x = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let y = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (x.floor() as u32, y.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let texel = |px: u32, py: u32| {
            let p = self.image.get_pixel(px, py).0;
            [0, 1, 2].map(|k| LINEAR[p[k] as usize])
        };
        let (a, b, c, d) = (texel(x0, y0), texel(x1, y0), texel(x0, y1), texel(x1, y1));
        [0, 1, 2].map(|k| {
            (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy
        })
    }

    /// Whether the picture shows something inside these triangles that the colours at their
    /// corners do not: more than 0.5% of the surface would look clearly different.
    fn loses_detail(&self, triangles: &[[usize; 3]], positions: &[Vec3], coords: &[Vec2]) -> bool {
        let size = Vec2::new(self.image.width() as f32, self.image.height() as f32);
        let (mut lost, mut total) = (0.0, 0.0);
        for t in triangles {
            let [a, b, c] = t.map(|i| positions[i]);
            let area = (b - a).cross(c - a).length() as f64;
            total += area;
            let uv = t.map(|i| coords[i]);
            let [ta, tb, tc] = uv.map(|c| self.place.transform_point2(c) * size);
            let texels = (tb - ta).perp_dot(tc - ta).abs() * 0.5;
            let longest = ta.distance(tb).max(tb.distance(tc)).max(tc.distance(ta));
            if longest <= 2.0 {
                continue;
            }
            let corners = uv.map(|c| self.sample(c));
            // Points spread evenly but never in step with a picture that repeats.
            let points = (texels / 4.0).max(longest / 4.0).clamp(4.0, 64.0) as usize;
            let different = (1..=points).filter(|&i| {
                let (mut x, mut y) = ((i as f32 * 0.754_877_7).fract(), (i as f32 * 0.569_840_3).fract());
                if x + y > 1.0 {
                    (x, y) = (1.0 - x, 1.0 - y);
                }
                let weights = [1.0 - x - y, x, y];
                let seen = self.sample(uv[0] * weights[0] + uv[1] * weights[1] + uv[2] * weights[2]);
                (0..3).any(|k| {
                    let kept: f32 = (0..3).map(|c| corners[c][k] * weights[c]).sum();
                    (crate::bake::linear_to_srgb(seen[k]) - crate::bake::linear_to_srgb(kept)).abs() > 0.1
                })
            }).count();
            lost += area * different as f64 / points as f64;
        }
        lost > total * 0.005
    }
}

#[derive(Clone, Copy)]
struct Corner {
    position: Vec3,
    color: [f32; 3],
    normal: Option<Vec3>,
}

/// Corners, with the index of the face's material.
type Face = (Option<usize>, Vec<Corner>);

/// One object of a file.
#[derive(Default)]
struct Draft {
    name: String,
    transform: Transform,
    faces: Vec<Face>,
    /// Its picture could not be read, or shows more than the corners can.
    unread_image: bool,
    lost_detail: bool,
}

impl Draft {
    /// One part for every finish, because a part has only one. Colours can differ inside a part.
    fn build(self, materials: &[Material]) -> Vec<SceneObject> {
        let material = |index: Option<usize>| index.and_then(|i| materials.get(i));
        let mut groups: Vec<(Finish, Option<usize>, Vec<Vec<Corner>>)> = Vec::new();
        for (index, face) in self.faces {
            let finish = material(index).map(|m| m.finish).unwrap_or_default();
            match groups.iter_mut().find(|(f, _, _)| *f == finish) {
                Some((_, _, faces)) => faces.push(face),
                None => groups.push((finish, index, vec![face])),
            }
        }
        let several = groups.len() > 1;
        let parts = groups.into_iter().enumerate().map(|(i, (finish, index, faces))| {
            let (mesh, color, flat) = mesh_of(&faces);
            let name = match material(index).map(|m| m.name.trim()).filter(|n| !n.is_empty()) {
                Some(material) if several => format!("{} {material}", self.name),
                _ if several => format!("{} {}", self.name, i + 1),
                _ => self.name.clone(),
            };
            let mut part = SceneObject::new_mesh(0, name, mesh, color);
            part.transform = self.transform.clone();
            part.roughness = finish.roughness.unwrap_or(part.roughness);
            part.metallic = finish.metallic.unwrap_or(part.metallic);
            if let Some((color, strength)) = finish.glow {
                (part.emission_color, part.emission_strength) = (color, strength);
            }
            part.flat_shading = flat && {
                // Only when it shows: a box looks the same either way.
                let faces = part.mesh.faces.iter().enumerate();
                let flat = faces.flat_map(|(fi, f)| f.iter().map(move |_| fi)).map(|fi| part.mesh.face_normal(fi));
                part.mesh.corner_normals(part.sharp_angle).iter().zip(flat).any(|(n, flat)| n.dot(flat) < 0.999)
            };
            part
        });
        parts.filter(|part| !part.mesh.faces.is_empty()).collect()
    }
}

/// Joins the corners that share a place and a colour, which files keep apart when their normals
/// or texture coordinates differ. Also returns the part colour, and whether every face is flat.
fn mesh_of(faces: &[Vec<Corner>]) -> (Mesh, [f32; 3], bool) {
    let first = faces.first().and_then(|f| f.first()).map_or(PLAIN_COLOR, |c| c.color);
    // One colour all over belongs to the part, where `set_material` changes it.
    let uniform = faces.iter().flatten().all(|c| c.color == first);
    let (mut positions, mut colors) = (Vec::new(), Vec::new());
    let mut index: HashMap<([u32; 3], [u32; 3]), usize> = HashMap::new();
    let mut flat = true;
    let faces = faces.iter().filter_map(|corners| {
        let mut face: Vec<usize> = corners.iter().map(|corner| {
            // Adding 0 turns -0 into 0, which is the same place.
            let key = ((corner.position + Vec3::ZERO).to_array().map(f32::to_bits), corner.color.map(f32::to_bits));
            *index.entry(key).or_insert_with(|| {
                positions.push(corner.position);
                colors.push(if uniform { [1.0; 3] } else { corner.color });
                positions.len() - 1
            })
        }).collect();
        face.dedup();
        while face.len() > 1 && face.first() == face.last() {
            face.pop();
        }
        let normal = corners.first().and_then(|c| c.normal);
        flat &= normal.is_some_and(|n| corners.iter().all(|c| c.normal.is_some_and(|m| m.dot(n) > 0.9999)));
        (face.len() >= 3).then_some(face)
    }).collect();
    let mut mesh = Mesh::new(positions, faces);
    mesh.colors = colors.into();
    (mesh, if uniform { first } else { [1.0; 3] }, flat)
}

fn finish_import(drafts: Vec<Draft>, materials: &[Material], mut warnings: Vec<String>) -> Result<Import, String> {
    let used = |draft: &Draft| draft.faces.iter().any(|(m, _)| m.is_some_and(|m| materials.get(m).is_some_and(|m| m.image)));
    let images = drafts.iter().filter(|d| d.unread_image || used(d)).count();
    if images > 0 {
        warnings.push(format!("{images} part(s) get their colour from an image, which is not imported."));
    }
    let detailed = drafts.iter().filter(|d| d.lost_detail).count();
    if detailed > 0 {
        warnings.push(format!("{detailed} part(s) have an image with more detail than their corners can hold; only the colour at each corner was kept."));
    }
    let parts: Vec<SceneObject> = drafts.into_iter().flat_map(|draft| draft.build(materials)).collect();
    if parts.is_empty() {
        return Err("it has no faces".into());
    }
    Ok(Import { parts, warnings })
}

// =============================================================================
// WAVEFRONT OBJ IMPORT
// =============================================================================

/// `folder` is where the file is, to find its `.mtl` material files.
fn import_obj(content: &str, folder: Option<&Path>) -> Result<Import, String> {
    let content = content.strip_prefix('\u{feff}').unwrap_or(content);
    // Objects separate parts; files without any use groups for that.
    let has_objects = content.lines().any(|l| l.trim_start().starts_with("o "));
    let mut positions: Vec<Vec3> = Vec::new();
    let mut colors: Vec<Option<[f32; 3]>> = Vec::new();
    let mut normals: Vec<Vec3> = Vec::new();
    let mut materials: Vec<Material> = Vec::new();
    let mut material = None;
    let mut drafts: Vec<Draft> = vec![Draft::default()];
    let mut current = 0;
    // Faces as (object, material, [(vertex, normal)]), until every vertex colour is known.
    type Reference = (usize, Option<usize>);
    let mut faces: Vec<(usize, Option<usize>, Vec<Reference>)> = Vec::new();
    let (mut warnings, mut skipped) = (Vec::new(), 0usize);
    // Colours are 0 to 1, but some programs write 0 to 255.
    let mut brightest = 1.0f32;

    let mut lines = content.lines().enumerate();
    while let Some((number, line)) = lines.next() {
        let mut line = std::borrow::Cow::Borrowed(line);
        while let Some(start) = line.trim_end().strip_suffix('\\') {
            let next = lines.next().map_or("", |(_, next)| next);
            line = format!("{start} {next}").into();
        }
        let line = line.split('#').next().unwrap_or("").trim();
        let (command, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let numbers = || -> Result<Vec<f32>, String> {
            let all: Result<Vec<f32>, _> = rest.split_whitespace().map(str::parse).collect();
            all.ok().filter(|n| n.len() >= 3 && n.iter().all(|n| n.is_finite()))
                .ok_or_else(|| format!("line {} is not a list of numbers: {line}", number + 1))
        };
        match command {
            "v" => {
                let n = numbers()?;
                positions.push(Vec3::new(n[0], n[1], n[2]));
                // `x y z r g b`; with four or five numbers there is only a weight.
                let color = (n.len() >= 6).then(|| [n[3], n[4], n[5]]);
                brightest = color.iter().flatten().fold(brightest, |a, &b| a.max(b));
                colors.push(color);
            }
            "vn" => {
                let n = numbers()?;
                normals.push(Vec3::new(n[0], n[1], n[2]).normalize_or_zero());
            }
            "f" => {
                // Counts from 1, or back from the end when negative.
                let pick = |text: &str, count: usize| -> Option<usize> {
                    let index = text.parse::<i64>().ok()?;
                    let index = if index < 0 { index + count as i64 } else { index - 1 };
                    usize::try_from(index).ok().filter(|&i| i < count)
                };
                let corners: Option<Vec<Reference>> = rest.split_whitespace().map(|token| {
                    let mut fields = token.split('/');
                    let vertex = pick(fields.next()?, positions.len())?;
                    Some((vertex, fields.nth(1).and_then(|n| pick(n, normals.len()))))
                }).collect();
                match corners.filter(|c| c.len() >= 3) {
                    Some(corners) => faces.push((current, material, corners)),
                    None => skipped += 1,
                }
            }
            "o" => {
                drafts.push(Draft { name: rest.into(), ..Default::default() });
                current = drafts.len() - 1;
            }
            "g" if !has_objects => {
                // A group can be continued further down.
                current = drafts.iter().position(|d| d.name == rest).unwrap_or_else(|| {
                    drafts.push(Draft { name: rest.into(), ..Default::default() });
                    drafts.len() - 1
                });
            }
            "mtllib" => {
                let folder = folder.unwrap_or(Path::new("."));
                let safe_join = |name: &str| -> Option<std::path::PathBuf> {
                    let rel = Path::new(name);
                    if rel.is_absolute()
                        || rel.components().any(|c| {
                            matches!(
                                c,
                                std::path::Component::ParentDir
                                    | std::path::Component::RootDir
                                    | std::path::Component::Prefix(_)
                            )
                        })
                    {
                        return None;
                    }
                    Some(folder.join(rel))
                };
                // One name with spaces, or several names.
                let whole = safe_join(rest).filter(|p| p.is_file());
                let files: Vec<Option<std::path::PathBuf>> = match whole {
                    Some(p) => vec![Some(p)],
                    None => rest.split_whitespace().map(safe_join).collect(),
                };
                for candidate in files {
                    match candidate.filter(|p| p.is_file()) {
                        Some(file) => match fs::read(&file) {
                            Ok(text) => materials.extend(read_mtl(&String::from_utf8_lossy(&text))),
                            Err(_) => warnings.push(format!("The materials in {} were not found.", file.display())),
                        },
                        None => warnings.push("A referenced material file could not be read.".into()),
                    }
                }
            }
            "usemtl" => material = materials.iter().position(|m| m.name == rest),
            _ => {}
        }
    }
    // Values just over 1 are rounding, not a different range.
    let range = if brightest > 2.0 { 255.0 } else { 1.0 };
    for (draft, material, corners) in faces {
        let base = material.and_then(|m: usize| materials[m].color).unwrap_or(PLAIN_COLOR);
        let corners = corners.into_iter().map(|(vertex, normal)| Corner {
            position: positions[vertex],
            color: colors[vertex].map_or(base, |c| c.map(|c| (c / range).clamp(0.0, 1.0))),
            normal: normal.map(|n| normals[n]),
        });
        drafts[draft].faces.push((material, corners.collect()));
    }
    if skipped > 0 {
        warnings.push(format!("{skipped} damaged face(s) were left out: they name vertices that do not exist."));
    }
    finish_import(drafts, &materials, warnings)
}

/// Colour, glow, and the roughness and metalness that newer exporters write.
fn read_mtl(text: &str) -> Vec<Material> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut materials: Vec<Material> = Vec::new();
    for line in text.lines() {
        let (command, rest) = line.trim().split_once(char::is_whitespace).unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        if command == "newmtl" {
            materials.push(Material { name: rest.into(), ..Default::default() });
            continue;
        }
        let Some(material) = materials.last_mut() else { continue };
        let numbers: Vec<f32> = rest.split_whitespace().map_while(|n| n.parse().ok()).filter(|n: &f32| n.is_finite()).collect();
        let color = <[f32; 3]>::try_from(numbers.as_slice()).ok().map(|c| c.map(|c| c.max(0.0)));
        let share = numbers.first().map(|n| n.clamp(0.0, 1.0));
        match command {
            "Kd" => material.color = color.map(|c| c.map(|c| c.min(1.0))),
            "Ke" => material.finish.glow = color.and_then(glow),
            "Pr" => material.finish.roughness = share,
            "Pm" => material.finish.metallic = share,
            "map_Kd" => material.image = true,
            _ => {}
        }
    }
    materials
}

/// Splits light of any brightness into a colour up to 1 and a strength.
fn glow(light: [f32; 3]) -> Option<([f32; 3], f32)> {
    let peak = light.into_iter().fold(0.0f32, f32::max);
    let strength = peak.max(1.0);
    (peak > 0.0).then(|| (light.map(|c| c / strength), strength))
}

// =============================================================================
// STL IMPORT (BINARY & ASCII)
// =============================================================================

fn import_stl(bytes: &[u8]) -> Result<Import, String> {
    // Text files start with `solid` (possibly after a UTF-8 BOM), but so do the headers of many binary ones.
    let count = bytes.get(80..84).map(|n| u32::from_le_bytes(n.try_into().unwrap()) as usize);
    let size = count.and_then(|count| count.checked_mul(50)?.checked_add(84));
    let text_bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let starts_with_solid = text_bytes
        .trim_ascii_start()
        .get(..5)
        .is_some_and(|head| head.eq_ignore_ascii_case(b"solid"));
    let can_be_binary = size.is_some_and(|size| size <= bytes.len());
    let mut triangles = Vec::new();
    if starts_with_solid && size != Some(bytes.len()) {
        match stl_text(&String::from_utf8_lossy(text_bytes)) {
            Ok(parsed) => triangles = parsed,
            Err(err) if !can_be_binary => return Err(err),
            Err(_) => {}
        }
    }
    // No corner in the text: it can still be a binary file with more data after its triangles.
    if triangles.is_empty() && (!starts_with_solid || can_be_binary) {
        // Some programs add data after the triangles.
        let data = size.and_then(|size| bytes.get(84..size)).ok_or("the file is cut off or not an STL file")?;
        triangles = data.chunks_exact(50).map(|t| {
            let number = |i: usize| f32::from_le_bytes(t[i * 4..i * 4 + 4].try_into().unwrap());
            // Three numbers of normal come first.
            [3, 6, 9].map(|i| Vec3::new(number(i), number(i + 1), number(i + 2)))
        }).collect();
    }
    if triangles.iter().flatten().any(|p| !p.is_finite()) {
        return Err("it has corners that are not at a finite place".into());
    }
    // STL repeats every corner. They are joined within a millionth of the part's size.
    let (min, max) = triangles.iter().flatten().fold(
        (glam::DVec3::splat(f64::INFINITY), glam::DVec3::splat(f64::NEG_INFINITY)),
        |(min, max), &p| {
            let p = p.as_dvec3();
            (min.min(p), max.max(p))
        },
    );
    let span = (max - min).max_element();
    let step = (span * 1e-6).max(f64::MIN_POSITIVE);
    let mut places: HashMap<[i64; 3], Vec3> = HashMap::new();
    let mut corner = |p: Vec3| {
        let rel = p.as_dvec3() - min;
        let key = [(rel.x / step).round() as i64, (rel.y / step).round() as i64, (rel.z / step).round() as i64];
        let position = *places.entry(key).or_insert(p);
        Corner { position, color: PLAIN_COLOR, normal: None }
    };
    let faces = triangles.iter().map(|t| (None, t.map(&mut corner).to_vec())).collect();
    finish_import(vec![Draft { faces, ..Default::default() }], &[], Vec::new())
}

fn stl_text(text: &str) -> Result<Vec<[Vec3; 3]>, String> {
    let mut corners = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        let Some((keyword, rest)) = trimmed.split_once(char::is_whitespace) else {
            continue;
        };
        if keyword.eq_ignore_ascii_case("vertex") {
            let numbers: Option<Vec<f32>> = rest.split_whitespace().map(|n| n.parse().ok()).collect();
            match numbers.as_deref() {
                Some(&[x, y, z]) => corners.push(Vec3::new(x, y, z)),
                _ => return Err(format!("line {} is not a corner: {}", number + 1, trimmed)),
            }
        }
    }
    if !corners.len().is_multiple_of(3) {
        return Err(format!("it has an incomplete triangle ({} vertices)", corners.len()));
    }
    Ok(corners.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect())
}

// =============================================================================
// GLTF 2.0 BINARY (.GLB) IMPORT
// =============================================================================

/// Every node with a mesh becomes a part with the node's name and placement. Godot
/// collision-hint nodes (`-colonly`, `-convcolonly`) are skipped.
fn import_glb(data: &[u8]) -> Result<Import, String> {
    use base64::Engine;
    use glam::Quat;
    use serde_json::Value;
    if !data.starts_with(b"glTF") || data.len() < 20 {
        return Err("it is not a binary glTF; export it as .glb".into());
    }
    let json_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let json_type = u32::from_le_bytes(data[16..20].try_into().unwrap());
    if json_type != 0x4E4F_534A {
        return Err("Invalid GLB JSON chunk header".into());
    }
    let json_end = 20usize
        .checked_add(json_len)
        .filter(|&end| end <= data.len())
        .ok_or("the file is cut off")?;
    let doc: Value = serde_json::from_slice(&data[20..json_end])
        .map_err(|e| format!("Invalid GLB JSON chunk: {e}"))?;
    let bin: &[u8] = if json_end == data.len() {
        &[]
    } else {
        let bin_header_end = json_end
            .checked_add(8)
            .filter(|&end| end <= data.len())
            .ok_or("the file is cut off")?;
        let bin_len = u32::from_le_bytes(data[json_end..json_end + 4].try_into().unwrap()) as usize;
        let bin_type = u32::from_le_bytes(data[json_end + 4..bin_header_end].try_into().unwrap());
        let bin_end = bin_header_end
            .checked_add(bin_len)
            .filter(|&end| end <= data.len())
            .ok_or("the file is cut off")?;
        // glTF asks readers to pass over chunks of a kind they do not know.
        if bin_type == 0x004E_4942 { &data[bin_header_end..bin_end] } else { &[] }
    };
    let empty = Vec::new();
    let list = |key: &str| doc[key].as_array().unwrap_or(&empty);
    let (accessors, views, meshes, nodes, materials_json, textures, images, samplers) = (
        list("accessors"),
        list("bufferViews"),
        list("meshes"),
        list("nodes"),
        list("materials"),
        list("textures"),
        list("images"),
        list("samplers"),
    );
    if meshes.is_empty() {
        return Err("it has no mesh".into());
    }
    let required = list("extensionsRequired").iter().filter_map(Value::as_str);
    if let Some(name) = required.into_iter().find(|n| n.contains("compression") || n.contains("quantization")) {
        return Err(format!("it is compressed ({name}); export it without compression"));
    }

    let read_size = |value: &Value| value.as_u64().and_then(|n| usize::try_from(n).ok());
    let base_image = |m: &Value| {
        let texture = textures.get(read_size(&m["pbrMetallicRoughness"]["baseColorTexture"]["index"])?)?;
        read_size(&texture["extensions"]["EXT_texture_webp"]["source"])
            .or_else(|| read_size(&texture["source"]))
    };
    // Only these: the others (bumps, roughness) can be large and are not used.
    let color_images: HashSet<usize> = materials_json.iter().filter_map(base_image).collect();
    let decoded_images: Vec<Option<std::sync::Arc<image::RgbaImage>>> = images
        .iter()
        .enumerate()
        .map(|(i, img)| {
            if !color_images.contains(&i) {
                return None;
            }
            let owned_bytes;
            let bytes: &[u8] = if let Some(view_idx) = read_size(&img["bufferView"]) {
                let view = views.get(view_idx)?;
                if view["buffer"].as_u64().unwrap_or(0) != 0 {
                    return None;
                }
                let offset = read_size(&view["byteOffset"]).unwrap_or(0);
                let len = read_size(&view["byteLength"])?;
                bin.get(offset..offset.checked_add(len)?)?
            } else if let Some(uri) = img["uri"].as_str() {
                let encoded = [
                    "data:image/png;base64,",
                    "data:image/jpeg;base64,",
                    "data:image/jpg;base64,",
                    "data:image/webp;base64,",
                ]
                .into_iter()
                .find_map(|prefix| uri.strip_prefix(prefix))?;
                owned_bytes = base64::engine::general_purpose::STANDARD.decode(encoded).ok()?;
                &owned_bytes
            } else {
                return None;
            };
            const MAX_GLB_TEX_SIDE: u32 = 8192;
            let (w, h) = image::ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .ok()?
                .into_dimensions()
                .ok()?;
            if w == 0 || h == 0 || w > MAX_GLB_TEX_SIDE || h > MAX_GLB_TEX_SIDE {
                return None;
            }
            let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
                .with_guessed_format()
                .ok()?;
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(MAX_GLB_TEX_SIDE);
            limits.max_image_height = Some(MAX_GLB_TEX_SIDE);
            reader.limits(limits);
            let decoded = reader.decode().ok()?;
            Some(std::sync::Arc::new(decoded.into_rgba8()))
        })
        .collect();

    let materials: Vec<Material> = materials_json.iter().map(|m| {
        let pbr = &m["pbrMetallicRoughness"];
        let number = |value: &Value, default: f64| value.as_f64().unwrap_or(default).clamp(0.0, 1.0) as f32;
        // An image that sets these is not read, and its factor alone would mean full metal.
        let read = pbr["metallicRoughnessTexture"].is_null();
        let light = [0, 1, 2].map(|i| m["emissiveFactor"][i].as_f64().unwrap_or(0.0).max(0.0) as f32);
        let strength = m["extensions"]["KHR_materials_emissive_strength"]["emissiveStrength"].as_f64().unwrap_or(1.0);
        let tex_info = &pbr["baseColorTexture"];
        let has_base_tex = !tex_info.is_null();
        let base_texture = has_base_tex.then(|| {
            let tex_idx = read_size(&tex_info["index"])?;
            let tex = textures.get(tex_idx)?;
            let image = decoded_images.get(base_image(m)?)?.clone()?;
            let moved = &tex_info["extensions"]["KHR_texture_transform"];
            let number = |value: &Value, default: f32| value.as_f64().map_or(default, |v| v as f32);
            let pair = |key: &str, default| Vec2::new(number(&moved[key][0], default), number(&moved[key][1], default));
            let scale = pair("scale", 1.0);
            let rotation = -number(&moved["rotation"], 0.0);
            let offset = pair("offset", 0.0);
            if !(scale.is_finite() && rotation.is_finite() && offset.is_finite()) {
                return None;
            }
            let sampler = read_size(&tex["sampler"]).and_then(|s| samplers.get(s));
            Some(GlbTexture {
                image,
                tex_coord: read_size(&moved["texCoord"]).or(read_size(&tex_info["texCoord"])).unwrap_or(0),
                // The file's angle turns the other way, because its V axis points down.
                place: Affine2::from_scale_angle_translation(scale, rotation, offset),
                wrap_s: sampler.and_then(|s| s["wrapS"].as_u64()).unwrap_or(10497),
                wrap_t: sampler.and_then(|s| s["wrapT"].as_u64()).unwrap_or(10497),
            })
        }).flatten();
        Material {
            name: m["name"].as_str().unwrap_or("").into(),
            color: Some([0, 1, 2].map(|i| number(&pbr["baseColorFactor"][i], 1.0))),
            finish: Finish {
                roughness: read.then(|| number(&pbr["roughnessFactor"], 1.0)),
                metallic: read.then(|| number(&pbr["metallicFactor"], 1.0)),
                glow: glow(light.map(|c| c * strength as f32)).filter(|(_, s)| s.is_finite()),
            },
            image: has_base_tex && base_texture.is_none(),
            base_texture,
        }
    }).collect();

    // Reads accessor `index` as rows of `width` numbers (floats as-is, integers as values,
    // normalised integers scaled to the component's normalised range).
    let read = |index: &Value, width: usize| -> Result<Vec<f64>, String> {
        let accessor = index
            .as_u64()
            .and_then(|i| accessors.get(i as usize))
            .ok_or("GLB refers to a missing accessor")?;
        if !accessor["sparse"].is_null() {
            return Err("Sparse GLB accessors are unsupported".into());
        }
        if let Some(kind) = accessor["type"].as_str() {
            let expected = match kind {
                "SCALAR" => Some(1),
                "VEC2" => Some(2),
                "VEC3" => Some(3),
                "VEC4" => Some(4),
                _ => None,
            };
            if expected != Some(width) {
                return Err(format!("GLB accessor type '{kind}' does not match expected width {width}"));
            }
        }
        let count = read_size(&accessor["count"]).filter(|&n| n > 0).ok_or("Invalid GLB accessor count")?;
        let component = accessor["componentType"].as_u64().unwrap_or(5126);
        let size = match component {
            5120 | 5121 => 1,
            5122 | 5123 => 2,
            5125 | 5126 => 4,
            other => return Err(format!("Unsupported GLB component type {other}")),
        };
        let view = read_size(&accessor["bufferView"])
            .and_then(|i| views.get(i))
            .ok_or("GLB accessor has no valid buffer view")?;
        if view["buffer"].as_u64().unwrap_or(0) != 0 {
            return Err("External GLB buffers are unsupported".into());
        }
        let view_offset = read_size(&view["byteOffset"]).unwrap_or(0);
        let view_bytes = read_size(&view["byteLength"])
            .and_then(|len| bin.get(view_offset..view_offset.checked_add(len)?))
            .ok_or("GLB buffer view reads past the binary chunk")?;
        let start = read_size(&accessor["byteOffset"]).unwrap_or(0);
        let row_size = size * width;
        let stride = read_size(&view["byteStride"]).unwrap_or(row_size);
        let end = (count - 1)
            .checked_mul(stride)
            .and_then(|last| last.checked_add(start))
            .and_then(|last| last.checked_add(row_size));
        if stride < row_size || end.is_none_or(|end| end > view_bytes.len()) {
            return Err("GLB accessor reads past its buffer view".into());
        }
        let normalized = accessor["normalized"].as_bool().unwrap_or(false);
        let mut out = Vec::with_capacity(count * width);
        for row in 0..count {
            for column in 0..width {
                let at = start + row * stride + column * size;
                let bytes = &view_bytes[at..at + size];
                let (value, max) = match component {
                    5120 => (bytes[0] as i8 as f64, 127.0),
                    5121 => (bytes[0] as f64, 255.0),
                    5122 => (i16::from_le_bytes(bytes.try_into().unwrap()) as f64, 32767.0),
                    5123 => (u16::from_le_bytes(bytes.try_into().unwrap()) as f64, 65535.0),
                    5125 => (u32::from_le_bytes(bytes.try_into().unwrap()) as f64, 1.0),
                    _ => (f32::from_le_bytes(bytes.try_into().unwrap()) as f64, 1.0),
                };
                out.push(if normalized && component != 5126 { (value / max).max(-1.0) } else { value });
            }
        }
        Ok(out)
    };

    let read_mesh = |mesh: &Value| -> Result<Draft, String> {
        let mut draft = Draft::default();
        for primitive in mesh["primitives"].as_array().unwrap_or(&empty) {
            let mode = primitive["mode"].as_u64().unwrap_or(4);
            if !matches!(mode, 4..=6) {
                continue;
            }
            let attributes = &primitive["attributes"];
            if attributes["POSITION"].is_null() {
                continue;
            }
            let vectors = |index: &Value| -> Result<Vec<Vec3>, String> {
                let numbers = read(index, 3)?;
                Ok(numbers.chunks_exact(3).map(|p| Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)).collect())
            };
            let positions = vectors(&attributes["POSITION"])?;
            let count = positions.len();
            if positions.iter().any(|p| !p.is_finite()) {
                return Err("GLB contains non-finite vertex positions".into());
            }
            // They only tell whether a face is flat, so a broken one is no reason to stop.
            let normals = if attributes["NORMAL"].is_null() { Vec::new() } else { vectors(&attributes["NORMAL"])? };
            let material = primitive["material"].as_u64().map(|i| i as usize);
            let factor = material.and_then(|i| materials.get(i)).and_then(|m| m.color);
            let color_accessor = &attributes["COLOR_0"];
            let mut colors = if color_accessor.is_null() {
                vec![factor.unwrap_or(PLAIN_COLOR); count]
            } else {
                let width = color_accessor
                    .as_u64()
                    .and_then(|i| accessors.get(i as usize))
                    .map_or(3, |a| if a["type"] == "VEC4" { 4 } else { 3 });
                let values = read(color_accessor, width)?;
                if values.len() / width != count {
                    return Err("GLB vertex colour count differs from the position count".into());
                }
                if values.iter().any(|value| !value.is_finite()) {
                    return Err("GLB contains non-finite vertex colours".into());
                }
                let factor = factor.unwrap_or([1.0; 3]);
                values.chunks_exact(width).map(|c| {
                    [0, 1, 2].map(|i| (c[i] as f32 * factor[i]).clamp(0.0, 1.0))
                }).collect()
            };
            // The picture's colour at each corner. Without usable coordinates the part keeps its
            // plain colour, and a warning says so.
            let mut picture = None;
            if let Some(texture) = material.and_then(|i| materials.get(i)).and_then(|m| m.base_texture.as_ref()) {
                let coords: Option<Vec<Vec2>> = read(&attributes[format!("TEXCOORD_{}", texture.tex_coord)], 2)
                    .ok()
                    .map(|c| c.chunks_exact(2).map(|c| Vec2::new(c[0] as f32, c[1] as f32)).collect())
                    .filter(|c: &Vec<Vec2>| c.len() == count && c.iter().all(|c| c.is_finite()));
                if let Some(coords) = &coords {
                    for (color, &coord) in colors.iter_mut().zip(coords) {
                        let sample = texture.sample(coord);
                        *color = [0, 1, 2].map(|k| (color[k] * sample[k]).clamp(0.0, 1.0));
                    }
                }
                draft.unread_image |= coords.is_none();
                picture = coords.map(|coords| (texture, coords));
            }
            let indices: Vec<usize> = if primitive["indices"].is_null() {
                (0..count).collect()
            } else {
                read(&primitive["indices"], 1)?
                    .into_iter()
                    .map(|i| {
                        if i >= 0.0 && i < count as f64 && i.fract() == 0.0 {
                            Ok(i as usize)
                        } else {
                            Err("GLB contains an invalid vertex index")
                        }
                    })
                    .collect::<Result<_, _>>()?
            };
            let corner = |i: usize| Corner {
                position: positions[i],
                color: colors[i],
                normal: normals.get(i).copied(),
            };
            let whole = |t: &[usize; 3]| t[0] != t[1] && t[1] != t[2] && t[2] != t[0];
            let triangles: Vec<[usize; 3]> = match mode {
                // In a strip every second triangle runs the other way round.
                5 => indices.windows(3).enumerate()
                    .map(|(i, t)| if i % 2 == 0 { [t[0], t[1], t[2]] } else { [t[1], t[0], t[2]] })
                    .filter(whole)
                    .collect(),
                6 => indices.windows(2).skip(1).map(|t| [indices[0], t[0], t[1]]).filter(whole).collect(),
                _ => indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect(),
            };
            if let Some((texture, coords)) = &picture {
                draft.lost_detail |= texture.loses_detail(&triangles, &positions, coords);
            }
            draft.faces.extend(triangles.iter().map(|t| (material, t.iter().map(|&i| corner(i)).collect())));
        }
        Ok(draft)
    };

    let mut drafts = Vec::new();
    if nodes.is_empty() {
        for mesh in meshes {
            let name = mesh["name"].as_str().unwrap_or("").into();
            drafts.push(Draft { name, ..read_mesh(mesh)? });
        }
    } else {
        let numbers = |v: &Value, n: usize| -> Result<Option<Vec<f32>>, String> {
            if v.is_null() {
                return Ok(None);
            }
            let Some(a) = v.as_array() else {
                return Err("GLB node transform must be a list of numbers".into());
            };
            if a.len() != n {
                return Err(format!("GLB node transform has {} numbers instead of {n}", a.len()));
            }
            let out: Vec<f32> = a
                .iter()
                .map(|x| x.as_f64().map(|f| f as f32).filter(|f| f.is_finite()))
                .collect::<Option<Vec<_>>>()
                .ok_or("GLB node contains a non-finite or non-numeric transform value")?;
            Ok(Some(out))
        };
        let local = |node: &Value| -> Result<Mat4, String> {
            if let Some(m) = numbers(&node["matrix"], 16)? {
                return Ok(Mat4::from_cols_slice(&m));
            }
            let t = numbers(&node["translation"], 3)?.map_or(Vec3::ZERO, |v| Vec3::from_slice(&v));
            let r = match numbers(&node["rotation"], 4)? {
                Some(v) => {
                    let q = Quat::from_slice(&v);
                    let len = q.length();
                    if !(len.is_finite() && len > 1e-8) {
                        return Err("GLB node has a zero or invalid rotation".into());
                    }
                    q / len
                }
                None => Quat::IDENTITY,
            };
            let s = numbers(&node["scale"], 3)?.map_or(Vec3::ONE, |v| Vec3::from_slice(&v));
            Ok(Mat4::from_scale_rotation_translation(s, r, t))
        };
        // Roots are the default scene's nodes, or every node that is nobody's child.
        let scene = doc["scene"].as_u64().unwrap_or(0) as usize;
        let mut stack: Vec<(usize, Mat4)> = match doc["scenes"][scene]["nodes"].as_array() {
            Some(roots) => roots.iter().rev().filter_map(|r| Some((r.as_u64()? as usize, Mat4::IDENTITY))).collect(),
            None => {
                let children: HashSet<u64> = nodes
                    .iter()
                    .flat_map(|n| n["children"].as_array().into_iter().flatten())
                    .filter_map(|c| c.as_u64())
                    .collect();
                (0..nodes.len()).rev().filter(|i| !children.contains(&(*i as u64))).map(|i| (i, Mat4::IDENTITY)).collect()
            }
        };
        let mut visited = vec![false; nodes.len()];
        while let Some((index, parent)) = stack.pop() {
            let Some(node) = nodes.get(index) else { continue };
            if std::mem::replace(&mut visited[index], true) {
                continue;
            }
            let matrix = parent * local(node)?;
            if !matrix.is_finite() {
                return Err("GLB node has a non-finite world transform".into());
            }
            let name = node["name"].as_str().unwrap_or("");
            let hint = ["-colonly", "-convcolonly"].iter().any(|s| name.ends_with(s));
            if let (false, Some(mesh)) = (hint, node["mesh"].as_u64().and_then(|m| meshes.get(m as usize))) {
                let name = if name.is_empty() { mesh["name"].as_str().unwrap_or("") } else { name };
                let mut draft = Draft { name: name.into(), ..read_mesh(mesh)? };
                match placement(matrix) {
                    Some(transform) => draft.transform = transform,
                    // Turned and stretched at once: only the corners themselves can show that.
                    None => {
                        let det = matrix.determinant();
                        for (_, face) in &mut draft.faces {
                            for corner in face.iter_mut() {
                                corner.position = matrix.transform_point3(corner.position);
                                if !corner.position.is_finite() {
                                    return Err("GLB node transform produced a non-finite vertex".into());
                                }
                                corner.normal = None;
                            }
                            if det < 0.0 {
                                face.reverse();
                            }
                        }
                    }
                }
                drafts.push(draft);
            }
            // Backwards, because the last one pushed is read first.
            for child in node["children"].as_array().into_iter().flatten().rev() {
                if let Some(child) = child.as_u64() {
                    stack.push((child as usize, matrix));
                }
            }
        }
    }
    finish_import(drafts, &materials, Vec::new())
}

/// `matrix` as the position, rotation and scale of a part, unless it also slants the part.
fn placement(matrix: Mat4) -> Option<Transform> {
    if !matrix.is_finite() {
        return None;
    }
    let det = matrix.determinant();
    if !det.is_finite() || det.abs() <= 1e-24 {
        return None;
    }
    let axes = [matrix.x_axis.truncate(), matrix.y_axis.truncate(), matrix.z_axis.truncate()];
    if axes.iter().any(|a| a.length_squared() <= 1e-16) {
        return None;
    }
    let (scale, rotation, translation) = matrix.to_scale_rotation_translation();
    let (x, y, z) = rotation.to_euler(EulerRot::XYZ);
    let transform = Transform {
        translation,
        rotation_deg: Vec3::new(x.to_degrees(), y.to_degrees(), z.to_degrees()),
        scale,
        ..Default::default()
    };
    let size = scale.abs().max_element();
    let same = transform.matrix().to_cols_array().iter().zip(matrix.to_cols_array())
        .enumerate()
        .all(|(i, (a, b))| (a - b).abs() <= 1e-5 * if i < 12 { size } else { b.abs().max(1.0) });
    (same && scale.is_finite() && scale.abs().min_element() > 1e-8).then_some(transform)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;

    fn parts(scene: &Scene) -> Vec<&SceneObject> {
        scene.objects.iter().collect()
    }

    fn obj(text: &str) -> Mesh {
        join(&import_obj(text, None).unwrap().parts).mesh
    }

    #[test]
    fn obj_normals_match_the_viewport_and_round_trip() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Smooth", Mesh::cube(1.0), [1.0; 3]);
        scene.add_mesh_object("Flat", Mesh::cube(1.0), [1.0; 3]);
        scene.objects[1].flat_shading = true;
        let text = obj_text(&parts(&scene), Mat4::IDENTITY);
        let normals: Vec<Vec3> = text
            .lines()
            .filter_map(|l| l.strip_prefix("vn "))
            .map(|l| Vec3::from_slice(&l.split(' ').map(|v| v.parse().unwrap()).collect::<Vec<f32>>()))
            .collect();
        assert_eq!(normals.len(), 12, "six per cube");
        let positions: Vec<Vec3> = text
            .lines()
            .filter_map(|l| l.strip_prefix("v "))
            .map(|l| Vec3::from_slice(&l.split(' ').map(|v| v.parse().unwrap()).collect::<Vec<f32>>()))
            .collect();
        let mut faces = 0;
        for line in text.lines().filter_map(|l| l.strip_prefix("f ")) {
            faces += 1;
            for corner in line.split(' ') {
                let (v, n) = corner.split_once("//").unwrap();
                let (p, n) = (positions[v.parse::<usize>().unwrap() - 1], normals[n.parse::<usize>().unwrap() - 1]);
                // Every corner of a cube side lies half a unit out along that side's normal.
                assert!((p.dot(n) - 0.5).abs() < 1e-5, "{line}");
            }
        }
        assert_eq!(faces, 12);
        assert_eq!(obj(&text).faces.len(), 12);
    }

    /// Mirrored parts came out inside out, and parts lost the colour they have in the viewport.
    #[test]
    fn exports_face_outwards_and_carry_the_part_colour() {
        let mut scene = Scene::empty();
        for (name, x) in [("Plain", 1.0), ("Mirrored", -1.0)] {
            // A box with one corner pulled out has bent faces, which split along one diagonal.
            let mut mesh = Mesh::cube(1.0);
            mesh.positions[2] += Vec3::splat(0.4);
            let i = scene.add_mesh_object(name, mesh, [0.5, 0.25, 1.0]);
            scene.objects[i].transform.scale = Vec3::new(x, 2.0, 1.0);
        }
        scene.objects[1].mesh.colors[0] = [0.5, 1.0, 0.0];
        let volumes: Vec<f32> = parts(&scene).iter().map(|part| {
            let obj = obj(&obj_text(&[part], Mat4::IDENTITY));
            assert!((Vec3::from(obj.colors[1]) - Vec3::new(0.5, 0.25, 1.0)).length() < 1e-3);
            let stl = join(&import_stl(&stl_bytes(&[part], Mat4::IDENTITY).unwrap()).unwrap().parts).mesh;
            // As other programs read a file: every face split from its first corner.
            let volume = |mesh: &Mesh| -> f32 {
                let fan = |f: &Vec<usize>| (2..f.len()).map(|i| [f[0], f[i - 1], f[i]]).collect::<Vec<_>>();
                mesh.faces.iter().flat_map(fan)
                    .map(|t| t.map(|v| mesh.positions[v]))
                    .map(|[a, b, c]| a.dot(b.cross(c)) / 6.0)
                    .sum()
            };
            let (a, b) = (volume(&obj), volume(&stl));
            assert!((a - b).abs() < 1e-3, "{}: .obj {a}, .stl {b}", part.name);
            a
        }).collect();
        assert!(volumes[0] > 2.0 && (volumes[0] - volumes[1]).abs() < 1e-3, "{volumes:?}");
        let painted = obj(&obj_text(&[&scene.objects[1]], Mat4::IDENTITY));
        assert_eq!(painted.colors[0], [0.25, 0.25, 0.0]);
    }

    #[test]
    fn plain_exports_follow_scale_and_origin() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Box", Mesh::cube(1.0), [1.0; 3]);
        scene.objects[0].transform.translation = Vec3::new(5.0, 3.0, -2.0);
        let folder = std::env::temp_dir().join(format!("rust_modeler_plain_{}", std::process::id()));
        let options = GltfOptions { scale: 10.0, center_base: true, ..Default::default() };
        for name in ["made/for/it/box.obj", "box.STL"] {
            let path = folder.join(name);
            let report = export_plain(&parts(&scene), &path, &options).unwrap();
            assert_eq!((report.parts, report.triangles, report.size), (1, 12, [10.0; 3]));
            let (min, max) = join(&import_file(&path).unwrap().parts).mesh.bounds();
            assert!((min - Vec3::new(-5.0, 0.0, -5.0)).length() < 1e-4, "{name}: {min}");
            assert!((max - Vec3::new(5.0, 10.0, 5.0)).length() < 1e-4, "{name}: {max}");
        }
        assert!(export_plain(&[], &folder.join("empty.obj"), &options).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }

    /// A model comes back from a `.glb` as the parts it was made of.
    #[test]
    fn glb_parts_come_back_as_they_were() {
        let mut scene = Scene::empty();
        let mut painted = Mesh::cylinder(0.5, 1.0, 12);
        painted.colors[3] = [0.2, 0.4, 0.6];
        scene.add_mesh_object("Lamp/Base", Mesh::cube(1.0), [0.8, 0.2, 0.1]);
        scene.add_mesh_object("Lamp/Pole", painted, [1.0; 3]);
        scene.add_mesh_object("Lamp/Bulb", Mesh::sphere(0.3, 8, 12), [1.0, 0.9, 0.5]);
        for (i, part) in scene.objects.iter_mut().enumerate() {
            let i = i as f32;
            (part.roughness, part.metallic) = (0.25 * i, 0.5);
            part.transform = Transform {
                translation: Vec3::new(i, 2.0, -i),
                rotation_deg: Vec3::new(10.0 * i, 35.0, 0.0),
                scale: Vec3::new(1.0, 0.5 + i, 2.0),
                ..Default::default()
            };
        }
        scene.objects[2].flat_shading = true;
        (scene.objects[2].emission_color, scene.objects[2].emission_strength) = ([1.0, 0.5, 0.25], 3.0);
        let path = std::env::temp_dir().join(format!("rust_modeler_lamp_{}.glb", std::process::id()));
        crate::gltf::export_glb(&parts(&scene), &path, &GltfOptions::default()).unwrap();
        let import = import_file(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(import.warnings.is_empty());
        assert_eq!(import.parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Base", "Pole", "Bulb"]);
        for (old, new) in scene.objects.iter().zip(&import.parts) {
            let name = &old.name;
            // Joined again, where the file keeps corners with different normals apart.
            assert!(new.mesh.positions.len() <= old.mesh.positions.len(), "{name}");
            assert!((new.transform.translation - old.transform.translation).length() < 1e-5, "{name}");
            assert!((new.transform.rotation_deg - old.transform.rotation_deg).length() < 1e-2, "{name}");
            assert!((new.transform.scale - old.transform.scale).length() < 1e-5, "{name}");
            assert!((new.roughness - old.roughness).abs() < 1e-3 && (new.metallic - old.metallic).abs() < 1e-3, "{name}");
            assert_eq!(new.flat_shading, old.flat_shading, "{name}");
            assert!((Vec3::from(new.color) - Vec3::from(old.color)).length() < 2e-3, "{name}: {:?}", new.color);
            let volume = |o: &SceneObject| crate::modeling::signed_volume(&o.mesh);
            assert!((volume(old) - volume(new)).abs() < 1e-3, "{name}");
        }
        assert!(import.parts[1].mesh.colors.contains(&[0.2, 0.4, 0.6]));
        let bulb = &import.parts[2];
        assert!((bulb.emission_strength - 3.0).abs() < 1e-3, "{}", bulb.emission_strength);
        assert!((Vec3::from(bulb.emission_color) - Vec3::new(1.0, 0.5, 0.25)).length() < 1e-3);
    }

    #[test]
    fn obj_objects_groups_and_materials_become_parts() {
        let folder = std::env::temp_dir().join(format!("rust_modeler_mtl_{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("my colours.mtl"), "newmtl Red\nKd 0.9 0.1 0.1\nPr 0.3\nPm 0\n\nnewmtl Blue\nKd 0.1 0.1 0.9\nPr 0.3\nPm 0\nnewmtl Steel\nKd 0.5 0.5 0.5\nPr 0.2\nPm 1\n").unwrap();
        let square = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nv 0 0 1\n";
        let text = format!("mtllib my colours.mtl\n{square}o Flag\nusemtl Red\nf 1 2 3\nusemtl Blue\nf 1 3 4 # the rest\no Mast\nusemtl Red\nf 1 2 5\nusemtl Steel\nf -4 -3 -1\n");
        let import = import_obj(&text, Some(&folder)).unwrap();
        fs::remove_dir_all(&folder).unwrap();
        let names: Vec<&str> = import.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Flag", "Mast Red", "Mast Steel"], "{:?}", import.warnings);
        // Two colours in one part, and one that belongs to the whole part.
        assert!(import.parts[0].mesh.colors.contains(&[0.9, 0.1, 0.1]) && import.parts[0].mesh.colors.contains(&[0.1, 0.1, 0.9]));
        assert_eq!((import.parts[1].color, import.parts[1].roughness), ([0.9, 0.1, 0.1], 0.3));
        assert_eq!((import.parts[2].metallic, import.parts[2].mesh.positions.len()), (1.0, 3));

        // Groups separate parts only when there are no objects, and can be continued.
        let groups = import_obj(&format!("{square}g a\nf 1 2 3\ng b\nf 1 3 4\ng a\nf 1 2 5\n"), None).unwrap();
        assert_eq!(groups.parts.iter().map(|p| (p.name.as_str(), p.mesh.faces.len())).collect::<Vec<_>>(), [("a", 2), ("b", 1)]);
        let both = import_obj(&format!("{square}o one\ng a\nf 1 2 3\ng b\nf 1 3 4\n"), None).unwrap();
        assert_eq!(both.parts.len(), 1);
    }

    #[test]
    fn damaged_obj_files_are_reported() {
        let square = "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\n";
        // A face over two lines was lost, and a missing corner quietly changed the shape.
        let split = import_obj(&format!("{square}f 1 2 \\\n 3 4\n"), None).unwrap();
        assert_eq!(split.parts[0].mesh.faces[0].len(), 4);
        let missing = import_obj(&format!("{square}f 1 2 3\nf 1 2 9 3\nf 0 1 2\nf -9 1 2\n"), None).unwrap();
        assert_eq!(missing.parts[0].mesh.faces.len(), 1);
        assert!(missing.warnings[0].starts_with("3 damaged face(s)"), "{:?}", missing.warnings);
        let error = |text: &str| import_obj(text, None).err().unwrap();
        // Leaving a vertex out would move every face after it.
        assert!(error("v 0 0 0\nv 1 zero 0\n").contains("line 2"));
        assert!(error("v 0 0 nan\n").contains("line 1"));
        assert!(error(square).contains("no faces"));
        let bright = import_obj("v 0 0 0 255 0 0\nv 1 0 0 255 0 0\nv 1 1 0 255 0 0\nf 1 2 3\n", None).unwrap();
        assert_eq!(bright.parts[0].color, [1.0, 0.0, 0.0]);
        let mixed = import_obj("v 0 0 0 255 0 0\nv 1 0 0\nv 1 1 0\nf 1 2 3\n", None).unwrap();
        assert_eq!(mixed.parts[0].mesh.colors[..], [[1.0, 0.0, 0.0], PLAIN_COLOR, PLAIN_COLOR]);
    }

    #[test]
    fn stl_files_of_any_size_and_kind_are_closed() {
        // Every edge is walked once each way.
        let closed = |part: &SceneObject| {
            let edges: std::collections::HashSet<(usize, usize)> = part.mesh.faces.iter()
                .flat_map(|f| (0..f.len()).map(|i| (f[i], f[(i + 1) % f.len()])))
                .collect();
            edges.iter().all(|&(a, b)| edges.contains(&(b, a)))
        };
        // Corners closer than 0.1 mm were joined, which took faces from small parts.
        let ball = SceneObject::new_mesh(1, "Ball", Mesh::sphere(0.001, 16, 32), [1.0; 3]);
        let triangles: usize = ball.mesh.faces.iter().map(|f| f.len() - 2).sum();
        let mut bytes = stl_bytes(&[&ball], Mat4::IDENTITY).unwrap();
        let back = import_stl(&bytes).unwrap();
        assert_eq!(back.parts[0].mesh.faces.len(), triangles);
        assert!(closed(&back.parts[0]));
        // The header of a binary file may say "solid", and data may follow the triangles.
        bytes[..5].copy_from_slice(b"solid");
        assert!(import_stl(&bytes).is_ok());
        bytes[..5].copy_from_slice(b"model");
        assert!(import_stl(&[&bytes[..], b"more"].concat()).is_ok());
        assert!(import_stl(&bytes[..500]).is_err());
        let text = "solid t\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid t\n";
        assert_eq!(import_stl(text.as_bytes()).unwrap().parts[0].mesh.faces.len(), 1);
        // Uppercase keywords and incomplete facets.
        assert_eq!(import_stl(text.to_uppercase().as_bytes()).unwrap().parts[0].mesh.faces.len(), 1);
        let incomplete = "solid t\nvertex 0 0 0\nvertex 1 0 0\nendsolid t\n";
        assert!(import_stl(incomplete.as_bytes()).err().unwrap().contains("incomplete triangle"));
        // A binary file whose header says "Solid", with more data after the triangles.
        for header in [b"solid", b"Solid"] {
            bytes[..5].copy_from_slice(header);
            assert_eq!(import_stl(&[&bytes[..], b"more"].concat()).unwrap().parts[0].mesh.faces.len(), triangles);
        }
        // Corrupt triangle count that would overflow unchecked size arithmetic.
        let mut huge = vec![0u8; 84];
        huge[80..84].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(import_stl(&huge).is_err());
        assert!(import_stl(text.replace("1 0 0", "1 0 x").as_bytes()).err().unwrap().contains("line 5"));
    }

    /// A square of two triangles with a picture on it.
    fn square_with_picture(
        coords: [[f32; 2]; 4],
        normals: [[f32; 3]; 4],
        picture: &image::RgbaImage,
        texture: serde_json::Value,
    ) -> Vec<u8> {
        let floats = |f: &[f32]| f.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let mut png = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let chunks = [
            floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0]),
            floats(normals.as_flattened()),
            floats(coords.as_flattened()),
            png.into_inner(),
        ];
        let (mut bin, mut views) = (Vec::new(), Vec::new());
        for chunk in chunks {
            views.push(serde_json::json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": chunk.len() }));
            bin.extend(chunk);
            bin.resize(bin.len().next_multiple_of(4), 0);
        }
        let accessor = |view: usize, kind: &str| {
            serde_json::json!({ "bufferView": view, "componentType": 5126, "count": 4, "type": kind })
        };
        let mut json = serde_json::to_vec(&serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": views,
            "accessors": [accessor(0, "VEC3"), accessor(1, "VEC3"), accessor(2, "VEC2")],
            "images": [{ "bufferView": 3, "mimeType": "image/png" }],
            "textures": [{ "source": 0 }],
            "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": texture } }],
            "meshes": [{ "primitives": [{
                "mode": 5, "material": 0, "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }
            }] }],
        })).unwrap();
        json.resize(json.len().next_multiple_of(4), b' ');
        let mut glb = [b"glTF".to_vec(), 2u32.to_le_bytes().to_vec()].concat();
        glb.extend((28 + json.len() as u32 + bin.len() as u32).to_le_bytes());
        for (kind, chunk) in [(b"JSON", &json), (b"BIN\0", &bin)] {
            glb.extend((chunk.len() as u32).to_le_bytes());
            glb.extend(kind);
            glb.extend(chunk);
        }
        glb
    }

    #[test]
    fn glb_pictures_are_placed_right_and_say_what_is_lost() {
        let up = [[0.0, 0.0, 1.0]; 4];
        let all = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        let plain = serde_json::json!({ "index": 0 });
        let import = |glb: Vec<u8>| import_glb(&glb).unwrap();
        let loses = |import: &Import| import.warnings.iter().any(|w| w.contains("more detail"));

        // A frame around a red field: all four corners are white. Repeating it changes nothing.
        let frame = image::RgbaImage::from_fn(64, 64, |x, y| {
            let inside = (8..56).contains(&x) && (8..56).contains(&y);
            image::Rgba(if inside { [220, 30, 30, 255] } else { [255; 4] })
        });
        assert!(loses(&import(square_with_picture(all, up, &frame, plain.clone()))));
        assert!(loses(&import(square_with_picture(all.map(|c| c.map(|v| v * 12.0)), up, &frame, plain.clone()))));
        // One colour, and a change that runs evenly from corner to corner, are kept in full.
        let even = image::RgbaImage::from_pixel(64, 64, image::Rgba([40, 90, 200, 255]));
        assert!(import(square_with_picture(all, up, &even, plain.clone())).warnings.is_empty());
        let mut scene = Scene::empty();
        let mut ball = Mesh::sphere(1.0, 16, 32);
        let colors: Vec<[f32; 3]> = ball.positions.iter().map(|p| (*p * 0.4 + 0.5).to_array()).collect();
        ball.colors = colors.into();
        scene.add_mesh_object("Ball", ball, [1.0; 3]);
        let options = GltfOptions { bake_texture: Some(1024), ..Default::default() };
        let baked = import(crate::gltf::build_glb(&parts(&scene), &options).unwrap().0);
        assert!(baked.warnings.is_empty(), "{:?}", baked.warnings);

        // Four fields: red and green above, blue and white below. The turned example is the one in
        // the text of `KHR_texture_transform`: only the lower left quarter of the picture.
        let fields = image::RgbaImage::from_fn(2, 2, |x, y| {
            image::Rgba([[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255; 4]][(x + 2 * y) as usize])
        });
        let color = |coord: [f32; 2], moved: serde_json::Value| {
            let texture = serde_json::json!({ "index": 0, "extensions": { "KHR_texture_transform": moved } });
            import(square_with_picture([coord; 4], up, &fields, texture)).parts[0].color
        };
        assert_eq!(color([0.25, 0.25], serde_json::json!({})), [1.0, 0.0, 0.0]);
        assert_eq!(color([0.25, 0.25], serde_json::json!({ "offset": [0.5, 0.0] })), [0.0, 1.0, 0.0]);
        let quarter = serde_json::json!({ "offset": [0.0, 1.0], "rotation": std::f32::consts::FRAC_PI_2, "scale": [0.5, 0.5] });
        let [r, g, b] = color([0.5, 0.5], quarter);
        assert!(r < 0.01 && g < 0.01 && b > 0.99, "{:?}", [r, g, b]);

        // Broken extras cost the picture at most, never the model.
        let mut broken = up;
        broken[0][0] = f32::NAN;
        assert!(import(square_with_picture(all, broken, &even, plain.clone())).warnings.is_empty());
        let mut nowhere = all;
        nowhere[0][0] = f32::NAN;
        let unread = import(square_with_picture(nowhere, up, &even, plain));
        assert!(unread.warnings[0].contains("not imported") && unread.parts[0].color == [1.0; 3]);
    }

    #[test]
    fn glb_baked_textures_strip_fan_and_header_validation() {
        // 1. Export a multi-coloured model with bake_texture and re-import it: colours come back.
        let mut scene = Scene::empty();
        scene.add_mesh_object("RedBox", Mesh::cube(1.0), [0.9, 0.1, 0.1]);
        let idx = scene.add_mesh_object("BlueBox", Mesh::cube(1.0), [0.1, 0.2, 0.9]);
        scene.objects[idx].transform.translation = Vec3::new(3.0, 0.0, 0.0);
        let (glb, _) = crate::gltf::build_glb(
            &parts(&scene),
            &GltfOptions { bake_texture: Some(128), ..Default::default() },
        )
        .unwrap();
        let imported = import_glb(&glb).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let red = imported.parts.iter().find(|p| p.name.contains("RedBox")).unwrap();
        let blue = imported.parts.iter().find(|p| p.name.contains("BlueBox")).unwrap();
        assert!(red.color[0] > 0.7 && red.color[2] < 0.2, "{:?}", red.color);
        assert!(blue.color[2] > 0.7 && blue.color[0] < 0.2, "{:?}", blue.color);

        // 2. Build minimal GLBs for TRIANGLE_STRIP (mode 5) and TRIANGLE_FAN (mode 6).
        let build_raw_glb = |doc: serde_json::Value, bin: &[u8]| -> Vec<u8> {
            let mut json = serde_json::to_vec(&doc).unwrap();
            while !json.len().is_multiple_of(4) { json.push(b' '); }
            let mut bin = bin.to_vec();
            while !bin.len().is_multiple_of(4) { bin.push(0); }
            let total = (12 + 8 + json.len() + 8 + bin.len()) as u32;
            let mut out = Vec::with_capacity(total as usize);
            out.extend_from_slice(b"glTF");
            out.extend_from_slice(&2u32.to_le_bytes());
            out.extend_from_slice(&total.to_le_bytes());
            out.extend_from_slice(&(json.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x4E4F_534Au32.to_le_bytes());
            out.extend_from_slice(&json);
            out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x004E_4942u32.to_le_bytes());
            out.extend_from_slice(&bin);
            out
        };
        let quad: [[f32; 3]; 4] = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ];
        let mut bin = Vec::new();
        for p in quad {
            for f in p { bin.extend_from_slice(&f.to_le_bytes()); }
        }
        let strip_doc = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" }],
            "meshes": [{ "name": "Strip", "primitives": [{ "mode": 5, "attributes": { "POSITION": 0 } }] }]
        });
        let strip = import_glb(&build_raw_glb(strip_doc, &bin)).unwrap();
        assert_eq!(strip.parts[0].mesh.faces.len(), 2);
        // Both triangles in the strip must face +Z after alternating winding.
        for fi in 0..2 {
            assert!(strip.parts[0].mesh.face_normal(fi).z > 0.99);
        }

        let fan_quad: [[f32; 3]; 4] = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        let mut fan_bin = Vec::new();
        for p in fan_quad {
            for f in p { fan_bin.extend_from_slice(&f.to_le_bytes()); }
        }
        let fan_doc = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": fan_bin.len() }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": fan_bin.len() }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" }],
            "meshes": [{ "name": "Fan", "primitives": [{ "mode": 6, "attributes": { "POSITION": 0 } }] }]
        });
        let fan = import_glb(&build_raw_glb(fan_doc, &fan_bin)).unwrap();
        assert_eq!(fan.parts[0].mesh.faces.len(), 2);
        for fi in 0..2 {
            assert!(fan.parts[0].mesh.face_normal(fi).z > 0.99);
        }

        // 3. Reject malformed GLB chunk headers and overflowing lengths cleanly.
        let mut bad_chunk = build_raw_glb(serde_json::json!({"asset":{"version":"2.0"}}), &[]);
        bad_chunk[16..20].copy_from_slice(b"XXXX");
        assert!(import_glb(&bad_chunk).is_err());
        bad_chunk[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
        bad_chunk[16..20].copy_from_slice(&0x4E4F_534Au32.to_le_bytes());
        assert!(import_glb(&bad_chunk).is_err());

        // 4. Zero-scale nodes must not panic; valid sibling nodes still import.
        let zero_scale_doc = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" }],
            "meshes": [{ "name": "Strip", "primitives": [{ "mode": 5, "attributes": { "POSITION": 0 } }] }],
            "nodes": [
                { "name": "Hidden", "mesh": 0, "scale": [0.0, 0.0, 0.0] },
                { "name": "Visible", "mesh": 0, "scale": [1.0, 1.0, 1.0] }
            ],
            "scenes": [{ "nodes": [0, 1] }],
            "scene": 0
        });
        let imported_zero = import_glb(&build_raw_glb(zero_scale_doc, &bin)).unwrap();
        assert_eq!(imported_zero.parts.len(), 1);
        assert_eq!(imported_zero.parts[0].name, "Visible");

        // 5. Zero quaternions and overflowing node transforms return Err instead of panicking or injecting NaN.
        let zero_quat_doc = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" }],
            "meshes": [{ "name": "Strip", "primitives": [{ "mode": 5, "attributes": { "POSITION": 0 } }] }],
            "nodes": [{ "name": "BadRot", "mesh": 0, "rotation": [0.0, 0.0, 0.0, 0.0] }],
            "scenes": [{ "nodes": [0] }],
            "scene": 0
        });
        assert!(import_glb(&build_raw_glb(zero_quat_doc, &bin)).is_err());

        let huge_trans_doc = serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": bin.len() }],
            "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3" }],
            "meshes": [{ "name": "Strip", "primitives": [{ "mode": 5, "attributes": { "POSITION": 0 } }] }],
            "nodes": [{ "name": "Huge", "mesh": 0, "translation": [1.0e308, 0.0, 0.0] }],
            "scenes": [{ "nodes": [0] }],
            "scene": 0
        });
        assert!(import_glb(&build_raw_glb(huge_trans_doc, &bin)).is_err());
    }

    #[test]
    fn obj_clamps_vertex_colors_handles_bom_and_blocks_unsafe_mtllib() {
        // High vertex-color multipliers (e.g., bright paint_faces on a part whose color was later raised)
        // must be clamped to [0, 1] so re-import does not misdetect a 0..255 range.
        let mut scene = Scene::empty();
        scene.add_mesh_object("Painted", Mesh::cube(1.0), [0.8, 0.8, 0.8]);
        scene.objects[0].mesh.colors[0] = [5.0, 5.0, 5.0];
        let text = obj_text(&parts(&scene), Mat4::IDENTITY);
        let reimported = import_obj(&text, None).unwrap();
        let avg_r: f32 = reimported.parts[0].mesh.colors.iter().map(|c| c[0]).sum::<f32>()
            / reimported.parts[0].mesh.colors.len() as f32;
        assert!(avg_r > 0.5, "colors should not be divided by 255: avg_r={avg_r}");

        // UTF-8 BOM on line 1 must not drop vertex 1.
        let bom_obj = "\u{feff}v 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        let bom_mesh = obj(bom_obj);
        assert_eq!(bom_mesh.faces.len(), 1);
        assert_eq!(bom_mesh.positions.len(), 3);

        // Unsafe mtllib paths (absolute or parent traversal) must be ignored with a warning.
        let traversal = "mtllib ../escape.mtl\nmtllib /dev/zero\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
        let imported = import_obj(traversal, Some(Path::new("."))).unwrap();
        assert_eq!(imported.parts.len(), 1);
        assert!(imported.warnings.len() >= 2, "{:?}", imported.warnings);
    }

    #[test]
    fn stl_handles_bom_and_binary_with_solid_header_and_trailing_bytes() {
        // UTF-8 BOM before ASCII `solid`
        let ascii_bom = b"\xEF\xBB\xBFsolid tri\nfacet normal 0 0 1\nouter loop\nvertex 0 0 0\nvertex 1 0 0\nvertex 0 1 0\nendloop\nendfacet\nendsolid tri\n";
        let ascii = import_stl(ascii_bom).unwrap();
        assert_eq!(ascii.parts[0].mesh.faces.len(), 1);

        // Binary STL whose 80-byte header starts with `solid` AND contains a malformed `vertex` line,
        // plus trailing metadata bytes so `size != bytes.len()`.
        let mut binary = Vec::new();
        let header = b"solid exported\nvertex not_a_number\n";
        binary.extend_from_slice(header);
        binary.resize(80, 0);
        binary.extend_from_slice(&1u32.to_le_bytes()); // 1 triangle
        let verts: [[f32; 3]; 4] = [
            [0.0, 0.0, 1.0], // normal
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        for v in verts {
            for f in v {
                binary.extend_from_slice(&f.to_le_bytes());
            }
        }
        binary.extend_from_slice(&0u16.to_le_bytes()); // attribute byte count
        binary.extend_from_slice(b"EXTRA_METADATA");
        let parsed = import_stl(&binary).unwrap();
        assert_eq!(parsed.parts[0].mesh.faces.len(), 1);
    }

    #[test]
    fn glb_with_an_8k_picture_keeps_its_colour() {
        let picture = image::RgbaImage::from_pixel(8192, 8192, image::Rgba([40, 90, 200, 255]));
        let corners = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
        let glb = square_with_picture(corners, [[0.0, 0.0, 1.0]; 4], &picture, serde_json::json!({ "index": 0 }));
        let imported = import_glb(&glb).unwrap();
        assert!(imported.warnings.is_empty(), "{:?}", imported.warnings);
        let [r, g, b] = imported.parts[0].color;
        assert!(b > 0.5 && r < 0.1 && g < 0.2, "{:?}", [r, g, b]);
    }

    #[test]
    fn import_glb_reads_jpeg_and_webp_base_color_textures() {
        use base64::Engine;
        let floats = |f: &[f32]| f.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
        let pack_glb = |json_val: serde_json::Value, mut bin: Vec<u8>| {
            bin.resize(bin.len().next_multiple_of(4), 0);
            let mut json = serde_json::to_vec(&json_val).unwrap();
            json.resize(json.len().next_multiple_of(4), b' ');
            let mut glb = [b"glTF".to_vec(), 2u32.to_le_bytes().to_vec()].concat();
            glb.extend((28 + json.len() as u32 + bin.len() as u32).to_le_bytes());
            for (kind, chunk) in [(b"JSON", &json), (b"BIN\0", &bin)] {
                glb.extend((chunk.len() as u32).to_le_bytes());
                glb.extend(kind);
                glb.extend(chunk);
            }
            glb
        };
        let geom_chunks = [
            floats(&[0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0]),
            floats(&[0.0, 0.0, 1.0].repeat(4)),
            floats(&[0.5, 0.5].repeat(4)),
        ];
        let accessor = |view: usize, kind: &str| {
            serde_json::json!({ "bufferView": view, "componentType": 5126, "count": 4, "type": kind })
        };

        // 1. Embedded JPEG bufferView.
        let mut jpeg_bytes = Vec::new();
        image::RgbImage::from_pixel(4, 4, image::Rgb([220, 40, 40]))
            .write_to(&mut std::io::Cursor::new(&mut jpeg_bytes), image::ImageFormat::Jpeg)
            .unwrap();
        let (mut bin, mut views) = (Vec::new(), Vec::new());
        for chunk in geom_chunks.iter().chain(std::iter::once(&jpeg_bytes)) {
            views.push(serde_json::json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": chunk.len() }));
            bin.extend(chunk);
            bin.resize(bin.len().next_multiple_of(4), 0);
        }
        let jpg_glb = pack_glb(serde_json::json!({
            "asset": { "version": "2.0" },
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": views,
            "accessors": [accessor(0, "VEC3"), accessor(1, "VEC3"), accessor(2, "VEC2")],
            "images": [{ "bufferView": 3, "mimeType": "image/jpeg" }],
            "textures": [{ "source": 0 }],
            "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
            "meshes": [{ "primitives": [{
                "mode": 5, "material": 0, "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }
            }] }],
        }), bin);
        let jpg_import = import_glb(&jpg_glb).unwrap();
        let [r, g, b] = jpg_import.parts[0].color;
        assert!(r > 0.5 && g < 0.08 && b < 0.08, "JPEG texture color unexpected: {:?}", [r, g, b]);

        // 2. Embedded WebP data URI via EXT_texture_webp.
        let rgba = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 255, 0, 255]));
        let mut webp_bytes = Vec::new();
        image::codecs::webp::WebPEncoder::new_lossless(&mut webp_bytes)
            .encode(&rgba, 4, 4, image::ExtendedColorType::Rgba8)
            .unwrap();
        let data_uri = format!(
            "data:image/webp;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&webp_bytes)
        );
        let (mut bin, mut views) = (Vec::new(), Vec::new());
        for chunk in &geom_chunks {
            views.push(serde_json::json!({ "buffer": 0, "byteOffset": bin.len(), "byteLength": chunk.len() }));
            bin.extend(chunk);
            bin.resize(bin.len().next_multiple_of(4), 0);
        }
        let webp_glb = pack_glb(serde_json::json!({
            "asset": { "version": "2.0" },
            "extensionsUsed": ["EXT_texture_webp"],
            "buffers": [{ "byteLength": bin.len() }],
            "bufferViews": views,
            "accessors": [accessor(0, "VEC3"), accessor(1, "VEC3"), accessor(2, "VEC2")],
            "images": [{ "uri": data_uri, "mimeType": "image/webp" }],
            "textures": [{ "extensions": { "EXT_texture_webp": { "source": 0 } } }],
            "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
            "meshes": [{ "primitives": [{
                "mode": 5, "material": 0, "attributes": { "POSITION": 0, "NORMAL": 1, "TEXCOORD_0": 2 }
            }] }],
        }), bin);
        let webp_import = import_glb(&webp_glb).unwrap();
        let [r, g, b] = webp_import.parts[0].color;
        assert!(r < 0.01 && g > 0.99 && b < 0.01, "WebP texture color unexpected: {:?}", [r, g, b]);
    }
}
