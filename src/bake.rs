//! Texture baking for the game-ready exporter: turns dense vertex-painted parts into
//! low-poly meshes with UVs and one colour atlas.
//!
//! 1. Every distinct part (identical copies are baked once and share their atlas space) is
//!    simplified by quadric edge collapse. The collapse order is recorded with its error, so
//!    one error threshold for the whole model decides how far each part goes: flat parts
//!    drop to a handful of triangles and the budget is spent where shape needs it. A shape
//!    is never pushed past a small fraction of its own thickness, so an unreachable budget
//!    leaves boxes as boxes instead of wedges.
//! 2. Triangles nothing can see (the sides of books pressed together, the underside of a
//!    part standing on another) are dropped. Parts only hide each other when the export
//!    merges them; separate parts may be moved apart in the game.
//! 3. The remaining triangles are grouped into charts of similar normal, projected flat,
//!    cropped to their visible area and packed into the atlas. Charts whose source colour
//!    is uniform share a small swatch; the others get texels in proportion to how finely
//!    the original is painted there.
//! 4. A bounding volume hierarchy finds the closest point on the ORIGINAL part for each
//!    texel. Its linear colour includes the procedural pattern and image layers. Empty
//!    texels are filled from their neighbours so filtering and mipmaps never show seams.
mod pattern;

use crate::bvh::{Bvh, closest_bary};
use crate::scene::{ProceduralPattern, SceneObject};
use crate::texture::{FACING, TextureLayer, apply_layers};
use glam::{DVec3, Mat4, Vec2, Vec3};
use std::collections::{BinaryHeap, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A simplified part in its own local space, ready to be written with `TEXCOORD_0`.
#[derive(Default, Clone)]
pub struct BakedPart {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub tangents: Vec<[f32; 4]>,
    pub indices: Vec<u32>,
}

pub struct Bake {
    /// One entry per input object, in order.
    pub parts: Vec<BakedPart>,
    /// Optional simplified collision geometry, before hidden faces are removed.
    pub collision_parts: Vec<BakedPart>,
    /// Additional LOD levels (`1..=lods`), each aligned with input objects.
    pub lod_parts: Vec<Vec<BakedPart>>,
    /// The albedo atlas as an sRGB-encoded RGB PNG.
    pub png: Vec<u8>,
    /// Optional tangent-space normal atlas (linear RGB PNG, baked when `bake_pbr` is true).
    pub normal_png: Option<Vec<u8>>,
    /// Optional ORM atlas (R = occlusion, G = roughness, B = metallic; linear RGB PNG).
    pub orm_png: Option<Vec<u8>>,
    pub size: u32,
    /// Atlas texels per unit length on the most finely painted surfaces.
    pub texels_per_unit: f32,
    /// Whether any chart needed more than a flat colour or gentle shading.
    pub painted: bool,
    /// Share of the resolution the painted detail asked for that fitted the atlas (1 = all).
    pub detail: f32,
}

pub const MIN_SIZE: u32 = 64;
pub const MAX_SIZE: u32 = 8192;
pub const DEFAULT_SIZE: u32 = 2048;

/// Empty texels kept around every chart so neighbours never bleed into each other.
const MARGIN: u32 = 2;
/// Side of the square a uniform colour gets in the atlas.
const SWATCH: u32 = 8;
/// Triangles join a chart while their normal is within about 53 degrees of its first one,
/// which bounds the stretch of the flat projection to 1.67.
const CHART_COS: f32 = 0.6;
/// However small the budget, a connected shape only deviates by this share of its thinnest
/// side (boxes stay boxes) and this share of its diagonal (blobs keep their form).
const THICKNESS_SHARE: f64 = 0.15;
const SIZE_SHARE: f64 = 0.005;
/// Texels per edge of the painted source mesh; more would only store interpolation.
const TEXELS_PER_SOURCE_EDGE: f32 = 2.0;
/// Directions tried from every surface sample before it counts as hidden.
const VISIBILITY_RAYS: usize = 16;
/// Colours further apart than this are different paint, not a gradient.
const COLOUR_STEP: f32 = 0.08;
/// Merging a black and a white vertex counts like moving the surface by this share of their
/// distance.
const PAINT_SHARE: f64 = 0.15;

// ---------------------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------------------

/// Runs `f` over `items` on all cores and returns the results in order.
pub(crate) fn parallel_map<T: Sync, R: Send>(items: &[T], f: impl Fn(usize, &T) -> R + Sync) -> Vec<R> {
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).min(items.len());
    if threads <= 1 {
        return items.iter().enumerate().map(|(i, item)| f(i, item)).collect();
    }
    let next = AtomicUsize::new(0);
    let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        if i >= items.len() {
                            return done;
                        }
                        done.push((i, f(i, &items[i])));
                    }
                })
            })
            .collect();
        for handle in handles {
            for (i, result) in handle.join().expect("bake worker panicked") {
                slots[i] = Some(result);
            }
        }
    });
    slots.into_iter().map(|slot| slot.expect("every item is processed")).collect()
}

