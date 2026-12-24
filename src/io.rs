use crate::gltf::GltfOptions;
use crate::mesh::Mesh;
use crate::scene::{ProceduralPattern, SceneObject};
use glam::{Mat4, Vec3};
use std::collections::HashMap;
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
            "OBJ keeps part and painted colours only: {layered} part(s) lose image layers and {patterned} part(s) a procedural pattern. A .glb with bake_texture keeps image layers."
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
    let mut out = String::from("# Exported by Rust 3D Modeler\n");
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
            [0, 1, 2].map(|k| c[k] * obj.color[k])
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
    let title = b"Binary STL exported by Rust 3D Modeler";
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
// WAVEFRONT OBJ IMPORT
// =============================================================================

pub fn import_obj_str(content: &str) -> Result<Mesh, String> {
    let mut positions = Vec::new();
    let mut colors = Vec::new();
    let mut has_vertex_colors = false;
    let mut faces = Vec::new();

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(cmd) = parts.next() else {
            continue;
        };
        match cmd {
            "v" => {
                let coords: Vec<f32> = parts.take(6).filter_map(|s| s.parse().ok()).collect();
                if coords.len() >= 3 {
                    positions.push(Vec3::new(coords[0], coords[1], coords[2]));
                    if coords.len() >= 6 {
                        colors.push([coords[3], coords[4], coords[5]]);
                        has_vertex_colors = true;
                    } else {
                        colors.push([1.0, 1.0, 1.0]);
                    }
                }
            }
            "f" => {
                let mut face = Vec::new();
                for token in parts {
                    let v_str = token.split('/').next().unwrap_or("");
                    if let Ok(raw_idx) = v_str.parse::<isize>() {
                        let idx = if raw_idx > 0 {
                            (raw_idx as usize).saturating_sub(1)
                        } else {
                            (positions.len() as isize + raw_idx).max(0) as usize
                        };
                        if idx < positions.len() {
                            face.push(idx);
                        }
                    }
                }
                if face.len() >= 3 {
                    faces.push(face);
                }
            }
            _ => {}
        }
    }

    if positions.is_empty() {
        return Err("OBJ file contains no vertices".to_string());
    }

    let mut mesh = Mesh::new(positions, faces);
    if has_vertex_colors && colors.len() == mesh.positions.len() {
        mesh.colors = colors.into();
    }
    Ok(mesh)
}

pub fn import_obj_file(path: &Path) -> Result<Mesh, String> {
    let content = fs::read_to_string(path).map_err(|e| format!("Failed to read OBJ: {e}"))?;
    import_obj_str(&content)
}

// =============================================================================
// STL IMPORT (BINARY & ASCII)
// =============================================================================

pub fn import_stl_file(path: &Path) -> Result<Mesh, String> {
    let bytes = fs::read(path).map_err(|e| format!("Failed to read STL: {e}"))?;
    if bytes.len() < 15 {
        return Err("STL file is too small".to_string());
    }

    // Check if binary STL matches expected byte length: 84 + 50 * num_tris
    if bytes.len() >= 84 {
        let num_tris = u32::from_le_bytes([bytes[80], bytes[81], bytes[82], bytes[83]]) as usize;
        if 84 + num_tris * 50 == bytes.len() {
            return parse_binary_stl(&bytes[84..], num_tris);
        }
    }

    // Fallback to ASCII STL
    let text = String::from_utf8_lossy(&bytes);
    parse_ascii_stl(&text)
}

fn weld_triangles_to_mesh(raw_tris: &[[Vec3; 3]]) -> Result<Mesh, String> {
    if raw_tris.is_empty() {
        return Err("STL file contains no triangles".to_string());
    }
    let mut positions = Vec::new();
    let mut faces = Vec::with_capacity(raw_tris.len());
    let mut weld_map: HashMap<(i64, i64, i64), usize> = HashMap::new();

    for tri in raw_tris {
        let mut face = Vec::with_capacity(3);
        for &v in tri {
            let key = (
                (v.x * 10000.0).round() as i64,
                (v.y * 10000.0).round() as i64,
                (v.z * 10000.0).round() as i64,
            );
            let idx = *weld_map.entry(key).or_insert_with(|| {
                let id = positions.len();
                positions.push(v);
                id
            });
            face.push(idx);
        }
        if face[0] != face[1] && face[1] != face[2] && face[2] != face[0] {
            faces.push(face);
        }
    }

    Ok(Mesh::new(positions, faces))
}

