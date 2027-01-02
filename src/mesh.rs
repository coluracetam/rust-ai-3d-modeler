use crate::camera::Ray;
use bytemuck::{Pod, Zeroable};
use glam::{Mat4, Quat, Vec3};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct GpuVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 3],
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EditElementMode {
    Vertex,
    Edge,
    Face,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RayHit {
    pub distance: f32,
    pub point: Vec3,
    pub normal: Vec3,
    pub face_idx: usize,
}

type QPt = (i32, i32, i32);

/// How close corners are to count as one, on parts of 1 m and more: for selecting and bevelling,
/// and for checking and smoothing.
pub const SELECT_WELD: f32 = 0.002;
pub const CHECK_WELD: f32 = 0.0005;

/// Rounds places to small cells, so that corners in nearly the same place count as one.
#[derive(Clone, Copy)]
pub struct WeldGrid {
    cells_per_metre: f32,
}

impl WeldGrid {
    #[inline]
    pub fn place(self, p: Vec3) -> QPt {
        let p = (p * self.cells_per_metre).round();
        (p.x as i32, p.y as i32, p.z as i32)
    }
}

/// Faces per bounding box in the raycast acceleration list.
const RAY_CHUNK: usize = 64;

/// Derived lookup structures, built lazily and reused until the mesh changes.
struct MeshDerived {
    key: (u64, u64),
    vert_faces: OnceLock<HashMap<QPt, Vec<usize>>>,
    edge_faces: OnceLock<HashMap<(QPt, QPt), Vec<usize>>>,
    bounds: OnceLock<(Vec3, Vec3)>,
    topology_hash: OnceLock<u64>,
    faces_by_signature: OnceLock<HashMap<u64, Option<usize>>>,
    /// Bounding box of every `RAY_CHUNK` consecutive faces.
    chunks: OnceLock<Vec<(Vec3, Vec3)>>,
}

/// Per-mesh cache keyed by geometry generations. Cloning yields an empty cache.
#[derive(Default)]
pub struct MeshCache(Mutex<Option<Arc<MeshDerived>>>);

impl Clone for MeshCache {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl std::fmt::Debug for MeshCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MeshCache")
    }
}

/// Entry distance of `ray` into an axis-aligned box, if it hits.
pub fn ray_box_entry(ray: &Ray, min: Vec3, max: Vec3) -> Option<f32> {
    let mut near = 0.0f32;
    let mut far = f32::INFINITY;
    for k in 0..3 {
        let o = ray.origin[k];
        let d = ray.direction[k];
        if d == 0.0 {
            if o < min[k] || o > max[k] {
                return None;
            }
        } else {
            let inv = 1.0 / d;
            let mut t0 = (min[k] - o) * inv;
            let mut t1 = (max[k] - o) * inv;
            if t0 > t1 {
                std::mem::swap(&mut t0, &mut t1);
            }
            near = near.max(t0);
            far = far.min(t1);
            if far < near {
                return None;
            }
        }
    }
    Some(near)
}

/// Copy-on-write storage for the large geometry arrays of a `Mesh`.
///
/// Reads go straight through; the first mutable access after a clone copies the data. This
/// makes cloning a scene (autosave snapshots, undo entries, revisions) cost a reference count
/// per array instead of a deep copy of millions of faces.
///
/// Every mutable access also gives the array a new `generation`, so callers can tell cheaply
/// whether geometry changed, including in-place edits that never call `Mesh::bump_version`.
pub struct Shared<T>(Arc<T>, u64);

fn next_generation() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

impl<T> Shared<T> {
    pub fn new(value: T) -> Self {
        Self(Arc::new(value), next_generation())
    }

    /// Changes whenever the contents may have changed; clones keep it until they are edited.
    pub fn generation(&self) -> u64 {
        self.1
    }

    /// Use the storage of `other` when the contents are equal.
    pub fn share_with(&mut self, other: &Self)
    where
        T: PartialEq,
    {
        if self == other {
            *self = other.clone();
        }
    }
}

impl<T: Default> Default for Shared<T> {
    fn default() -> Self {
        Self::new(T::default())
    }
}

impl<T: Serialize> Serialize for Shared<T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.as_ref().serialize(serializer)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Shared<T> {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        T::deserialize(deserializer).map(Self::new)
    }
}

impl<T> Clone for Shared<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), self.1)
    }
}

impl<T> From<T> for Shared<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> std::ops::Deref for Shared<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for Shared<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.1 = next_generation();
        Arc::make_mut(&mut self.0)
    }
}

impl<T: std::fmt::Debug> std::fmt::Debug for Shared<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: PartialEq> PartialEq for Shared<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || *self.0 == *other.0
    }
}

impl<'a, T> IntoIterator for &'a Shared<T>
where
    &'a T: IntoIterator,
{
    type Item = <&'a T as IntoIterator>::Item;
    type IntoIter = <&'a T as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        (&*self.0).into_iter()
    }
}

impl<'a, T: Clone> IntoIterator for &'a mut Shared<T>
where
    &'a mut T: IntoIterator,
{
    type Item = <&'a mut T as IntoIterator>::Item;
    type IntoIter = <&'a mut T as IntoIterator>::IntoIter;
    fn into_iter(self) -> Self::IntoIter {
        self.1 = next_generation();
        Arc::make_mut(&mut self.0).into_iter()
    }
}

impl<A> FromIterator<A> for Shared<Vec<A>> {
    fn from_iter<I: IntoIterator<Item = A>>(iter: I) -> Self {
        Self::new(iter.into_iter().collect())
    }
}

fn de_vec3s<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Shared<Vec<Vec3>>, D::Error> {
    crate::codec::vec3s::deserialize(d).map(Shared::new)
}

pub(crate) fn de_rgbs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Shared<Vec<[f32; 3]>>, D::Error> {
    crate::codec::rgbs::deserialize(d).map(Shared::new)
}

pub(crate) fn de_f32s<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Shared<Vec<f32>>, D::Error> {
    crate::codec::f32s::deserialize(d).map(Shared::new)
}

fn de_faces<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Shared<Vec<Vec<usize>>>, D::Error> {
    crate::codec::faces::deserialize(d).map(Shared::new)
}

/// Edges where the surface turns by more than this many degrees are drawn sharp unless a part
/// says otherwise. Matches what baking for export does.
pub const DEFAULT_SHARP_ANGLE: f32 = 40.0;

/// One corner of a face, for `Mesh::corner_normals`.
#[derive(Clone, Copy, Default)]
struct Corner {
    /// Its place among all face corners.
    slot: u32,
    /// The normal of its face.
    normal: Vec3,
    /// Its vertex, and the ones before and after it around the face.
    at: u32,
    before: u32,
    after: u32,
}