pub fn linear_to_srgb(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

fn srgb8(color: [f32; 3]) -> [u8; 3] {
    color.map(|c| (linear_to_srgb(c) * 255.0).round() as u8)
}

// ---------------------------------------------------------------------------------------
// The original part: triangles, colours and a closest-point index
// ---------------------------------------------------------------------------------------

/// A part as painted, in "sized" space: local space times the absolute part scale, so
/// lengths and areas are world lengths and areas whatever the part's rotation or mirroring.
struct Source {
    positions: Vec<Vec3>,
    /// Viewport colour per vertex: vertex colour times part colour, linear.
    colors: Vec<[f32; 3]>,
    tris: Vec<[u32; 3]>,
    scale: Vec3,
    pattern: pattern::Pattern,
    /// Image layers (titles, labels), in the part's local space.
    layers: Vec<TextureLayer>,
    /// Only parts with a pattern or image layers need local shading normals.
    surface_triangles: Vec<SurfaceTriangle>,
    /// Material properties and source normals used when baking PBR maps.
    roughness: f32,
    metallic: f32,
    has_pattern: bool,
    diag: f32,
    source_normals: Vec<[Vec3; 3]>,
}

struct SurfaceTriangle {
    /// Local shading normals for triplanar projection and image facing.
    normals: [Vec3; 3],
    density: f32,
}

fn part_scale(obj: &SceneObject) -> Vec3 {
    let scale = obj.transform.scale.abs();
    if scale.is_finite() && scale.min_element() > 1e-9 { scale } else { Vec3::ONE }
}

impl Source {
    fn new(obj: &SceneObject) -> Self {
        Self::from_object(obj, true)
    }

    fn from_object(obj: &SceneObject, clamp_colors: bool) -> Self {
        let mesh = &obj.mesh;
        let scale = part_scale(obj);
        let positions: Vec<Vec3> = mesh.positions.iter().map(|&p| p * scale).collect();
        let colors = (0..positions.len())
            .map(|i| {
                let vc = mesh.colors.get(i).copied().unwrap_or([1.0; 3]);
                [0, 1, 2].map(|k| {
                    let c = vc[k] * obj.color[k];
                    if clamp_colors {
                        c.clamp(0.0, 1.0)
                    } else if c.is_finite() {
                        c.max(0.0)
                    } else {
                        1.0
                    }
                })
            })
            .collect();
        let mut tris = Vec::new();
        let mut surface_triangles = Vec::new();
        let mut source_normals = Vec::new();
        let pattern = pattern::Pattern::of(obj);
        let has_pattern = obj.pattern != ProceduralPattern::None;
        let textured = has_pattern || !obj.textures.is_empty();
        let smooth = obj.smoothing();
        let corner_normals = smooth.map(|angle| mesh.corner_normals(angle));
        let mut next_slot = 0;
        for (fi, face) in mesh.faces.iter().enumerate() {
            let slot = next_slot;
            next_slot += face.len();
            if face.len() < 3 || face.iter().any(|&v| v >= positions.len()) {
                continue;
            }
            let face_normal = mesh.face_normal(fi);
            for corners in mesh.face_triangles(face) {
                let tri = corners.map(|c| face[c] as u32);
                let [a, b, c] = tri.map(|v| positions[v as usize]);
                let normal = (b - a).cross(c - a);
                let area = normal.length_squared();
                if area > 0.0 && area.is_finite() {
                    tris.push(tri);
                    let normals = corners
                        .map(|corner| corner_normals.as_ref().map_or(face_normal, |n| n[slot + corner]));
                    source_normals.push(normals);
                    if textured {
                        let points = tri.map(|v| mesh.positions[v as usize]);
                        let density = obj.textures.iter().map(|layer| {
                            layer_density(layer, scale, points, normals)
                        }).fold(pattern.density(scale, normal), f32::max);
                        surface_triangles.push(SurfaceTriangle { normals, density });
                    }
                }
            }
        }
        let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        for &p in &positions {
            min = min.min(p);
            max = max.max(p);
        }
        let diag = if min.is_finite() && max.is_finite() { (max - min).length().max(1e-4) } else { 1.0 };
        Self {
            positions,
            colors,
            tris,
            scale,
            pattern,
            layers: obj.textures.clone(),
            surface_triangles,
            roughness: obj.roughness.clamp(0.0, 1.0),
            metallic: obj.metallic.clamp(0.0, 1.0),
            has_pattern,
            diag,
            source_normals,
        }
    }
}

/// The density of a layer that could cover any of a source triangle. A probe texel can
/// land on the triangle and still miss a small label, so use the whole triangle here.
fn layer_density(layer: &TextureLayer, scale: Vec3, points: [Vec3; 3], normals: [Vec3; 3]) -> f32 {
    let facing = layer.normal();
    let [a, b, c] = normals;
    let can_face = if a == b && b == c {
        a.normalize_or_zero().dot(facing) >= FACING
    } else {
        // An interpolated normal can face the layer even if its corners fall below FACING.
        normals.iter().any(|n| n.dot(facing) > 0.0)
    };
    if !can_face || layer.opacity <= 0.0 {
        return 0.0;
    }
    let (u_axis, v_axis) = layer.projection_axes(facing);
    let [a, b, c] = points.map(|p| {
        let d = p - layer.origin;
        Vec3::new(d.dot(u_axis), d.dot(v_axis), d.dot(facing))
    });
    let min = a.min(b).min(c);
    let max = a.max(b).max(c);
    if min.x > 1.0 || max.x < 0.0 || min.y > 1.0 || max.y < 0.0
        || min.z > layer.depth || max.z < -layer.depth
    {
        return 0.0;
    }
    let texel = ((layer.u_axis * scale).length() / layer.image.width as f32)
        .min((layer.v_axis * scale).length() / layer.image.height as f32);
    1.0 / texel.max(1e-9)
}

/// Identical parts (same geometry, colours and size) are baked once.
fn source_key(obj: &SceneObject, bake_pbr: bool) -> (u64, usize, usize) {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |w: u64| {
        h = (h ^ w).wrapping_mul(0x0000_0100_0000_01b3);
        h ^= h >> 29;
    };
    if bake_pbr {
        mix(((obj.roughness.clamp(0.0, 1.0) * 1000.0).round() as u64) << 16
            | (obj.metallic.clamp(0.0, 1.0) * 1000.0).round() as u64);
    }
    let mesh = &obj.mesh;
    for p in mesh.positions.iter() {
        mix(p.x.to_bits() as u64 | (p.y.to_bits() as u64) << 32);
        mix(p.z.to_bits() as u64);
    }
    for c in mesh.colors.iter() {
        mix(c[0].to_bits() as u64 | (c[1].to_bits() as u64) << 32);
        mix(c[2].to_bits() as u64);
    }
    for face in mesh.faces.iter() {
        mix(0xface_0000 + face.len() as u64);
        for &v in face {
            mix(v as u64);
        }
    }
    for v in obj.color.iter().chain(part_scale(obj).to_array().iter()) {
        mix(v.to_bits() as u64);
    }
    mix(obj.smoothing().map_or(u64::MAX, |angle| angle.to_bits() as u64));
    if obj.pattern != ProceduralPattern::None {
        mix(0xface_1000 + obj.pattern.shader_id() as u64);
        for value in obj.secondary_color.into_iter().chain([obj.texture_scale]) {
            mix(value.to_bits() as u64);
        }
    }
    if (obj.pattern != ProceduralPattern::None || !obj.textures.is_empty()) && !obj.flat_shading {
        for n in mesh.normals.iter() {
            for v in n.to_array() {
                mix(v.to_bits() as u64);
            }
        }
    }
    // Two books with different titles are different parts even on the same mesh.
    for layer in &obj.textures {
        mix(0x1a7e_0000 + ((layer.image.width as u64) << 32 | layer.image.height as u64));
        for chunk in layer.image.rgba.chunks(8) {
            mix(chunk.iter().fold(0u64, |word, &byte| word << 8 | byte as u64));
        }
        for v in [layer.origin, layer.u_axis, layer.v_axis].iter().flat_map(|v| v.to_array()).chain([layer.depth, layer.opacity]) {
            mix(v.to_bits() as u64);
        }
    }
    (h, mesh.positions.len(), mesh.faces.len())
}

#[derive(Clone, Copy, PartialEq)]
enum Pass {
    Probe,
    Colour,
}

impl Source {
    /// Colour at the closest point, the size of its source triangle, and the texel
    /// density needed for any pattern or images on that triangle.
    fn color_at(&self, index: &Bvh, p: Vec3, normal: Vec3, pass: Pass) -> ([f32; 3], f32, f32) {
        let Some((ti, bary)) = index.closest(&self.positions, p, normal) else {
            return ([1.0; 3], f32::INFINITY, 0.0);
        };
        let tri = self.tris[ti];
        let [ca, cb, cc] = tri.map(|v| self.colors[v as usize]);
        let [a, b, c] = tri.map(|v| self.positions[v as usize]);
        let mut color = [0, 1, 2].map(|k| ca[k] * bary[0] + cb[k] * bary[1] + cc[k] * bary[2]);
        let size = (b - a).cross(c - a).length().sqrt();
        let mut density = 0.0;
        if let Some(surface) = self.surface_triangles.get(ti).filter(|t| t.density > 0.0) {
            // These charts always count as painted. The sizing pass only needs their
            // density, so avoid evaluating noise or reading images for discarded texels.
            if pass == Pass::Probe {
                return (color, size, surface.density);
            }
            // The shader uses local space. The source is in sized space (local times scale).
            let [la, lb, lc] = [a, b, c].map(|v| v / self.scale);
            let point = la * bary[0] + lb * bary[1] + lc * bary[2];
            let [na, nb, nc] = surface.normals;
            let local_normal = if na == nb && nb == nc {
                na
            } else {
                (na * bary[0] + nb * bary[1] + nc * bary[2]).normalize_or_zero()
            };
            color = self.pattern.sample(color, point, local_normal);
            color = apply_layers(&self.layers, color, point, local_normal);
            density = surface.density;
        }
        (color, size, density)
    }

    /// World/sized-space bumped normal and raytraced ambient occlusion at `p`.
    fn pbr_at(&self, index: &Bvh, p: Vec3, low_normal: Vec3) -> (Vec3, f32) {
        let fallback = low_normal.normalize_or_zero();
        let Some((ti, bary)) = index.closest(&self.positions, p, low_normal) else {
            return (fallback, 1.0);
        };
        let tri = self.tris[ti];
        let [a, b, c] = tri.map(|v| self.positions[v as usize]);
        let [la, lb, lc] = [a, b, c].map(|v| v / self.scale);
        let local_point = la * bary[0] + lb * bary[1] + lc * bary[2];
        let [na, nb, nc] = self.source_normals.get(ti).copied().unwrap_or([fallback; 3]);
        let local_n = if na == nb && nb == nc {
            na.normalize_or_zero()
        } else {
            (na * bary[0] + nb * bary[1] + nc * bary[2]).normalize_or_zero()
        };
        let bumped_local = if self.has_pattern {
            self.pattern.bump_normal(local_point, local_n)
        } else {
            local_n
        };
        // Transform local normal into sized space (inverse scale).
        let sized_n = (bumped_local / self.scale).try_normalize().unwrap_or(fallback);
        // 8 deterministic hemisphere rays around `sized_n` for ambient occlusion.
        let t1 = sized_n.any_orthonormal_vector();
        let t2 = sized_n.cross(t1).normalize_or_zero();
        let origin = p + sized_n * (self.diag * 0.004);
        let mut hits = 0u32;
        for i in 0..8 {
            let angle = (i as f32) * (std::f32::consts::TAU / 8.0) + 0.37;
            let elev = if i % 2 == 0 { 0.45 } else { 0.80 };
            let r = (1.0f32 - elev * elev).sqrt();
            let dir = (t1 * (angle.cos() * r) + t2 * (angle.sin() * r) + sized_n * elev).normalize_or_zero();
            if index.blocked(&self.positions, origin, dir) {
                hits += 1;
            }
        }
        let ao = (1.0 - (hits as f32 / 8.0) * 0.75).clamp(0.25, 1.0);
        (sized_n, ao)
    }
}

// ---------------------------------------------------------------------------------------
// Simplification: quadric edge collapse with a recorded collapse order
// ---------------------------------------------------------------------------------------

/// Error quadric: `eval(p) = pᵀAp + 2b·p + c`, the summed squared distance to its planes.
#[derive(Clone, Copy, Default)]
struct Quadric {
    a: [f64; 6],
    b: DVec3,
    c: f64,
    /// Summed weight of the planes, so `eval / weight` is a mean squared distance.
    weight: f64,
}

impl Quadric {
    fn plane(normal: DVec3, point: DVec3, weight: f64) -> Self {
        let d = -normal.dot(point);
        let n = normal;
        Self {
            a: [n.x * n.x, n.x * n.y, n.x * n.z, n.y * n.y, n.y * n.z, n.z * n.z].map(|v| v * weight),
            b: n * d * weight,
            c: d * d * weight,
            weight,
        }
    }

    fn add(&mut self, other: &Quadric) {
        for (mine, theirs) in self.a.iter_mut().zip(other.a) {
            *mine += theirs;
        }
        self.b += other.b;
        self.c += other.c;
        self.weight += other.weight;
    }

    fn eval(&self, p: DVec3) -> f64 {
        let [xx, xy, xz, yy, yz, zz] = self.a;
        let ap = DVec3::new(
            xx * p.x + xy * p.y + xz * p.z,
            xy * p.x + yy * p.y + yz * p.z,
            xz * p.x + yz * p.y + zz * p.z,
        );
        p.dot(ap) + 2.0 * self.b.dot(p) + self.c
    }

    /// The point with the least error, pulled gently towards `anchor` wherever the planes
    /// leave it free (along a crease, anywhere on a flat area).
    fn minimum(&self, anchor: DVec3) -> Option<DVec3> {
        let [xx, xy, xz, yy, yz, zz] = self.a;
        let w = 1e-7 * (xx + yy + zz).max(1e-300);
        let (xx, yy, zz) = (xx + w, yy + w, zz + w);
        let rhs = anchor * w - self.b;
        let (c0, c1, c2) = (yy * zz - yz * yz, xz * yz - xy * zz, xy * yz - xz * yy);
        let det = xx * c0 + xy * c1 + xz * c2;
        if !det.is_finite() || det.abs() < 1e-300 {
            return None;
        }
        let inv = 1.0 / det;
        let p = DVec3::new(
            (c0 * rhs.x + c1 * rhs.y + c2 * rhs.z) * inv,
            (c1 * rhs.x + (xx * zz - xz * xz) * rhs.y + (xy * xz - xx * yz) * rhs.z) * inv,
            (c2 * rhs.x + (xy * xz - xx * yz) * rhs.y + (xx * yy - xy * xy) * rhs.z) * inv,
        );
        p.is_finite().then_some(p)
    }
}

struct Collapse {
    from: u32,
    to: u32,
    position: DVec3,
    /// Highest error of this and every earlier collapse of the part, so thresholds cut the
    /// log at one point.
    cost: f64,
    removed: u32,
}

/// A part welded by position (colour seams and hard edges share vertices again).
struct Welded {
    positions: Vec<DVec3>,
    tris: Vec<[u32; 3]>,
    /// The source triangle each one came from.
    origin: Vec<u32>,
}

fn weld(source: &Source) -> Welded {
    let (mut min, mut max) = (DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY));
    for &p in &source.positions {
        let p = p.as_dvec3();
        min = min.min(p);
        max = max.max(p);
    }
    if !min.is_finite() || !max.is_finite() {
        return Welded { positions: Vec::new(), tris: Vec::new(), origin: Vec::new() };
    }
    // Stay below the shortest edge so welding cannot merge its endpoints, while keeping
    // quantized grid indices well below i64::MAX even when a mesh contains sliver triangles.
    let shortest_edge = source.tris.iter().flat_map(|tri| {
        let [a, b, c] = tri.map(|v| source.positions[v as usize].as_dvec3());
        [(b - a).length(), (c - b).length(), (a - c).length()]
    }).fold(f64::INFINITY, f64::min);
    let span = (max - min).length();
    let cell = (span * 1e-6)
        .min(shortest_edge * 0.25)
        .max(span * 1e-12)
        .max(f64::MIN_POSITIVE);
    let mut lookup: HashMap<[i64; 3], u32> = HashMap::with_capacity(source.positions.len());
    let mut positions = Vec::new();
    let remap: Vec<u32> = source
        .positions
        .iter()
        .map(|p| {
            let p = p.as_dvec3();
            let rel = p - min;
            let key = [(rel.x / cell).round() as i64, (rel.y / cell).round() as i64, (rel.z / cell).round() as i64];
            *lookup.entry(key).or_insert_with(|| {
                positions.push(p);
                positions.len() as u32 - 1
            })
        })
        .collect();
    let (tris, origin) = source
        .tris
        .iter()
        .map(|t| t.map(|v| remap[v as usize]))
        .zip(0..)
        .filter(|(t, _)| t[0] != t[1] && t[1] != t[2] && t[0] != t[2])
        .unzip();
    Welded { positions, tris, origin }
}

struct Entry {
    cost: f64,
    a: u32,
    b: u32,
    versions: (u32, u32),
}

impl PartialEq for Entry {
    fn eq(&self, other: &Self) -> bool {
        self.cost.total_cmp(&other.cost).is_eq()
    }
}
impl Eq for Entry {}
impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Entry {
    // Reversed: the heap pops the cheapest collapse first.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        other.cost.total_cmp(&self.cost)
    }
}

struct Simplifier {
    positions: Vec<DVec3>,
    quadrics: Vec<Quadric>,
    tris: Vec<[u32; 3]>,
    alive: Vec<bool>,
    /// Triangles around every vertex.
    around: Vec<Vec<u32>>,
    /// Bumped when a vertex moves, so queued collapses that used the old one are skipped.
    versions: Vec<u32>,
    marks: Vec<u32>,
    stamp: u32,
    pairs: Vec<(u32, u32)>,
    /// Largest mean squared deviation allowed at each vertex (see `THICKNESS_SHARE`).
    limits: Vec<f64>,
    /// Colour at each vertex when the paint has to survive (see `keep_colours`), else empty.
    paint: Vec<DVec3>,
}

const DEAD: u32 = u32::MAX;

impl Simplifier {
    fn new(welded: &Welded) -> Self {
        let count = welded.positions.len();
        let mut quadrics = vec![Quadric::default(); count];
        let mut around = vec![Vec::new(); count];
        let mut edges: Vec<(u32, u32, u32)> = Vec::with_capacity(welded.tris.len() * 3);
        for (ti, tri) in welded.tris.iter().enumerate() {
            let [a, b, c] = tri.map(|v| welded.positions[v as usize]);
            let cross = (b - a).cross(c - a);
            let area = cross.length() * 0.5;
            if area > 0.0 {
                let q = Quadric::plane(cross / (area * 2.0), a, area);
                for &v in tri {
                    quadrics[v as usize].add(&q);
                }
            }
            for k in 0..3 {
                around[tri[k] as usize].push(ti as u32);
                let (u, v) = (tri[k], tri[(k + 1) % 3]);
                edges.push((u.min(v), u.max(v), ti as u32));
            }
        }
        // Open borders are held in place by a plane through each border edge, square to
        // its triangle; without it sheets would shrink from their edges.
        edges.sort_unstable();
        let mut i = 0;
        while i < edges.len() {
            let mut j = i + 1;
            while j < edges.len() && edges[j].0 == edges[i].0 && edges[j].1 == edges[i].1 {
                j += 1;
            }
            if j - i == 1 {
                let (u, v, ti) = edges[i];
                let [a, b, c] = welded.tris[ti as usize].map(|x| welded.positions[x as usize]);
                let (pu, pv) = (welded.positions[u as usize], welded.positions[v as usize]);
                let edge = pv - pu;
                if let Some(normal) = edge.cross((b - a).cross(c - a)).try_normalize() {
                    let q = Quadric::plane(normal, pu, edge.length_squared() * 10.0);
                    quadrics[u as usize].add(&q);
                    quadrics[v as usize].add(&q);
                }
            }
            i = j;
        }
        // Each connected shape may only deviate by a share of its own thinnest side.
        let mut parent: Vec<u32> = (0..count as u32).collect();
        fn root(parent: &mut [u32], mut v: u32) -> u32 {
            while parent[v as usize] != v {
                parent[v as usize] = parent[parent[v as usize] as usize];
                v = parent[v as usize];
            }
            v
        }
        for tri in &welded.tris {
            let a = root(&mut parent, tri[0]);
            for &v in &tri[1..] {
                let b = root(&mut parent, v);
                parent[b as usize] = a;
            }
        }
        let mut boxes = vec![(DVec3::splat(f64::INFINITY), DVec3::splat(f64::NEG_INFINITY)); count];
        for v in 0..count as u32 {
            let r = root(&mut parent, v) as usize;
            boxes[r].0 = boxes[r].0.min(welded.positions[v as usize]);
            boxes[r].1 = boxes[r].1.max(welded.positions[v as usize]);
        }
        let limits = (0..count as u32)
            .map(|v| {
                let (min, max) = boxes[root(&mut parent, v) as usize];
                let size = max - min;
                let thickness = size.min_element().max(size.max_element() * 0.02);
                (thickness * THICKNESS_SHARE).min(size.length() * SIZE_SHARE).powi(2)
            })
            .collect();
        Self {
            limits,
            positions: welded.positions.clone(),
            quadrics,
            tris: welded.tris.clone(),
            alive: vec![true; welded.tris.len()],
            around,
            versions: vec![0; count],
            marks: vec![0; count],
            stamp: 0,
            pairs: Vec::new(),
            paint: Vec::new(),
        }
    }