fn parse_binary_stl(data: &[u8], num_tris: usize) -> Result<Mesh, String> {
    let mut tris = Vec::with_capacity(num_tris);
    for i in 0..num_tris {
        let base = i * 50;
        let read_vec3 = |off: usize| -> Vec3 {
            let x = f32::from_le_bytes(data[off..off + 4].try_into().unwrap_or([0; 4]));
            let y = f32::from_le_bytes(data[off + 4..off + 8].try_into().unwrap_or([0; 4]));
            let z = f32::from_le_bytes(data[off + 8..off + 12].try_into().unwrap_or([0; 4]));
            Vec3::new(x, y, z)
        };
        let v0 = read_vec3(base + 12);
        let v1 = read_vec3(base + 24);
        let v2 = read_vec3(base + 36);
        tris.push([v0, v1, v2]);
    }
    weld_triangles_to_mesh(&tris)
}

fn parse_ascii_stl(text: &str) -> Result<Mesh, String> {
    let mut tris = Vec::new();
    let mut current = Vec::with_capacity(3);

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("vertex") {
            let coords: Vec<f32> = rest
                .split_whitespace()
                .take(3)
                .filter_map(|s| s.parse().ok())
                .collect();
            if coords.len() == 3 {
                current.push(Vec3::new(coords[0], coords[1], coords[2]));
                if current.len() == 3 {
                    tris.push([current[0], current[1], current[2]]);
                    current.clear();
                }
            }
        }
    }

    weld_triangles_to_mesh(&tris)
}

// =============================================================================
// GLTF 2.0 BINARY (.GLB) IMPORT
// =============================================================================