/// Group the corners around one point: two faces belong together when they share an edge there
/// across which the normal turns by no more than the angle whose cosine is `sharp`. Returns the
/// first corner of the group each corner is in.
fn gentle_groups(here: &[Corner], points: &[u32], sharp: f32) -> Vec<usize> {
    fn root(groups: &mut [usize], mut i: usize) -> usize {
        while groups[i] != i {
            groups[i] = groups[groups[i]];
            i = groups[i];
        }
        i
    }
    // The far ends of the edges leaving this point, with the corners beside each.
    let mut edges: Vec<(u32, usize)> = here
        .iter()
        .enumerate()
        .flat_map(|(i, c)| [(points[c.before as usize], i), (points[c.after as usize], i)])
        .collect();
    edges.sort_unstable();
    let mut groups: Vec<usize> = (0..here.len()).collect();
    for beside in edges.chunk_by(|a, b| a.0 == b.0) {
        for (k, &(_, i)) in beside.iter().enumerate() {
            if here[i].normal == Vec3::ZERO {
                continue;
            }
            for &(_, j) in &beside[k + 1..] {
                if here[j].normal != Vec3::ZERO && here[i].normal.dot(here[j].normal) >= sharp {
                    let (a, b) = (root(&mut groups, i), root(&mut groups, j));
                    groups[a.max(b)] = a.min(b);
                }
            }
        }
    }
    (0..here.len()).map(|i| root(&mut groups, i)).collect()
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Mesh {
    #[serde(serialize_with = "crate::codec::vec3s::serialize", deserialize_with = "de_vec3s")]
    pub positions: Shared<Vec<Vec3>>,
    #[serde(serialize_with = "crate::codec::vec3s::serialize", deserialize_with = "de_vec3s")]
    pub normals: Shared<Vec<Vec3>>,
    #[serde(serialize_with = "crate::codec::rgbs::serialize", deserialize_with = "de_rgbs")]
    pub colors: Shared<Vec<[f32; 3]>>,
    /// Each face is a polygon (typically 3 or 4 vertex indices in counter-clockwise order).
    #[serde(serialize_with = "crate::codec::faces::serialize", deserialize_with = "de_faces")]
    pub faces: Shared<Vec<Vec<usize>>>,

    #[serde(skip)]
    pub selected_vertices: HashSet<usize>,
    #[serde(skip)]
    pub selected_edges: HashSet<(usize, usize)>,
    #[serde(default)]
    pub selected_faces: HashSet<usize>,
    #[serde(skip)]
    pub version: u64,
    #[serde(skip)]
    cache: MeshCache,
}

impl Mesh {
    fn derived(&self) -> Arc<MeshDerived> {
        let key = self.geometry_stamp();
        let mut slot = self.cache.0.lock().unwrap_or_else(|e| e.into_inner());
        match &*slot {
            Some(d) if d.key == key => d.clone(),
            _ => {
                let d = Arc::new(MeshDerived {
                    key,
                    vert_faces: OnceLock::new(),
                    edge_faces: OnceLock::new(),
                    bounds: OnceLock::new(),
                    topology_hash: OnceLock::new(),
                    faces_by_signature: OnceLock::new(),
                    chunks: OnceLock::new(),
                });
                *slot = Some(d.clone());
                d
            }
        }
    }

    /// Drop the derived data explicitly.
    pub fn invalidate_caches(&self) {
        *self.cache.0.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn with_vert_faces<R>(&self, f: impl FnOnce(&HashMap<QPt, Vec<usize>>) -> R) -> R {
        let grid = self.weld_grid(SELECT_WELD);
        let d = self.derived();
        f(d.vert_faces.get_or_init(|| {
            let mut map: HashMap<QPt, Vec<usize>> = HashMap::new();
            for (fi, face) in self.faces.iter().enumerate() {
                for &vi in face {
                    if let Some(&p) = self.positions.get(vi) {
                        map.entry(grid.place(p)).or_default().push(fi);
                    }
                }
            }
            map
        }))
    }

    fn with_edge_faces<R>(&self, f: impl FnOnce(&HashMap<(QPt, QPt), Vec<usize>>) -> R) -> R {
        let grid = self.weld_grid(SELECT_WELD);
        let d = self.derived();
        f(d.edge_faces.get_or_init(|| {
            let mut map: HashMap<(QPt, QPt), Vec<usize>> = HashMap::new();
            for (fi, face) in self.faces.iter().enumerate() {
                let n = face.len();
                if n < 3 {
                    continue;
                }
                for i in 0..n {
                    if let (Some(&pa), Some(&pb)) = (
                        self.positions.get(face[i]),
                        self.positions.get(face[(i + 1) % n]),
                    ) {
                        map.entry(Self::edge_key(grid, pa, pb)).or_default().push(fi);
                    }
                }
            }
            map
        }))
    }

    fn edge_key(grid: WeldGrid, a: Vec3, b: Vec3) -> (QPt, QPt) {
        let (qa, qb) = (grid.place(a), grid.place(b));
        if qa <= qb { (qa, qb) } else { (qb, qa) }
    }

    fn chunk_bounds(&self) -> Arc<MeshDerived> {
        let d = self.derived();
        d.chunks.get_or_init(|| {
            self.faces
                .chunks(RAY_CHUNK)
                .map(|chunk| {
                    let mut lo = Vec3::splat(f32::INFINITY);
                    let mut hi = Vec3::splat(f32::NEG_INFINITY);
                    for &vi in chunk.iter().flatten() {
                        if let Some(&p) = self.positions.get(vi) {
                            lo = lo.min(p);
                            hi = hi.max(p);
                        }
                    }
                    (lo, hi)
                })
                .collect()
        });
        d
    }

    pub fn new(positions: Vec<Vec3>, faces: Vec<Vec<usize>>) -> Self {
        let count = positions.len();
        let mut mesh = Self {
            positions: positions.into(),
            normals: vec![Vec3::Y; count].into(),
            colors: vec![[1.0, 1.0, 1.0]; count].into(),
            faces: faces.into(),
            selected_vertices: HashSet::new(),
            selected_edges: HashSet::new(),
            selected_faces: HashSet::new(),
            version: 1,
            cache: MeshCache::default(),
        };
        mesh.recalculate_normals();
        mesh
    }

    /// Identifies the current vertex positions and faces. Unlike `version` it ignores selection
    /// changes, and it also catches in-place edits made without `bump_version`.
    pub fn geometry_stamp(&self) -> (u64, u64) {
        (self.positions.generation(), self.faces.generation())
    }

    #[inline]
    pub fn bump_version(&mut self) {
        static VERSION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(10);
        self.version = VERSION.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    /// Stable topology identity, independent of selection and rendering caches.
    pub fn topology_hash(&self) -> u64 {
        // Comment targets compare this on every lookup, so it is cached with the other derived data.
        *self.derived().topology_hash.get_or_init(|| self.compute_topology_hash())
    }

    fn compute_topology_hash(&self) -> u64 {
        let mut hash = 14695981039346656037u64;
        for n in std::iter::once(self.positions.len()).chain(
            self.faces
                .iter()
                .flat_map(|f| std::iter::once(f.len()).chain(f.iter().copied())),
        ) {
            for byte in (n as u64).to_le_bytes() {
                hash = (hash ^ byte as u64).wrapping_mul(1099511628211);
            }
        }
        hash
    }

    pub fn face_signature(&self, index: usize) -> u64 {
        let mut points: Vec<_> = self.faces[index]
            .iter()
            .map(|&i| {
                let p = self.positions[i] * 100000.0;
                (p.x.round() as i64, p.y.round() as i64, p.z.round() as i64)
            })
            .collect();
        points.sort_unstable();
        let mut hash = 14695981039346656037u64;
        for (x, y, z) in points {
            for v in [x, y, z] {
                for b in v.to_le_bytes() {
                    hash = (hash ^ b as u64).wrapping_mul(1099511628211);
                }
            }
        }
        hash
    }

    /// Remap face signatures to their current indices if each match is unique.
    pub fn remap_face_signatures(&self, signatures: &[u64]) -> Option<Vec<usize>> {
        let derived = self.derived();
        let faces = derived.faces_by_signature.get_or_init(|| {
            let mut faces = HashMap::with_capacity(self.faces.len());
            for index in 0..self.faces.len() {
                faces
                    .entry(self.face_signature(index))
                    .and_modify(|face| *face = None)
                    .or_insert(Some(index));
            }
            faces
        });
        signatures.iter().map(|signature| *faces.get(signature)?).collect()
    }

    /// Connected islands within the selected subset, including split imported vertices.
    /// Islands are ordered by their lowest face index; each island is sorted.
    pub fn selected_components(&self) -> Vec<Vec<usize>> {
        let mut faces: Vec<usize> = self
            .selected_faces
            .iter()
            .copied()
            .filter(|&i| i < self.faces.len())
            .collect();
        faces.sort_unstable();

        // Union-find over welded vertices; each vertex index is quantized and hashed only once.
        fn find(parent: &mut [u32], mut x: u32) -> u32 {
            while parent[x as usize] != x {
                parent[x as usize] = parent[parent[x as usize] as usize];
                x = parent[x as usize];
            }
            x
        }
        const UNSEEN: u32 = u32::MAX;
        let mut weld = vec![UNSEEN; self.positions.len()];
        let grid = self.weld_grid(SELECT_WELD);
        let mut ids: HashMap<(i32, i32, i32), u32> = HashMap::new();
        let mut parent: Vec<u32> = Vec::new();
        for &fi in &faces {
            let mut first = None;
            for &vi in &self.faces[fi] {
                if weld[vi] == UNSEEN {
                    let next = parent.len() as u32;
                    let id = *ids.entry(grid.place(self.positions[vi])).or_insert(next);
                    if id == next {
                        parent.push(next);
                    }
                    weld[vi] = id;
                }
                match first {
                    None => first = Some(weld[vi]),
                    Some(f) => {
                        let (ra, rb) = (find(&mut parent, f), find(&mut parent, weld[vi]));
                        if ra != rb {
                            parent[rb as usize] = ra;
                        }
                    }
                }
            }
        }

        let mut group_of_root = vec![usize::MAX; parent.len()];
        let mut result: Vec<Vec<usize>> = Vec::new();
        for &fi in &faces {
            let Some(&vi) = self.faces[fi].first() else {
                result.push(vec![fi]);
                continue;
            };
            let root = find(&mut parent, weld[vi]) as usize;
            if group_of_root[root] == usize::MAX {
                group_of_root[root] = result.len();
                result.push(Vec::new());
            }
            result[group_of_root[root]].push(fi);
        }
        result
    }

    pub fn canonical_edge(a: usize, b: usize) -> (usize, usize) {
        if a <= b { (a, b) } else { (b, a) }
    }

    pub fn unique_edges(&self) -> Vec<(usize, usize)> {
        let mut set = HashSet::new();
        for face in &self.faces {
            let n = face.len();
            if n < 2 {
                continue;
            }
            for i in 0..n {
                let a = face[i];
                let b = face[(i + 1) % n];
                set.insert(Self::canonical_edge(a, b));
            }
        }
        let mut edges: Vec<_> = set.into_iter().collect();
        edges.sort_unstable();
        edges
    }

    pub fn face_normal(&self, face_idx: usize) -> Vec3 {
        let Some(face) = self.faces.get(face_idx) else {
            return Vec3::Y;
        };
        if face.len() < 3 {
            return Vec3::Y;
        }
        self.face_area_vector(face_idx).normalize_or_zero()
    }

    /// The point of the surface closest to `p`, and the way the surface faces there. On an edge or
    /// a corner it is the face that points most along `facing`.
    pub fn nearest_surface(&self, p: Vec3, facing: Vec3) -> Option<(Vec3, Vec3)> {
        let tolerance = 1e-5 * (1.0 + p.length());
        let mut best: Option<(f32, f32, Vec3, Vec3)> = None;
        for face in self.faces.iter() {
            for triangle in self.face_triangles(face) {
                let [a, b, c] = triangle.map(|corner| self.positions[face[corner]]);
                let reach = best.map_or(f32::INFINITY, |(distance, ..)| distance + tolerance);
                if p.distance_squared(p.clamp(a.min(b).min(c), a.max(b).max(c))) > reach * reach {
                    continue;
                }
                let Some(normal) = (b - a).cross(c - a).try_normalize() else { continue };
                let [u, v, w] = crate::bvh::closest_bary(p, a, b, c);
                let point = a * u + b * v + c * w;
                let (distance, along) = (p.distance(point), normal.dot(facing));
                let closer = best.is_none_or(|(least, most, ..)| {
                    distance < least - tolerance || (distance <= least + tolerance && along > most)
                });
                if closer {
                    // Ties are measured from the closest one, so they do not add up.
                    let least = best.map_or(distance, |(least, ..)| least.min(distance));
                    best = Some((least, along, point, normal));
                }
            }
        }
        best.map(|(_, _, point, normal)| (point, normal))
    }

    /// The triangles that stand for `face` wherever it is drawn, picked, cut or exported, as
    /// places in `face`: a fan from its first corner, or from the second when `bent_fan_start`
    /// says so.
    pub fn face_triangles(&self, face: &[usize]) -> impl Iterator<Item = [usize; 3]> + use<> {
        let n = face.len();
        let start = self.bent_fan_start(face).unwrap_or(0);
        (1..n.max(2) - 1).map(move |i| [start, (start + i) % n, (start + i + 1) % n])
    }

    /// Where to start the fan of a four-sided face that is not flat; None for every other face.
    ///
    /// The two ways to split a bent face are different surfaces. Going by the order of the corners
    /// would split the two sides of a thin sheet differently, and the underside would show through
    /// the top. The diagonal further out, along the way the face points, keeps them apart.
    pub fn bent_fan_start(&self, face: &[usize]) -> Option<usize> {
        let &[a, b, c, d] = face else { return None };
        let [a, b, c, d] = [a, b, c, d].map(|v| self.positions[v]);
        let (ac, bd) = (c - a, d - b);
        // Square to both diagonals, so each of them lies at one height along it.
        let out = ac.cross(bd);
        let bend = (b - a).dot(out);
        let size = ac.length().max(bd.length());
        if !(bend.abs() > 1e-4 * size * out.length()) {
            return None;
        }
        // Next to an inward or straight corner only one diagonal gives two proper triangles.
        let proper = |t: [Vec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).dot(out) > 0.01 * out.length_squared();
        let from_first = proper([a, b, c]) && proper([a, c, d]);
        let from_second = proper([b, c, d]) && proper([b, d, a]);
        let second = if from_first == from_second { bend > 0.0 } else { from_second };
        Some(second as usize)
    }

    pub fn face_center(&self, face_idx: usize) -> Vec3 {
        let face = &self.faces[face_idx];
        if face.is_empty() {
            return Vec3::ZERO;
        }
        let sum: Vec3 = face.iter().map(|&idx| self.positions[idx]).sum();
        sum / (face.len() as f32)
    }

    pub fn recalculate_normals(&mut self) {
        if self.colors.len() < self.positions.len() {
            self.colors.resize(self.positions.len(), [1.0, 1.0, 1.0]);
        }
        let mut accum = vec![Vec3::ZERO; self.positions.len()];
        for (fi, face) in self.faces.iter().enumerate() {
            let n = self.face_normal(fi);
            for &vi in face {
                if vi < accum.len() {
                    accum[vi] += n;
                }
            }
        }
        self.normals = accum
            .into_iter()
            .map(|n| {
                if n.length_squared() > 1e-8 {
                    n.normalize()
                } else {
                    Vec3::Y
                }
            })
            .collect();
        self.bump_version();
    }

    /// The welded point of each vertex: vertices at exactly the same position share one. Parts
    /// split their vertices where the colour changes, and that alone must not make an edge sharp.
    fn welded_points(&self) -> (Vec<u32>, usize) {
        const EMPTY: u32 = u32::MAX;
        let size = (self.positions.len() * 2).next_power_of_two().max(16);
        let mut slots = vec![EMPTY; size];
        let mut firsts: Vec<Vec3> = Vec::with_capacity(self.positions.len());
        let points = self
            .positions
            .iter()
            .map(|&p| {
                // Adding 0 turns -0 into 0, which compares equal but has other bits.
                let [x, y, z] = (p + Vec3::ZERO).to_array().map(|v| v.to_bits() as u64);
                let hash = (x ^ y.rotate_left(21) ^ z.rotate_left(42)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                let mut slot = (hash >> 32) as usize & (size - 1);
                while slots[slot] != EMPTY && firsts[slots[slot] as usize] != p {
                    slot = (slot + 1) & (size - 1);
                }
                if slots[slot] == EMPTY {
                    slots[slot] = firsts.len() as u32;
                    firsts.push(p);
                }
                slots[slot]
            })
            .collect();
        (points, firsts.len())
    }

    /// One shading normal per face corner, in face order: smooth across gentle edges, and
    /// broken along edges where the surface turns by more than `sharp_angle` degrees.
    ///
    /// Around each point the faces are grouped by walking over its gentle edges, and every group
    /// gets the average of its faces, weighted by the angle each has there so that it does not
    /// matter how a flat side is divided. At 180 nothing is sharp and `normals` is used as is.
    pub fn corner_normals(&self, sharp_angle: f32) -> Vec<Vec3> {
        if sharp_angle >= 179.9 {
            let normal = |&v: &usize| self.normals.get(v).copied().unwrap_or(Vec3::Y);
            return self.faces.iter().flatten().map(normal).collect();
        }
        let usable = |face: &[usize]| face.len() >= 3 && face.iter().all(|&v| v < self.positions.len());
        let (points, point_count) = self.welded_points();

        // The corners at each point, back to back: point p owns starts[p]..starts[p + 1].
        let mut starts = vec![0usize; point_count + 2];
        for &v in self.faces.iter().filter(|f| usable(f)).flatten() {
            starts[points[v] as usize + 2] += 1;
        }
        for p in 2..starts.len() {
            starts[p] += starts[p - 1];
        }
        let mut corners = vec![Corner::default(); starts[point_count + 1]];
        let mut slot = 0;
        for (fi, face) in self.faces.iter().enumerate() {
            if usable(face) {
                let normal = self.face_normal(fi);
                for (i, &v) in face.iter().enumerate() {
                    let next = &mut starts[points[v] as usize + 1];
                    corners[*next] = Corner {
                        slot: (slot + i) as u32,
                        normal,
                        at: v as u32,
                        before: face[if i == 0 { face.len() - 1 } else { i - 1 }] as u32,
                        after: face[if i + 1 == face.len() { 0 } else { i + 1 }] as u32,
                    };
                    *next += 1;
                }
            }
            slot += face.len();
        }

        let mut out = vec![Vec3::Y; slot];
        let angle = sharp_angle.clamp(0.0, 180.0).to_radians();
        // A hair of slack, so the edges of a nine-sided column count as the 40 degrees they are.
        let sharp = angle.cos() - 1e-4;
        let surely_gentle = (angle * 0.5).cos();
        // A face without an area has no direction of its own.
        let flat = |c: &Corner| c.normal == Vec3::ZERO;
        let weighted = |c: &Corner| {
            let [at, before, after] = [c.at, c.before, c.after].map(|v| self.positions[v as usize]);
            let (a, b) = ((before - at).normalize_or_zero(), (after - at).normalize_or_zero());
            c.normal * a.dot(b).clamp(-1.0, 1.0).acos()
        };
        // The average of a group; exactly the face normal when its faces are parallel.
        let average = |group: &mut dyn Iterator<Item = &Corner>| {
            let (mut first, mut same, mut sum) = (Vec3::ZERO, true, Vec3::ZERO);
            for c in group.filter(|c| !flat(c)) {
                if first == Vec3::ZERO {
                    first = c.normal;
                }
                same &= c.normal == first;
                sum += weighted(c);
            }
            if same { first } else { sum.normalize_or(first) }
        };
        for p in 0..point_count {
            let here = &corners[starts[p]..starts[p + 1]];
            let Some(first) = here.iter().find(|c| !flat(c)).map(|c| c.normal) else { continue };
            // Most points lie on a flat or gently curved surface and need no grouping.
            let all = if here.iter().all(|c| c.normal == first) { first } else { average(&mut here.iter()) };
            if here.iter().all(|c| flat(c) || c.normal.dot(all) >= surely_gentle) {
                here.iter().for_each(|c| out[c.slot as usize] = all);
                continue;
            }
            let groups = gentle_groups(here, &points, sharp);
            for (i, c) in here.iter().enumerate() {
                if flat(c) {
                    out[c.slot as usize] = all;
                } else if groups[i] == i {
                    let mut members = here.iter().zip(&groups).filter(|&(_, &g)| g == i).map(|(c, _)| c);
                    let normal = average(&mut members);
                    for (c, _) in here.iter().zip(&groups).filter(|&(c, &g)| g == i && !flat(c)) {
                        out[c.slot as usize] = normal;
                    }
                }
            }
        }
        out
    }

    // =========================================================================
    // PRIMITIVE GENERATORS
    // =========================================================================

    pub fn cube(size: f32) -> Self {
        let h = size * 0.5;
        let positions = vec![
            Vec3::new(-h, -h, h),  // 0
            Vec3::new(h, -h, h),   // 1
            Vec3::new(h, h, h),    // 2
            Vec3::new(-h, h, h),   // 3
            Vec3::new(-h, -h, -h), // 4
            Vec3::new(h, -h, -h),  // 5
            Vec3::new(h, h, -h),   // 6
            Vec3::new(-h, h, -h),  // 7
        ];
        let faces = vec![
            vec![0, 1, 2, 3], // Front (+Z)
            vec![5, 4, 7, 6], // Back (-Z)
            vec![4, 0, 3, 7], // Left (-X)
            vec![1, 5, 6, 2], // Right (+X)
            vec![3, 2, 6, 7], // Top (+Y)
            vec![4, 5, 1, 0], // Bottom (-Y)
        ];
        Self::new(positions, faces)
    }

    pub fn plane(size: f32, subdivisions: usize) -> Self {
        let subs = subdivisions.max(1);
        let half = size * 0.5;
        let step = size / (subs as f32);
        let mut positions = Vec::with_capacity((subs + 1) * (subs + 1));
        for z in 0..=subs {
            for x in 0..=subs {
                let px = -half + (x as f32) * step;
                let pz = -half + (z as f32) * step;
                positions.push(Vec3::new(px, 0.0, pz));
            }
        }
        let mut faces = Vec::with_capacity(subs * subs);
        let row = subs + 1;
        for z in 0..subs {
            for x in 0..subs {
                let i0 = z * row + x;
                let i1 = i0 + 1;
                let i2 = (z + 1) * row + x + 1;
                let i3 = (z + 1) * row + x;
                faces.push(vec![i0, i3, i2, i1]);
            }
        }
        Self::new(positions, faces)
    }

    pub fn sphere(radius: f32, rings: usize, sectors: usize) -> Self {
        let rings = rings.max(4);
        let sectors = sectors.max(6);
        let mut positions = Vec::new();
        let mut faces = Vec::new();

        // Top pole (0)
        positions.push(Vec3::new(0.0, radius, 0.0));

        // Intermediate rings
        for r in 1..rings {
            let phi = std::f32::consts::PI * (r as f32) / (rings as f32);
            let y = radius * phi.cos();
            let ring_r = radius * phi.sin();
            for s in 0..sectors {
                let theta = 2.0 * std::f32::consts::PI * (s as f32) / (sectors as f32);
                let x = ring_r * theta.sin();
                let z = ring_r * theta.cos();
                positions.push(Vec3::new(x, y, z));
            }
        }

        // Bottom pole
        let bottom_idx = positions.len();
        positions.push(Vec3::new(0.0, -radius, 0.0));

        // Top cap triangles
        for s in 0..sectors {
            let next_s = (s + 1) % sectors;
            faces.push(vec![0, 1 + s, 1 + next_s]);
        }

        // Quad rings
        for r in 0..(rings - 2) {
            let ring_start = 1 + r * sectors;
            let next_ring_start = ring_start + sectors;
            for s in 0..sectors {
                let next_s = (s + 1) % sectors;
                faces.push(vec![
                    ring_start + s,
                    next_ring_start + s,
                    next_ring_start + next_s,
                    ring_start + next_s,
                ]);
            }
        }

        // Bottom cap triangles
        let last_ring_start = 1 + (rings - 2) * sectors;
        for s in 0..sectors {
            let next_s = (s + 1) % sectors;
            faces.push(vec![
                last_ring_start + s,
                bottom_idx,
                last_ring_start + next_s,
            ]);
        }

        Self::new(positions, faces)
    }

    pub fn cylinder(radius: f32, height: f32, segments: usize) -> Self {
        let segs = segments.max(6);
        let half_h = height * 0.5;
        let mut positions = Vec::new();
        let mut faces = Vec::new();

        // Top ring: 0..segs
        for s in 0..segs {
            let theta = 2.0 * std::f32::consts::PI * (s as f32) / (segs as f32);
            positions.push(Vec3::new(
                radius * theta.sin(),
                half_h,
                radius * theta.cos(),
            ));
        }
        // Bottom ring: segs..2*segs
        for s in 0..segs {
            let theta = 2.0 * std::f32::consts::PI * (s as f32) / (segs as f32);
            positions.push(Vec3::new(
                radius * theta.sin(),
                -half_h,
                radius * theta.cos(),
            ));
        }

        // Top center & bottom center for clean caps
        let top_center = positions.len();
        positions.push(Vec3::new(0.0, half_h, 0.0));
        let bottom_center = positions.len();
        positions.push(Vec3::new(0.0, -half_h, 0.0));

        for s in 0..segs {
            let next = (s + 1) % segs;
            // Side quad
            faces.push(vec![s, segs + s, segs + next, next]);
            // Top cap triangle
            faces.push(vec![top_center, s, next]);
            // Bottom cap triangle
            faces.push(vec![bottom_center, segs + next, segs + s]);
        }

        Self::new(positions, faces)
    }

    pub fn torus(
        major_radius: f32,
        minor_radius: f32,
        major_segments: usize,
        minor_segments: usize,
    ) -> Self {
        let maj = major_segments.max(8);
        let min = minor_segments.max(6);
        let mut positions = Vec::with_capacity(maj * min);
        let mut faces = Vec::with_capacity(maj * min);

        for i in 0..maj {
            let u = 2.0 * std::f32::consts::PI * (i as f32) / (maj as f32);
            let cos_u = u.cos();
            let sin_u = u.sin();
            for j in 0..min {
                let v = 2.0 * std::f32::consts::PI * (j as f32) / (min as f32);
                let cos_v = v.cos();
                let sin_v = v.sin();
                let r = major_radius + minor_radius * cos_v;
                let x = r * sin_u;
                let y = minor_radius * sin_v;
                let z = r * cos_u;
                positions.push(Vec3::new(x, y, z));
            }
        }

        for i in 0..maj {
            let next_i = (i + 1) % maj;
            for j in 0..min {
                let next_j = (j + 1) % min;
                let i0 = i * min + j;
                let i1 = next_i * min + j;
                let i2 = next_i * min + next_j;
                let i3 = i * min + next_j;
                faces.push(vec![i0, i1, i2, i3]);
            }
        }

        Self::new(positions, faces)
    }

    // =========================================================================
    // SELECTION & EDIT MODE OPERATIONS
    // =========================================================================

    pub fn clear_selection(&mut self) {
        self.selected_vertices.clear();
        self.selected_edges.clear();
        self.selected_faces.clear();
        self.bump_version();
    }

    pub fn select_all(&mut self, mode: EditElementMode) {
        match mode {
            EditElementMode::Vertex => {
                self.selected_vertices = (0..self.positions.len()).collect();
            }
            EditElementMode::Edge => {
                self.selected_edges = self.unique_edges().into_iter().collect();
            }
            EditElementMode::Face => {
                self.selected_faces = (0..self.faces.len()).collect();
            }
        }
        self.bump_version();
    }

    /// Returns the set of vertex indices affected by the current selection in `mode`.
    pub fn active_vertex_indices(&self, mode: EditElementMode) -> HashSet<usize> {
        let mut verts = HashSet::new();
        match mode {
            EditElementMode::Vertex => {
                verts.extend(&self.selected_vertices);
            }
            EditElementMode::Edge => {
                for &(a, b) in &self.selected_edges {
                    verts.insert(a);
                    verts.insert(b);
                }
            }
            EditElementMode::Face => {
                for &fi in &self.selected_faces {
                    if let Some(face) = self.faces.get(fi) {
                        verts.extend(face.iter().copied());
                    }
                }
            }
        }
        verts
    }

    /// Active vertices plus any coincident split vertices at the same position, so moving a
    /// painted or imported face does not detach it from neighbouring faces.
    fn welded_active_vertices(&self, mode: EditElementMode) -> HashSet<usize> {
        let verts = self.active_vertex_indices(mode);
        if verts.is_empty() {
            return verts;
        }
        let grid = self.weld_grid(CHECK_WELD);
        let keys: HashSet<QPt> = verts
            .iter()
            .filter_map(|&vi| self.positions.get(vi).map(|&p| grid.place(p)))
            .collect();
        (0..self.positions.len())
            .filter(|&vi| keys.contains(&grid.place(self.positions[vi])))
            .collect()
    }

    pub fn selection_centroid(&self, mode: EditElementMode) -> Option<Vec3> {
        let verts = self.active_vertex_indices(mode);
        if verts.is_empty() {
            return None;
        }
        let grid = self.weld_grid(CHECK_WELD);
        let mut seen = HashSet::new();
        let mut sum = Vec3::ZERO;
        let mut count = 0usize;
        for vi in verts {
            if let Some(&p) = self.positions.get(vi)
                && seen.insert(grid.place(p))
            {
                sum += p;
                count += 1;
            }
        }
        (count > 0).then(|| sum / (count as f32))
    }

    pub fn bounds(&self) -> (Vec3, Vec3) {
        if self.positions.is_empty() {
            return (Vec3::ZERO, Vec3::ZERO);
        }
        *self.derived().bounds.get_or_init(|| {
            let mut min_p = Vec3::splat(f32::MAX);
            let mut max_p = Vec3::splat(f32::MIN);
            for &p in &self.positions {
                min_p = min_p.min(p);
                max_p = max_p.max(p);
            }
            (min_p, max_p)
        })
    }

    /// Selects or unselects faces within `radius` of `local_center` (for 3D section brush/pin selection).
    pub fn select_faces_in_sphere(
        &mut self,
        local_center: Vec3,
        radius: f32,
        hit_face_idx: Option<usize>,
        additive: bool,
        subtract: bool,
    ) {
        if !additive && !subtract {
            self.selected_faces.clear();
            self.selected_vertices.clear();
            self.selected_edges.clear();
        }
        let r2 = (radius.max(0.01)) * (radius.max(0.01));
        for fi in 0..self.faces.len() {
            let fc = self.face_center(fi);
            let mut inside = fc.distance_squared(local_center) <= r2;
            if !inside {
                for &vi in &self.faces[fi] {
                    if let Some(&p) = self.positions.get(vi) {
                        if p.distance_squared(local_center) <= r2 {
                            inside = true;
                            break;
                        }
                    }
                }
            }
            if inside {
                if subtract {
                    self.selected_faces.remove(&fi);
                } else {
                    self.selected_faces.insert(fi);
                }
            }
        }
        if let Some(fi) = hit_face_idx {
            if fi < self.faces.len() {
                if subtract {
                    self.selected_faces.remove(&fi);
                } else {
                    self.selected_faces.insert(fi);
                }
            }
        }
        self.bump_version();
    }

    /// Computes `(centroid, avg_normal, bounds_min, bounds_max)` in local space for `selected_faces`.
    pub fn selected_faces_bounds_and_normal(&self) -> Option<(Vec3, Vec3, Vec3, Vec3)> {
        if self.selected_faces.is_empty() {
            return None;
        }
        let mut min_pt = Vec3::splat(f32::MAX);
        let mut max_pt = Vec3::splat(f32::MIN);
        let mut sum_pt = Vec3::ZERO;
        let mut v_count = 0usize;
        let mut sum_norm = Vec3::ZERO;

        for &fi in &self.selected_faces {
            if fi < self.faces.len() {
                sum_norm += self.face_normal(fi);
                for &vi in &self.faces[fi] {
                    if let Some(&p) = self.positions.get(vi) {
                        min_pt = min_pt.min(p);
                        max_pt = max_pt.max(p);
                        sum_pt += p;
                        v_count += 1;
                    }
                }
            }
        }
        if v_count == 0 {
            return None;
        }
        let centroid = sum_pt / (v_count as f32);
        let avg_norm = if sum_norm.length_squared() > 1e-6 {
            sum_norm.normalize()
        } else {
            Vec3::Y
        };
        Some((centroid, avg_norm, min_pt, max_pt))
    }

    /// `weld` on parts of 1 m and more, and the same share of the size of smaller ones, so that a
    /// 2 cm part keeps its details apart as a 2 m one does.
    pub fn weld_grid(&self, weld: f32) -> WeldGrid {
        let (min, max) = self.bounds();
        let size = (max - min).max_element();
        let cell = if size >= 1.0 {
            weld
        } else {
            // Not finer than the numbers themselves are that far from the origin.
            let finest = min.abs().max(max.abs()).max_element() * 2.5e-7;
            (size * weld).max(finest).max(1e-9)
        };
        WeldGrid { cells_per_metre: 1.0 / cell }
    }

    /// Finds all faces belonging to the connected 3D sub-part (island/component) containing `seed_face_idx`.
    /// Uses spatially welded vertex positions (see `weld_grid`) so faceted pieces with split vertices still group as one sub-part.
    pub fn compute_connected_component(&self, seed_face_idx: usize) -> HashSet<usize> {
        let mut result = HashSet::new();
        if seed_face_idx >= self.faces.len() {
            return result;
        }

        let grid = self.weld_grid(SELECT_WELD);
        self.with_vert_faces(|vert_to_faces| {
            let mut queue = std::collections::VecDeque::new();
            result.insert(seed_face_idx);
            queue.push_back(seed_face_idx);

            while let Some(curr) = queue.pop_front() {
                for &vi in &self.faces[curr] {
                    if let Some(&p) = self.positions.get(vi) {
                        if let Some(neighbors) = vert_to_faces.get(&grid.place(p)) {
                            for &nb in neighbors {
                                if result.insert(nb) {
                                    queue.push_back(nb);
                                }
                            }
                        }
                    }
                }
            }
        });

        result
    }

    /// Selects or unselects the connected 3D sub-part containing `seed_face_idx`.
    pub fn select_connected_component(
        &mut self,
        seed_face_idx: usize,
        additive: bool,
        subtract: bool,
    ) {
        let comp = self.compute_connected_component(seed_face_idx);
        self.apply_face_set_selection(&comp, additive, subtract);
    }

    /// Finds a contiguous surface patch starting at `seed_face_idx` bounded by sharp creases (`crease_angle_deg`).
    pub fn compute_smart_surface(
        &self,
        seed_face_idx: usize,
        crease_angle_deg: f32,
    ) -> HashSet<usize> {
        let grid = self.weld_grid(SELECT_WELD);
        let mut result = HashSet::new();
        if seed_face_idx >= self.faces.len() {
            return result;
        }

        let cos_step = crease_angle_deg.clamp(2.0, 90.0).to_radians().cos();
        let cos_seed = (crease_angle_deg * 1.75)
            .clamp(5.0, 88.0)
            .to_radians()
            .cos();
        let seed_normal = self.face_normal(seed_face_idx);

        self.with_edge_faces(|edge_to_faces| {
            let mut queue = std::collections::VecDeque::new();
            result.insert(seed_face_idx);
            queue.push_back(seed_face_idx);

            while let Some(curr) = queue.pop_front() {
                let curr_normal = self.face_normal(curr);
                let face = &self.faces[curr];
                let n = face.len();
                for i in 0..n {
                    let va = face[i];
                    let vb = face[(i + 1) % n];
                    if let (Some(&pa), Some(&pb)) = (self.positions.get(va), self.positions.get(vb))
                    {
                        let key = Self::edge_key(grid, pa, pb);
                        if let Some(neighbors) = edge_to_faces.get(&key) {
                            for &nb in neighbors {
                                if !result.contains(&nb) {
                                    let nb_normal = self.face_normal(nb);
                                    if curr_normal.dot(nb_normal) >= cos_step
                                        && seed_normal.dot(nb_normal) >= cos_seed
                                    {
                                        result.insert(nb);
                                        queue.push_back(nb);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        });

        result
    }

    /// Selects or unselects a contiguous crease-bounded surface patch starting at `seed_face_idx`.
    pub fn select_smart_surface(
        &mut self,
        seed_face_idx: usize,
        crease_angle_deg: f32,
        additive: bool,
        subtract: bool,
    ) {
        let patch = self.compute_smart_surface(seed_face_idx, crease_angle_deg);
        self.apply_face_set_selection(&patch, additive, subtract);
    }

    pub fn apply_face_set_selection(
        &mut self,
        faces_set: &HashSet<usize>,
        additive: bool,
        subtract: bool,
    ) {
        if !additive && !subtract {
            self.selected_faces.clear();
            self.selected_vertices.clear();
            self.selected_edges.clear();
        }
        for &fi in faces_set {
            if fi < self.faces.len() {
                if subtract {
                    self.selected_faces.remove(&fi);
                } else {
                    self.selected_faces.insert(fi);
                }
            }
        }
        self.bump_version();
    }

    /// Expands `selected_faces` by 1 ring of adjacent faces across shared vertices.
    pub fn grow_selection(&mut self) -> bool {
        if self.selected_faces.is_empty() {
            return false;
        }
        let before_len = self.selected_faces.len();
        let grid = self.weld_grid(SELECT_WELD);
        let mut active_qverts = HashSet::new();
        for &fi in &self.selected_faces {
            if let Some(face) = self.faces.get(fi) {
                for &vi in face {
                    if let Some(&p) = self.positions.get(vi) {
                        active_qverts.insert(grid.place(p));
                    }
                }
            }
        }
        for (fi, face) in self.faces.iter().enumerate() {
            if self.selected_faces.contains(&fi) {
                continue;
            }
            for &vi in face {
                if let Some(&p) = self.positions.get(vi) {
                    if active_qverts.contains(&grid.place(p)) {
                        self.selected_faces.insert(fi);
                        break;
                    }
                }
            }
        }
        self.bump_version();
        self.selected_faces.len() != before_len
    }

    /// Contracts `selected_faces` by removing faces that touch unselected faces.
    pub fn shrink_selection(&mut self) -> bool {
        if self.selected_faces.is_empty() {
            return false;
        }
        let grid = self.weld_grid(SELECT_WELD);
        let mut unselected_qverts = HashSet::new();
        for (fi, face) in self.faces.iter().enumerate() {
            if !self.selected_faces.contains(&fi) {
                for &vi in face {
                    if let Some(&p) = self.positions.get(vi) {
                        unselected_qverts.insert(grid.place(p));
                    }
                }
            }
        }
        let mut to_remove = Vec::new();
        for &fi in &self.selected_faces {
            if let Some(face) = self.faces.get(fi) {
                for &vi in face {
                    if let Some(&p) = self.positions.get(vi) {
                        if unselected_qverts.contains(&grid.place(p)) {
                            to_remove.push(fi);
                            break;
                        }
                    }
                }
            }
        }
        let changed = !to_remove.is_empty();
        for fi in to_remove {
            self.selected_faces.remove(&fi);
        }
        self.bump_version();
        changed
    }

    /// Builds 3D highlight wireframe lines for a subset of faces (used for live hover preview of sub-parts/surfaces).
    pub fn build_face_subset_lines(
        &self,
        face_indices: &HashSet<usize>,
        model_matrix: Mat4,
        color: [f32; 3],
    ) -> Vec<GpuVertex> {
        let mut seen_edges = HashSet::new();
        let mut lines = Vec::with_capacity(face_indices.len() * 6);
        for &fi in face_indices {
            let Some(face) = self.faces.get(fi) else {
                continue;
            };
            let n = face.len();
            if n < 3 {
                continue;
            }
            for i in 0..n {
                let a = face[i];
                let b = face[(i + 1) % n];
                let edge = Self::canonical_edge(a, b);
                if seen_edges.insert(edge) {
                    let pa = model_matrix.transform_point3(self.positions[a]);
                    let pb = model_matrix.transform_point3(self.positions[b]);
                    lines.push(GpuVertex {
                        position: pa.to_array(),
                        normal: [0.0, 1.0, 0.0],
                        color,
                    });
                    lines.push(GpuVertex {
                        position: pb.to_array(),
                        normal: [0.0, 1.0, 0.0],
                        color,
                    });
                }
            }
        }
        lines
    }

    pub fn translate_selected(&mut self, delta: Vec3, mode: EditElementMode) {
        let verts = self.welded_active_vertices(mode);
        for vi in verts {
            if let Some(p) = self.positions.get_mut(vi) {
                *p += delta;
            }
        }
        self.recalculate_normals();
    }

    pub fn scale_selected(&mut self, scale: Vec3, mode: EditElementMode) {
        let Some(center) = self.selection_centroid(mode) else {
            return;
        };
        let verts = self.welded_active_vertices(mode);
        for vi in verts {
            if let Some(p) = self.positions.get_mut(vi) {
                *p = center + (*p - center) * scale;
            }
        }
        self.recalculate_normals();
    }

    pub fn rotate_selected(&mut self, rotation: Quat, mode: EditElementMode) {
        let Some(center) = self.selection_centroid(mode) else {
            return;
        };
        let verts = self.welded_active_vertices(mode);
        for vi in verts {
            if let Some(p) = self.positions.get_mut(vi) {
                *p = center + rotation * (*p - center);
            }
        }
        self.recalculate_normals();
    }

    /// Raises the selected faces by `distance` and closes the gap with walls.
    ///
    /// Every connected region goes its own way, along its average normal. Where that cancels out,
    /// as on a band around a column, each corner moves away from its own faces instead. A closed
    /// region has no border to raise it from and stays; false when nothing could be raised.
    pub fn extrude_selected_faces(&mut self, distance: f32) -> bool {
        let (points, _) = self.welded_points();
        let mut raised = false;
        for region in self.selected_regions(&points) {
            // An edge is on the border when no face of the region has it the other way round.
            let edges = |mesh: &Self| -> Vec<(usize, usize)> {
                region.iter().map(|&fi| &mesh.faces[fi])
                    .flat_map(|f| (0..f.len()).map(|i| (f[i], f[(i + 1) % f.len()])))
                    .collect()
            };
            let edges = edges(self);
            let directed: HashSet<(u32, u32)> = edges.iter().map(|&(u, v)| (points[u], points[v])).collect();
            let border: Vec<(usize, usize)> = edges.into_iter()
                .filter(|&(u, v)| points[u] != points[v] && !directed.contains(&(points[v], points[u])))
                .collect();
            if border.is_empty() {
                continue;
            }
            raised = true;

            let normals: Vec<Vec3> = region.iter().map(|&fi| self.face_normal(fi)).collect();
            let average = normals.iter().sum::<Vec3>() / normals.len() as f32;
            let mut offsets: HashMap<u32, Vec3> = HashMap::new();
            if average.length() < 0.1 {
                // Each different normal counts once, however many faces share it.
                let mut around: HashMap<u32, Vec<Vec3>> = HashMap::new();
                for (&fi, &n) in region.iter().zip(&normals) {
                    for &vi in &self.faces[fi] {
                        let seen = around.entry(points[vi]).or_default();
                        if n != Vec3::ZERO && seen.iter().all(|s| s.dot(n) < 0.999) {
                            seen.push(n);
                        }
                    }
                }
                offsets.extend(around.into_iter().map(|(point, normals)| {
                    let way = normals.iter().sum::<Vec3>().normalize_or(normals.first().copied().unwrap_or(Vec3::Y));
                    // Further out at a corner, so that the faces themselves move by `distance`.
                    let slope = normals.iter().map(|n| way.dot(*n)).fold(1.0f32, f32::min).max(0.35);
                    (point, way * (distance / slope))
                }));
            }
            let straight = average.normalize_or(Vec3::Y);

            let mut raised_to: HashMap<usize, usize> = HashMap::new();
            for &fi in &region {
                for i in 0..self.faces[fi].len() {
                    let vi = self.faces[fi][i];
                    let new = *raised_to.entry(vi).or_insert_with(|| {
                        let offset = offsets.get(&points[vi]).copied().unwrap_or(straight * distance);
                        let color = self.colors.get(vi).copied().unwrap_or([0.78, 0.80, 0.84]);
                        let position = self.positions[vi] + offset;
                        self.positions.push(position);
                        self.normals.push(straight);
                        self.colors.push(color);
                        self.positions.len() - 1
                    });
                    self.faces[fi][i] = new;
                }
            }
            self.faces.extend(border.into_iter().map(|(u, v)| vec![u, v, raised_to[&v], raised_to[&u]]));
        }
        if raised {
            self.compact_unused_vertices();
            self.recalculate_normals();
        }
        raised
    }

    /// The selected faces in groups that are joined along edges.
    fn selected_regions(&self, points: &[u32]) -> Vec<Vec<usize>> {
        let mut selected: Vec<usize> = self.selected_faces.iter().copied()
            .filter(|&fi| self.faces.get(fi).is_some_and(|f| f.len() >= 3))
            .collect();
        selected.sort_unstable();
        let edges = |fi: usize| {
            let face = &self.faces[fi];
            (0..face.len()).map(move |i| {
                let (a, b) = (points[face[i]], points[face[(i + 1) % face.len()]]);
                (a.min(b), a.max(b))
            })
        };
        let mut at_edge: HashMap<(u32, u32), Vec<usize>> = HashMap::new();
        for &fi in &selected {
            for edge in edges(fi) {
                at_edge.entry(edge).or_default().push(fi);
            }
        }
        let mut seen: HashSet<usize> = HashSet::new();
        let mut regions = Vec::new();
        for &first in &selected {
            if !seen.insert(first) {
                continue;
            }
            let mut region = vec![first];
            let mut next = 0;
            while let Some(&fi) = region.get(next) {
                next += 1;
                for edge in edges(fi) {
                    // Every edge is looked at once.
                    for other in at_edge.remove(&edge).unwrap_or_default() {
                        if seen.insert(other) {
                            region.push(other);
                        }
                    }
                }
            }
            regions.push(region);
        }
        regions
    }

    /// Inset each selected face by `inset_factor` (in `0.05..0.95`) and optional `depth` offset along normal.
    pub fn inset_selected_faces(&mut self, inset_factor: f32, depth: f32) -> bool {
        if self.selected_faces.is_empty() {
            return false;
        }
        let factor = inset_factor.clamp(0.05, 0.95);
        let mut selected: Vec<usize> = self.selected_faces.iter().copied().collect();
        selected.sort_unstable();

        for fi in selected {
            if fi >= self.faces.len() {
                continue;
            }
            let old_face = self.faces[fi].clone();
            if old_face.len() < 3 {
                continue;
            }
            let center = self.face_center(fi);
            let normal = self.face_normal(fi);

            let mut new_ring = Vec::with_capacity(old_face.len());
            for &vi in &old_face {
                let p = self.positions[vi];
                let inset_pos = p.lerp(center, factor) + normal * depth;
                let color = self.colors.get(vi).copied().unwrap_or([0.78, 0.80, 0.84]);
                let new_vi = self.positions.len();
                self.positions.push(inset_pos);
                self.normals.push(normal);
                self.colors.push(color);
                new_ring.push(new_vi);
            }

            // Replace original face with the inner inset face
            self.faces[fi] = new_ring.clone();

            // Connect outer ring to inner ring with quad border faces
            let n = old_face.len();
            for i in 0..n {
                let next = (i + 1) % n;
                self.faces.push(vec![
                    old_face[i],
                    old_face[next],
                    new_ring[next],
                    new_ring[i],
                ]);
            }
        }

        self.recalculate_normals();
        true
    }

    /// Loop cut / Subdivide:
    /// If faces are selected (or all faces if none selected), subdivides quads into 4 quads and triangles into 3 quads / 4 triangles,
    /// inserting edge midpoints (loop cuts across quad strips). Faces next to them keep their shape
    /// and get the new corners on the shared edges, so that a closed part stays closed.
    pub fn subdivide_or_loop_cut(&mut self) -> bool {
        if self.faces.is_empty() {
            return false;
        }

        let target_faces: HashSet<usize> = if self.selected_faces.is_empty() {
            (0..self.faces.len()).collect()
        } else {
            self.selected_faces.clone()
        };

        let mut edge_midpoints: HashMap<(usize, usize), usize> = HashMap::new();
        let mut get_midpoint = |mesh: &mut Self, a: usize, b: usize| -> usize {
            let key = Self::canonical_edge(a, b);
            if let Some(&idx) = edge_midpoints.get(&key) {
                return idx;
            }
            let mid_pos = (mesh.positions[a] + mesh.positions[b]) * 0.5;
            let ca = mesh.colors.get(a).copied().unwrap_or([0.78, 0.80, 0.84]);
            let cb = mesh.colors.get(b).copied().unwrap_or([0.78, 0.80, 0.84]);
            let mid_col = [
                (ca[0] + cb[0]) * 0.5,
                (ca[1] + cb[1]) * 0.5,
                (ca[2] + cb[2]) * 0.5,
            ];
            let new_idx = mesh.positions.len();
            mesh.positions.push(mid_pos);
            mesh.normals.push(Vec3::Y);
            mesh.colors.push(mid_col);
            edge_midpoints.insert(key, new_idx);
            new_idx
        };

        let (points, _) = self.welded_points();
        let edge = |face: &[usize], i: usize| {
            let (a, b) = (points[face[i]], points[face[(i + 1) % face.len()]]);
            (a.min(b), a.max(b))
        };
        let divided: HashSet<(u32, u32)> = target_faces.iter()
            .filter_map(|&fi| self.faces.get(fi).filter(|f| f.len() >= 3))
            .flat_map(|face| (0..face.len()).map(|i| edge(face, i)))
            .collect();

        let mut new_faces = Vec::with_capacity(self.faces.len() * 4);
        let mut new_selected_faces = HashSet::new();

        for fi in 0..self.faces.len() {
            let face = self.faces[fi].clone();
            if !target_faces.contains(&fi) || face.len() < 3 {
                if face.len() < 3 || !(0..face.len()).any(|i| divided.contains(&edge(&face, i))) {
                    new_faces.push(face);
                    continue;
                }
                // The fan of the face as it was, for when no new corner is a better start.
                let first = self.bent_fan_start(&face).unwrap_or(0);
                let mut corners = Vec::with_capacity(face.len() * 2);
                for i in (0..face.len()).map(|i| (first + i) % face.len()) {
                    corners.push(face[i]);
                    if divided.contains(&edge(&face, i)) {
                        corners.push(get_midpoint(self, face[i], face[(i + 1) % face.len()]));
                    }
                }
                new_faces.push(self.start_at_best_corner(corners));
                continue;
            }

            let n = face.len();
            let center_pos = self.face_center(fi);
            let center_idx = self.positions.len();
            let c0 = self
                .colors
                .get(face[0])
                .copied()
                .unwrap_or([0.78, 0.80, 0.84]);
            self.positions.push(center_pos);
            self.normals.push(Vec3::Y);
            self.colors.push(c0);

            let mut mids = Vec::with_capacity(n);
            for i in 0..n {
                let a = face[i];
                let b = face[(i + 1) % n];
                mids.push(get_midpoint(self, a, b));
            }

            for i in 0..n {
                let prev = (i + n - 1) % n;
                let sub_face_idx = new_faces.len();
                new_faces.push(vec![face[i], mids[i], center_idx, mids[prev]]);
                if !self.selected_faces.is_empty() {
                    new_selected_faces.insert(sub_face_idx);
                }
            }
        }

        self.faces = new_faces.into();
        self.selected_faces = new_selected_faces;
        self.recalculate_normals();
        true
    }

    /// Turns a face so that the fan from its first corner has no empty or flipped triangle, if one
    /// of its corners allows that. A corner in the middle of an edge is a bad neighbour to start next to.
    fn start_at_best_corner(&self, mut face: Vec<usize>) -> Vec<usize> {
        let at = |i: usize| self.positions[face[i % face.len()]];
        let count = face.len();
        let whole: Vec3 = (1..count - 1).map(|i| (at(i) - at(0)).cross(at(i + 1) - at(0))).sum();
        let worst = |start: usize| {
            (1..count - 1)
                .map(|i| (at(start + i) - at(start)).cross(at(start + i + 1) - at(start)).dot(whole))
                .fold(f32::MAX, f32::min)
        };
        let good = 1e-4 * whole.length_squared();
        let start = (0..count).find(|&start| worst(start) > good).unwrap_or_else(|| {
            // At least the first triangle, which gives the face its normal.
            let first = |start: usize| (at(start + 1) - at(start)).cross(at(start + 2) - at(start)).dot(whole);
            (0..count).max_by(|&a, &b| first(a).total_cmp(&first(b))).unwrap_or(0)
        });
        face.rotate_left(start);
        face
    }

    /// Delete currently selected faces (or faces incident to selected vertices/edges).
    pub fn delete_selected(&mut self, mode: EditElementMode) -> bool {
        let before = self.faces.len();
        match mode {
            EditElementMode::Face => {
                if self.selected_faces.is_empty() {
                    return false;
                }
                let selected = self.selected_faces.clone();
                self.faces = self
                    .faces
                    .iter()
                    .enumerate()
                    .filter_map(|(i, f)| {
                        if !selected.contains(&i) {
                            Some(f.clone())
                        } else {
                            None
                        }
                    })
                    .collect();
                self.selected_faces.clear();
            }
            EditElementMode::Edge => {
                if self.selected_edges.is_empty() {
                    return false;
                }
                let sel_edges = self.selected_edges.clone();
                self.faces.retain(|f| {
                    let n = f.len();
                    for i in 0..n {
                        let e = Self::canonical_edge(f[i], f[(i + 1) % n]);
                        if sel_edges.contains(&e) {
                            return false;
                        }
                    }
                    true
                });
                self.selected_edges.clear();
            }
            EditElementMode::Vertex => {
                if self.selected_vertices.is_empty() {
                    return false;
                }
                let sel_verts = self.selected_vertices.clone();
                self.faces
                    .retain(|f| !f.iter().any(|vi| sel_verts.contains(vi)));
                self.selected_vertices.clear();
            }
        }
        let changed = self.faces.len() != before;
        if changed {
            self.compact_unused_vertices();
        }
        self.recalculate_normals();
        changed
    }

    /// Drops vertices no face refers to anymore so bounds and queries reflect remaining faces.
    pub(crate) fn compact_unused_vertices(&mut self) {
        let mut used = vec![false; self.positions.len()];
        for face in self.faces.iter() {
            for &vi in face {
                if let Some(slot) = used.get_mut(vi) {
                    *slot = true;
                }
            }
        }
        if used.iter().all(|&u| u) {
            return;
        }
        let mut remap = vec![usize::MAX; self.positions.len()];
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let mut colors = Vec::new();
        for (old, keep) in used.into_iter().enumerate() {
            if keep {
                remap[old] = positions.len();
                positions.push(self.positions[old]);
                normals.push(self.normals.get(old).copied().unwrap_or(Vec3::Y));
                colors.push(self.colors.get(old).copied().unwrap_or([1.0; 3]));
            }
        }
        for face in self.faces.iter_mut() {
            for vi in face.iter_mut() {
                if let Some(&new_vi) = remap.get(*vi)
                    && new_vi != usize::MAX
                {
                    *vi = new_vi;
                }
            }
        }
        self.selected_vertices = self
            .selected_vertices
            .iter()
            .filter_map(|&vi| remap.get(vi).copied().filter(|&n| n != usize::MAX))
            .collect();
        self.selected_edges = self
            .selected_edges
            .iter()
            .filter_map(|&(a, b)| {
                let na = remap.get(a).copied().filter(|&n| n != usize::MAX)?;
                let nb = remap.get(b).copied().filter(|&n| n != usize::MAX)?;
                Some(Self::canonical_edge(na, nb))
            })
            .collect();
        self.positions = positions.into();
        self.normals = normals.into();
        self.colors = colors.into();
    }

    // =========================================================================
    // RAYCASTING & PICKING
    // =========================================================================

    /// Möller–Trumbore ray-triangle intersection
    fn ray_triangle_intersect(ray: &Ray, v0: Vec3, v1: Vec3, v2: Vec3) -> Option<(f32, Vec3)> {
        let eps = 1e-6;
        let edge1 = v1 - v0;
        let edge2 = v2 - v0;
        let h = ray.direction.cross(edge2);
        let a = edge1.dot(h);
        if a.abs() < eps {
            return None;
        }
        let f = 1.0 / a;
        let s = ray.origin - v0;
        let u = f * s.dot(h);
        if !(0.0..=1.0).contains(&u) {
            return None;
        }
        let q = s.cross(edge1);
        let v = f * ray.direction.dot(q);
        if v < 0.0 || u + v > 1.0 {
            return None;
        }
        let t = f * edge2.dot(q);
        if t > eps {
            let normal = edge1.cross(edge2).normalize_or_zero();
            Some((t, normal))
        } else {
            None
        }
    }

    /// Intersect a local-space ray with the mesh. Returns the closest `RayHit`.
    pub fn ray_intersect(&self, local_ray: &Ray) -> Option<RayHit> {
        self.ray_intersect_filtered(local_ray, |_| true)
    }

    pub fn ray_intersect_filtered(
        &self,
        local_ray: &Ray,
        visible: impl Fn(Vec3) -> bool,
    ) -> Option<RayHit> {
        if self.faces.is_empty() {
            return None;
        }
        let (lo, hi) = self.bounds();
        let pad = (hi - lo).abs() * 1e-4 + Vec3::splat(1e-5);
        ray_box_entry(local_ray, lo - pad, hi + pad)?;
        let mut closest: Option<RayHit> = None;
        let derived = self.chunk_bounds();
        let chunks = derived.chunks.get().expect("chunk bounds built");

        for (ci, &(lo, hi)) in chunks.iter().enumerate() {
            let pad = (hi - lo).abs() * 1e-4 + Vec3::splat(1e-5);
            match ray_box_entry(local_ray, lo - pad, hi + pad) {
                Some(t) if closest.as_ref().is_none_or(|c| t <= c.distance) => {}
                _ => continue,
            }
            let start = ci * RAY_CHUNK;
            for (offset, face) in self.faces[start..(start + RAY_CHUNK).min(self.faces.len())]
                .iter()
                .enumerate()
            {
                let fi = start + offset;
                if face.len() < 3 {
                    continue;
                }
                for corners in self.face_triangles(face) {
                    let [v0, v1, v2] = corners.map(|c| self.positions[face[c]]);
                    if let Some((t, normal)) = Self::ray_triangle_intersect(local_ray, v0, v1, v2) {
                        if visible(local_ray.at(t))
                            && closest.as_ref().map_or(true, |c| t < c.distance)
                        {
                            closest = Some(RayHit {
                                distance: t,
                                point: local_ray.at(t),
                                normal,
                                face_idx: fi,
                            });
                        }
                    }
                }
            }
        }

        closest
    }

    /// Pick the closest vertex to `local_ray` within `max_radius`.
    pub fn pick_vertex(&self, local_ray: &Ray, max_radius: f32) -> Option<usize> {
        let mut best_vi = None;
        let mut best_dist = max_radius;
        for (vi, &pos) in self.positions.iter().enumerate() {
            let to_pt = pos - local_ray.origin;
            let t = to_pt.dot(local_ray.direction);
            if t < 0.0 {
                continue;
            }
            let closest_pt = local_ray.at(t);
            let perp_dist = (pos - closest_pt).length();
            if perp_dist < best_dist {
                best_dist = perp_dist;
                best_vi = Some(vi);
            }
        }
        best_vi
    }

    /// Pick the closest edge to `local_ray` within `max_radius`.
    pub fn pick_edge(&self, local_ray: &Ray, max_radius: f32) -> Option<(usize, usize)> {
        let mut best_edge = None;
        let mut best_dist = max_radius;

        for (a, b) in self.unique_edges() {
            let pa = self.positions[a];
            let pb = self.positions[b];
            let seg = pb - pa;
            let seg_len = seg.length();
            if seg_len < 1e-6 {
                continue;
            }
            let seg_dir = seg / seg_len;
            let t_seg = local_ray.closest_t_on_axis(pa, seg_dir).clamp(0.0, seg_len);
            let pt_on_seg = pa + seg_dir * t_seg;
            let t_ray = (pt_on_seg - local_ray.origin).dot(local_ray.direction);
            if t_ray < 0.0 {
                continue;
            }
            let pt_on_ray = local_ray.at(t_ray);
            let dist = (pt_on_seg - pt_on_ray).length();
            if dist < best_dist {
                best_dist = dist;
                best_edge = Some((a, b));
            }
        }
        best_edge
    }

    // =========================================================================
    // AI VERTEX COLOR BAKING (AMBIENT OCCLUSION, CAVITY WEAR & GRADIENTS)
    // =========================================================================

    pub fn reset_vertex_colors(&mut self, color: [f32; 3]) {
        self.colors = vec![color; self.positions.len()].into();
        self.bump_version();
    }

    /// Darkens hollows and undersides and highlights the edges that stick out, in the vertex
    /// colours. `model` places the part in the scene, where up is up.
    pub fn bake_ao_and_curvature(
        &mut self,
        model: Mat4,
        ao_strength: f32,
        wear_strength: f32,
        crevice_color: [f32; 3],
        wear_color: [f32; 3],
    ) {
        if self.positions.is_empty() {
            return;
        }
        self.colors.resize(self.positions.len(), [1.0; 3]);
        // Hard edges have separate vertices for each side, so the bends are measured per place.
        let (places, count) = self.welded_points();
        let mut normals = vec![Vec3::ZERO; count];
        // The way to the neighbours, the lengths of those edges, and how many there are.
        let mut around = vec![(Vec3::ZERO, 0.0_f32, 0.0_f32); count];
        let mut pieces: Vec<usize> = (0..count).collect();
        fn piece_of(pieces: &mut [usize], mut place: usize) -> usize {
            while pieces[place] != place {
                pieces[place] = pieces[pieces[place]];
                place = pieces[place];
            }
            place
        }
        for (fi, face) in self.faces.iter().enumerate() {
            let normal = self.face_normal(fi);
            for (i, &from) in face.iter().enumerate() {
                let to = face[(i + 1) % face.len()];
                let edge = self.positions[to] - self.positions[from];
                let (a, b) = (places[from] as usize, places[to] as usize);
                normals[a] += normal;
                for (place, edge) in [(a, edge), (b, -edge)] {
                    around[place].0 += edge;
                    around[place].1 += edge.length();
                    around[place].2 += 1.0;
                }
                let (a, b) = (piece_of(&mut pieces, a), piece_of(&mut pieces, b));
                pieces[a] = b;
            }
        }
        // Above 0 where the surface sticks out, below 0 in a hollow.
        let bends: Vec<f32> = around
            .iter()
            .zip(&normals)
            .map(|((way, length, edges), n)| {
                let mean = (length / edges.max(1.0)).max(1e-9);
                (-way.dot(n.normalize_or_zero()) / edges.max(1.0) / mean).clamp(-1.0, 1.0)
            })
            .collect();
        // Wear shows as a contrast with the rest of the piece. A plain box has only corners, and
        // highlighting them all would just make the whole box lighter.
        let mut least = vec![f32::MAX; count];
        for place in 0..count {
            let piece = piece_of(&mut pieces, place);
            least[piece] = least[piece].min(bends[place].max(0.0));
        }

        let (heights, facing) = self.heights_and_facing(model);
        for vi in 0..self.positions.len() {
            let place = places[vi] as usize;
            let under = (-facing[vi]).max(0.0) * 0.45 + (1.0 - heights[vi]) * 0.25;
            let hollow = ((-bends[place]).max(0.0) * 1.6 + under.clamp(0.0, 1.0)).clamp(0.0, 1.0);
            let ao = (hollow * ao_strength).clamp(0.0, 0.92);
            let ridge = (bends[place] - least[piece_of(&mut pieces, place)]).max(0.0);
            let wear = (ridge * 1.8 * wear_strength).clamp(0.0, 0.90);
            let color = Vec3::from(self.colors[vi]);
            let color = color.lerp(crevice_color.into(), ao).lerp(wear_color.into(), wear);
            self.colors[vi] = color.to_array();
        }
        self.bump_version();
    }

    /// For each vertex, how high it is in the part from 0 to 1, and how far it faces up from -1
    /// to 1, both in the scene.
    fn heights_and_facing(&self, model: Mat4) -> (Vec<f32>, Vec<f32>) {
        let heights: Vec<f32> = self.positions.iter().map(|&p| model.transform_point3(p).y).collect();
        let low = heights.iter().copied().fold(f32::MAX, f32::min);
        let high = heights.iter().copied().fold(f32::MIN, f32::max);
        let normal_matrix = model.inverse().transpose();
        let up = |n: &Vec3| normal_matrix.transform_vector3(*n).normalize_or(Vec3::Y).y;
        (
            heights.iter().map(|y| (y - low) / (high - low).max(1e-6)).collect(),
            (0..heights.len()).map(|vi| up(self.normals.get(vi).unwrap_or(&Vec3::Y))).collect(),
        )
    }

    /// Blends the vertex colours towards `bottom` at the foot of the part and `top` at its head;
    /// an end without a colour stays as it is.
    pub fn paint_gradient(&mut self, model: Mat4, bottom: Option<[f32; 3]>, top: Option<[f32; 3]>, blend: f32) {
        self.colors.resize(self.positions.len(), [1.0; 3]);
        let (heights, _) = self.heights_and_facing(model);
        for (color, height) in self.colors.iter_mut().zip(heights) {
            let own = Vec3::from(*color);
            let [bottom, top] = [bottom, top].map(|c| c.map_or(own, Vec3::from));
            *color = own.lerp(bottom.lerp(top, height), blend.clamp(0.0, 1.0)).to_array();
        }
        self.bump_version();
    }

    /// Covers what faces up in the scene, such as with snow, moss or dust. `threshold` is how far
    /// up a surface has to face, from -1 to 1. The coat ends at edges sharper than `sharp_angle`,
    /// where the vertices are split.
    pub fn paint_top_coat(&mut self, model: Mat4, sharp_angle: f32, coat: [f32; 3], threshold: f32, strength: f32) {
        self.colors.resize(self.positions.len(), [1.0; 3]);
        let mut corners = self.corner_normals(sharp_angle).into_iter();
        let normal_matrix = model.inverse().transpose();
        // The vertex to use for each cover at an original vertex, in thousandths.
        let mut covered: HashMap<(usize, i32), usize> = HashMap::new();
        let mut taken = vec![false; self.positions.len()];
        for vertex in self.faces.iter_mut().flatten() {
            let up = normal_matrix.transform_vector3(corners.next().unwrap_or(Vec3::Y)).normalize_or(Vec3::Y).y;
            let cover = ((up - threshold) / (1.0 - threshold).max(0.05)).clamp(0.0, 1.0) * strength.clamp(0.0, 1.0);
            let own = *vertex;
            *vertex = *covered.entry((own, (cover * 1000.0).round() as i32)).or_insert_with(|| {
                let color = Vec3::from(self.colors[own]).lerp(coat.into(), cover).to_array();
                if !std::mem::replace(&mut taken[own], true) {
                    // Painted below: the other corners here still start from its own colour.
                    return own;
                }
                let normal = self.normals.get(own).copied().unwrap_or(Vec3::Y);
                let position = self.positions[own];
                self.positions.push(position);
                self.normals.push(normal);
                self.colors.push(color);
                self.positions.len() - 1
            });
        }
        for ((own, cover), vertex) in covered {
            if own == vertex {
                self.colors[own] = Vec3::from(self.colors[own]).lerp(coat.into(), cover as f32 / 1000.0).to_array();
            }
        }
        self.bump_version();
    }

    // =========================================================================
    // GPU BUFFER GENERATION
    // =========================================================================

    /// Triangles for drawing. `smoothing` is the sharp edge angle (see `corner_normals`), or None
    /// to shade every face flat.
    pub fn build_gpu_triangles(&self, base_color: [f32; 3], smoothing: Option<f32>) -> Vec<GpuVertex> {
        let mut out = Vec::with_capacity(self.faces.len() * 6);
        let normals = smoothing.map(|angle| self.corner_normals(angle));
        let mut next_slot = 0;
        for (fi, face) in self.faces.iter().enumerate() {
            let slot = next_slot;
            next_slot += face.len();
            if face.len() < 3 {
                continue;
            }
            let is_face_selected = self.selected_faces.contains(&fi);
            let face_n = self.face_normal(fi);

            for corners in self.face_triangles(face) {
                for corner in corners {
                    let vi = face[corner];
                    let pos = self.positions[vi].to_array();
                    let norm = normals.as_ref().map_or(face_n, |n| n[slot + corner]).to_array();
                    let vc = self.colors.get(vi).copied().unwrap_or([1.0, 1.0, 1.0]);
                    let mut col = [
                        vc[0] * base_color[0],
                        vc[1] * base_color[1],
                        vc[2] * base_color[2],
                    ];
                    if is_face_selected {
                        // Studio accent (teal), strong enough to read on any material.
                        col = [
                            col[0] * 0.52 + 0.48 * 0.30,
                            col[1] * 0.52 + 0.48 * 0.92,
                            col[2] * 0.52 + 0.48 * 0.78,
                        ];
                    }
                    out.push(GpuVertex {
                        position: pos,
                        normal: norm,
                        color: col,
                    });
                }
            }
        }
        out
    }

    /// Border edges of the selected face region (welded by position), in local space.
    pub fn build_selection_outline(&self, color: [f32; 3]) -> Vec<GpuVertex> {
        // Rebuilt whenever the selection changes, so each vertex is welded (hashed) only once
        // and edges are matched by sorting rather than through a second hash map.
        const UNSEEN: u32 = u32::MAX;
        let mut weld = vec![UNSEEN; self.positions.len()];
        let grid = self.weld_grid(SELECT_WELD);
        let mut ids: HashMap<(i32, i32, i32), u32> = HashMap::new();
        // (welded a -> welded b, a, b) for every directed edge of the selected faces.
        let mut edges: Vec<(u64, u32, u32)> = Vec::new();
        for &fi in &self.selected_faces {
            let Some(face) = self.faces.get(fi) else { continue };
            for i in 0..face.len() {
                let (a, b) = (face[i], face[(i + 1) % face.len()]);
                for v in [a, b] {
                    if weld[v] == UNSEEN {
                        let next = ids.len() as u32;
                        weld[v] = *ids.entry(grid.place(self.positions[v])).or_insert(next);
                    }
                }
                if weld[a] != weld[b] {
                    edges.push((((weld[a] as u64) << 32) | weld[b] as u64, a as u32, b as u32));
                }
            }
        }
        edges.sort_unstable_by_key(|e| e.0);
        edges.dedup_by_key(|e| e.0);
        let mut lines = Vec::new();
        for &(key, a, b) in &edges {
            // An edge whose reverse is also present lies inside the region.
            let reverse = key.rotate_left(32);
            if edges.binary_search_by_key(&reverse, |e| e.0).is_ok() {
                continue;
            }
            for v in [a, b] {
                lines.push(GpuVertex {
                    position: self.positions[v as usize].to_array(),
                    normal: [0.0, 1.0, 0.0],
                    color,
                });
            }
        }
        lines
    }

    /// Builds line segments (`GpuVertex` pairs) for wireframe and selection highlights in world space.
    pub fn build_wireframe_lines(
        &self,
        model_matrix: Mat4,
        default_color: [f32; 3],
        highlight_selection: bool,
    ) -> Vec<GpuVertex> {
        let edges = self.unique_edges();
        let mut lines = Vec::with_capacity(edges.len() * 2);
        for (a, b) in edges {
            let pa = model_matrix.transform_point3(self.positions[a]);
            let pb = model_matrix.transform_point3(self.positions[b]);
            let is_sel = highlight_selection
                && (self.selected_edges.contains(&(a, b))
                    || (self.selected_vertices.contains(&a)
                        && self.selected_vertices.contains(&b)));
            let color = if is_sel {
                [1.0, 0.65, 0.1]
            } else {
                default_color
            };
            lines.push(GpuVertex {
                position: pa.to_array(),
                normal: [0.0, 1.0, 0.0],
                color,
            });
            lines.push(GpuVertex {
                position: pb.to_array(),
                normal: [0.0, 1.0, 0.0],
                color,
            });
        }
        lines
    }
}

/// What `Mesh::select_similar` compares against the faces already selected.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SimilarBy {
    /// Faces pointing the same way (tolerance in degrees).
    Normal,
    /// Faces of about the same size (tolerance as a fraction, 0.15 = within 15%).
    Area,
    /// Faces with about the same vertex colour (tolerance as RGB distance).
    Color,
}

impl SimilarBy {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "normal" | "direction" => Ok(Self::Normal),
            "area" | "size" => Ok(Self::Area),
            "color" | "colour" => Ok(Self::Color),
            other => Err(format!("Unknown similarity '{other}'. Use normal, area or color.")),
        }
    }

    pub fn default_tolerance(self) -> f32 {
        match self {
            Self::Normal => 8.0,
            Self::Area => 0.15,
            Self::Color => 0.08,
        }
    }
}

// =========================================================================
// SELECTION QUERIES (face picking, similarity, paths, volumes)
// =========================================================================
impl Mesh {
    pub fn face_area(&self, fi: usize) -> f32 {
        self.face_area_vector(fi).length()
    }

    /// The area of the whole face, pointing the way it faces.
    pub fn face_area_vector(&self, fi: usize) -> Vec3 {
        let Some(face) = self.faces.get(fi).filter(|face| face.len() >= 3) else { return Vec3::ZERO };
        let p0 = self.positions[face[0]];
        let mut sum = Vec3::ZERO;
        for i in 1..face.len() - 1 {
            sum += (self.positions[face[i]] - p0).cross(self.positions[face[i + 1]] - p0);
        }
        sum * 0.5
    }

    /// Average vertex colour of a face (white when the mesh has no vertex colours).
    pub fn face_color(&self, fi: usize) -> [f32; 3] {
        let Some(face) = self.faces.get(fi) else { return [1.0; 3] };
        let mut sum = Vec3::ZERO;
        for &vi in face {
            sum += Vec3::from_array(self.colors.get(vi).copied().unwrap_or([1.0; 3]));
        }
        (sum / face.len().max(1) as f32).to_array()
    }

    /// Select every unselected face and deselect the rest.
    pub fn invert_selection(&mut self) {
        let inverted: HashSet<usize> = (0..self.faces.len())
            .filter(|i| !self.selected_faces.contains(i))
            .collect();
        self.selected_faces = inverted;
        self.selected_vertices.clear();
        self.selected_edges.clear();
        self.bump_version();
    }

    /// Faces that resemble any currently selected face. Does not change the selection.
    pub fn compute_similar(&self, by: SimilarBy, tolerance: f32) -> HashSet<usize> {
        const MAX_REFERENCES: usize = 48;
        let mut out = HashSet::new();
        let selected: Vec<usize> = {
            let mut v: Vec<usize> = self
                .selected_faces
                .iter()
                .copied()
                .filter(|&i| i < self.faces.len())
                .collect();
            v.sort_unstable();
            v
        };
        if selected.is_empty() {
            return out;
        }
        match by {
            SimilarBy::Normal => {
                let min_dot = tolerance.clamp(0.0, 180.0).to_radians().cos();
                let mut refs: Vec<Vec3> = Vec::new();
                for &fi in &selected {
                    let n = self.face_normal(fi);
                    if n.length_squared() > 0.5 && !refs.iter().any(|r| r.dot(n) > 0.9995) {
                        refs.push(n);
                        if refs.len() >= MAX_REFERENCES {
                            break;
                        }
                    }
                }
                for fi in 0..self.faces.len() {
                    let n = self.face_normal(fi);
                    if refs.iter().any(|r| r.dot(n) >= min_dot) {
                        out.insert(fi);
                    }
                }
            }
            SimilarBy::Area => {
                let tol = tolerance.max(0.0);
                let mut refs: Vec<f32> = Vec::new();
                for &fi in &selected {
                    let a = self.face_area(fi);
                    if a > 1e-10 && !refs.iter().any(|r| (r - a).abs() <= r * 0.01) {
                        refs.push(a);
                        if refs.len() >= MAX_REFERENCES {
                            break;
                        }
                    }
                }
                for fi in 0..self.faces.len() {
                    let a = self.face_area(fi);
                    if refs.iter().any(|r| (r - a).abs() <= r * tol) {
                        out.insert(fi);
                    }
                }
            }
            SimilarBy::Color => {
                let mut refs: Vec<Vec3> = Vec::new();
                for &fi in &selected {
                    let c = Vec3::from_array(self.face_color(fi));
                    if !refs.iter().any(|r| r.distance(c) < 0.01) {
                        refs.push(c);
                        if refs.len() >= MAX_REFERENCES {
                            break;
                        }
                    }
                }
                for fi in 0..self.faces.len() {
                    let c = Vec3::from_array(self.face_color(fi));
                    if refs.iter().any(|r| r.distance(c) <= tolerance) {
                        out.insert(fi);
                    }
                }
            }
        }
        out
    }

    /// Add every face that resembles the current selection. Returns how many were added.
    pub fn select_similar(&mut self, by: SimilarBy, tolerance: f32) -> usize {
        let similar = self.compute_similar(by, tolerance);
        let before = self.selected_faces.len();
        self.selected_faces.extend(similar);
        self.bump_version();
        self.selected_faces.len() - before
    }

    /// Faces sharing an edge with `fi` (welded by position).
    pub fn face_neighbors(&self, fi: usize) -> Vec<usize> {
        let grid = self.weld_grid(SELECT_WELD);
        let Some(face) = self.faces.get(fi) else { return Vec::new() };
        let n = face.len();
        self.with_edge_faces(|edges| {
            let mut out = Vec::new();
            for i in 0..n {
                let key = Self::edge_key(grid, self.positions[face[i]], self.positions[face[(i + 1) % n]]);
                if let Some(list) = edges.get(&key) {
                    for &other in list {
                        if other != fi && !out.contains(&other) {
                            out.push(other);
                        }
                    }
                }
            }
            out
        })
    }

    /// Shortest chain of edge-adjacent faces from `from` to `to`, both included.
    pub fn face_path(&self, from: usize, to: usize) -> Option<Vec<usize>> {
        use std::cmp::Reverse;
        use std::collections::BinaryHeap;
        if from >= self.faces.len() || to >= self.faces.len() {
            return None;
        }
        if from == to {
            return Some(vec![from]);
        }
        let mut dist: HashMap<usize, f32> = HashMap::new();
        let mut prev: HashMap<usize, usize> = HashMap::new();
        // Distances are non-negative, so their bit patterns order the same way.
        let mut heap = BinaryHeap::new();
        dist.insert(from, 0.0);
        heap.push(Reverse((0u32, from)));
        while let Some(Reverse((bits, fi))) = heap.pop() {
            let d = f32::from_bits(bits);
            if fi == to {
                let mut path = vec![to];
                let mut cur = to;
                while let Some(&p) = prev.get(&cur) {
                    path.push(p);
                    cur = p;
                }
                path.reverse();
                return Some(path);
            }
            if d > dist.get(&fi).copied().unwrap_or(f32::INFINITY) {
                continue;
            }
            let centre = self.face_center(fi);
            for next in self.face_neighbors(fi) {
                let nd = d + centre.distance(self.face_center(next));
                if nd < dist.get(&next).copied().unwrap_or(f32::INFINITY) {
                    dist.insert(next, nd);
                    prev.insert(next, fi);
                    heap.push(Reverse((nd.to_bits(), next)));
                }
            }
        }
        None
    }

    /// Faces whose centre, moved to world space by `model`, lies inside the world box.
    pub fn faces_in_world_box(&self, model: Mat4, min: Vec3, max: Vec3) -> HashSet<usize> {
        (0..self.faces.len())
            .filter(|&fi| {
                if self.faces[fi].len() < 3 {
                    return false;
                }
                let c = model.transform_point3(self.face_center(fi));
                c.cmpge(min).all() && c.cmple(max).all()
            })
            .collect()
    }
}

#[cfg(test)]
mod face_edit_tests {
    use super::*;
    use crate::modeling::signed_volume;

    /// How many edges are not shared by exactly two faces that run opposite ways, by position.
    fn open_edges(mesh: &Mesh) -> usize {
        let (points, _) = mesh.welded_points();
        let mut edges: HashMap<(u32, u32), i32> = HashMap::new();
        for face in mesh.faces.iter() {
            for i in 0..face.len() {
                let (a, b) = (points[face[i]], points[face[(i + 1) % face.len()]]);
                *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        edges.values().filter(|&&n| n != 0).count()
    }

    fn select(mut mesh: Mesh, faces: impl IntoIterator<Item = usize>) -> Mesh {
        mesh.selected_faces = faces.into_iter().collect();
        mesh
    }

    /// The same shape with corners of its own for every face, as in imported files.
    fn split(mesh: &Mesh) -> Mesh {
        let positions = mesh.faces.iter().flatten().map(|&v| mesh.positions[v]).collect();
        let mut next = 0;
        let faces = mesh.faces.iter().map(|f| f.iter().map(|_| { next += 1; next - 1 }).collect()).collect();
        Mesh::new(positions, faces)
    }

    #[test]
    fn dividing_some_faces_keeps_the_part_closed() {
        let shapes = [Mesh::cube(1.0), Mesh::sphere(1.0, 8, 12), Mesh::cylinder(0.5, 1.0, 9), Mesh::torus(1.0, 0.3, 12, 8)];
        for mesh in shapes.iter().flat_map(|m| [m.clone(), split(m)]) {
            for chosen in [vec![0], vec![0, 1], vec![1, 4, 5]] {
                let mut divided = select(mesh.clone(), chosen.clone());
                let corners: usize = chosen.iter().map(|&f| mesh.faces[f].len()).sum();
                assert!(divided.subdivide_or_loop_cut());
                assert_eq!(divided.faces.len(), mesh.faces.len() - chosen.len() + corners);
                assert_eq!(divided.selected_faces.len(), corners);
                assert_eq!(open_edges(&divided), 0);
                assert!((signed_volume(&divided) - signed_volume(&mesh)).abs() < 2e-2 * signed_volume(&mesh));
                // No face lost its direction to a corner in the middle of an edge.
                assert!((0..divided.faces.len()).all(|f| divided.face_normal(f).length() > 0.99));
                for face in divided.faces.iter() {
                    for t in divided.face_triangles(face) {
                        let [a, b, c] = t.map(|i| divided.positions[face[i]]);
                        assert!((b - a).cross(c - a).length() > 1e-6, "empty triangle in {face:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn every_region_is_raised_its_own_way() {
        // Faces 0 and 1 of a cube are opposite sides: the average of their normals is nothing.
        for cube in [Mesh::cube(1.0), split(&Mesh::cube(1.0))] {
            let mut mesh = select(cube.clone(), [0, 1]);
            assert!(mesh.face_normal(0).dot(mesh.face_normal(1)) < -0.99);
            assert!(mesh.extrude_selected_faces(0.5));
            assert!((signed_volume(&mesh) - 2.0).abs() < 1e-5, "{}", signed_volume(&mesh));
            assert_eq!((mesh.faces.len(), open_edges(&mesh)), (14, 0));
            // Two sides that meet move together, with no wall between them.
            let next = (1..6).find(|&f| mesh.face_normal(0).dot(cube.face_normal(f)).abs() < 0.1).unwrap();
            let mut mesh = select(cube.clone(), [0, next]);
            assert!(mesh.extrude_selected_faces(0.5));
            assert_eq!((mesh.faces.len(), open_edges(&mesh)), (12, 0));
            // The four sides around: each moves out by the distance.
            let sides = (0..6).filter(|&f| cube.face_normal(f).y.abs() < 0.1);
            let mut mesh = select(cube.clone(), sides);
            assert!(mesh.extrude_selected_faces(0.5));
            let (min, max) = mesh.bounds();
            assert!((max - min - Vec3::new(2.0, 1.0, 2.0)).length() < 1e-5, "{min} {max}");
            assert_eq!(open_edges(&mesh), 0);
            // All of it has no border.
            let mut mesh = select(cube.clone(), 0..6);
            assert!(!mesh.extrude_selected_faces(0.5));
            assert_eq!(mesh.positions[..], cube.positions[..]);
        }
    }

    #[test]
    fn moving_scaling_and_rotating_selected_faces_keeps_split_meshes_closed() {
        let mut painted = Mesh::cube(1.0);
        crate::modeling_ops::paint_faces(&mut painted, &HashSet::from([4]), [1.0, 0.0, 0.0], 1.0);
        assert!(painted.positions.len() > 8);

        for base in [Mesh::cube(1.0), split(&Mesh::cube(1.0)), painted] {
            let mut translated = select(base.clone(), [4]);
            translated.translate_selected(Vec3::new(0.0, 0.5, 0.0), EditElementMode::Face);
            assert_eq!(open_edges(&translated), 0);
            assert!((signed_volume(&translated) - 1.5).abs() < 1e-5, "{}", signed_volume(&translated));

            let mut scaled = select(base.clone(), [4]);
            scaled.scale_selected(Vec3::new(0.5, 1.0, 0.5), EditElementMode::Face);
            assert_eq!(open_edges(&scaled), 0);
            // Frustum of height 1 with base area 1 and top area 0.25: V = (1 + 0.25 + 0.5) / 3.
            let expected_vol = (1.0 + 0.25 + 0.5) / 3.0;
            assert!((signed_volume(&scaled) - expected_vol).abs() < 1e-5, "{}", signed_volume(&scaled));

            let mut rotated = select(base.clone(), [4]);
            rotated.rotate_selected(Quat::from_rotation_y(std::f32::consts::FRAC_PI_4), EditElementMode::Face);
            assert_eq!(open_edges(&rotated), 0);

            // Centroid of two adjacent split faces matches the welded cube's geometric centroid.
            let welded_c = select(Mesh::cube(1.0), [0, 4]).selection_centroid(EditElementMode::Face).unwrap();
            let split_c = select(base.clone(), [0, 4]).selection_centroid(EditElementMode::Face).unwrap();
            assert!(welded_c.distance(split_c) < 1e-5, "{welded_c} vs {split_c}");
        }
    }

    #[test]
    fn deleting_selected_faces_compacts_unused_vertices_and_shrinks_bounds() {
        // Two stacked cubes: deleting the top cube's faces drops its orphaned vertices and bounds.
        let mut mesh = Mesh::cube(1.0);
        let top = crate::modeling::transformed(&Mesh::cube(1.0), glam::Mat4::from_translation(Vec3::new(0.0, 2.0, 0.0)));
        crate::modeling::append(&mut mesh, &top);
        assert!((mesh.bounds().1.y - 2.5).abs() < 1e-5);

        mesh.selected_faces = (6..12).collect();
        assert!(mesh.delete_selected(EditElementMode::Face));
        assert_eq!(mesh.faces.len(), 6);
        assert_eq!(mesh.positions.len(), 8);
        assert!((mesh.bounds().1.y - 0.5).abs() < 1e-5, "{:?}", mesh.bounds());

        mesh.selected_faces = (0..6).collect();
        assert!(mesh.delete_selected(EditElementMode::Face));
        assert!(mesh.faces.is_empty());
        assert!(mesh.positions.is_empty());
        assert_eq!(mesh.bounds(), (Vec3::ZERO, Vec3::ZERO));
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;

    fn brute_force(mesh: &Mesh, ray: &Ray) -> Option<(usize, f32)> {
        let mut best: Option<(usize, f32)> = None;
        for (fi, face) in mesh.faces.iter().enumerate() {
            for corners in mesh.face_triangles(face) {
                let [a, b, c] = corners.map(|c| mesh.positions[face[c]]);
                if let Some((t, _)) = Mesh::ray_triangle_intersect(ray, a, b, c) {
                    if best.is_none_or(|(_, bt)| t < bt) {
                        best = Some((fi, t));
                    }
                }
            }
        }
        best
    }

    #[test]
    fn chunked_raycast_matches_brute_force() {
        let mesh = Mesh::sphere(1.0, 48, 64);
        assert!(mesh.faces.len() > RAY_CHUNK * 10);
        for i in 0..400 {
            let a = i as f32 * 0.37;
            let origin = Vec3::new(a.cos() * 4.0, (a * 0.7).sin() * 3.0, a.sin() * 4.0);
            let target = Vec3::new((a * 1.3).sin() * 0.9, (a * 2.1).cos() * 0.9, 0.0);
            let ray = Ray::new(origin, target - origin);
            let fast = mesh.ray_intersect(&ray).map(|h| (h.face_idx, h.distance));
            let slow = brute_force(&mesh, &ray);
            match (fast, slow) {
                (Some((_, t1)), Some((_, t2))) => assert!((t1 - t2).abs() < 1e-4),
                (None, None) => {}
                other => panic!("mismatch for ray {i}: {other:?}"),
            }
        }
        let miss = Ray::new(Vec3::new(5.0, 5.0, 5.0), Vec3::X);
        assert!(mesh.ray_intersect(&miss).is_none());
    }

    #[test]
    fn caches_follow_geometry_edits() {
        let mut mesh = Mesh::cube(2.0);
        let down = Ray::new(Vec3::new(0.0, 5.0, 0.0), -Vec3::Y);
        assert!((mesh.ray_intersect(&down).unwrap().distance - 4.0).abs() < 1e-4);
        assert_eq!(mesh.bounds().1, Vec3::ONE);
        assert_eq!(mesh.compute_connected_component(0).len(), 6);

        // In-place edit without a version bump: explicit invalidation refreshes everything.
        for p in &mut mesh.positions {
            *p *= 2.0;
        }
        mesh.invalidate_caches();
        assert_eq!(mesh.bounds().1, Vec3::splat(2.0));
        assert!((mesh.ray_intersect(&down).unwrap().distance - 3.0).abs() < 1e-4);

        // Topology changes change the cache key on their own.
        let base = mesh.positions.len();
        mesh.positions.extend(
            Mesh::cube(1.0)
                .positions
                .iter()
                .map(|p| *p + Vec3::X * 10.0),
        );
        mesh.faces.extend(
            Mesh::cube(1.0)
                .faces
                .iter()
                .map(|f| f.iter().map(|v| v + base).collect()),
        );
        assert_eq!(mesh.compute_connected_component(0).len(), 6);
        assert_eq!(mesh.compute_connected_component(6).len(), 6);
        assert!(mesh.bounds().1.x > 10.0);

        // Clones never share a cache.
        let clone = mesh.clone();
        mesh.positions[0] = Vec3::splat(-50.0);
        mesh.invalidate_caches();
        assert!(clone.bounds().0.x > -10.0);
        assert!(mesh.bounds().0.x <= -50.0);
    }
}

#[cfg(test)]
mod bent_face_tests {
    use super::*;

    const CELLS: usize = 10;
    const THICKNESS: f32 = 0.0009;

    /// A sheet of paper whose corners curl up. The underside lists its corners the other way
    /// round, beginning `turn` corners further on.
    fn curled_sheet(turn: usize) -> Mesh {
        let row = CELLS + 1;
        let top = (0..row * row).map(|i| {
            let [x, z] = [i / row, i % row].map(|k| 0.304 * (k as f32 / CELLS as f32 - 0.5));
            let far = (x.hypot(z) - 0.15).max(0.0);
            Vec3::new(x, 0.1 * far + 0.45 * far.powf(1.4), z)
        });
        let mut positions: Vec<Vec3> = top.collect();
        positions.extend(positions.clone().iter().map(|p| *p - Vec3::Y * THICKNESS));
        let cells = (0..CELLS * CELLS).map(|i| (i / CELLS) * row + i % CELLS);
        let mut faces: Vec<Vec<usize>> = cells.map(|a| vec![a, a + 1, a + row + 1, a + row]).collect();
        for i in 0..faces.len() {
            let mut under: Vec<usize> = faces[i].iter().rev().map(|v| v + row * row).collect();
            under.rotate_left(turn);
            faces.push(under);
        }
        Mesh::new(positions, faces)
    }

    #[test]
    fn the_underside_of_a_thin_bent_sheet_stays_under_it() {
        for turn in 0..4 {
            let mesh = curled_sheet(turn);
            let drawn = mesh.build_gpu_triangles([1.0; 3], None);
            for cell in 0..CELLS * CELLS {
                // Just beside the middle, where no edge of a triangle runs.
                let middle = mesh.face_center(cell) + Vec3::new(1e-4, 1.0, 3e-5);
                let ray = Ray { origin: middle, direction: Vec3::NEG_Y };
                // What is drawn there, from above.
                let mut heights: Vec<f32> = drawn
                    .chunks_exact(3)
                    .filter_map(|t| {
                        let [a, b, c] = [t[0], t[1], t[2]].map(|v| Vec3::from_array(v.position));
                        Mesh::ray_triangle_intersect(&ray, a, b, c).map(|(t, _)| ray.at(t).y)
                    })
                    .collect();
                heights.sort_by(|a, b| b.total_cmp(a));
                heights.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
                assert_eq!(heights.len(), 2, "cell {cell}, turn {turn}");
                assert!(heights[0] - heights[1] > THICKNESS - 1e-6, "cell {cell}, turn {turn}: {heights:?}");
                // And a click there lands on the top, where it is drawn.
                let hit = mesh.ray_intersect(&ray).unwrap();
                assert_eq!(hit.face_idx, cell);
                assert!((hit.point.y - heights[0]).abs() < 1e-6);
            }
        }
    }

    #[test]
    fn a_bent_face_splits_the_same_way_from_any_corner() {
        let points = [Vec3::ZERO, Vec3::new(0.0, 0.2, 1.0), Vec3::new(1.0, 0.0, 1.0), Vec3::new(1.0, 0.1, 0.0)];
        let diagonal = |points: [Vec3; 4], turn: usize, reverse: bool| {
            let mut face: Vec<usize> = (0..4).collect();
            if reverse {
                face.reverse();
            }
            face.rotate_left(turn);
            let mesh = Mesh::new(points.to_vec(), vec![face.clone()]);
            let tris: Vec<[usize; 3]> = mesh.face_triangles(&face).map(|t| t.map(|c| face[c])).collect();
            assert_eq!(tris.len(), 2);
            let mut shared: Vec<usize> = tris[0].into_iter().filter(|v| tris[1].contains(v)).collect();
            shared.sort();
            shared
        };
        // An arrowhead: only the diagonal at its inward corner (2) stays inside it.
        let arrow = [Vec3::ZERO, Vec3::new(1.0, 0.1, 2.0), Vec3::new(1.0, 0.0, 0.6), Vec3::new(2.0, 0.0, 0.0)];
        for turn in 0..4 {
            assert_eq!(diagonal(points, turn, false), [1, 3], "the ridge, seen from above");
            assert_eq!(diagonal(points, turn, true), [0, 2], "the ridge, seen from below");
            for reverse in [false, true] {
                assert_eq!(diagonal(arrow, turn, reverse), [0, 2]);
            }
        }
    }

    #[test]
    fn other_faces_fan_from_their_first_corner() {
        let mut mesh = Mesh::cube(1.0);
        for face in mesh.faces.iter() {
            assert!(mesh.face_triangles(face).eq([[0, 1, 2], [0, 2, 3]]));
        }
        mesh.positions[0].y -= 0.3;
        assert!(mesh.face_triangles(&[0, 1, 2]).eq([[0, 1, 2]]));
        assert!(mesh.face_triangles(&[0, 1, 2, 3, 7]).eq([[0, 1, 2], [0, 2, 3], [0, 3, 4]]));
        for short in [&[][..], &[0], &[0, 1]] {
            assert_eq!(mesh.face_triangles(short).count(), 0);
        }
    }
}

#[cfg(test)]
mod shading_tests {
    use super::*;

    /// (face normal, shading normal, position) of every corner.
    fn corners(mesh: &Mesh, angle: f32) -> Vec<(Vec3, Vec3, Vec3)> {
        let normals = mesh.corner_normals(angle);
        let faces = mesh.faces.iter().enumerate();
        let at = faces.flat_map(|(fi, face)| face.iter().map(move |&v| (mesh.face_normal(fi), mesh.positions[v])));
        at.zip(normals).map(|((face, p), n)| (face, n, p)).collect()
    }

    #[test]
    fn cube_edges_are_sharp_unless_everything_is_smooth() {
        let cube = Mesh::cube(2.0);
        assert!(corners(&cube, DEFAULT_SHARP_ANGLE).iter().all(|(face, n, _)| face == n));
        // 91 degrees takes in the right angles, 180 is the plain vertex normal.
        for angle in [91.0, 180.0] {
            assert!(corners(&cube, angle).iter().all(|(_, n, p)| n.distance(p.normalize()) < 1e-5));
        }
    }

    #[test]
    fn round_sides_stay_smooth_beside_sharp_rims() {
        for segments in [9, 32] {
            for (face, n, p) in corners(&Mesh::cylinder(0.5, 2.0, segments), DEFAULT_SHARP_ANGLE) {
                let expected = if face.y.abs() > 0.9 { face } else { Vec3::new(p.x, 0.0, p.z).normalize() };
                assert!(n.distance(expected) < 1e-3, "{segments}: {n} instead of {expected}");
            }
        }
        // Eight sides turn by 45 degrees each: a column with facets.
        assert!(corners(&Mesh::cylinder(0.5, 2.0, 8), DEFAULT_SHARP_ANGLE).iter().all(|(f, n, _)| f.distance(*n) < 1e-5));
    }

    /// Painting a face splits its vertices, which must not show up as an edge.
    #[test]
    fn painting_does_not_break_smooth_shading() {
        let plain = Mesh::sphere(1.0, 24, 32);
        let mut painted = plain.clone();
        crate::modeling_ops::paint_faces(&mut painted, &(40..90).collect(), [1.0, 0.0, 0.0], 1.0);
        assert!(painted.positions.len() > plain.positions.len());
        painted.recalculate_normals();
        assert_eq!(plain.corner_normals(DEFAULT_SHARP_ANGLE), painted.corner_normals(DEFAULT_SHARP_ANGLE));
    }

    /// A hole drilled through a block: round inside, crisp rim, and flat where the cut left the
    /// block in many pieces.
    #[test]
    fn boolean_cuts_shade_like_the_parts() {
        use crate::modeling::{BooleanOp, boolean};
        let drill = Mesh::cylinder(0.4, 3.0, 32);
        let cut = boolean(&Mesh::cube(2.0), Mat4::IDENTITY, &drill, Mat4::IDENTITY, BooleanOp::Subtract, [1.0; 3]).unwrap();
        for (face, n, p) in corners(&cut, DEFAULT_SHARP_ANGLE) {
            let inside = face.y.abs() < 0.1 && Vec3::new(p.x, 0.0, p.z).length() < 0.41;
            let expected = if inside { -Vec3::new(p.x, 0.0, p.z).normalize() } else { face };
            assert!(n.distance(expected) < 1e-3, "{n} instead of {expected} at {p}");
        }
    }

    #[test]
    fn unusable_faces_keep_every_corner_in_its_place() {
        let mut mesh = Mesh::cube(2.0);
        let faces: &mut Vec<Vec<usize>> = &mut mesh.faces;
        faces.insert(0, vec![0, 1]);
        faces.insert(3, vec![0, 1, 1]);
        faces.push(vec![0, 1, 99]);
        let normals = mesh.corner_normals(DEFAULT_SHARP_ANGLE);
        assert_eq!(normals.len(), 24 + 8);
        assert_eq!(normals[2..6], [Vec3::Z; 4]);
        assert!(normals.iter().all(|n| n.is_normalized()));
        assert!(Mesh::default().corner_normals(DEFAULT_SHARP_ANGLE).is_empty());
    }

    #[test]
    fn degenerate_face_does_not_corrupt_smooth_group_above_90_deg() {
        // Place a zero-area triangle before a real vertical wall sharing vertices 0 and 1.
        let mesh = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(1.0, 1.0, 0.0),
                Vec3::new(0.0, 1.0, 0.0),
            ],
            vec![
                vec![0, 1, 1],          // degenerate face with normal Vec3::ZERO
                vec![0, 1, 2, 3],       // real face with normal +Z
            ],
        );
        let normals = mesh.corner_normals(120.0);
        // The real face corners (indices 3..7) must point +Z, not fall back to Vec3::Y.
        for &n in &normals[3..7] {
            assert!(n.distance(Vec3::Z) < 1e-5, "got {n}, expected +Z");
        }
    }

    #[test]
    fn extrude_compacts_orphaned_interior_vertices_for_bounds() {
        let mut sphere = Mesh::sphere(1.0, 16, 24);
        sphere.selected_faces = (0..sphere.faces.len())
            .filter(|&fi| sphere.face_normal(fi).y > 0.7)
            .collect();
        assert!(sphere.extrude_selected_faces(-0.5));
        let (_, max) = sphere.bounds();
        assert!(max.y < 0.85, "orphaned top pole vertex inflated bounds.max.y to {}", max.y);
    }

    #[test]
    fn the_nearest_surface_is_the_closest_one_and_faces_the_way_asked() {
        let near = |a: Vec3, b: Vec3| assert!(a.distance(b) < 1e-5, "{a} should be {b}");
        let cube = Mesh::cube(2.0);
        for (p, facing, at, side) in [
            (Vec3::new(1.5, 0.2, 0.3), Vec3::X, Vec3::new(1.0, 0.2, 0.3), Vec3::X),
            (Vec3::new(0.7, 0.2, 0.3), Vec3::X, Vec3::new(1.0, 0.2, 0.3), Vec3::X),
            // On an edge two sides are as close.
            (Vec3::new(1.0, 1.0, 0.3), Vec3::X, Vec3::new(1.0, 1.0, 0.3), Vec3::X),
            (Vec3::new(1.0, 1.0, 0.3), Vec3::Y, Vec3::new(1.0, 1.0, 0.3), Vec3::Y),
        ] {
            let (point, normal) = cube.nearest_surface(p, facing).unwrap();
            near(point, at);
            near(normal, side);
        }
        assert!(Mesh::default().nearest_surface(Vec3::ZERO, Vec3::Y).is_none());

        // The same distance as the sculpting tools find.
        let ball = Mesh::sphere(1.0, 16, 24);
        for i in 0..200 {
            let t = i as f32;
            let p = Vec3::new((t * 1.7).sin(), (t * 2.3).cos(), (t * 0.9).sin()) * (0.2 + t * 0.01);
            let (point, _) = ball.nearest_surface(p, p).unwrap();
            let (distance, _) = crate::voxel::surface_normal_at(&ball, p).unwrap();
            assert!((point.distance(p) - distance).abs() < 3e-5, "{p}: {} and {distance}", point.distance(p));
        }
    }

    #[test]
    fn face_normal_handles_concave_and_collinear_ngons_and_ray_box_slab_boundaries() {
        // Concave L-shape in XZ where vertex 1 is a reflex corner, overall normal +Y.
        let concave = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 1.0), // reflex corner
                Vec3::new(2.0, 0.0, 0.0),
                Vec3::new(2.0, 0.0, -2.0),
                Vec3::new(0.0, 0.0, -2.0),
            ],
            vec![vec![0, 1, 2, 3, 4]],
        );
        assert!(concave.face_normal(0).distance(Vec3::Y) < 1e-5);

        // Axis-aligned rays lying directly on min/max AABB slab boundaries must hit, not miss.
        let hit_min = ray_box_entry(&Ray::new(Vec3::new(-1.0, 0.0, 0.5), Vec3::X), Vec3::ZERO, Vec3::ONE);
        let hit_max = ray_box_entry(&Ray::new(Vec3::new(-1.0, 1.0, 0.5), Vec3::X), Vec3::ZERO, Vec3::ONE);
        let miss_out = ray_box_entry(&Ray::new(Vec3::new(-1.0, -0.1, 0.5), Vec3::X), Vec3::ZERO, Vec3::ONE);
        assert!((hit_min.expect("hit on min slab") - 1.0).abs() < 1e-5);
        assert!((hit_max.expect("hit on max slab") - 1.0).abs() < 1e-5);
        assert!(miss_out.is_none());
    }

    /// Prints the cost on a dense mesh: `cargo test corner_normal_cost -- --ignored --nocapture`.
    #[test]
    #[ignore = "measurement"]
    fn corner_normal_cost() {
        let mesh = Mesh::sphere(1.0, 700, 700);
        let time = |label: &str, work: &dyn Fn()| {
            let best = (0..5).map(|_| {
                let start = std::time::Instant::now();
                work();
                start.elapsed()
            });
            println!("{label}: {:?}", best.min().unwrap());
        };
        println!("{} faces", mesh.faces.len());
        time("vertex normals", &|| mesh.clone().recalculate_normals());
        time("corner normals", &|| drop(mesh.corner_normals(DEFAULT_SHARP_ANGLE)));
        time("triangles, all smooth", &|| drop(mesh.build_gpu_triangles([1.0; 3], Some(180.0))));
        time("triangles, sharp edges", &|| drop(mesh.build_gpu_triangles([1.0; 3], Some(DEFAULT_SHARP_ANGLE))));
    }
}