    /// Makes paint count as shape. Edges between differently coloured faces are held in place
    /// like open borders, and merging vertices of different colours has a cost.
    fn keep_colours(&mut self, source: &Source, welded: &Welded) {
        let color = |t: usize, v: u32| {
            let corner = welded.tris[t].iter().position(|&x| x == v).unwrap_or(0);
            let vertex = source.tris[welded.origin[t] as usize][corner];
            Vec3::from_array(source.colors[vertex as usize]).as_dvec3()
        };
        let mut sums = vec![(DVec3::ZERO, 0.0); welded.positions.len()];
        let mut edges: Vec<(u32, u32, u32)> = Vec::with_capacity(welded.tris.len() * 3);
        for (t, tri) in welded.tris.iter().enumerate() {
            for k in 0..3 {
                let (u, v) = (tri[k], tri[(k + 1) % 3]);
                edges.push((u.min(v), u.max(v), t as u32));
                sums[u as usize].0 += color(t, u);
                sums[u as usize].1 += 1.0;
            }
        }
        self.paint = sums.into_iter().map(|(sum, count)| sum / f64::max(count, 1.0)).collect();
        edges.sort_unstable();
        for shared in edges.chunk_by(|a, b| (a.0, a.1) == (b.0, b.1)) {
            let (u, v, first) = shared[0];
            let differs = |other: u32, vertex: u32| {
                color(first as usize, vertex).distance(color(other as usize, vertex)) > COLOUR_STEP as f64
            };
            if !shared[1..].iter().any(|&(_, _, t)| differs(t, u) || differs(t, v)) {
                continue;
            }
            let (pu, pv) = (welded.positions[u as usize], welded.positions[v as usize]);
            let edge = pv - pu;
            for &(_, _, t) in shared {
                let [a, b, c] = welded.tris[t as usize].map(|x| welded.positions[x as usize]);
                if let Some(normal) = edge.cross((b - a).cross(c - a)).try_normalize() {
                    let q = Quadric::plane(normal, pu, edge.length_squared());
                    self.quadrics[u as usize].add(&q);
                    self.quadrics[v as usize].add(&q);
                }
            }
        }
    }

    /// Error and best position for merging `a` and `b`, and the mean squared distance the
    /// merged vertex would have from the surfaces it stands for.
    fn target(&self, a: u32, b: u32) -> (f64, DVec3, f64) {
        let mut q = self.quadrics[a as usize];
        q.add(&self.quadrics[b as usize]);
        let (pa, pb) = (self.positions[a as usize], self.positions[b as usize]);
        let mid = (pa + pb) * 0.5;
        let length2 = (pb - pa).length_squared();
        let position = match q.minimum(mid) {
            Some(p) if (p - mid).length_squared() <= 4.0 * length2 => p,
            _ => [pa, pb, mid]
                .into_iter()
                .min_by(|x, y| q.eval(*x).total_cmp(&q.eval(*y)))
                .unwrap_or(mid),
        };
        // The tiny length term orders collapses on flat areas: short edges first.
        let error = q.eval(position).max(0.0);
        let deviation = if q.weight > 0.0 { error / q.weight } else { 0.0 };
        let paint = if self.paint.is_empty() {
            0.0
        } else {
            let step = self.paint[a as usize].distance_squared(self.paint[b as usize]);
            step * (PAINT_SHARE * length2).powi(2)
        };
        (error + paint + 1e-12 * length2 * length2, position, deviation)
    }

    fn other_vertices(tri: [u32; 3], v: u32) -> (u32, u32) {
        if tri[0] == v {
            (tri[1], tri[2])
        } else if tri[1] == v {
            (tri[2], tri[0])
        } else {
            (tri[0], tri[1])
        }
    }

    /// Whether merging `b` into `a` at `position` keeps the surface sound: no pinched or
    /// doubled triangles and no triangle turned over.
    fn valid(&mut self, a: u32, b: u32, position: DVec3) -> bool {
        self.stamp += 2;
        let (near_a, common_mark) = (self.stamp - 1, self.stamp);
        let mut shared = 0;
        self.pairs.clear();
        for &t in &self.around[a as usize] {
            let tri = self.tris[t as usize];
            if tri.contains(&b) {
                shared += 1;
                continue;
            }
            let (x, y) = Self::other_vertices(tri, a);
            self.marks[x as usize] = near_a;
            self.marks[y as usize] = near_a;
            self.pairs.push((x.min(y), x.max(y)));
        }
        for &t in &self.around[a as usize] {
            let tri = self.tris[t as usize];
            if tri.contains(&b) {
                let (x, y) = Self::other_vertices(tri, a);
                let third = if x == b { y } else { x };
                self.marks[third as usize] = near_a;
            }
        }
        if shared == 0 {
            return false;
        }
        self.pairs.sort_unstable();
        let mut common = 0;
        for &t in &self.around[b as usize] {
            let tri = self.tris[t as usize];
            let (x, y) = Self::other_vertices(tri, b);
            for v in [x, y] {
                if v != a && self.marks[v as usize] == near_a {
                    self.marks[v as usize] = common_mark;
                    common += 1;
                }
            }
            if !tri.contains(&a) && self.pairs.binary_search(&(x.min(y), x.max(y))).is_ok() {
                return false;
            }
        }
        if common != shared {
            return false;
        }
        for (moved, skip) in [(a, b), (b, a)] {
            for &t in &self.around[moved as usize] {
                let tri = self.tris[t as usize];
                if tri.contains(&skip) {
                    continue;
                }
                let old = tri.map(|v| self.positions[v as usize]);
                let new = tri.map(|v| if v == moved { position } else { self.positions[v as usize] });
                let n0 = (old[1] - old[0]).cross(old[2] - old[0]);
                let n1 = (new[1] - new[0]).cross(new[2] - new[0]);
                let scale = n0.length() * n1.length();
                if n0.length_squared() > 0.0 && n0.dot(n1) < 0.2 * scale {
                    return false;
                }
            }
        }
        true
    }

    /// Merges `b` into `a` and returns how many triangles that removed.
    fn collapse(&mut self, a: u32, b: u32, position: DVec3) -> u32 {
        let mut removed = 0;
        for t in std::mem::take(&mut self.around[b as usize]) {
            let tri = self.tris[t as usize];
            if tri.contains(&a) {
                self.alive[t as usize] = false;
                removed += 1;
                for v in tri {
                    if v != b {
                        self.around[v as usize].retain(|&x| x != t);
                    }
                }
            } else {
                self.tris[t as usize] = tri.map(|v| if v == b { a } else { v });
                self.around[a as usize].push(t);
            }
        }
        let q = self.quadrics[b as usize];
        if !self.paint.is_empty() {
            let (ends, along) = (self.positions[a as usize], self.positions[b as usize]);
            let edge = along - ends;
            let t = ((position - ends).dot(edge) / edge.length_squared().max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
            self.paint[a as usize] = self.paint[a as usize].lerp(self.paint[b as usize], t);
        }
        self.positions[a as usize] = position;
        self.quadrics[a as usize].add(&q);
        self.versions[a as usize] += 1;
        self.versions[b as usize] = DEAD;
        removed
    }

    fn push(&self, heap: &mut BinaryHeap<Entry>, a: u32, b: u32) {
        let (cost, _, deviation) = self.target(a, b);
        if deviation > self.limits[a as usize] {
            return;
        }
        heap.push(Entry { cost, a, b, versions: (self.versions[a as usize], self.versions[b as usize]) });
    }

    /// Collapses edges, cheapest first, until nothing more can go or the error passes
    /// `max_cost`, and returns the order they were done in.
    fn run(&mut self, max_cost: f64) -> Vec<Collapse> {
        let mut log = Vec::new();
        let mut highest = 0.0_f64;
        loop {
            // A rejected collapse can become possible once its surroundings change, so
            // the queue is rebuilt until a full pass makes no progress.
            let mut edges: Vec<(u32, u32)> = Vec::new();
            for (t, tri) in self.tris.iter().enumerate() {
                if self.alive[t] {
                    for k in 0..3 {
                        let (u, v) = (tri[k], tri[(k + 1) % 3]);
                        edges.push((u.min(v), u.max(v)));
                    }
                }
            }
            edges.sort_unstable();
            edges.dedup();
            let mut heap = BinaryHeap::with_capacity(edges.len());
            for (u, v) in edges {
                self.push(&mut heap, u, v);
            }
            let before = log.len();
            while let Some(entry) = heap.pop() {
                if entry.cost > max_cost {
                    break;
                }
                let (a, b) = (entry.a, entry.b);
                if entry.versions != (self.versions[a as usize], self.versions[b as usize]) {
                    continue;
                }
                let (_, position, _) = self.target(a, b);
                if !self.valid(a, b, position) {
                    continue;
                }
                let removed = self.collapse(a, b, position);
                highest = highest.max(entry.cost);
                log.push(Collapse { from: b, to: a, position, cost: highest, removed });
                self.stamp += 1;
                let stamp = self.stamp;
                for i in 0..self.around[a as usize].len() {
                    let tri = self.tris[self.around[a as usize][i] as usize];
                    for v in tri {
                        if v != a && self.marks[v as usize] != stamp {
                            self.marks[v as usize] = stamp;
                            self.push(&mut heap, a, v);
                        }
                    }
                }
            }
            if log.len() == before {
                return log;
            }
        }
    }
}

/// The simplified part after the first `count` collapses of `log`.
struct LowMesh {
    positions: Vec<Vec3>,
    tris: Vec<[u32; 3]>,
}

fn replay(welded: &Welded, log: &[Collapse], count: usize) -> LowMesh {
    let mut target: Vec<u32> = (0..welded.positions.len() as u32).collect();
    let mut positions = welded.positions.clone();
    for collapse in &log[..count.min(log.len())] {
        target[collapse.from as usize] = collapse.to;
        positions[collapse.to as usize] = collapse.position;
    }
    for v in 0..target.len() {
        let mut root = v as u32;
        while target[root as usize] != root {
            root = target[root as usize];
        }
        let mut walk = v as u32;
        while target[walk as usize] != root {
            walk = std::mem::replace(&mut target[walk as usize], root);
        }
    }
    let mut compact = vec![u32::MAX; positions.len()];
    let mut out = LowMesh { positions: Vec::new(), tris: Vec::new() };
    for tri in &welded.tris {
        let tri = tri.map(|v| target[v as usize]);
        if tri[0] == tri[1] || tri[1] == tri[2] || tri[0] == tri[2] {
            continue;
        }
        out.tris.push(tri.map(|v| {
            if compact[v as usize] == u32::MAX {
                compact[v as usize] = out.positions.len() as u32;
                out.positions.push(positions[v as usize].as_vec3());
            }
            compact[v as usize]
        }));
    }
    out
}

pub struct Simplified {
    pub mesh: crate::mesh::Mesh,
    pub triangles_before: usize,
    pub triangles: usize,
    /// Fewest triangles that still follow the shape closely. Below this it changes visibly.
    pub faithful: usize,
}

/// A copy of `mesh` with about `target` triangles, for editing: edge collapse that keeps corners,
/// silhouettes and painted borders, and never opens a closed surface.
pub fn simplify(mesh: &crate::mesh::Mesh, target: usize) -> Simplified {
    let part = SceneObject::new_mesh(0, "", mesh.clone(), [1.0; 3]);
    let source = Source::from_object(&part, false);
    let welded = weld(&source);
    let painted = source.colors.iter().any(|c| *c != source.colors[0]);
    let mut simplifier = Simplifier::new(&welded);
    if painted {
        simplifier.keep_colours(&source, &welded);
    }
    let mut log = simplifier.run(f64::INFINITY);
    let mut left = welded.tris.len() - log.iter().map(|c| c.removed as usize).sum::<usize>();
    let faithful = left;
    if left > target {
        // Asked for less than the shape allows: go on, cheapest change first.
        simplifier.limits.fill(f64::INFINITY);
        let more = simplifier.run(f64::INFINITY);
        left -= more.iter().map(|c| c.removed as usize).sum::<usize>();
        log.extend(more);
    }
    let mut count = log.len();
    while count > 0 && left + log[count - 1].removed as usize <= target {
        count -= 1;
        left += log[count].removed as usize;
    }
    let low = replay(&welded, &log, count);
    let color = source.colors.first().copied().unwrap_or([1.0; 3]);
    let (positions, colors, tris) = if painted {
        paint(&source, &low)
    } else {
        (low.positions.clone(), vec![color; low.positions.len()], low.tris.clone())
    };
    let mut result = crate::mesh::Mesh::new(positions, tris.iter().map(|t| t.map(|v| v as usize).to_vec()).collect());
    result.colors = colors.into();
    result.recalculate_normals();
    Simplified { triangles_before: source.tris.len(), triangles: tris.len(), faithful, mesh: result }
}

/// Vertex colours for a simplified part, read from the original. A vertex on a border between two
/// colours is split so the border stays crisp.
fn paint(source: &Source, low: &LowMesh) -> (Vec<Vec3>, Vec<[f32; 3]>, Vec<[u32; 3]>) {
    let index = Bvh::new(&source.positions, &source.tris);
    let corners = parallel_map(&low.tris, |_, tri| {
        let points = tri.map(|v| low.positions[v as usize]);
        let normal = (points[1] - points[0]).cross(points[2] - points[0]);
        let centre = (points[0] + points[1] + points[2]) / 3.0;
        // Just inside the triangle, so a corner on a border sees its own side of it.
        points.map(|p| Vec3::from_array(source.color_at(&index, p.lerp(centre, 0.05), normal, Pass::Colour).0))
    });
    let mut positions = Vec::with_capacity(low.positions.len());
    let mut sums: Vec<(Vec3, f32)> = Vec::with_capacity(low.positions.len());
    let mut copies: Vec<Vec<u32>> = vec![Vec::new(); low.positions.len()];
    let tris = low
        .tris
        .iter()
        .zip(corners)
        .map(|(tri, colors)| {
            [0, 1, 2].map(|k| {
                let v = tri[k] as usize;
                let same = copies[v].iter().copied().find(|&c| {
                    let (sum, count) = sums[c as usize];
                    (sum / count).distance(colors[k]) <= COLOUR_STEP
                });
                let vertex = same.unwrap_or_else(|| {
                    positions.push(low.positions[v]);
                    sums.push((Vec3::ZERO, 0.0));
                    copies[v].push(positions.len() as u32 - 1);
                    positions.len() as u32 - 1
                });
                sums[vertex as usize].0 += colors[k];
                sums[vertex as usize].1 += 1.0;
                vertex
            })
        })
        .collect();
    (positions, sums.into_iter().map(|(sum, count)| (sum / count).to_array()).collect(), tris)
}

// ---------------------------------------------------------------------------------------
// Charts: groups of triangles unwrapped by one flat projection
// ---------------------------------------------------------------------------------------

struct Chart {
    tris: Vec<u32>,
    /// Corner positions on the chart's plane, in world units from its lower-left corner.
    corners: Vec<[Vec2; 3]>,
    extent: Vec2,
    /// Unit vectors in sized space along chart U and V axes (used for tangent-space normal maps).
    u_dir: Vec3,
    v_dir: Vec3,
}

fn triangle_normal(low: &LowMesh, tri: u32) -> Vec3 {
    let [a, b, c] = low.tris[tri as usize].map(|v| low.positions[v as usize]);
    (b - a).cross(c - a)
}

/// Which triangles of a simplified part can be seen at all, and the surface points found
/// visible on each (with the spacing they were taken at).
struct Seen {
    keep: Vec<bool>,
    points: Vec<Vec<(Vec3, f32)>>,
}

/// Something that can hide a surface: triangles in some space and the way into it.
struct Occluder<'a> {
    matrix: Mat4,
    bvh: &'a Bvh,
    positions: &'a [Vec3],
}