/// Reads every mesh of a binary glTF into one mesh, applying node transforms and keeping
/// vertex colours. Godot collision-hint nodes (`-colonly`, `-convcolonly`) are skipped.
pub fn import_glb_file(path: &Path) -> Result<Mesh, String> {
    use glam::Quat;
    use serde_json::Value;
    let data = fs::read(path).map_err(|e| format!("Failed to read GLB: {e}"))?;
    if data.len() < 20 {
        return Err("File is too short to be a valid GLB".to_string());
    }
    if u32::from_le_bytes(data[0..4].try_into().unwrap()) != 0x46546C67 {
        return Err("Invalid GLB magic header".to_string());
    }
    let json_len = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
    let json_end = 20 + json_len;
    if data.len() < json_end + 8 {
        return Err("Truncated GLB chunks".to_string());
    }
    let doc: Value = serde_json::from_slice(&data[20..json_end])
        .map_err(|e| format!("Invalid GLB JSON chunk: {e}"))?;
    let bin_len = u32::from_le_bytes(data[json_end..json_end + 4].try_into().unwrap()) as usize;
    let bin_start = json_end + 8;
    if data.len() < bin_start + bin_len {
        return Err("Truncated GLB binary buffer".to_string());
    }
    let bin = &data[bin_start..bin_start + bin_len];
    let empty = Vec::new();
    let list = |key: &str| doc[key].as_array().unwrap_or(&empty);
    let (accessors, views, meshes, nodes, materials) = (
        list("accessors"),
        list("bufferViews"),
        list("meshes"),
        list("nodes"),
        list("materials"),
    );
    if meshes.is_empty() {
        return Err("No mesh in GLB".to_string());
    }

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
        let read_size = |value: &Value| value.as_u64().and_then(|n| usize::try_from(n).ok());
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

    let mut positions: Vec<Vec3> = Vec::new();
    let mut colors: Vec<[f32; 3]> = Vec::new();
    let mut faces: Vec<Vec<usize>> = Vec::new();
    let mut add_mesh = |mesh: &Value, matrix: Mat4| -> Result<(), String> {
        for primitive in mesh["primitives"].as_array().unwrap_or(&empty) {
            if primitive["mode"].as_u64().unwrap_or(4) != 4 {
                continue;
            }
            let attributes = &primitive["attributes"];
            if attributes["POSITION"].is_null() {
                continue;
            }
            let base = positions.len();
            let points = read(&attributes["POSITION"], 3)?;
            positions.extend(points.chunks_exact(3).map(|p| {
                matrix.transform_point3(Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32))
            }));
            let count = positions.len() - base;
            if positions[base..].iter().any(|p| !p.is_finite()) {
                return Err("GLB contains non-finite vertex positions".into());
            }
            let factor = primitive["material"].as_u64().and_then(|i| materials.get(i as usize));
            let factor = [0, 1, 2].map(|channel| {
                factor.and_then(|m| m["pbrMetallicRoughness"]["baseColorFactor"][channel].as_f64())
                    .unwrap_or(1.0).clamp(0.0, 1.0) as f32
            });
            let color_accessor = &attributes["COLOR_0"];
            if color_accessor.is_null() {
                colors.resize(positions.len(), factor);
            } else {
                let width = color_accessor
                    .as_u64()
                    .and_then(|i| accessors.get(i as usize))
                    .map_or(3, |a| if a["type"] == "VEC4" { 4 } else { 3 });
                let values = read(color_accessor, width)?;
                if values.len() / width != count {
                    return Err("GLB vertex colour count differs from the position count".into());
                }
                colors.extend(values.chunks_exact(width).map(|c| {
                    [0, 1, 2].map(|i| (c[i] as f32 * factor[i]).clamp(0.0, 1.0))
                }));
                if colors[base..].iter().flatten().any(|value| !value.is_finite()) {
                    return Err("GLB contains non-finite vertex colours".into());
                }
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
            let flip = matrix.determinant() < 0.0;
            for tri in indices.chunks_exact(3) {
                let (a, b, c) = (base + tri[0], base + tri[1], base + tri[2]);
                faces.push(if flip { vec![a, c, b] } else { vec![a, b, c] });
            }
        }
        Ok(())
    };

    if nodes.is_empty() {
        for mesh in meshes {
            add_mesh(mesh, Mat4::IDENTITY)?;
        }
    } else {
        let numbers = |v: &Value, n: usize| -> Option<Vec<f32>> {
            let a = v.as_array()?;
            (a.len() == n).then(|| a.iter().map(|x| x.as_f64().unwrap_or(0.0) as f32).collect())
        };
        let local = |node: &Value| -> Mat4 {
            if let Some(m) = numbers(&node["matrix"], 16) {
                return Mat4::from_cols_slice(&m);
            }
            let t = numbers(&node["translation"], 3).map_or(Vec3::ZERO, |v| Vec3::from_slice(&v));
            let r = numbers(&node["rotation"], 4).map_or(Quat::IDENTITY, |v| Quat::from_slice(&v).normalize());
            let s = numbers(&node["scale"], 3).map_or(Vec3::ONE, |v| Vec3::from_slice(&v));
            Mat4::from_scale_rotation_translation(s, r, t)
        };
        // Roots are the default scene's nodes, or every node that is nobody's child.
        let scene = doc["scene"].as_u64().unwrap_or(0) as usize;
        let mut stack: Vec<(usize, Mat4)> = match doc["scenes"][scene]["nodes"].as_array() {
            Some(roots) => roots.iter().filter_map(|r| Some((r.as_u64()? as usize, Mat4::IDENTITY))).collect(),
            None => {
                let children: std::collections::HashSet<u64> = nodes
                    .iter()
                    .flat_map(|n| n["children"].as_array().into_iter().flatten())
                    .filter_map(|c| c.as_u64())
                    .collect();
                (0..nodes.len()).filter(|i| !children.contains(&(*i as u64))).map(|i| (i, Mat4::IDENTITY)).collect()
            }
        };
        let mut visited = vec![false; nodes.len()];
        while let Some((index, parent)) = stack.pop() {
            let Some(node) = nodes.get(index) else { continue };
            if std::mem::replace(&mut visited[index], true) {
                continue;
            }
            let matrix = parent * local(node);
            let name = node["name"].as_str().unwrap_or("");
            let hint = ["-colonly", "-convcolonly"].iter().any(|s| name.ends_with(s));
            if let (false, Some(mesh)) = (hint, node["mesh"].as_u64().and_then(|m| meshes.get(m as usize))) {
                add_mesh(mesh, matrix)?;
            }
            for child in node["children"].as_array().into_iter().flatten() {
                if let Some(child) = child.as_u64() {
                    stack.push((child as usize, matrix));
                }
            }
        }
    }
    if positions.is_empty() || faces.is_empty() {
        return Err("The GLB has no triangle geometry".to_string());
    }
    let mut mesh = Mesh::new(positions, faces);
    mesh.colors = colors.into();
    Ok(mesh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::Scene;

    fn parts(scene: &Scene) -> Vec<&SceneObject> {
        scene.objects.iter().collect()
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
        let positions: Vec<Vec3> = import_obj_str(&text).unwrap().positions.to_vec();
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
        assert_eq!(import_obj_str(&text).unwrap().faces.len(), 12);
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
            let obj = import_obj_str(&obj_text(&[part], Mat4::IDENTITY)).unwrap();
            assert!((Vec3::from(obj.colors[1]) - Vec3::new(0.5, 0.25, 1.0)).length() < 1e-3);
            let bytes = stl_bytes(&[part], Mat4::IDENTITY).unwrap();
            let stl = parse_binary_stl(&bytes[84..], (bytes.len() - 84) / 50).unwrap();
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
        let painted = import_obj_str(&obj_text(&[&scene.objects[1]], Mat4::IDENTITY)).unwrap();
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
            let back = if name.ends_with("obj") { import_obj_file(&path) } else { import_stl_file(&path) };
            let (min, max) = back.unwrap().bounds();
            assert!((min - Vec3::new(-5.0, 0.0, -5.0)).length() < 1e-4, "{name}: {min}");
            assert!((max - Vec3::new(5.0, 10.0, 5.0)).length() < 1e-4, "{name}: {max}");
        }
        assert!(export_plain(&[], &folder.join("empty.obj"), &options).is_err());
        fs::remove_dir_all(&folder).unwrap();
    }
}