fn ray_directions() -> Vec<Vec3> {
    // Evenly spread over the hemisphere, leaving out the last few degrees above the
    // surface: a slit seen only at a grazing angle is not worth texture space.
    (0..VISIBILITY_RAYS)
        .map(|i| {
            let z = 0.1 + 0.9 * (i as f32 + 0.5) / VISIBILITY_RAYS as f32;
            let angle = i as f32 * 2.399_963;
            let r = (1.0 - z * z).sqrt();
            Vec3::new(r * angle.cos(), r * angle.sin(), z)
        })
        .collect()
}

/// Samples triangle `tri` about every `spacing` and keeps the samples from which some ray
/// leaves the model without meeting anything, in at least one of the placements.
fn visible_points(
    low: &LowMesh,
    tri: u32,
    occluders: &[Occluder],
    rays: &[Vec3],
    spacing: f32,
    lift: f32,
) -> Vec<(Vec3, f32)> {
    let [a, b, c] = low.tris[tri as usize].map(|v| low.positions[v as usize]);
    let longest = (b - a).length().max((c - b).length()).max((a - c).length());
    let steps = ((longest / spacing).ceil() as usize).clamp(1, 16);
    let frames: Vec<Option<(Vec3, Vec3, Vec3)>> = occluders
        .iter()
        .map(|occluder| {
            let [wa, wb, wc] = [a, b, c].map(|p| occluder.matrix.transform_point3(p));
            let flip = if occluder.matrix.determinant() < 0.0 { -1.0 } else { 1.0 };
            let normal = ((wb - wa).cross(wc - wa) * flip).try_normalize()?;
            let tangent = normal.any_orthonormal_vector();
            Some((normal, tangent, normal.cross(tangent)))
        })
        .collect();
    let mut out = Vec::new();
    let mut test = |p: Vec3| {
        let seen = occluders.iter().zip(&frames).any(|(occluder, frame)| {
            let Some((normal, tangent, bitangent)) = frame else { return true };
            let origin = occluder.matrix.transform_point3(p) + *normal * lift;
            rays.iter().any(|ray| {
                let direction = *tangent * ray.x + *bitangent * ray.y + *normal * ray.z;
                !occluder.bvh.blocked(occluder.positions, origin, direction)
            })
        });
        if seen {
            out.push((p, longest / steps as f32));
        }
    };
    let n = steps as f32;
    let at = |u: f32, v: f32| a + (b - a) * u + (c - a) * v;
    for i in 0..steps {
        for j in 0..steps - i {
            test(at((i as f32 + 1.0 / 3.0) / n, (j as f32 + 1.0 / 3.0) / n));
            if j + 1 < steps - i {
                test(at((i as f32 + 2.0 / 3.0) / n, (j as f32 + 2.0 / 3.0) / n));
            }
        }
    }
    // A face is often seen only as a strip along one edge (a book standing next to a
    // slightly shorter one), so the edges get their own samples just inside the border.
    let centre = (a + b + c) / 3.0;
    for (p, q) in [(a, b), (b, c), (c, a)] {
        for i in 0..steps {
            let edge = p + (q - p) * ((i as f32 + 0.5) / n);
            let inward = centre - edge;
            test(edge + inward * (2.0 * lift / inward.length().max(1e-12)).min(0.5));
        }
    }
    out
}

fn build_charts(low: &LowMesh, seen: &Seen) -> Vec<Chart> {
    let count = low.tris.len();
    let normals: Vec<Vec3> = (0..count as u32).map(|t| triangle_normal(low, t)).collect();
    let mut edges: Vec<(u32, u32, u32)> = Vec::with_capacity(count * 3);
    for (t, tri) in low.tris.iter().enumerate().filter(|(t, _)| seen.keep[*t]) {
        for k in 0..3 {
            let (u, v) = (tri[k], tri[(k + 1) % 3]);
            edges.push((u.min(v), u.max(v), t as u32));
        }
    }
    edges.sort_unstable();
    let mut neighbours: Vec<Vec<u32>> = vec![Vec::new(); count];
    let mut i = 0;
    while i < edges.len() {
        let mut j = i + 1;
        while j < edges.len() && edges[j].0 == edges[i].0 && edges[j].1 == edges[i].1 {
            j += 1;
        }
        for x in i..j {
            for y in i..j {
                if x != y {
                    neighbours[edges[x].2 as usize].push(edges[y].2);
                }
            }
        }
        i = j;
    }
    // The largest triangles seed charts first, so charts grow from the big flat areas.
    let mut seeds: Vec<u32> = (0..count as u32).filter(|&t| seen.keep[t as usize]).collect();
    seeds.sort_unstable_by(|&a, &b| {
        normals[b as usize].length_squared().total_cmp(&normals[a as usize].length_squared())
    });
    let mut assigned = vec![false; count];
    let mut charts = Vec::new();
    for seed in seeds {
        if assigned[seed as usize] {
            continue;
        }
        let normal = normals[seed as usize].try_normalize().unwrap_or(Vec3::Y);
        let mut tris = vec![seed];
        assigned[seed as usize] = true;
        let mut next = 0;
        while next < tris.len() {
            let t = tris[next];
            next += 1;
            for &n in &neighbours[t as usize] {
                if assigned[n as usize] {
                    continue;
                }
                let facing = normals[n as usize].try_normalize().is_none_or(|x| x.dot(normal) >= CHART_COS);
                if facing {
                    assigned[n as usize] = true;
                    tris.push(n);
                }
            }
        }
        charts.push(flatten(low, tris, normal, seen));
    }
    charts
}

/// Projects a chart along `normal`, turns it to the tightest bounding rectangle and crops
/// that to the part of the chart that can be seen. What lies outside the crop still gets
/// texture coordinates, but nothing ever looks at them.
fn flatten(low: &LowMesh, tris: Vec<u32>, normal: Vec3, seen: &Seen) -> Chart {
    let tangent = normal.any_orthonormal_vector();
    let bitangent = normal.cross(tangent);
    let project = |p: Vec3| Vec2::new(p.dot(tangent), p.dot(bitangent));
    let flat: Vec<[Vec2; 3]> =
        tris.iter().map(|&t| low.tris[t as usize].map(|v| project(low.positions[v as usize]))).collect();
    let bounds = |axis: Vec2| {
        let side = axis.perp();
        let (mut min, mut max) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
        for corner in flat.iter().flatten() {
            let p = Vec2::new(corner.dot(axis), corner.dot(side));
            min = min.min(p);
            max = max.max(p);
        }
        (min, max)
    };
    // Candidate directions come from the chart's own edges; boxes and panels line up.
    let step = (flat.len() / 64).max(1);
    let mut best = (Vec2::X, f32::INFINITY);
    for tri in flat.iter().step_by(step) {
        for k in 0..3 {
            let Some(axis) = (tri[(k + 1) % 3] - tri[k]).try_normalize() else { continue };
            let (min, max) = bounds(axis);
            let size = max - min;
            if size.x * size.y < best.1 {
                best = (axis, size.x * size.y);
            }
        }
    }
    let mut axis = best.0;
    let (min, max) = bounds(axis);
    if (max - min).y > (max - min).x {
        axis = axis.perp();
    }
    let side = axis.perp();
    let (mut min, mut max) = bounds(axis);
    let (mut seen_min, mut seen_max) = (Vec2::splat(f32::INFINITY), Vec2::splat(f32::NEG_INFINITY));
    for &t in &tris {
        for &(p, spacing) in &seen.points[t as usize] {
            let flat = project(p);
            let p = Vec2::new(flat.dot(axis), flat.dot(side));
            seen_min = seen_min.min(p - spacing);
            seen_max = seen_max.max(p + spacing);
        }
    }
    if seen_min.x <= seen_max.x {
        min = min.max(seen_min);
        max = max.min(seen_max);
        // The crop may have made the chart taller than wide.
        if (max - min).y > (max - min).x {
            let turn = |p: Vec2| Vec2::new(p.y, -p.x);
            let (a, b) = (turn(min), turn(max));
            (min, max) = (a.min(b), a.max(b));
            axis = side;
        }
    }
    let side = axis.perp();
    let corners = flat.iter().map(|tri| tri.map(|c| Vec2::new(c.dot(axis), c.dot(side)) - min)).collect();
    let u_dir = (tangent * axis.x + bitangent * axis.y).normalize_or_zero();
    let v_dir = (tangent * side.x + bitangent * side.y).normalize_or_zero();
    Chart { tris, corners, extent: (max - min).max(Vec2::ZERO), u_dir, v_dir }
}

/// A chart's texels: colour and how far the texel centre is from the chart (0 inside it,
/// infinite where the chart does not reach).
struct Tile {
    width: u32,
    height: u32,
    colors: Vec<[f32; 3]>,
    normals: Vec<[u8; 3]>,
    orm: Vec<[u8; 3]>,
    distance: Vec<f32>,
    /// Size of the source triangles found under the texels inside the chart.
    source_sizes: Vec<f32>,
    texture_density: f32,
}

fn tile_size(extent: Vec2, density: f32, margin: u32) -> (u32, u32) {
    let side = |length: f32| ((length * density).ceil() as u32).max(1).saturating_add(2 * margin);
    (side(extent.x), side(extent.y))
}

/// Colours a chart at `density` texels per unit. Texels up to one texel outside the chart
/// take the colour of its nearest edge so filtering at the border reads real surface.
/// `samples` squared points are averaged per texel.
#[allow(clippy::too_many_arguments)]
fn sample_chart(
    low: &LowMesh,
    chart: &Chart,
    source: &Source,
    index: &Bvh,
    density: f32,
    pass: Pass,
    samples: u32,
    bake_pbr: bool,
) -> Tile {
    let margin = if pass == Pass::Probe { 0 } else { MARGIN };
    let (width, height) = tile_size(chart.extent, density, margin);
    let texels = (width * height) as usize;
    let mut owner = vec![u32::MAX; texels];
    let mut distance = vec![f32::INFINITY; texels];
    let place = |corner: Vec2| (corner * density + Vec2::splat(margin as f32)).extend(0.0);
    for (i, corners) in chart.corners.iter().enumerate() {
        let [a, b, c] = corners.map(place);
        let (min, max) = (a.min(b).min(c) - 1.0, a.max(b).max(c) + 1.0);
        let x_range = (min.x.floor().max(0.0) as u32)..(max.x.ceil().max(0.0) as u32).min(width);
        for y in (min.y.floor().max(0.0) as u32)..(max.y.ceil().max(0.0) as u32).min(height) {
            for x in x_range.clone() {
                let p = Vec3::new(x as f32 + 0.5, y as f32 + 0.5, 0.0);
                let bary = closest_bary(p, a, b, c);
                let d = (a * bary[0] + b * bary[1] + c * bary[2] - p).length();
                let d = if d < 1e-4 { 0.0 } else { d };
                let texel = (y * width + x) as usize;
                if d <= 1.0 && d < distance[texel] {
                    distance[texel] = d;
                    owner[texel] = i as u32;
                }
            }
        }
    }
    let want_pbr = bake_pbr && pass == Pass::Colour;
    let mut colors = vec![[0.0; 3]; texels];
    let mut normals = if want_pbr { vec![[128u8, 128, 255]; texels] } else { Vec::new() };
    let mut orm = if want_pbr {
        vec![[255u8, (source.roughness * 255.0).round() as u8, (source.metallic * 255.0).round() as u8]; texels]
    } else {
        Vec::new()
    };
    let mut source_sizes = Vec::new();
    let mut texture_density = 0.0_f32;
    let r_u8 = (source.roughness.clamp(0.0, 1.0) * 255.0).round() as u8;
    let m_u8 = (source.metallic.clamp(0.0, 1.0) * 255.0).round() as u8;
    for texel in 0..texels {
        let i = owner[texel];
        if i == u32::MAX {
            continue;
        }
        let [a, b, c] = chart.corners[i as usize].map(place);
        let tri = chart.tris[i as usize];
        let [pa, pb, pc] = low.tris[tri as usize].map(|v| low.positions[v as usize]);
        let normal = (pb - pa).cross(pc - pa);
        let (x, y) = ((texel as u32 % width) as f32, (texel as u32 / width) as f32);
        let samples = if distance[texel] > 0.0 { 1 } else { samples.max(1) };
        let mut sum = [0.0; 3];
        let mut n_sum = Vec3::ZERO;
        let mut ao_sum = 0.0f32;
        for sy in 0..samples {
            for sx in 0..samples {
                let offset = |s: u32| (s as f32 + 0.5) / samples as f32;
                let bary = closest_bary(Vec3::new(x + offset(sx), y + offset(sy), 0.0), a, b, c);
                let sample_pos = pa * bary[0] + pb * bary[1] + pc * bary[2];
                let (color, source_size, density_at_point) =
                    source.color_at(index, sample_pos, normal, pass);
                texture_density = texture_density.max(density_at_point);
                for k in 0..3 {
                    sum[k] += color[k];
                }
                if want_pbr {
                    let (hn, ao) = source.pbr_at(index, sample_pos, normal);
                    n_sum += hn;
                    ao_sum += ao;
                }
                if samples == 1 && distance[texel] == 0.0 {
                    source_sizes.push(source_size);
                }
            }
        }
        let inv = 1.0 / (samples * samples) as f32;
        colors[texel] = sum.map(|v| v * inv);
        if want_pbr {
            let low_n = normal.normalize_or_zero();
            let t_axis = (chart.u_dir - low_n * chart.u_dir.dot(low_n)).normalize_or_zero();
            let b_axis = (low_n.cross(t_axis)).normalize_or_zero();
            let sign = if b_axis.dot(chart.v_dir) < 0.0 { -1.0 } else { 1.0 };
            let high_n = n_sum.try_normalize().unwrap_or(low_n);
            let ts = Vec3::new(high_n.dot(t_axis), high_n.dot(b_axis) * sign, high_n.dot(low_n).max(0.05))
                .normalize_or_zero();
            normals[texel] = [
                ((ts.x * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((ts.y * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
                ((ts.z * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8,
            ];
            orm[texel] = [((ao_sum * inv).clamp(0.0, 1.0) * 255.0).round() as u8, r_u8, m_u8];
        }
    }
    Tile { width, height, colors, normals, orm, distance, source_sizes, texture_density }
}

/// How much atlas a chart needs.
#[derive(Clone, Copy, PartialEq)]
enum Detail {
    /// One colour everywhere: the chart points at a shared swatch.
    Flat([u8; 3]),
    /// Gentle shading only: half the resolution is plenty.
    Smooth,
    Painted,
}

fn chart_detail(tile: &Tile) -> Detail {
    let inside = |i: usize| tile.distance[i] == 0.0;
    let any_inside = (0..tile.colors.len()).any(inside);
    let used = |i: usize| if any_inside { inside(i) } else { tile.distance[i].is_finite() };
    let encoded: Vec<[f32; 3]> = tile.colors.iter().map(|c| c.map(|v| linear_to_srgb(v) * 255.0)).collect();
    let (mut min, mut max, mut sum, mut count) = ([f32::INFINITY; 3], [f32::NEG_INFINITY; 3], [0.0f32; 3], 0.0);
    let mut step = 0.0_f32;
    let width = tile.width as usize;
    for i in (0..encoded.len()).filter(|&i| used(i)) {
        count += 1.0;
        for k in 0..3 {
            min[k] = min[k].min(encoded[i][k]);
            max[k] = max[k].max(encoded[i][k]);
            sum[k] += tile.colors[i][k];
        }
        for other in [(i % width + 1 < width).then_some(i + 1), (i + width < encoded.len()).then_some(i + width)] {
            if let Some(other) = other.filter(|&o| used(o)) {
                for k in 0..3 {
                    step = step.max((encoded[i][k] - encoded[other][k]).abs());
                }
            }
        }
    }
    if count == 0.0 {
        return Detail::Flat([255; 3]);
    }
    let range = (0..3).map(|k| max[k] - min[k]).fold(0.0, f32::max);
    if range <= 2.5 {
        Detail::Flat(srgb8(sum.map(|v| v / count)))
    } else if step <= 2.5 {
        Detail::Smooth
    } else {
        Detail::Painted
    }
}

/// Places rectangles in rows, tallest first. `None` when they do not fit.
fn pack(sizes: &[(u32, u32)], atlas: u32) -> Option<Vec<(u32, u32)>> {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_unstable_by(|&a, &b| sizes[b].1.cmp(&sizes[a].1).then(sizes[b].0.cmp(&sizes[a].0)));
    let mut places = vec![(0, 0); sizes.len()];
    let (mut x, mut y, mut row) = (0u32, 0u32, 0u32);
    for i in order {
        let (w, h) = sizes[i];
        if w > atlas || h > atlas {
            return None;
        }
        if x + w > atlas {
            x = 0;
            y += row;
            row = 0;
        }
        if y + h > atlas {
            return None;
        }
        places[i] = (x, y);
        x += w;
        row = row.max(h);
    }
    Some(places)
}

// ---------------------------------------------------------------------------------------
// The whole bake
// ---------------------------------------------------------------------------------------

struct Unique {
    source: Source,
    welded: Welded,
    log: Vec<Collapse>,
    smoothing: Option<f32>,
    /// How many of the input objects are this part.
    copies: usize,
}

struct Unwrapped {
    low: LowMesh,
    charts: Vec<Chart>,
    index: Bvh,
}

/// Simplifies `objects` to about `max_triangles` (in total; `None` keeps every triangle the
/// shape needs) and bakes their colours into an atlas of at most `size` x `size` pixels
/// (smaller when that holds all the detail the parts have). `merged` says the
/// parts will be joined into one mesh, so faces hidden by OTHER parts can go too.
pub fn bake(
    objects: &[&SceneObject],
    max_triangles: Option<usize>,
    size: u32,
    merged: bool,
    keep_collision: bool,
) -> Result<Bake, String> {
    bake_with_options(objects, max_triangles, size, merged, keep_collision, false, 0)
}

pub fn bake_with_options(
    objects: &[&SceneObject],
    max_triangles: Option<usize>,
    mut size: u32,
    merged: bool,
    keep_collision: bool,
    bake_pbr: bool,
    lods: u32,
) -> Result<Bake, String> {
    if !(MIN_SIZE..=MAX_SIZE).contains(&size) {
        return Err(format!("The texture size must be between {MIN_SIZE} and {MAX_SIZE} pixels"));
    }
    // Identical parts are baked once.
    let keys = parallel_map(objects, |_, obj| {
        let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        let matrix = obj.transform.matrix();
        for &p in obj.mesh.positions.iter() {
            let p = matrix.transform_point3(p);
            min = min.min(p);
            max = max.max(p);
        }
        (source_key(obj, bake_pbr), min, max)
    });
    let mut unique_of: HashMap<(u64, usize, usize), usize> = HashMap::new();
    let mut representatives: Vec<Vec<usize>> = Vec::new();
    let mut object_unique = Vec::with_capacity(objects.len());
    let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
    for (i, (key, part_min, part_max)) in keys.iter().enumerate() {
        if part_min.is_finite() && part_max.is_finite() {
            min = min.min(*part_min);
            max = max.max(*part_max);
        }
        let unique = *unique_of.entry(*key).or_insert_with(|| {
            representatives.push(Vec::new());
            representatives.len() - 1
        });
        representatives[unique].push(i);
        object_unique.push(unique);
    }
    let diagonal = if min.is_finite() && max.is_finite() { (max - min).length() } else { 1.0 };
    // Collapses below this error do not change the shape visibly; they are always taken.
    let free = 1e-12 * (diagonal as f64).powi(4);

    let budgeted = max_triangles.is_some();
    let uniques: Vec<Unique> = parallel_map(&representatives, |_, copies| {
        let obj = objects[copies[0]];
        let source = Source::new(obj);
        let welded = weld(&source);
        let log = Simplifier::new(&welded).run(if budgeted { f64::INFINITY } else { free });
        Unique { source, welded, log, smoothing: obj.smoothing(), copies: copies.len() }
    });

    // One error threshold for the whole model: take the cheapest collapses anywhere until
    // the budget is met.
    let mut order: Vec<(f64, u32, u32)> = uniques
        .iter()
        .enumerate()
        .flat_map(|(i, u)| u.log.iter().map(move |c| (c.cost, i as u32, c.removed * u.copies as u32)))
        .collect();
    order.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
    let placement = |object: usize| {
        objects[object].transform.matrix() * Mat4::from_scale(part_scale(objects[object]).recip())
    };
    let rays = ray_directions();
    let budget = max_triangles.unwrap_or(usize::MAX);
    let mut aim = budget;
    let mut pass = 0;
    let (lows, seen) = loop {
        let mut total: usize = uniques.iter().map(|u| u.welded.tris.len() * u.copies).sum();
        let mut taken = vec![0usize; uniques.len()];
        let mut squeezed = false;
        for &(cost, unique, removed) in &order {
            if cost > free {
                if total <= aim {
                    break;
                }
                squeezed = true;
            }
            taken[unique as usize] += 1;
            total = total.saturating_sub(removed as usize);
        }
        let lows: Vec<LowMesh> =
            parallel_map(&uniques, |i, unique| replay(&unique.welded, &unique.log, taken[i]));

        // Drop what cannot be seen. Merged parts hide each other where they stand in the
        // model; a separate part is only hidden by itself.
        let mut world_positions: Vec<Vec3> = Vec::new();
        let mut world_tris: Vec<[u32; 3]> = Vec::new();
        if merged {
            for (object, &unique) in object_unique.iter().enumerate() {
                let matrix = placement(object);
                let base = world_positions.len() as u32;
                world_positions.extend(lows[unique].positions.iter().map(|&p| matrix.transform_point3(p)));
                world_tris.extend(lows[unique].tris.iter().map(|t| t.map(|v| v + base)));
            }
        }
        let world = Bvh::new(&world_positions, &world_tris);
        let own: Vec<Bvh> = if merged {
            Vec::new()
        } else {
            parallel_map(&lows, |_, low| Bvh::new(&low.positions, &low.tris))
        };
        let triangles: Vec<(usize, u32)> = lows
            .iter()
            .enumerate()
            .flat_map(|(u, low)| (0..low.tris.len() as u32).map(move |t| (u, t)))
            .collect();
        let mut found = parallel_map(&triangles, |_, &(u, t)| {
            let occluders: Vec<Occluder> = if merged {
                representatives[u]
                    .iter()
                    .map(|&object| Occluder { matrix: placement(object), bvh: &world, positions: &world_positions })
                    .collect()
            } else {
                vec![Occluder { matrix: Mat4::IDENTITY, bvh: &own[u], positions: &lows[u].positions }]
            };
            visible_points(&lows[u], t, &occluders, &rays, diagonal * 0.005, diagonal * 1e-4)
        })
        .into_iter();
        let seen: Vec<Seen> = lows
            .iter()
            .map(|low| {
                let points: Vec<Vec<(Vec3, f32)>> = found.by_ref().take(low.tris.len()).collect();
                Seen { keep: points.iter().map(|p| !p.is_empty()).collect(), points }
            })
            .collect();
        // The budget is for what gets exported. When hidden faces took a good part of it,
        // simplify once more with the budget raised by that share.
        let kept: usize = seen
            .iter()
            .zip(&uniques)
            .map(|(seen, unique)| seen.keep.iter().filter(|&&k| k).count() * unique.copies)
            .sum();
        pass += 1;
        if pass == 1 && squeezed && kept > 0 && kept < budget - budget / 10 {
            aim = (budget as f64 * total as f64 / kept as f64 * 0.97) as usize;
            continue;
        }
        break (lows, seen);
    };

    let lows: Vec<(LowMesh, Seen)> = lows.into_iter().zip(seen).collect();
    let charts = parallel_map(&lows, |i, (low, seen)| {
        (build_charts(low, seen), Bvh::new(&uniques[i].source.positions, &uniques[i].source.tris))
    });
    let unwrapped: Vec<Unwrapped> = lows
        .into_iter()
        .zip(charts)
        .map(|((low, _), (charts, index))| Unwrapped { low, charts, index })
        .collect();

    // Every chart of every distinct part, largest first so workers share the load evenly.
    let mut jobs: Vec<(usize, usize)> = unwrapped
        .iter()
        .enumerate()
        .flat_map(|(u, part)| (0..part.charts.len()).map(move |c| (u, c)))
        .collect();
    let area = |&(u, c): &(usize, usize)| {
        let extent = unwrapped[u].charts[c].extent;
        extent.x * extent.y
    };
    jobs.sort_unstable_by(|a, b| area(b).total_cmp(&area(a)));
    let total_area: f32 = jobs.iter().map(area).sum();
    let atlas_texels = (size as f32) * (size as f32);
    // A first look at half the texels the charts would get if all were painted alike:
    // is the chart one colour, and how finely is the original painted there?
    let estimate = if total_area > 0.0 { (atlas_texels * 0.6 / total_area).sqrt() } else { 1.0 };
    let probe = estimate * 0.5;
    let details: Vec<(Detail, f32)> = parallel_map(&jobs, |_, &(u, c)| {
        let part = &unwrapped[u];
        let chart = &part.charts[c];
        // Small charts are still looked at closely enough to see whether they are painted.
        let span = chart.extent.max_element().max(1e-9);
        let density = probe.max(8.0 / span).min(probe * 64.0).min(size as f32 / span);
        let mut tile = sample_chart(&part.low, chart, &uniques[u].source, &part.index, density, Pass::Probe, 1, false);
        let force_detail = bake_pbr
            && (uniques[u].source.has_pattern || uniques[u].source.tris.len() > part.low.tris.len());
        let detail = if tile.texture_density > 0.0 {
            Detail::Painted
        } else {
            let d = chart_detail(&tile);
            if force_detail && matches!(d, Detail::Flat(_)) { Detail::Smooth } else { d }
        };
        let sizes = &mut tile.source_sizes;
        let wanted = if sizes.is_empty() {
            density
        } else {
            // The finer third of the chart sets the pace for vertex-painted details.
            let third = sizes.len() / 3;
            let (_, fine, _) = sizes.select_nth_unstable_by(third, f32::total_cmp);
            TEXELS_PER_SOURCE_EDGE / fine.max(1e-9)
        };
        let max_density = (size.saturating_sub(2 * MARGIN).max(1) as f32) / span;
        let wanted = wanted.max(tile.texture_density).min(max_density);
        (detail, if detail == Detail::Smooth { wanted * 0.5 } else { wanted })
    });

    // Swatches for the flat colours (and ORM when baking PBR maps), then the densest layout.
    let mut swatches: Vec<([u8; 3], [u8; 3])> = details
        .iter()
        .zip(&jobs)
        .filter_map(|((d, _), &(u, _))| {
            let Detail::Flat(color) = d else { return None };
            let orm = if bake_pbr {
                let s = &uniques[u].source;
                [255u8, (s.roughness * 255.0).round() as u8, (s.metallic * 255.0).round() as u8]
            } else {
                [255, 128, 0]
            };
            Some((*color, orm))
        })
        .collect();
    swatches.sort_unstable();
    swatches.dedup();
    let layout = |share: f32, size: u32| {
        let mut sizes: Vec<(u32, u32)> = vec![(SWATCH, SWATCH); swatches.len()];
        for (job, (detail, wanted)) in jobs.iter().zip(&details) {
            if !matches!(detail, Detail::Flat(_)) {
                sizes.push(tile_size(unwrapped[job.0].charts[job.1].extent, wanted * share, MARGIN));
            }
        }
        pack(&sizes, size)
    };
    // `share` 1 gives every chart the texels its source detail asks for.
    let mut share = 0.0_f32;
    let mut places = layout(share, size)
        .ok_or("The parts have too many separate surfaces for this texture size; use a larger one")?;
    if let Some(found) = layout(1.0, size) {
        (places, share) = (found, 1.0);
        // `size` is the most the texture may take; a smaller one that holds the same
        // detail is better for the game.
        while size / 2 >= MIN_SIZE {
            let Some(found) = layout(1.0, size / 2) else { break };
            (places, size) = (found, size / 2);
        }
    } else {
        let (mut low, mut high) = (0.0_f32, 1.0_f32);
        // If `high` still exceeds the atlas even after many halvings, find a working lower bound first.
        let mut probe_share = 0.5_f32;
        for _ in 0..32 {
            match layout(probe_share, size) {
                Some(found) => {
                    places = found;
                    low = probe_share;
                    break;
                }
                None => {
                    high = probe_share;
                    probe_share *= 0.5;
                }
            }
        }
        for _ in 0..20 {
            let middle = (low + high) * 0.5;
            match layout(middle, size) {
                Some(found) => (places, low) = (found, middle),
                None => high = middle,
            }
        }
        share = low;
    }
    let painted = details.iter().any(|(d, _)| *d == Detail::Painted);
    let density = details
        .iter()
        .filter(|(d, _)| *d == Detail::Painted)
        .map(|(_, wanted)| wanted * share)
        .fold(0.0, f32::max);

    // Fill the atlas.
    let side = size as usize;
    let mut pixels = vec![[0u8; 3]; side * side];
    let mut filled = vec![false; side * side];
    let mut normal_pixels = if bake_pbr { vec![[128u8, 128, 255]; side * side] } else { Vec::new() };
    let mut normal_filled = if bake_pbr { vec![false; side * side] } else { Vec::new() };
    let mut orm_pixels = if bake_pbr { vec![[255u8, 128, 0]; side * side] } else { Vec::new() };
    let mut orm_filled = if bake_pbr { vec![false; side * side] } else { Vec::new() };
    for (&(swatch, orm), &(x, y)) in swatches.iter().zip(&places) {
        for row in y..y + SWATCH {
            for column in x..x + SWATCH {
                let texel = row as usize * side + column as usize;
                pixels[texel] = swatch;
                filled[texel] = true;
                if bake_pbr {
                    normal_pixels[texel] = [128, 128, 255];
                    normal_filled[texel] = true;
                    orm_pixels[texel] = orm;
                    orm_filled[texel] = true;
                }
            }
        }
    }
    let mut next_place = swatches.len();
    // Where each chart sits: the texel of its lower-left corner and its density, or the
    // centre of its swatch.
    let mut chart_places: Vec<Vec<(Vec2, f32)>> =
        unwrapped.iter().map(|part| vec![(Vec2::ZERO, 0.0); part.charts.len()]).collect();
    let mut to_sample: Vec<(usize, usize, f32, (u32, u32))> = Vec::new();
    for (job, (detail, wanted)) in jobs.iter().zip(&details) {
        match detail {
            Detail::Flat(color) => {
                let orm = if bake_pbr {
                    let s = &uniques[job.0].source;
                    [255u8, (s.roughness * 255.0).round() as u8, (s.metallic * 255.0).round() as u8]
                } else {
                    [255, 128, 0]
                };
                let (x, y) = places[swatches.binary_search(&(*color, orm)).expect("swatch exists")];
                let centre = Vec2::new(x as f32, y as f32) + SWATCH as f32 * 0.5;
                chart_places[job.0][job.1] = (centre, 0.0);
            }
            _ => {
                let (x, y) = places[next_place];
                next_place += 1;
                let chart_density = wanted * share;
                chart_places[job.0][job.1] =
                    (Vec2::new((x + MARGIN) as f32, (y + MARGIN) as f32), chart_density);
                to_sample.push((job.0, job.1, chart_density, (x, y)));
            }
        }
    }
    // With fewer texels than the source has detail, two by two samples per texel keep
    // fine painted lines from flickering in and out.
    let samples = if share < 0.99 { 2 } else { 1 };
    let tiles = parallel_map(&to_sample, |_, &(u, c, chart_density, _)| {
        let part = &unwrapped[u];
        sample_chart(&part.low, &part.charts[c], &uniques[u].source, &part.index, chart_density, Pass::Colour, samples, bake_pbr)
    });
    for (tile, &(_, _, _, (x, y))) in tiles.iter().zip(&to_sample) {
        for row in 0..tile.height {
            for column in 0..tile.width {
                let from = (row * tile.width + column) as usize;
                if tile.distance[from].is_finite() {
                    let texel = (y + row) as usize * side + (x + column) as usize;
                    pixels[texel] = srgb8(tile.colors[from]);
                    filled[texel] = true;
                    if bake_pbr {
                        normal_pixels[texel] = tile.normals[from];
                        normal_filled[texel] = true;
                        orm_pixels[texel] = tile.orm[from];
                        orm_filled[texel] = true;
                    }
                }
            }
        }
    }
    drop(tiles);
    dilate(&mut pixels, &mut filled, side, [255; 3]);
    let encode_rgb = |buf: &[[u8; 3]]| -> Result<Vec<u8>, String> {
        let mut out = Vec::new();
        use image::ImageEncoder;
        let encoder = image::codecs::png::PngEncoder::new_with_quality(
            &mut out,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        );
        encoder
            .write_image(bytemuck::cast_slice(buf), size, size, image::ExtendedColorType::Rgb8)
            .map_err(|e| format!("Could not encode the texture: {e}"))?;
        Ok(out)
    };
    let png = encode_rgb(&pixels)?;
    let normal_png = if bake_pbr {
        dilate(&mut normal_pixels, &mut normal_filled, side, [128, 128, 255]);
        Some(encode_rgb(&normal_pixels)?)
    } else {
        None
    };
    let orm_png = if bake_pbr {
        dilate(&mut orm_pixels, &mut orm_filled, side, [255, 128, 0]);
        Some(encode_rgb(&orm_pixels)?)
    } else {
        None
    };

    // Vertices: one per (position, chart, shading normal).
    let built: Vec<BakedPart> = parallel_map(&unwrapped, |u, part| {
        build_part(part, &chart_places[u], uniques[u].source.scale, uniques[u].smoothing, size as f32, bake_pbr)
    });
    let mut lod_parts = Vec::new();
    for level in 1..=lods.min(3) {
        let factor = 0.5_f32.powi(level as i32);
        let level_built: Vec<BakedPart> = parallel_map(&built, |_, part| {
            let tris = part.indices.len() / 3;
            let target = ((tris as f32) * factor).round().max(4.0) as usize;
            if target < tris { simplify_baked_part(part, target) } else { part.clone() }
        });
        lod_parts.push(object_unique.iter().map(|&u| level_built[u].clone()).collect());
    }
    let collision_parts = if keep_collision {
        object_unique.iter().map(|&u| {
            let low = &unwrapped[u].low;
            let scale = uniques[u].source.scale;
            BakedPart {
                positions: low.positions.iter().map(|&p| (p / scale).to_array()).collect(),
                indices: low.tris.iter().flatten().copied().collect(),
                ..Default::default()
            }
        }).collect()
    } else {
        Vec::new()
    };
    Ok(Bake {
        collision_parts,
        parts: object_unique.iter().map(|&u| built[u].clone()).collect(),
        lod_parts,
        png,
        normal_png,
        orm_png,
        size,
        texels_per_unit: density,
        painted,
        detail: share,
    })
}

/// Spreads colours into every empty texel from its nearest filled one.
fn dilate(pixels: &mut [[u8; 3]], filled: &mut [bool], side: usize, fallback: [u8; 3]) {
    let mut frontier: Vec<u32> = (0..filled.len() as u32).filter(|&i| filled[i as usize]).collect();
    if frontier.is_empty() {
        pixels.fill(fallback);
        return;
    }
    while !frontier.is_empty() {
        let mut next = Vec::new();
        for &texel in &frontier {
            let (x, y) = (texel as usize % side, texel as usize / side);
            let neighbours = [
                (x > 0).then(|| texel as usize - 1),
                (x + 1 < side).then(|| texel as usize + 1),
                (y > 0).then(|| texel as usize - side),
                (y + 1 < side).then(|| texel as usize + side),
            ];
            for neighbour in neighbours.into_iter().flatten() {
                if !filled[neighbour] {
                    filled[neighbour] = true;
                    pixels[neighbour] = pixels[texel as usize];
                    next.push(neighbour as u32);
                }
            }
        }
        frontier = next;
    }
}

fn build_part(
    part: &Unwrapped,
    places: &[(Vec2, f32)],
    scale: Vec3,
    smoothing: Option<f32>,
    size: f32,
    emit_tangents: bool,
) -> BakedPart {
    let low = &part.low;
    let normals: Vec<Vec3> = (0..low.tris.len() as u32).map(|t| triangle_normal(low, t)).collect();
    let crease_cos = smoothing.map(|angle| angle.to_radians().cos());
    let mut around: Vec<Vec<u32>> = if crease_cos.is_some() {
        vec![Vec::new(); low.positions.len()]
    } else {
        Vec::new()
    };
    if crease_cos.is_some() {
        for (t, tri) in low.tris.iter().enumerate() {
            for &v in tri {
                around[v as usize].push(t as u32);
            }
        }
    }
    let mut out = BakedPart::default();
    let mut lookup: HashMap<(u32, u32, [i16; 3]), u32> = HashMap::new();
    for (c, chart) in part.charts.iter().enumerate() {
        let (origin, density) = places[c];
        for (i, &t) in chart.tris.iter().enumerate() {
            let face = normals[t as usize].try_normalize().unwrap_or(Vec3::Y);
            for k in 0..3 {
                let v = low.tris[t as usize][k];
                let normal = if let Some(threshold) = crease_cos {
                    // Smooth across gentle edges, hard across sharp ones; weighted by area.
                    let mut sum = Vec3::ZERO;
                    for &other in &around[v as usize] {
                        let n = normals[other as usize];
                        if n.try_normalize().is_some_and(|unit| unit.dot(face) >= threshold) {
                            sum += n;
                        }
                    }
                    sum.try_normalize().unwrap_or(face)
                } else {
                    face
                };
                // Back to the part's local space, where normals scale inversely to lengths.
                let normal = (normal * scale).try_normalize().unwrap_or(face);
                let key = (v, c as u32, normal.to_array().map(|x| (x * 16000.0) as i16));
                let index = *lookup.entry(key).or_insert_with(|| {
                    out.positions.push((low.positions[v as usize] / scale).to_array());
                    out.normals.push(normal.to_array());
                    out.uvs.push(((origin + chart.corners[i][k] * density) / size).to_array());
                    if emit_tangents {
                        let u_local = (chart.u_dir / scale).try_normalize().unwrap_or(normal.any_orthonormal_vector());
                        let v_local = (chart.v_dir / scale).try_normalize().unwrap_or(normal.cross(u_local));
                        let t = (u_local - normal * u_local.dot(normal))
                            .try_normalize()
                            .unwrap_or_else(|| normal.any_orthonormal_vector());
                        let w = if normal.cross(t).dot(v_local) < 0.0 { -1.0 } else { 1.0 };
                        out.tangents.push([t.x, t.y, t.z, w]);
                    }
                    out.positions.len() as u32 - 1
                });
                out.indices.push(index);
            }
        }
    }
    out
}

/// Simplifies a baked part while keeping UV seams and chart boundaries pinned so UVs never tear.
pub fn simplify_baked_part(part: &BakedPart, target_tris: usize) -> BakedPart {
    let mut tris: Vec<[u32; 3]> = part
        .indices
        .chunks_exact(3)
        .map(|t| [t[0], t[1], t[2]])
        .collect();
    let mut alive_tris = tris.len();
    if alive_tris <= target_tris || part.positions.is_empty() {
        return part.clone();
    }

    let nverts = part.positions.len();
    let mut pos: Vec<Vec3> = part.positions.iter().map(|&p| Vec3::from(p)).collect();
    let mut norm: Vec<Vec3> = part.normals.iter().map(|&n| Vec3::from(n)).collect();
    let mut uv: Vec<Vec2> = part.uvs.iter().map(|&u| Vec2::from(u)).collect();
    let mut tan: Vec<[f32; 4]> = part.tangents.clone();

    // Pin boundary edges and vertices sharing a quantized position (UV seams / sharp creases).
    let mut pinned = vec![false; nverts];
    let mut pos_buckets: HashMap<[i64; 3], usize> = HashMap::new();
    for (vi, p) in pos.iter().enumerate() {
        let key = [(p.x * 1e4).round() as i64, (p.y * 1e4).round() as i64, (p.z * 1e4).round() as i64];
        if let Some(&prev) = pos_buckets.get(&key) {
            pinned[prev] = true;
            pinned[vi] = true;
        } else {
            pos_buckets.insert(key, vi);
        }
    }
    let mut edge_counts: HashMap<(u32, u32), usize> = HashMap::new();
    for t in &tris {
        for k in 0..3 {
            let (a, b) = (t[k], t[(k + 1) % 3]);
            let key = if a < b { (a, b) } else { (b, a) };
            *edge_counts.entry(key).or_insert(0) += 1;
        }
    }
    for (&(a, b), &count) in &edge_counts {
        if count == 1 {
            pinned[a as usize] = true;
            pinned[b as usize] = true;
        }
    }

    let mut alive = vec![true; tris.len()];
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); nverts];
    for (ti, t) in tris.iter().enumerate() {
        for &v in t {
            incident[v as usize].push(ti);
        }
    }

    let mut edges: Vec<(f32, u32, u32)> = edge_counts
        .keys()
        .filter(|&&(a, b)| !pinned[a as usize] || !pinned[b as usize])
        .map(|&(a, b)| (pos[a as usize].distance_squared(pos[b as usize]), a, b))
        .collect();
    edges.sort_by(|x, y| x.0.total_cmp(&y.0));

    let mut parent: Vec<u32> = (0..nverts as u32).collect();
    let find = |parent: &mut [u32], mut v: u32| -> u32 {
        while parent[v as usize] != v {
            parent[v as usize] = parent[parent[v as usize] as usize];
            v = parent[v as usize];
        }
        v
    };

    for (_, raw_a, raw_b) in edges {
        if alive_tris <= target_tris {
            break;
        }
        let mut a = find(&mut parent, raw_a);
        let mut b = find(&mut parent, raw_b);
        if a == b || (pinned[a as usize] && pinned[b as usize]) {
            continue;
        }
        // Always collapse unpinned `b` into `a` (preferring pinned vertex as `a`).
        if pinned[b as usize] {
            std::mem::swap(&mut a, &mut b);
        }
        let new_p = if pinned[a as usize] { pos[a as usize] } else { (pos[a as usize] + pos[b as usize]) * 0.5 };
        let new_uv = if pinned[a as usize] { uv[a as usize] } else { (uv[a as usize] + uv[b as usize]) * 0.5 };

        // Reject collapses that would flip any surviving adjacent triangle.
        let mut ok = true;
        let check = |ti: usize| -> bool {
            if !alive[ti] {
                return true;
            }
            let t = tris[ti];
            if t.contains(&a) && t.contains(&b) {
                return true;
            }
            let old = t.map(|v| pos[v as usize]);
            let old_n = (old[1] - old[0]).cross(old[2] - old[0]);
            if old_n.length_squared() < 1e-12 {
                return true;
            }
            let new = t.map(|v| if v == a || v == b { new_p } else { pos[v as usize] });
            let new_n = (new[1] - new[0]).cross(new[2] - new[0]);
            old_n.dot(new_n) > 0.1 * old_n.length() * new_n.length()
        };
        for &ti in incident[a as usize].iter().chain(&incident[b as usize]) {
            if !check(ti) {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }

        pos[a as usize] = new_p;
        uv[a as usize] = new_uv;
        if !pinned[a as usize] {
            norm[a as usize] = (norm[a as usize] + norm[b as usize]).try_normalize().unwrap_or(norm[a as usize]);
            if !tan.is_empty() {
                let ta = Vec3::new(tan[a as usize][0], tan[a as usize][1], tan[a as usize][2]);
                let tb = Vec3::new(tan[b as usize][0], tan[b as usize][1], tan[b as usize][2]);
                let tn = (ta + tb).try_normalize().unwrap_or(ta);
                tan[a as usize] = [tn.x, tn.y, tn.z, tan[a as usize][3]];
            }
        }
        parent[b as usize] = a;
        let b_tris = std::mem::take(&mut incident[b as usize]);
        for ti in b_tris {
            if !alive[ti] {
                continue;
            }
            for v in &mut tris[ti] {
                if *v == b {
                    *v = a;
                }
            }
            if tris[ti][0] == tris[ti][1] || tris[ti][1] == tris[ti][2] || tris[ti][2] == tris[ti][0] {
                alive[ti] = false;
                alive_tris -= 1;
            } else {
                incident[a as usize].push(ti);
            }
        }
    }

    let mut out = BakedPart::default();
    let mut remap: HashMap<u32, u32> = HashMap::new();
    for (ti, t) in tris.iter().enumerate() {
        if !alive[ti] {
            continue;
        }
        for &v in t {
            let nv = *remap.entry(v).or_insert_with(|| {
                let idx = out.positions.len() as u32;
                out.positions.push(pos[v as usize].to_array());
                out.normals.push(norm[v as usize].to_array());
                out.uvs.push(uv[v as usize].to_array());
                if !tan.is_empty() {
                    out.tangents.push(tan[v as usize]);
                }
                idx
            });
            out.indices.push(nv);
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::mesh::Mesh;
    use crate::scene::Scene;

    /// A densely tessellated unit cube whose +X side is painted with red and blue stripes.
    pub fn striped_block() -> Scene {
        let mut mesh = Mesh::cube(1.0);
        for _ in 0..4 {
            mesh.selected_faces = (0..mesh.faces.len()).collect();
            mesh.subdivide_or_loop_cut();
        }
        let colors: Vec<[f32; 3]> = mesh
            .positions
            .iter()
            .map(|p| {
                if p.x < 0.49 {
                    [0.8, 0.8, 0.8]
                } else if ((p.y + 0.5) * 4.0).floor() as i32 % 2 == 0 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0]
                }
            })
            .collect();
        mesh.colors = colors.into();
        let mut scene = Scene::empty();
        scene.add_mesh_object("Block", mesh, [1.0, 1.0, 1.0]);
        scene
    }

    #[test]
    fn flat_parts_simplify_to_their_shape() {
        let scene = striped_block();
        let source = Source::new(&scene.objects[0]);
        assert!(source.tris.len() > 2000);
        let welded = weld(&source);
        let log = Simplifier::new(&welded).run(1e-12);
        let low = replay(&welded, &log, log.len());
        assert_eq!(low.tris.len(), 12, "a cube needs 12 triangles");
        for p in &low.positions {
            assert!(p.abs().max_element() < 0.5 + 1e-4 && p.abs().min_element() > 0.5 - 1e-4, "{p}");
        }
        let seen = Seen { keep: vec![true; 12], points: vec![Vec::new(); 12] };
        assert_eq!(build_charts(&low, &seen).len(), 6);
    }

    #[test]
    fn closest_point_reads_the_painted_colour() {
        let scene = striped_block();
        let source = Source::new(&scene.objects[0]);
        let index = Bvh::new(&source.positions, &source.tris);
        let (red, size, _) = source.color_at(&index, Vec3::new(0.6, -0.4, 0.1), Vec3::X, Pass::Colour);
        let (blue, _, _) = source.color_at(&index, Vec3::new(0.6, -0.1, 0.1), Vec3::X, Pass::Colour);
        let (grey, _, _) = source.color_at(&index, Vec3::new(-0.7, 0.0, 0.0), Vec3::NEG_X, Pass::Colour);
        assert!((size - 1.0 / 16.0).abs() < 1e-4, "{size}");
        // A ray from inside the block is stopped; one from outside pointing away is not.
        assert!(index.blocked(&source.positions, Vec3::ZERO, Vec3::new(0.3, 0.2, 0.9)));
        assert!(!index.blocked(&source.positions, Vec3::new(0.0, 0.6, 0.0), Vec3::new(0.3, 0.2, 0.9)));
        assert!(red[0] > 0.9 && red[2] < 0.1, "{red:?}");
        assert!(blue[2] > 0.9 && blue[0] < 0.1, "{blue:?}");
        assert!((grey[0] - 0.8).abs() < 1e-3);
    }

    #[test]
    fn patterns_use_local_coordinates_and_sit_under_image_layers() {
        let mut wall = SceneObject::new_mesh(1, "Wall", Mesh::cube(1.0), [1.0, 0.0, 0.0]);
        wall.pattern = ProceduralPattern::Bricks;
        wall.secondary_color = [0.0, 0.0, 1.0];
        wall.texture_scale = 2.0;
        wall.transform.scale = Vec3::new(-3.0, 2.0, 0.01);
        wall.transform.rotation_deg.y = 90.0;
        wall.textures.push(TextureLayer {
            name: "Wash".into(),
            image: std::sync::Arc::new(crate::texture::TextureImage::new(1, 1, vec![0, 255, 0, 255]).unwrap()),
            origin: Vec3::new(-0.5, 0.5, 0.5),
            u_axis: Vec3::X,
            v_axis: Vec3::NEG_Y * 0.5,
            depth: 0.01,
            opacity: 0.5,
        });
        let source = Source::new(&wall);
        let index = Bvh::new(&source.positions, &source.tris);
        let sample = |x, y| source.color_at(&index, Vec3::new(x, y, 0.5) * source.scale, Vec3::Z, Pass::Colour);
        // Horizontal joints at y = ±0.25 in local space. Only the top half has the wash.
        let (washed, _, density) = sample(0.17, 0.25);
        assert!(Vec3::from(washed).abs_diff_eq(Vec3::new(0.0, 0.5, 0.5), 1e-5));
        assert!((density - 64.0).abs() < 1e-4, "wall thickness must not affect density");
        assert!(Vec3::from(sample(0.17, -0.25).0).abs_diff_eq(Vec3::Z, 1e-5));
        assert!(sample(0.17, -0.125).0[0] > 0.8);
    }

    #[test]
    fn only_matching_patterns_share_atlas_space() {
        let mut tile = SceneObject::new_mesh(1, "Tile", Mesh::plane(1.0, 1), [1.0, 0.0, 0.0]);
        let plain = source_key(&tile, false);
        tile.secondary_color = [0.0, 0.0, 1.0];
        assert_eq!(plain, source_key(&tile, false));
        tile.pattern = ProceduralPattern::Checker;
        let mut copy = tile.clone();
        copy.transform.translation = Vec3::X;
        copy.transform.rotation_deg.y = 90.0;
        let mut other = copy.clone();
        other.secondary_color = [0.0, 1.0, 0.0];
        let mut fine = tile.clone();
        fine.texture_scale *= 2.0;
        let mut bricks = tile.clone();
        bricks.pattern = ProceduralPattern::Bricks;
        let baked = bake(&[&tile, &copy, &other, &fine, &bricks], None, 512, false, false).unwrap();
        assert_eq!(baked.parts[0].uvs, baked.parts[1].uvs);
        for part in &baked.parts[2..] {
            assert_ne!(baked.parts[0].uvs, part.uvs);
        }
        let atlas = image::load_from_memory(&baked.png).unwrap().to_rgb8();
        for color in [[255, 0, 0], [0, 255, 0], [0, 0, 255]] {
            assert!(atlas.pixels().filter(|p| p.0 == color).count() > 100, "{color:?}");
        }
    }

    #[test]
    fn small_image_layers_keep_their_space_in_the_atlas() {
        use crate::texture::{TextureImage, TextureLayer};
        use std::sync::Arc;

        let mut scene = Scene::empty();
        scene.add_mesh_object("Crate", Mesh::cube(1.0), [0.4; 3]);
        let obj = &mut scene.objects[0];
        obj.textures.push(TextureLayer {
            name: "Decal".into(),
            image: Arc::new(TextureImage::new(32, 32, [255, 0, 0, 255].repeat(32 * 32)).unwrap()),
            origin: Vec3::new(0.217, 0.338, 0.5),
            u_axis: Vec3::X * 0.017,
            v_axis: Vec3::NEG_Y * 0.014,
            depth: 0.01,
            opacity: 1.0,
        });
        let baked = bake(&[obj], None, 512, false, false).unwrap();
        let atlas = image::load_from_memory(&baked.png).unwrap().to_rgb8();
        let red_texels = atlas
            .pixels()
            .filter(|p| p[0] > 220 && p[1] < 60 && p[2] < 60)
            .count();
        assert!(red_texels >= 20, "{red_texels} red texels");
    }

    #[test]
    fn hidden_faces_are_dropped_only_between_merged_parts() {
        let mut scene = striped_block();
        scene.add_mesh_object("Crate", Mesh::cube(1.0), [0.5, 0.4, 0.3]);
        scene.objects[1].transform.translation = Vec3::new(1.0, 0.0, 0.0);
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let triangles = |merged: bool| -> Vec<usize> {
            let baked = bake(&parts, None, 256, merged, false).unwrap();
            baked.parts.iter().map(|p| p.indices.len() / 3).collect()
        };
        // The two sides pressed together cannot be seen once the parts are one mesh.
        assert_eq!(triangles(true), [10, 10]);
        assert_eq!(triangles(false), [12, 12]);
    }

    #[test]
    fn baking_preserves_small_geometry() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("Small cube", Mesh::cube(1e-6), [1.0; 3]);
        let baked = bake(&[&scene.objects[0]], None, 64, false, false).unwrap();
        assert_eq!(baked.parts[0].indices.len(), 36);
    }

    #[test]
    fn charts_are_cropped_to_what_can_be_seen() {
        let low = LowMesh {
            positions: vec![Vec3::ZERO, Vec3::X, Vec3::new(1.0, 1.0, 0.0), Vec3::Y],
            tris: vec![[0, 1, 2], [0, 2, 3]],
        };
        let all = Seen { keep: vec![true; 2], points: vec![Vec::new(); 2] };
        let whole = &build_charts(&low, &all)[0];
        assert!((whole.extent - Vec2::ONE).length() < 1e-5);
        // Only a strip along one edge is visible: the chart shrinks to it.
        let strip = Seen {
            keep: vec![true; 2],
            points: vec![vec![(Vec3::new(0.3, 0.05, 0.0), 0.05), (Vec3::new(0.9, 0.1, 0.0), 0.05)], Vec::new()],
        };
        let cropped = &build_charts(&low, &strip)[0];
        assert_eq!(cropped.tris.len(), 2);
        assert!((cropped.extent - Vec2::new(0.7, 0.15)).length() < 1e-4, "{}", cropped.extent);
        // A triangle nothing sees is left out.
        let half = Seen { keep: vec![true, false], points: strip.points.clone() };
        assert_eq!(build_charts(&low, &half)[0].tris, [0]);
    }

    #[test]
    fn bake_shares_identical_parts_and_respects_the_budget() {
        let mut scene = striped_block();
        let copy = scene.objects[0].clone();
        scene.objects.push(copy);
        scene.objects[1].transform.translation = Vec3::new(3.0, 0.0, 0.0);
        scene.add_mesh_object("Ball", Mesh::sphere(1.0, 64, 48), [0.2, 0.6, 0.3]);
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let baked = bake(&parts, Some(400), 256, false, false).unwrap();
        let triangles: usize = baked.parts.iter().map(|p| p.indices.len() / 3).sum();
        assert!(triangles <= 400 && triangles > 200, "{triangles}");
        // The blocks stay boxes and the sphere takes the rest of the budget.
        assert_eq!(baked.parts[0].indices.len(), 36);
        assert_eq!(baked.parts[0].uvs, baked.parts[1].uvs);
        for part in &baked.parts {
            assert_eq!(part.uvs.len(), part.positions.len());
            assert!(part.uvs.iter().flatten().all(|&v| (0.0..=1.0).contains(&v)));
            assert!(part.normals.iter().all(|n| (Vec3::from(*n).length() - 1.0).abs() < 1e-3));
        }
        assert!(bake(&parts, None, 16, false, false).is_err());
    }

    #[test]
    fn simplify_preserves_unclamped_paint_colors_and_borders() {
        // Simulate a dark part (base 0.2) where half of the +X side was painted white (multiplier 5.0).
        let mut mesh = Mesh::cube(1.0);
        for _ in 0..2 {
            mesh.selected_faces = (0..mesh.faces.len()).collect();
            mesh.subdivide_or_loop_cut();
        }
        let colors: Vec<[f32; 3]> = mesh
            .positions
            .iter()
            .map(|p| if p.x > 0.49 && p.y > 0.0 { [5.0, 5.0, 5.0] } else { [1.0, 1.0, 1.0] })
            .collect();
        mesh.colors = colors.into();
        let simplified = simplify(&mesh, 24);
        assert!(
            simplified.mesh.colors.iter().any(|c| c[0] > 4.5 && c[1] > 4.5 && c[2] > 4.5),
            "unclamped bright paint_faces multipliers must survive simplify"
        );
    }

    #[test]
    fn weld_does_not_collapse_mesh_with_sliver_triangle() {
        let mut mesh = Mesh::cube(10.0);
        let base = mesh.positions.len();
        let positions = &mut *mesh.positions;
        positions.push(Vec3::new(0.0, 0.0, 0.0));
        positions.push(Vec3::new(1.0e-19, 0.0, 0.0));
        positions.push(Vec3::new(0.0, 10.0, 0.0));
        mesh.colors.extend([[1.0; 3]; 3]);
        mesh.faces.push(vec![base, base + 1, base + 2]);
        let obj = SceneObject::new_mesh(0, "Sliver", mesh, [1.0; 3]);
        let source = Source::new(&obj);
        let welded = weld(&source);
        // The 10m cube's 12 triangles must all survive intact.
        assert!(welded.tris.len() >= 12, "only {} tris survived", welded.tris.len());
        assert!(welded.positions.len() >= 8, "only {} verts survived", welded.positions.len());
    }

    #[test]
    fn bake_respects_flat_shading_and_does_not_collapse_high_density_charts() {
        let mut scene = Scene::empty();
        scene.add_mesh_object("FlatBall", Mesh::sphere(1.0, 16, 12), [0.8, 0.4, 0.2]);
        scene.objects[0].flat_shading = true;
        scene.add_mesh_object("SmoothBall", Mesh::sphere(1.0, 16, 12), [0.8, 0.4, 0.2]);
        scene.objects[1].flat_shading = false;
        scene.objects[1].sharp_angle = 80.0;
        let parts: Vec<&SceneObject> = scene.objects.iter().collect();
        let baked = bake(&parts, None, 128, false, false).unwrap();
        // Flat and smooth copies must not share the same baked vertex normals.
        assert!(
            baked.parts[0].positions.len() > baked.parts[1].positions.len(),
            "flat={} should split more vertices than smooth={}",
            baked.parts[0].positions.len(),
            baked.parts[1].positions.len()
        );

        // A painted mesh with a tiny high-density texture layer on a large face must not collapse
        // `detail` to 0.0 during the atlas packing search.
        let mut decal_scene = striped_block();
        let tiny_img = std::sync::Arc::new(
            crate::texture::TextureImage::new(64, 64, vec![255; 64 * 64 * 4]).unwrap(),
        );
        decal_scene.objects[0].textures.push(TextureLayer {
            name: "Tiny".into(),
            image: tiny_img,
            origin: Vec3::new(0.5, 0.00001, -0.00001),
            u_axis: Vec3::new(0.0, 0.0, 0.00002),
            v_axis: Vec3::new(0.0, -0.00002, 0.0),
            depth: 0.05,
            opacity: 1.0,
        });
        let baked_decal = bake(&[&decal_scene.objects[0]], None, 128, false, false).unwrap();
        assert!(baked_decal.detail > 0.0, "atlas packing must not collapse detail to 0");
    }
}
