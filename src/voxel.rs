use crate::bvh::{Bvh, Winding};
use crate::mesh::{Mesh, Shared};
use glam::Vec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SculptBrush {
    Draw,
    Inflate,
    Smooth,
    Flatten,
    Grab,
    Pinch,
    Crease,
}

impl SculptBrush {
    pub fn label(&self) -> &'static str {
        match self {
            SculptBrush::Draw => "Draw / Clay",
            SculptBrush::Inflate => "Inflate",
            SculptBrush::Smooth => "Smooth",
            SculptBrush::Flatten => "Flatten",
            SculptBrush::Grab => "Grab",
            SculptBrush::Pinch => "Pinch",
            SculptBrush::Crease => "Crease",
        }
    }

    pub fn all() -> &'static [SculptBrush] {
        &[
            SculptBrush::Draw,
            SculptBrush::Inflate,
            SculptBrush::Smooth,
            SculptBrush::Flatten,
            SculptBrush::Grab,
            SculptBrush::Pinch,
            SculptBrush::Crease,
        ]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SculptSettings {
    pub brush: SculptBrush,
    pub radius: f32,
    pub strength: f32,
    pub invert: bool,
    pub symmetry_x: bool,
    pub symmetry_y: bool,
    pub symmetry_z: bool,
    pub dyntopo_enabled: bool,
    pub dyntopo_detail_size: f32,
    pub voxel_remesh_resolution: usize,
}

impl Default for SculptSettings {
    fn default() -> Self {
        Self {
            brush: SculptBrush::Draw,
            radius: 0.45,
            strength: 0.35,
            invert: false,
            symmetry_x: false,
            symmetry_y: false,
            symmetry_z: false,
            dyntopo_enabled: false,
            dyntopo_detail_size: 0.18,
            voxel_remesh_resolution: 32,
        }
    }
}

/// Smooth polynomial falloff in `[0..1]` for normalized distance `t = dist / radius`.
#[inline]
pub fn brush_falloff(t: f32) -> f32 {
    if t >= 1.0 {
        0.0
    } else {
        let u = 1.0 - t * t;
        u * u
    }
}

/// Apply a sculpt stroke (including any active mirror symmetry axes) to `mesh` in local space.
/// Returns how many vertices were inside the brush.
pub fn apply_sculpt_stroke(
    mesh: &mut Mesh,
    local_hit: Vec3,
    local_normal: Vec3,
    grab_delta: Vec3,
    settings: &SculptSettings,
) -> usize {
    let mut dabs = vec![(local_hit, local_normal, grab_delta)];
    for (on, mirror) in [
        (settings.symmetry_x, Vec3::new(-1.0, 1.0, 1.0)),
        (settings.symmetry_y, Vec3::new(1.0, -1.0, 1.0)),
        (settings.symmetry_z, Vec3::new(1.0, 1.0, -1.0)),
    ] {
        if !on {
            continue;
        }
        for i in 0..dabs.len() {
            let (center, normal, delta) = dabs[i];
            let mirrored = (center * mirror, normal * mirror, delta * mirror);
            if center.distance(mirrored.0) > settings.radius * 1e-3 {
                dabs.push(mirrored);
            } else {
                // On the mirror plane both halves are the same dab; a second one would double it.
                dabs[i] = (center, normal + mirrored.1, (delta + mirrored.2) * 0.5);
            }
        }
    }

    if settings.dyntopo_enabled && settings.brush != SculptBrush::Grab {
        for &(center, _, _) in &dabs {
            subdivide_edges_in_sphere(mesh, center, settings.radius, settings.dyntopo_detail_size);
        }
    }

    // Evaluate every mirrored dab against the same starting positions so overlapping symmetry
    // brushes stay symmetric and centerline vertices stay on the mirror plane.
    let base_positions = mesh.positions.to_vec();
    let ids = matches!(settings.brush, SculptBrush::Inflate | SculptBrush::Smooth)
        .then(|| weld_ids(mesh));
    let mut moves = vec![Move::default(); base_positions.len()];
    let mut touched = 0;
    for (center, normal, delta) in dabs {
        touched += base_positions
            .iter()
            .filter(|p| p.distance(center) < settings.radius)
            .count();
        accumulate_sculpt_dab(
            mesh,
            &base_positions,
            ids.as_deref(),
            &mut moves,
            center,
            normal.normalize_or_zero(),
            delta,
            settings,
        );
    }
    for (pos, m) in mesh.positions.iter_mut().zip(moves) {
        *pos += m.total();
    }

    mesh.recalculate_normals();
    touched
}

/// Distance from `p` to the closest surface of `mesh` and the direction that surface faces there.
/// On an edge or a corner this is the average of the faces that meet at it.
pub fn surface_normal_at(mesh: &Mesh, p: Vec3) -> Option<(f32, Vec3)> {
    let mut faces = Vec::new();
    let mut best = f32::INFINITY;
    for (fi, face) in mesh.faces.iter().enumerate().filter(|(_, f)| f.len() >= 3) {
        let distance = mesh
            .face_triangles(face)
            .map(|t| distance_to_triangle(p, t.map(|c| mesh.positions[face[c]])))
            .fold(f32::INFINITY, f32::min);
        best = best.min(distance);
        faces.push((fi, distance));
    }
    let tolerance = 1e-5 * (1.0 + p.length());
    let normal: Vec3 = faces
        .iter()
        .filter(|(_, distance)| *distance <= best + tolerance)
        .map(|&(fi, _)| mesh.face_normal(fi))
        .sum();
    best.is_finite().then(|| (best, normal.try_normalize().unwrap_or(Vec3::Y)))
}

fn distance_to_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> f32 {
    let normal = (b - a).cross(c - a).normalize_or_zero();
    let edges = [(a, b), (b, c), (c, a)];
    if normal != Vec3::ZERO && edges.iter().all(|&(u, v)| (v - u).cross(p - u).dot(normal) >= 0.0) {
        return (p - a).dot(normal).abs();
    }
    edges
        .iter()
        .map(|&(u, v)| {
            let along = v - u;
            let t = (p - u).dot(along) / along.length_squared().max(f32::MIN_POSITIVE);
            p.distance(u + along * t.clamp(0.0, 1.0))
        })
        .fold(f32::INFINITY, f32::min)
}

/// One number per vertex, shared by the vertices at the same place. Hard edges and colour borders
/// keep separate vertices there, which have to move together or the surface tears.
fn weld_ids(mesh: &Mesh) -> Vec<u32> {
    let (min, max) = mesh.bounds();
    let cell = ((max - min).max_element() * 1e-6).max(f32::MIN_POSITIVE) as f64;
    let mut seen: HashMap<[i64; 3], u32> = HashMap::with_capacity(mesh.positions.len());
    mesh.positions
        .iter()
        .map(|p| {
            let key = p.to_array().map(|v| (v as f64 / cell).round() as i64);
            let next = seen.len() as u32;
            *seen.entry(key).or_insert(next)
        })
        .collect()
}

/// What the dabs of one stroke do to a vertex, whatever order they come in.
#[derive(Clone, Copy)]
struct Move {
    /// Pushes along a direction add up.
    push: Vec3,
    /// Offsets to where the dabs pull the vertex, times their weights, and the sum of those weights.
    pull: Vec3,
    weight: f32,
    /// The share of the way that would be left if the dabs pulled one after the other.
    left: f32,
}

impl Default for Move {
    fn default() -> Self {
        Self { push: Vec3::ZERO, pull: Vec3::ZERO, weight: 0.0, left: 1.0 }
    }
}

impl Move {
    /// Go the share `weight` of the way along `offset`.
    fn toward(&mut self, offset: Vec3, weight: f32) {
        self.pull += offset * weight;
        self.weight += weight;
        self.left *= 1.0 - weight;
    }

    /// Mirrored dabs that overlap pull together, but never past the place they pull to: adding up
    /// their weights would overshoot and make a smoothed surface rougher.
    fn total(&self) -> Vec3 {
        if self.weight.abs() < 1e-9 {
            return self.push;
        }
        self.push + self.pull * ((1.0 - self.left) / self.weight)
    }
}

fn accumulate_sculpt_dab(
    mesh: &Mesh,
    positions: &[Vec3],
    ids: Option<&[u32]>,
    moves: &mut [Move],
    center: Vec3,
    normal: Vec3,
    grab_delta: Vec3,
    settings: &SculptSettings,
) {
    let radius = settings.radius.max(1e-5);
    let r2 = radius * radius;
    let dir_sign = if settings.invert { -1.0 } else { 1.0 };
    let strength = settings.strength * 0.15;

    match settings.brush {
        SculptBrush::Draw => {
            for (pos, m) in positions.iter().zip(moves.iter_mut()) {
                let d2 = pos.distance_squared(center);
                if d2 < r2 {
                    let w = brush_falloff(d2.sqrt() / radius);
                    m.push += normal * (dir_sign * strength * radius * w);
                }
            }
        }
        SculptBrush::Inflate => {
            let ids = ids.expect("weld_ids computed for Inflate");
            let mut normals: HashMap<u32, Vec3> = HashMap::new();
            for (i, pos) in positions.iter().enumerate() {
                if pos.distance_squared(center) < r2 {
                    *normals.entry(ids[i]).or_default() += mesh.normals.get(i).copied().unwrap_or(normal);
                }
            }
            for (i, (pos, m)) in positions.iter().zip(moves.iter_mut()).enumerate() {
                let d2 = pos.distance_squared(center);
                if d2 < r2 {
                    let w = brush_falloff(d2.sqrt() / radius);
                    let vn = normals.get(&ids[i]).map_or(normal, |n| n.normalize_or(normal));
                    m.push += vn * (dir_sign * strength * radius * w);
                }
            }
        }
        SculptBrush::Smooth => {
            // Neighbours of every place inside the brush sphere, whichever vertex they belong to.
            let ids = ids.expect("weld_ids computed for Smooth");
            let mut neighbors: HashMap<u32, HashMap<u32, Vec3>> = HashMap::new();
            for face in &mesh.faces {
                let n = face.len();
                for i in 0..n {
                    let (a, b) = (face[i], face[(i + 1) % n]);
                    for (from, to) in [(a, b), (b, a)] {
                        if ids[from] != ids[to] && positions[from].distance_squared(center) < r2 {
                            neighbors.entry(ids[from]).or_default().insert(ids[to], positions[to]);
                        }
                    }
                }
            }
            let smooth_factor = (settings.strength * 0.65).clamp(0.05, 0.95);
            for (vi, (pos, m)) in positions.iter().zip(moves.iter_mut()).enumerate() {
                let d = pos.distance(center);
                let Some(around) = neighbors.get(&ids[vi]).filter(|_| d < radius) else {
                    continue;
                };
                let w = brush_falloff(d / radius) * smooth_factor;
                // Summed in a fixed order, so vertices at one place end up at exactly one place.
                let mut around: Vec<(u32, Vec3)> = around.iter().map(|(&id, &p)| (id, p)).collect();
                around.sort_unstable_by_key(|n| n.0);
                let avg: Vec3 = around.iter().map(|n| n.1).sum::<Vec3>() / around.len() as f32;
                m.toward(avg - *pos, w);
            }
        }
        SculptBrush::Flatten => {
            // Compute average plane of vertices within radius
            let mut sum_pos = Vec3::ZERO;
            let mut sum_norm = Vec3::ZERO;
            let mut count = 0usize;
            for (i, &pos) in positions.iter().enumerate() {
                if pos.distance_squared(center) < r2 {
                    sum_pos += pos;
                    sum_norm += mesh.normals.get(i).copied().unwrap_or(normal);
                    count += 1;
                }
            }
            if count == 0 {
                return;
            }
            let plane_pt = sum_pos / (count as f32);
            let plane_n = if sum_norm.length_squared() > 1e-6 {
                sum_norm.normalize()
            } else {
                normal
            };
            let flat_strength = (settings.strength * 0.5).clamp(0.05, 1.0);
            for (pos, m) in positions.iter().zip(moves.iter_mut()) {
                let d2 = pos.distance_squared(center);
                if d2 < r2 {
                    let w = brush_falloff(d2.sqrt() / radius) * flat_strength;
                    let signed_dist = (*pos - plane_pt).dot(plane_n);
                    let projected = *pos - plane_n * signed_dist;
                    m.toward(projected - *pos, w);
                }
            }
        }
        SculptBrush::Grab => {
            for (pos, m) in positions.iter().zip(moves.iter_mut()) {
                let d2 = pos.distance_squared(center);
                if d2 < r2 {
                    let w = brush_falloff(d2.sqrt() / radius);
                    m.push += grab_delta * w;
                }
            }
        }
        SculptBrush::Pinch => {
            let pinch_strength = (settings.strength * 0.35 * dir_sign).clamp(-0.8, 0.8);
            for (pos, m) in positions.iter().zip(moves.iter_mut()) {
                let d2 = pos.distance_squared(center);
                if d2 < r2 {
                    let w = brush_falloff(d2.sqrt() / radius) * pinch_strength;
                    m.toward(center - *pos, w);
                }
            }
        }
        SculptBrush::Crease => {
            for (pos, m) in positions.iter().zip(moves.iter_mut()) {
                let d2 = pos.distance_squared(center);
                if d2 < r2 {
                    let t = d2.sqrt() / radius;
                    let w = brush_falloff(t);
                    let sharp = w * w;
                    // Pull toward center and push/carve along normal
                    let to_center = center - *pos;
                    m.toward(to_center, sharp * settings.strength * 0.25);
                    m.push -= normal * (dir_sign * sharp * strength * radius * 0.9);
                }
            }
        }
    }
}

/// Dynamic Topology (Dyntopo): splits the triangles the brush sphere touches until none of their
/// edges is longer than `max_edge_len`.
///
/// Edges are always cut in every face that shares them, so the surface stays closed. A triangle is
/// only ever cut through its longest edge; when the face on the other side has a longer one, that
/// is cut first. This keeps the triangles around the brush from turning into slivers.
pub fn subdivide_edges_in_sphere(mesh: &mut Mesh, center: Vec3, radius: f32, max_edge_len: f32) {
    let max_len = max_edge_len.max(radius * 0.05).max(1e-6);
    let touches = |mesh: &Mesh, face: usize| {
        let f = &mesh.faces[face];
        mesh.face_triangles(f).any(|t| distance_to_triangle(center, t.map(|c| mesh.positions[f[c]])) < radius)
    };
    let too_long = |mesh: &Mesh, face: usize| {
        let f = &mesh.faces[face];
        // A diagonal of a polygon becomes an edge once it is triangulated.
        (0..f.len()).any(|i| (0..i).any(|j| mesh.positions[f[i]].distance(mesh.positions[f[j]]) > max_len))
    };
    let mut queue: Vec<usize> = (0..mesh.faces.len())
        .filter(|&f| mesh.faces[f].len() >= 3 && too_long(mesh, f) && touches(mesh, f))
        .collect();
    if queue.is_empty() {
        return;
    }
    let mut refiner = Refiner::new(mesh);
    let limit = refiner.mesh.faces.len() + Refiner::MAX_NEW_FACES;
    while let Some(face) = queue.pop() {
        if refiner.mesh.faces.len() >= limit {
            break;
        }
        if refiner.mesh.faces[face].len() > 3 {
            queue.push(face);
            queue.extend(refiner.triangulate(face));
            continue;
        }
        if refiner.longest_edge(face).0 <= max_len || !touches(refiner.mesh, face) {
            continue;
        }
        queue.push(face);
        queue.extend(refiner.split_towards(face));
    }
}

/// A mesh being refined, with the faces around every edge.
struct Refiner<'a> {
    mesh: &'a mut Mesh,
    ids: Vec<u32>,
    next_id: u32,
    /// Faces that share an edge, by the weld ids of its ends.
    around: HashMap<(u32, u32), Vec<usize>>,
}

impl<'a> Refiner<'a> {
    /// Per dab; a detail size far below the brush radius must not run away.
    const MAX_NEW_FACES: usize = 200_000;

    fn new(mesh: &'a mut Mesh) -> Self {
        let ids = weld_ids(mesh);
        let next_id = ids.iter().max().map_or(0, |m| m + 1);
        if mesh.colors.len() < mesh.positions.len() {
            mesh.colors.resize(mesh.positions.len(), [1.0; 3]);
        }
        if mesh.normals.len() != mesh.positions.len() {
            mesh.recalculate_normals();
        }
        mesh.selected_vertices.clear();
        mesh.selected_edges.clear();
        let mut refiner = Self { mesh, ids, next_id, around: HashMap::new() };
        for face in 0..refiner.mesh.faces.len() {
            refiner.link(face);
        }
        refiner
    }

    fn key(&self, a: usize, b: usize) -> (u32, u32) {
        let (a, b) = (self.ids[a], self.ids[b]);
        (a.min(b), a.max(b))
    }

    fn edges(&self, face: usize) -> Vec<(u32, u32)> {
        let f = &self.mesh.faces[face];
        (0..f.len()).map(|i| self.key(f[i], f[(i + 1) % f.len()])).collect()
    }

    fn link(&mut self, face: usize) {
        for key in self.edges(face) {
            self.around.entry(key).or_default().push(face);
        }
    }

    fn unlink(&mut self, face: usize) {
        for key in self.edges(face) {
            if let Some(faces) = self.around.get_mut(&key) {
                faces.retain(|&f| f != face);
            }
        }
    }

    /// Put `pieces` in the place of a face. Returns the faces that were added for them.
    fn replace(&mut self, face: usize, pieces: Vec<Vec<usize>>) -> Vec<usize> {
        self.unlink(face);
        let selected = self.mesh.selected_faces.contains(&face);
        let mut added = Vec::new();
        for (i, piece) in pieces.into_iter().enumerate() {
            let target = if i == 0 {
                self.mesh.faces[face] = piece;
                face
            } else {
                self.mesh.faces.push(piece);
                added.push(self.mesh.faces.len() - 1);
                self.mesh.faces.len() - 1
            };
            if selected {
                self.mesh.selected_faces.insert(target);
            }
            self.link(target);
        }
        added
    }

    fn triangulate(&mut self, face: usize) -> Vec<usize> {
        let f = self.mesh.faces[face].clone();
        if self.mesh.bent_fan_start(&f).is_some() {
            let pieces = self.mesh.face_triangles(&f).map(|t| t.map(|c| f[c]).to_vec()).collect();
            return self.replace(face, pieces);
        }
        let normal = self.mesh.face_normal(face);
        let across = normal.any_orthonormal_vector();
        let up = normal.cross(across);
        let flat: Vec<glam::Vec2> = f
            .iter()
            .map(|&v| glam::Vec2::new(self.mesh.positions[v].dot(across), self.mesh.positions[v].dot(up)))
            .collect();
        let pieces = crate::modeling_ops::triangulate_polygon(&flat);
        self.replace(face, pieces.into_iter().map(|t| t.map(|i| f[i]).to_vec()).collect())
    }

    /// Length and place of a triangle's longest edge. Equal lengths are ordered by the edge's ends,
    /// so both sides of an edge agree on which one is longer.
    fn longest_edge(&self, face: usize) -> (f32, (u32, u32)) {
        let f = &self.mesh.faces[face];
        (0..f.len())
            .map(|i| {
                let (a, b) = (f[i], f[(i + 1) % f.len()]);
                (self.mesh.positions[a].distance(self.mesh.positions[b]), self.key(a, b))
            })
            .max_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)))
            .unwrap_or((0.0, (0, 0)))
    }

    /// Cut one edge on the way to cutting the longest edge of `face`. Returns the added faces.
    fn split_towards(&mut self, mut face: usize) -> Vec<usize> {
        loop {
            let (length, key) = self.longest_edge(face);
            let mut longer = None;
            for &other in &self.around[&key] {
                if self.mesh.faces[other].len() > 3 {
                    return self.triangulate(other);
                }
                let theirs = self.longest_edge(other);
                if theirs.1 != key && theirs.0.total_cmp(&length).then(theirs.1.cmp(&key)).is_gt() {
                    longer = Some(other);
                }
            }
            match longer {
                Some(other) => face = other,
                None => return self.cut(key),
            }
        }
    }

    /// Cut an edge in the middle, in every triangle that has it.
    fn cut(&mut self, key: (u32, u32)) -> Vec<usize> {
        let id = self.next_id;
        self.next_id += 1;
        let mut middles: HashMap<(usize, usize), usize> = HashMap::new();
        let mut place = None;
        let mut added = Vec::new();
        for face in self.around.get(&key).cloned().unwrap_or_default() {
            let f = self.mesh.faces[face].clone();
            let Some(i) = (0..3).find(|&i| self.key(f[i], f[(i + 1) % 3]) == key) else {
                continue;
            };
            let (a, b, c) = (f[i], f[(i + 1) % 3], f[(i + 2) % 3]);
            // Each side of a hard edge or colour border gets its own vertex, at the same place.
            let m = *middles.entry(Mesh::canonical_edge(a, b)).or_insert_with(|| {
                let mesh = &mut *self.mesh;
                let position = *place.get_or_insert((mesh.positions[a] + mesh.positions[b]) * 0.5);
                let normal = (mesh.normals[a] + mesh.normals[b]).normalize_or_zero();
                let color = (Vec3::from_array(mesh.colors[a]) + Vec3::from_array(mesh.colors[b])) * 0.5;
                mesh.positions.push(position);
                mesh.normals.push(normal);
                mesh.colors.push(color.to_array());
                self.ids.push(id);
                mesh.positions.len() - 1
            });
            added.extend(self.replace(face, vec![vec![a, m, c], vec![m, b, c]]));
        }
        added
    }
}

// =============================================================================
// VOXEL GRID & SURFACE NETS / BLOCKY MESHER
// =============================================================================

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoxelMeshingMode {
    SmoothSurfaceNets,
    BlockyVoxels,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VoxelBrushOp {
    AddSphere,
    SubtractSphere,
    AddBox,
    SubtractBox,
    SmoothField,
    PaintColor,
}

impl VoxelBrushOp {
    pub fn label(&self) -> &'static str {
        match self {
            VoxelBrushOp::AddSphere => "Add Voxel Sphere",
            VoxelBrushOp::SubtractSphere => "Carve Voxel Sphere",
            VoxelBrushOp::AddBox => "Add Voxel Box",
            VoxelBrushOp::SubtractBox => "Carve Voxel Box",
            VoxelBrushOp::SmoothField => "Smooth Voxel Field",
            VoxelBrushOp::PaintColor => "Paint Voxel Color",
        }
    }

    pub fn all() -> &'static [VoxelBrushOp] {
        &[
            VoxelBrushOp::AddSphere,
            VoxelBrushOp::SubtractSphere,
            VoxelBrushOp::AddBox,
            VoxelBrushOp::SubtractBox,
            VoxelBrushOp::SmoothField,
            VoxelBrushOp::PaintColor,
        ]
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoxelGrid {
    pub dims: [usize; 3],
    pub voxel_size: f32,
    /// Signed distance / density values (`< 0.0` is inside/solid, `> 0.0` is outside/empty).
    /// Shared like the arrays of a `Mesh`: take one `&mut` before a loop, not one per voxel.
    #[serde(serialize_with = "crate::codec::f32s::serialize", deserialize_with = "crate::mesh::de_f32s")]
    pub sdf: Shared<Vec<f32>>,
    #[serde(serialize_with = "crate::codec::rgbs::serialize", deserialize_with = "crate::mesh::de_rgbs")]
    pub colors: Shared<Vec<[f32; 3]>>,
    pub meshing_mode: VoxelMeshingMode,
    /// Middle of the grid in the part's local space.
    #[serde(default)]
    pub center: Vec3,
}

impl VoxelGrid {
    /// Finest grid a part can be converted to, along its longest side.
    pub const MAX_RESOLUTION: usize = 128;
    /// A grid stops growing here; every undo step that changes it holds a copy (up to 16 bytes per voxel).
    const MAX_CELLS: usize = 2_000_000;
    /// Empty voxels kept around a converted part, so its surface stays closed.
    const PAD: usize = 2;

    pub fn new_sphere(resolution: usize, world_size: f32, radius: f32) -> Self {
        let res = resolution.clamp(8, 96);
        let voxel_size = world_size / (res as f32);
        let total = res * res * res;
        let mut sdf = vec![1.0; total];

        let mut grid = Self {
            dims: [res, res, res],
            voxel_size,
            sdf: Shared::default(),
            colors: vec![[0.82, 0.76, 0.70]; total].into(),
            meshing_mode: VoxelMeshingMode::SmoothSurfaceNets,
            center: Vec3::ZERO,
        };

        for z in 0..res {
            for y in 0..res {
                for x in 0..res {
                    let p = grid.cell_pos(x, y, z);
                    let idx = grid.idx(x, y, z);
                    sdf[idx] = p.length() - radius;
                }
            }
        }
        grid.sdf = sdf.into();
        grid
    }

    /// The part as voxels, with its colours, and the share of its surface that was lost (see
    /// `Remeshed::lost`). `resolution` sets the voxel size from the part's longest side.
    pub fn from_mesh(mesh: &Mesh, resolution: usize) -> Result<(Self, f32), String> {
        let surface = Surface::new(mesh).ok_or("the part has no faces")?;
        let winding = Winding::new(&surface.bvh, &surface.positions);
        let grid = Self::from_surface(&surface, &winding, resolution)?;
        let lost = lost_share(&surface, &winding, &grid.extract_surface_nets_mesh(), grid.voxel_size);
        Ok((grid, lost))
    }

    fn from_surface(surface: &Surface, winding: &Winding, resolution: usize) -> Result<Self, String> {
        let resolution = resolution.clamp(12, Self::MAX_RESOLUTION);
        let size = surface.max - surface.min;
        let voxel_size = size.max_element() * 1.35 / resolution as f32;
        if !voxel_size.is_normal() {
            return Err("the part has no size".into());
        }
        let dims = size.to_array().map(|s| (s / voxel_size).ceil() as usize + 2 * Self::PAD);
        let mut grid = Self {
            dims,
            voxel_size,
            sdf: Shared::default(),
            colors: Shared::default(),
            meshing_mode: VoxelMeshingMode::SmoothSurfaceNets,
            center: (surface.min + surface.max) * 0.5,
        };
        let layers: Vec<usize> = (0..dims[2]).collect();
        let cells = crate::bake::parallel_map(&layers, |_, &z| {
            let mut layer = Vec::with_capacity(dims[0] * dims[1]);
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let p = grid.cell_pos(x, y, z);
                    let (distance, color) = surface.nearest(p);
                    // Either sign counts as inside: some parts are inside out.
                    let inside = winding.at(p).abs() > 0.5;
                    layer.push((if inside { -distance } else { distance }, color));
                }
            }
            layer
        });
        let (sdf, colors): (Vec<_>, Vec<_>) = cells.into_iter().flatten().unzip();
        grid.sdf = sdf.into();
        grid.colors = colors.into();
        if !grid.sdf.iter().any(|&d| d < 0.0) {
            return Err(format!(
                "nothing would be left of the part: it is either an open surface without an inside, or thinner than one voxel ({voxel_size:.4}) at resolution {resolution}. Close it with edit_mesh fill_holes, or use a higher resolution (up to {})",
                Self::MAX_RESOLUTION
            ));
        }
        Ok(grid)
    }

    /// Add empty voxels where the box `min..max` reaches past the grid. Returns false when the
    /// grid would get too large and was left as it is.
    fn grow_to(&mut self, min: Vec3, max: Vec3) -> bool {
        let half = Vec3::from_array(self.dims.map(|d| d as f32)) * 0.5 * self.voxel_size;
        // The outermost voxels always stay empty, so the shape has to end before them.
        let pad = Self::PAD as f32 * self.voxel_size;
        let count = |v: f32| if v > 0.0 { (v / self.voxel_size).ceil().min(1e6) as usize } else { 0 };
        let below = (self.center - half - (min - pad)).to_array().map(count);
        let above = ((max + pad) - (self.center + half)).to_array().map(count);
        if below == [0; 3] && above == [0; 3] {
            return true;
        }
        let dims = [0, 1, 2].map(|k| self.dims[k] + below[k] + above[k]);
        let cells = dims.iter().try_fold(1usize, |n, &d| n.checked_mul(d));
        if dims.iter().any(|&d| d > 512) || cells.is_none_or(|n| n > Self::MAX_CELLS) {
            return false;
        }
        let mut sdf = Vec::with_capacity(dims[0] * dims[1] * dims[2]);
        let mut colors = Vec::with_capacity(sdf.capacity());
        for z in 0..dims[2] {
            for y in 0..dims[1] {
                for x in 0..dims[0] {
                    let cell = [x, y, z];
                    let old = [0, 1, 2].map(|k| cell[k].saturating_sub(below[k]).min(self.dims[k] - 1));
                    let away = Vec3::from_array([0, 1, 2].map(|k| cell[k] as f32 - (old[k] + below[k]) as f32));
                    let i = self.idx(old[0], old[1], old[2]);
                    sdf.push(self.sdf[i] + away.length() * self.voxel_size);
                    colors.push(self.colors[i]);
                }
            }
        }
        let shift = Vec3::from_array([0, 1, 2].map(|k| above[k] as f32 - below[k] as f32));
        self.center += shift * 0.5 * self.voxel_size;
        self.dims = dims;
        self.sdf = sdf.into();
        self.colors = colors.into();
        true
    }

    #[inline]
    pub fn idx(&self, x: usize, y: usize, z: usize) -> usize {
        (z * self.dims[1] + y) * self.dims[0] + x
    }

    /// The middle of a voxel.
    #[inline]
    pub fn cell_pos(&self, x: usize, y: usize, z: usize) -> Vec3 {
        self.place(Vec3::new(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5))
    }

    /// The lowest corner of a voxel. Voxels that share a corner get exactly the same point for it:
    /// going half a voxel from each middle would leave gaps the size of a rounding error.
    #[inline]
    fn corner_pos(&self, x: usize, y: usize, z: usize) -> Vec3 {
        self.place(Vec3::new(x as f32, y as f32, z as f32))
    }

    #[inline]
    fn place(&self, steps: Vec3) -> Vec3 {
        let half = Vec3::from_array(self.dims.map(|d| d as f32)) * 0.5;
        (steps - half) * self.voxel_size + self.center
    }

    #[inline]
    pub fn get_sdf(&self, x: usize, y: usize, z: usize) -> f32 {
        if x >= self.dims[0] || y >= self.dims[1] || z >= self.dims[2] {
            return 1.0;
        }
        self.sdf[self.idx(x, y, z)]
    }

    /// Apply a volumetric CSG / brush operation at `local_center` with `radius`. Returns false
    /// when an added shape reaches past the largest grid allowed and was cut off.
    pub fn apply_brush(
        &mut self,
        op: VoxelBrushOp,
        local_center: Vec3,
        radius: f32,
        brush_color: [f32; 3],
        symmetry_x: bool,
    ) -> bool {
        let centers = if symmetry_x && local_center.x.abs() > 1e-4 {
            vec![
                local_center,
                Vec3::new(-local_center.x, local_center.y, local_center.z),
            ]
        } else {
            vec![local_center]
        };

        let mut complete = true;
        for center in centers {
            if matches!(op, VoxelBrushOp::AddSphere | VoxelBrushOp::AddBox) {
                let reach = self.brush_radius(radius);
                complete &= self.grow_to(center - reach, center + reach);
            }
            self.apply_single_brush(op, center, radius, brush_color);
        }
        complete
    }

    /// A brush smaller than a voxel would do nothing.
    fn brush_radius(&self, radius: f32) -> f32 {
        radius.max(self.voxel_size * 1.2)
    }

    fn apply_single_brush(
        &mut self,
        op: VoxelBrushOp,
        center: Vec3,
        radius: f32,
        brush_color: [f32; 3],
    ) {
        let r = self.brush_radius(radius);
        let [nx, ny, nz] = self.dims;

        // Taken out so that the loops can write to them, and only the ones this brush changes:
        // the others stay shared with the undo steps.
        if op == VoxelBrushOp::SmoothField {
            let before = self.sdf.clone();
            let old: &[f32] = &before;
            let mut field = std::mem::take(&mut self.sdf);
            let sdf: &mut [f32] = &mut field;
            let r2 = (r * 1.25).powi(2);
            for z in 1..(nz.saturating_sub(1)) {
                for y in 1..(ny.saturating_sub(1)) {
                    for x in 1..(nx.saturating_sub(1)) {
                        let p = self.cell_pos(x, y, z);
                        if p.distance_squared(center) <= r2 {
                            let avg = (old[self.idx(x - 1, y, z)]
                                + old[self.idx(x + 1, y, z)]
                                + old[self.idx(x, y - 1, z)]
                                + old[self.idx(x, y + 1, z)]
                                + old[self.idx(x, y, z - 1)]
                                + old[self.idx(x, y, z + 1)])
                                / 6.0;
                            let id = self.idx(x, y, z);
                            sdf[id] = old[id] * 0.4 + avg * 0.6;
                        }
                    }
                }
            }
            self.sdf = field;
            return;
        }

        let paints = matches!(op, VoxelBrushOp::AddSphere | VoxelBrushOp::AddBox | VoxelBrushOp::PaintColor);
        let mut field = std::mem::take(&mut self.sdf);
        let mut paint = std::mem::take(&mut self.colors);
        let sdf: &mut [f32] = if op == VoxelBrushOp::PaintColor { &mut [] } else { &mut field };
        let colors: &mut [[f32; 3]] = if paints { &mut paint } else { &mut [] };

        // Keep a 1-voxel border empty so surfaces remain closed
        for z in 1..(nz.saturating_sub(1)) {
            for y in 1..(ny.saturating_sub(1)) {
                for x in 1..(nx.saturating_sub(1)) {
                    let p = self.cell_pos(x, y, z);
                    let id = self.idx(x, y, z);
                    match op {
                        VoxelBrushOp::AddSphere => {
                            let d = p.distance(center) - r;
                            if d < sdf[id] {
                                sdf[id] = d;
                                colors[id] = brush_color;
                            }
                        }
                        VoxelBrushOp::SubtractSphere => {
                            let d = p.distance(center) - r;
                            sdf[id] = sdf[id].max(-d);
                        }
                        VoxelBrushOp::AddBox => {
                            let q = (p - center).abs() - Vec3::splat(r * 0.85);
                            let d = q.max(Vec3::ZERO).length() + q.max_element().min(0.0);
                            if d < sdf[id] {
                                sdf[id] = d;
                                colors[id] = brush_color;
                            }
                        }
                        VoxelBrushOp::SubtractBox => {
                            let q = (p - center).abs() - Vec3::splat(r * 0.85);
                            let d = q.max(Vec3::ZERO).length() + q.max_element().min(0.0);
                            sdf[id] = sdf[id].max(-d);
                        }
                        VoxelBrushOp::PaintColor => {
                            let d = p.distance(center);
                            if d <= r {
                                let w = brush_falloff(d / r) * 0.5;
                                let c = &mut colors[id];
                                c[0] = c[0] * (1.0 - w) + brush_color[0] * w;
                                c[1] = c[1] * (1.0 - w) + brush_color[1] * w;
                                c[2] = c[2] * (1.0 - w) + brush_color[2] * w;
                            }
                        }
                        VoxelBrushOp::SmoothField => {}
                    }
                }
            }
        }
        self.sdf = field;
        self.colors = paint;
    }

    pub fn extract_mesh(&self) -> Mesh {
        match self.meshing_mode {
            VoxelMeshingMode::SmoothSurfaceNets => self.extract_surface_nets_mesh(),
            VoxelMeshingMode::BlockyVoxels => self.extract_blocky_mesh(),
        }
    }

    /// Dual Surface Nets iso-surface extraction (`sdf == 0.0`):
    /// Produces a clean, smooth quad mesh with adaptive vertex placement inside active dual cells.
    pub fn extract_surface_nets_mesh(&self) -> Mesh {
        self.surface_nets().0
    }

    /// Fills voxels until no two inside voxels touch only along an edge. The surface of a shape like that
    /// would have edges with four faces, which is not closed.
    pub fn join_diagonals(&mut self) {
        let [nx, ny, nz] = self.dims;
        let steps = [1, nx, nx * ny];
        let sdf = &mut *self.sdf;
        let mut changed = true;
        while changed {
            changed = false;
            for (z, y, x) in (0..nz).flat_map(|z| (0..ny).flat_map(move |y| (0..nx).map(move |x| (z, y, x)))) {
                let first = (z * ny + y) * nx + x;
                for (a, b) in [(0, 1), (0, 2), (1, 2)] {
                    let room = |axis: usize| [x, y, z][axis] + 1 < [nx, ny, nz][axis];
                    if !room(a) || !room(b) {
                        continue;
                    }
                    let ids = [first, first + steps[a], first + steps[b], first + steps[a] + steps[b]];
                    let inside = ids.map(|i| sdf[i] < 0.0);
                    if inside[0] == inside[3] && inside[1] == inside[2] && inside[0] != inside[1] {
                        let (p, q) = if inside[0] { (ids[1], ids[2]) } else { (ids[0], ids[3]) };
                        let nearer = if sdf[p] <= sdf[q] { p } else { q };
                        sdf[nearer] = -1e-3 * self.voxel_size;
                        changed = true;
                    }
                }
            }
        }
    }

    /// The mesh of `extract_surface_nets_mesh` and the cell of every vertex: it lies between the middles of the
    /// voxels `[x, y, z]` and `[x + 1, y + 1, z + 1]`.
    pub fn surface_nets(&self) -> (Mesh, Vec<[usize; 3]>) {
        let [nx, ny, nz] = self.dims;
        if nx < 2 || ny < 2 || nz < 2 {
            return Default::default();
        }

        let mut cells = Vec::new();
        let mut positions = Vec::new();
        let mut colors = Vec::new();
        let mut cell_to_vert: HashMap<(usize, usize, usize), usize> = HashMap::new();

        let corner_offsets = [
            (0, 0, 0),
            (1, 0, 0),
            (0, 1, 0),
            (1, 1, 0),
            (0, 0, 1),
            (1, 0, 1),
            (0, 1, 1),
            (1, 1, 1),
        ];

        let cell_edges = [
            (0, 1),
            (2, 3),
            (4, 5),
            (6, 7),
            (0, 2),
            (1, 3),
            (4, 6),
            (5, 7),
            (0, 4),
            (1, 5),
            (2, 6),
            (3, 7),
        ];

        // 1. Place dual vertex in every `(x, y, z)` cell that straddles the 0-isosurface
        for z in 0..(nz - 1) {
            for y in 0..(ny - 1) {
                for x in 0..(nx - 1) {
                    let mut vals = [0.0f32; 8];
                    let mut pos8 = [Vec3::ZERO; 8];
                    let mut mask = 0u8;

                    for (i, &(dx, dy, dz)) in corner_offsets.iter().enumerate() {
                        let v = self.get_sdf(x + dx, y + dy, z + dz);
                        vals[i] = v;
                        pos8[i] = self.cell_pos(x + dx, y + dy, z + dz);
                        if v < 0.0 {
                            mask |= 1 << i;
                        }
                    }

                    if mask == 0 || mask == 0xFF {
                        continue;
                    }

                    // Average zero-crossing points across the 12 cell edges
                    let mut avg_pt = Vec3::ZERO;
                    let mut crossings = 0usize;
                    for &(a, b) in &cell_edges {
                        let va = vals[a];
                        let vb = vals[b];
                        if (va < 0.0) != (vb < 0.0) {
                            let denom = (va - vb).abs().max(1e-6);
                            let t = (va.abs() / denom).clamp(0.0, 1.0);
                            avg_pt += pos8[a].lerp(pos8[b], t);
                            crossings += 1;
                        }
                    }

                    let dual_pt = if crossings > 0 {
                        avg_pt / (crossings as f32)
                    } else {
                        (pos8[0] + pos8[7]) * 0.5
                    };

                    let v_idx = positions.len();
                    positions.push(dual_pt);
                    cells.push([x, y, z]);
                    colors.push(self.colors.get(self.idx(x, y, z)).copied().unwrap_or([1.0; 3]));
                    cell_to_vert.insert((x, y, z), v_idx);
                }
            }
        }

        // 2. Emit a quad for every grid edge that changes sign. The edges that start in the first
        // layer count too: a shape cut off at the end of the grid gets its wall there.
        let mut faces = Vec::new();

        for z in 0..(nz - 1) {
            for y in 0..(ny - 1) {
                for x in 0..(nx - 1) {
                    let v0 = self.get_sdf(x, y, z);

                    // X-axis edge from (x, y, z) to (x + 1, y, z)
                    let vx = self.get_sdf(x + 1, y, z);
                    if y > 0 && z > 0 && (v0 < 0.0) != (vx < 0.0) {
                        if let (Some(&c0), Some(&c1), Some(&c2), Some(&c3)) = (
                            cell_to_vert.get(&(x, y - 1, z - 1)),
                            cell_to_vert.get(&(x, y, z - 1)),
                            cell_to_vert.get(&(x, y, z)),
                            cell_to_vert.get(&(x, y - 1, z)),
                        ) {
                            if v0 < 0.0 {
                                faces.push(vec![c0, c1, c2, c3]);
                            } else {
                                faces.push(vec![c0, c3, c2, c1]);
                            }
                        }
                    }

                    // Y-axis edge from (x, y, z) to (x, y + 1, z)
                    let vy = self.get_sdf(x, y + 1, z);
                    if x > 0 && z > 0 && (v0 < 0.0) != (vy < 0.0) {
                        if let (Some(&c0), Some(&c1), Some(&c2), Some(&c3)) = (
                            cell_to_vert.get(&(x - 1, y, z - 1)),
                            cell_to_vert.get(&(x - 1, y, z)),
                            cell_to_vert.get(&(x, y, z)),
                            cell_to_vert.get(&(x, y, z - 1)),
                        ) {
                            if v0 < 0.0 {
                                faces.push(vec![c0, c1, c2, c3]);
                            } else {
                                faces.push(vec![c0, c3, c2, c1]);
                            }
                        }
                    }

                    // Z-axis edge from (x, y, z) to (x, y, z + 1)
                    let vz = self.get_sdf(x, y, z + 1);
                    if x > 0 && y > 0 && (v0 < 0.0) != (vz < 0.0) {
                        if let (Some(&c0), Some(&c1), Some(&c2), Some(&c3)) = (
                            cell_to_vert.get(&(x - 1, y - 1, z)),
                            cell_to_vert.get(&(x, y - 1, z)),
                            cell_to_vert.get(&(x, y, z)),
                            cell_to_vert.get(&(x - 1, y, z)),
                        ) {
                            if v0 < 0.0 {
                                faces.push(vec![c0, c1, c2, c3]);
                            } else {
                                faces.push(vec![c0, c3, c2, c1]);
                            }
                        }
                    }
                }
            }
        }

        let mut mesh = Mesh::new(positions, faces);
        mesh.colors = colors.into();
        mesh.recalculate_normals();
        (mesh, cells)
    }

    /// Blocky cubic voxel mesh generator with hidden-face culling.
    pub fn extract_blocky_mesh(&self) -> Mesh {
        let [nx, ny, nz] = self.dims;
        let mut positions = Vec::new();
        let mut colors = Vec::new();
        let mut faces = Vec::new();

        // Each side's direction, and its corners as steps from the voxel's lowest corner.
        let dirs: [([isize; 3], [[usize; 3]; 4]); 6] = [
            ([1, 0, 0], [[1, 0, 1], [1, 0, 0], [1, 1, 0], [1, 1, 1]]),
            ([-1, 0, 0], [[0, 0, 0], [0, 0, 1], [0, 1, 1], [0, 1, 0]]),
            ([0, 1, 0], [[0, 1, 1], [1, 1, 1], [1, 1, 0], [0, 1, 0]]),
            ([0, -1, 0], [[0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1]]),
            ([0, 0, 1], [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]]),
            ([0, 0, -1], [[1, 0, 0], [0, 0, 0], [0, 1, 0], [1, 1, 0]]),
        ];

        for z in 0..nz {
            for y in 0..ny {
                for x in 0..nx {
                    if self.get_sdf(x, y, z) >= 0.0 {
                        continue;
                    }
                    let col = self.colors[self.idx(x, y, z)];

                    for (d, corners) in &dirs {
                        let nx_i = x as isize + d[0];
                        let ny_i = y as isize + d[1];
                        let nz_i = z as isize + d[2];
                        let neighbor_solid = nx_i >= 0
                            && ny_i >= 0
                            && nz_i >= 0
                            && (nx_i as usize) < nx
                            && (ny_i as usize) < ny
                            && (nz_i as usize) < nz
                            && self.get_sdf(nx_i as usize, ny_i as usize, nz_i as usize) < 0.0;

                        if !neighbor_solid {
                            let base = positions.len();
                            for c in corners {
                                positions.push(self.corner_pos(x + c[0], y + c[1], z + c[2]));
                                colors.push(col);
                            }
                            faces.push(vec![base, base + 1, base + 2, base + 3]);
                        }
                    }
                }
            }
        }

        let mut mesh = Mesh::new(positions, faces);
        mesh.colors = colors.into();
        mesh.recalculate_normals();
        mesh
    }
}

/// A part's triangles, indexed for closest-point queries.
struct Surface {
    positions: Vec<Vec3>,
    colors: Vec<[f32; 3]>,
    tris: Vec<[u32; 3]>,
    bvh: Bvh,
    min: Vec3,
    max: Vec3,
}

impl Surface {
    fn new(mesh: &Mesh) -> Option<Self> {
        let positions = mesh.positions.to_vec();
        let mut tris = Vec::with_capacity(mesh.faces.len() * 2);
        let (mut min, mut max) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for face in mesh.faces.iter().filter(|f| f.len() >= 3) {
            tris.extend(mesh.face_triangles(face).map(|t| t.map(|c| face[c] as u32)));
            for &v in face {
                min = min.min(positions[v]);
                max = max.max(positions[v]);
            }
        }
        if tris.is_empty() {
            return None;
        }
        let colors = (0..positions.len()).map(|i| mesh.colors.get(i).copied().unwrap_or([1.0; 3])).collect();
        let bvh = Bvh::new(&positions, &tris);
        Some(Self { positions, colors, tris, bvh, min, max })
    }

    /// Distance to the surface and the colour painted at the closest point.
    fn nearest(&self, p: Vec3) -> (f32, [f32; 3]) {
        // Without a direction, both sides of the surface count the same.
        let Some((t, bary)) = self.bvh.closest(&self.positions, p, Vec3::ZERO) else {
            return (f32::INFINITY, [1.0; 3]);
        };
        let corner = |k: usize| self.tris[t][k] as usize;
        let mix = |v: &dyn Fn(usize) -> Vec3| (0..3).map(|k| v(corner(k)) * bary[k]).sum::<Vec3>();
        let point = mix(&|v| self.positions[v]);
        let color = mix(&|v| Vec3::from_array(self.colors[v]));
        (p.distance(point), color.to_array())
    }
}

pub struct Remeshed {
    pub mesh: Mesh,
    pub voxel_size: f32,
    /// Share of the part's visible surface (0..1) that the new mesh does not follow, because it
    /// belongs to features thinner than the grid can hold.
    pub lost: f32,
}

/// Voxel Remesh: Converts an arbitrary polygon `Mesh` into a signed distance field at `resolution`
/// and extracts a clean, uniform quad mesh via Dual Surface Nets. Vertex colours are kept.
pub fn voxel_remesh(mesh: &Mesh, resolution: usize) -> Result<Remeshed, String> {
    let surface = Surface::new(mesh).ok_or("the part has no faces")?;
    let winding = Winding::new(&surface.bvh, &surface.positions);
    let grid = VoxelGrid::from_surface(&surface, &winding, resolution)?;
    let mut remeshed = grid.extract_surface_nets_mesh();
    let colors: Vec<[f32; 3]> = remeshed.positions.iter().map(|&p| surface.nearest(p).1).collect();
    remeshed.colors = colors.into();
    let lost = lost_share(&surface, &winding, &remeshed, grid.voxel_size);
    Ok(Remeshed { mesh: remeshed, voxel_size: grid.voxel_size, lost })
}

/// Share of the outer surface further than a voxel from `result`, judged at triangle centres.
fn lost_share(surface: &Surface, winding: &Winding, result: &Mesh, voxel_size: f32) -> f32 {
    let Some(result) = Surface::new(result) else {
        return 1.0;
    };
    let step = surface.tris.len().div_ceil(20_000);
    let (mut lost, mut total) = (0.0, 0.0);
    for tri in surface.tris.iter().step_by(step) {
        let [a, b, c] = tri.map(|v| surface.positions[v as usize]);
        let cross = (b - a).cross(c - a);
        let (area, normal) = (cross.length(), cross.normalize_or_zero());
        let centre = (a + b + c) / 3.0;
        // Surface buried inside another piece of the part is meant to go.
        let clear = |side: f32| winding.at(centre + normal * (voxel_size * 0.05 * side)).abs() < 0.5;
        if area <= 0.0 || !(clear(1.0) || clear(-1.0)) {
            continue;
        }
        total += area;
        if result.nearest(centre).0 > voxel_size {
            lost += area;
        }
    }
    if total > 0.0 { lost / total } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modeling::{append, signed_volume, transformed};
    use crate::modeling_ops::check_mesh;
    use glam::Mat4;

    fn cone() -> Mesh {
        let profile = [glam::Vec2::new(0.0, 0.0), glam::Vec2::new(0.5, 0.0), glam::Vec2::new(0.0, 2.0)];
        crate::modeling::lathe(&profile, 12, 360.0, true, [1.0; 3]).unwrap()
    }

    #[test]
    fn remeshing_keeps_the_shape_of_every_part() {
        let mut overlapping = Mesh::cube(1.0);
        append(&mut overlapping, &transformed(&Mesh::cube(1.0), Mat4::from_translation(Vec3::new(0.5, 0.25, 0.0))));
        let mut inside_out = Mesh::sphere(1.0, 16, 24);
        inside_out.faces.iter_mut().for_each(|f| f.reverse());
        for (name, mesh, volume) in [
            ("cube", Mesh::cube(1.0), 1.0),
            ("2 cm cube", Mesh::cube(0.02), 8e-6),
            ("cone", cone(), 0.5),
            ("torus", Mesh::torus(1.0, 0.3, 32, 16), signed_volume(&Mesh::torus(1.0, 0.3, 32, 16))),
            ("overlapping cubes", overlapping, 2.0 - 0.375),
            ("inside out", inside_out, signed_volume(&Mesh::sphere(1.0, 16, 24))),
        ] {
            let result = voxel_remesh(&mesh, 40).unwrap();
            let found = signed_volume(&result.mesh);
            assert!((found / volume - 1.0).abs() < 0.05, "{name}: {found}, expected {volume}");
            assert!(result.lost < 0.02, "{name}: lost {}", result.lost);
            // Small parts are below check_mesh's millimetre grid, so check them enlarged.
            let scale = 1.0 / (mesh.bounds().1 - mesh.bounds().0).max_element();
            let report = check_mesh(&transformed(&result.mesh, Mat4::from_scale(Vec3::splat(scale))));
            assert!(report.watertight && !report.inside_out && report.components == 1, "{name}: {report:?}");
        }
    }

    #[test]
    fn remeshing_keeps_painted_colours() {
        let mut mesh = Mesh::sphere(1.0, 24, 32);
        let colors: Vec<[f32; 3]> = mesh.positions.iter().map(|p| if p.y > 0.0 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] }).collect();
        mesh.colors = colors.into();
        let result = voxel_remesh(&mesh, 32).unwrap().mesh;
        for (p, c) in result.positions.iter().zip(result.colors.iter()) {
            if p.y.abs() > 0.2 {
                let expected = if p.y > 0.0 { [1.0, 0.0, 0.0] } else { [0.0, 0.0, 1.0] };
                assert!((Vec3::from_array(*c) - Vec3::from_array(expected)).length() < 1e-3, "{p}: {c:?}");
            }
        }
    }

    #[test]
    fn remeshing_reports_what_it_cannot_hold() {
        assert!(voxel_remesh(&Mesh::plane(1.0, 4), 32).is_err(), "a sheet has no inside");
        assert!(voxel_remesh(&Mesh::default(), 32).is_err());
        // A block with a thin rod that falls between the voxels.
        let mut mesh = Mesh::cube(1.0);
        let rod = Mat4::from_translation(Vec3::new(0.013, 1.0, 0.017)) * Mat4::from_scale(Vec3::new(0.01, 1.2, 0.01));
        append(&mut mesh, &transformed(&Mesh::cube(1.0), rod));
        assert!(voxel_remesh(&mesh, 12).unwrap().lost > 0.0);
        assert!(voxel_remesh(&Mesh::cube(1.0), 12).unwrap().lost < 0.01);
    }

    #[test]
    fn a_part_away_from_its_origin_becomes_voxels_in_place_and_can_grow() {
        // Like a chair, whose origin is on the ground.
        let mut mesh = transformed(&Mesh::cube(1.0), Mat4::from_translation(Vec3::new(4.0, 0.5, -2.0)));
        mesh.colors = vec![[0.2, 0.9, 0.1]; mesh.positions.len()].into();
        let (mut grid, lost) = VoxelGrid::from_mesh(&mesh, 32).unwrap();
        assert!(lost < 0.02);
        let voxel = grid.voxel_size;
        let (min, max) = grid.extract_mesh().bounds();
        assert!((min - Vec3::new(3.5, 0.0, -2.5)).length() < voxel && (max - Vec3::new(4.5, 1.0, -1.5)).length() < voxel);

        // A ball on top, well past the grid that was made for the cube.
        assert!(grid.apply_brush(VoxelBrushOp::AddSphere, Vec3::new(4.0, 2.0, -2.0), 0.6, [1.0, 0.0, 0.0], false));
        let grown = grid.extract_mesh();
        let (min, max) = grown.bounds();
        assert!((max.y - 2.6).abs() < voxel && min.y.abs() < voxel, "{min} {max}");
        let ball = 4.0 / 3.0 * std::f32::consts::PI * 0.6f32.powi(3);
        let volume = signed_volume(&grown);
        assert!((volume - 1.0 - ball).abs() < 0.08, "{volume}");
        assert!(check_mesh(&grown).watertight);
        assert!(grown.colors.iter().any(|c| c[1] > 0.8) && grown.colors.iter().any(|c| c[0] > 0.8));

        // Too far away for one grid: reported, and the part is left alone.
        let before = grid.dims;
        assert!(!grid.apply_brush(VoxelBrushOp::AddSphere, Vec3::new(400.0, 0.0, 0.0), 0.5, [1.0; 3], false));
        assert_eq!(grid.dims, before);
    }

    #[test]
    #[ignore]
    fn measure_remeshing() {
        for (name, mesh, res) in [
            ("cube", Mesh::cube(1.0), 32),
            ("2 cm cube", Mesh::cube(0.02), 32),
            ("cone", cone(), 32),
            ("sphere", Mesh::sphere(1.0, 32, 48), 32),
            ("dense sphere", Mesh::sphere(1.0, 100, 100), 48),
            ("dense sphere", Mesh::sphere(1.0, 100, 100), 128),
        ] {
            let start = std::time::Instant::now();
            let result = voxel_remesh(&mesh, res).unwrap();
            println!(
                "{name} at {res}: {} faces in {:.0} ms, volume {} -> {}, lost {:.3}",
                result.mesh.faces.len(), start.elapsed().as_secs_f32() * 1e3,
                signed_volume(&mesh), signed_volume(&result.mesh), result.lost
            );
        }
    }
}

#[cfg(test)]
mod sculpt_tests {
    use super::*;
    use crate::modeling::{append, transformed};
    use crate::modeling_ops::{Rng, check_mesh, subdivide_smooth};
    use glam::Mat4;

    fn settings(brush: SculptBrush, radius: f32) -> SculptSettings {
        SculptSettings { brush, radius, strength: 1.0, ..Default::default() }
    }

    /// Every face with its own corners, as imported and flat-shaded parts have.
    fn separate_faces(mesh: &Mesh) -> Mesh {
        let mut positions = Vec::new();
        let faces = mesh
            .faces
            .iter()
            .map(|f| {
                let first = positions.len();
                positions.extend(f.iter().map(|&v| mesh.positions[v]));
                (first..positions.len()).collect()
            })
            .collect();
        Mesh::new(positions, faces)
    }

    fn closed(mesh: &Mesh) -> bool {
        let report = check_mesh(mesh);
        report.watertight && !report.inside_out && report.inconsistent_edges == 0
    }

    #[test]
    fn dynamic_topology_never_opens_the_surface() {
        let mut rng = Rng::new(11);
        let mut rounded = Mesh::cube(1.6);
        subdivide_smooth(&mut rounded, 2).unwrap();
        for (name, source) in [
            ("cube", Mesh::cube(1.6)),
            ("separate cube", separate_faces(&Mesh::cube(1.6))),
            ("ball", Mesh::sphere(1.0, 12, 16)),
            ("separate rounded cube", separate_faces(&rounded)),
        ] {
            for brush in [SculptBrush::Draw, SculptBrush::Inflate, SculptBrush::Smooth, SculptBrush::Crease] {
                let mut mesh = source.clone();
                for _ in 0..6 {
                    let toward = Vec3::new(rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), rng.range(-1.0, 1.0));
                    let hit = toward.normalize_or(Vec3::Y) * 0.8;
                    let (_, normal) = surface_normal_at(&mesh, hit).unwrap();
                    let mut s = settings(brush, rng.range(0.2, 0.6));
                    s.strength = 0.5;
                    s.dyntopo_enabled = true;
                    s.dyntopo_detail_size = s.radius * 0.3;
                    s.symmetry_x = rng.next_f32() > 0.5;
                    apply_sculpt_stroke(&mut mesh, hit, normal, Vec3::ZERO, &s);
                }
                assert!(mesh.faces.len() > source.faces.len(), "{name} {brush:?}");
                assert!(closed(&mesh), "{name} {brush:?}: {:?}", check_mesh(&mesh));
            }
        }
    }

    #[test]
    fn refining_reaches_the_detail_size_without_slivers() {
        let mut mesh = Mesh::cube(2.0);
        mesh.selected_faces = [4].into_iter().collect(); // the top
        let center = Vec3::new(0.3, 1.0, 0.2);
        subdivide_edges_in_sphere(&mut mesh, center, 0.3, 0.06);
        assert!(closed(&mesh));
        let sides = |f: &Vec<usize>| [0, 1, 2].map(|i| mesh.positions[f[i]].distance(mesh.positions[f[(i + 1) % 3]]));
        for (fi, f) in mesh.faces.iter().enumerate().filter(|(_, f)| f.len() == 3) {
            let sides = sides(f);
            let longest = sides.iter().copied().fold(0.0, f32::max);
            if mesh.face_center(fi).distance(center) < 0.28 {
                assert!(longest <= 0.0601, "{longest}");
            }
            // Right triangles cut in halves stay right triangles: height is half the base.
            assert!(mesh.face_area(fi) / (longest * longest) > 0.12, "sliver: {sides:?}");
        }
        // The selection still covers the top and nothing else.
        let area: f32 = mesh.selected_faces.iter().map(|&f| mesh.face_area(f)).sum();
        assert!((area - 4.0).abs() < 1e-3, "{area}");
        assert!(mesh.selected_faces.iter().all(|&f| mesh.face_normal(f).y > 0.99));
        // Where the edges are short enough already, nothing changes.
        let faces = mesh.faces.len();
        subdivide_edges_in_sphere(&mut mesh, center, 0.2, 0.1);
        assert_eq!(mesh.faces.len(), faces);
    }

    #[test]
    fn brushes_move_faces_that_meet_at_hard_edges_together() {
        let mut rounded = Mesh::cube(1.0);
        subdivide_smooth(&mut rounded, 2).unwrap();
        let source = separate_faces(&rounded);
        for &brush in SculptBrush::all() {
            let mut mesh = source.clone();
            let hit = Vec3::new(0.1, source.bounds().1.y, 0.1);
            let touched = apply_sculpt_stroke(&mut mesh, hit, Vec3::Y, Vec3::new(0.0, 0.1, 0.05), &settings(brush, 0.4));
            assert!(touched > 0 && mesh.positions.to_vec() != source.positions.to_vec(), "{brush:?}");
            assert!(closed(&mesh), "{brush:?}: {:?}", check_mesh(&mesh));
        }
    }

    #[test]
    fn voxel_surfaces_are_closed() {
        for mode in [VoxelMeshingMode::SmoothSurfaceNets, VoxelMeshingMode::BlockyVoxels] {
            let (mut ball_on_cube, _) = VoxelGrid::from_mesh(&Mesh::cube(1.0), 32).unwrap();
            ball_on_cube.meshing_mode = mode;
            assert!(ball_on_cube.apply_brush(VoxelBrushOp::AddSphere, Vec3::new(0.0, 0.4, 0.0), 0.5, [1.0; 3], false));
            // Far more than a grid can hold: it ends at the grid's walls, on all six sides.
            let (mut cut_off, _) = VoxelGrid::from_mesh(&Mesh::cube(1.0), 32).unwrap();
            cut_off.meshing_mode = mode;
            assert!(!cut_off.apply_brush(VoxelBrushOp::AddBox, Vec3::ZERO, 45.0, [1.0; 3], false));
            for (name, grid) in [("ball on cube", ball_on_cube), ("cut off", cut_off)] {
                let r = check_mesh(&grid.extract_mesh());
                assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0 && r.components == 1, "{name} {mode:?}: {r:?}");
            }
        }
    }

    #[test]
    fn a_stroke_on_the_mirror_plane_is_not_doubled() {
        let bump = |symmetry: bool, x: f32| {
            let mut mesh = Mesh::plane(4.0, 40);
            let mut s = settings(SculptBrush::Draw, 0.5);
            s.symmetry_x = symmetry;
            apply_sculpt_stroke(&mut mesh, Vec3::new(x, 0.0, 0.0), Vec3::Y, Vec3::ZERO, &s);
            mesh
        };
        let (plain, mirrored) = (bump(false, 0.0), bump(true, 0.0));
        assert!((plain.bounds().1.y - mirrored.bounds().1.y).abs() < 1e-5);
        let both = bump(true, 1.0);
        let raised = |x: f32| both.positions.iter().filter(|p| (p.x - x).abs() < 0.4 && p.y > 0.01).count();
        assert!(raised(1.0) > 0 && raised(1.0) == raised(-1.0));
    }

    #[test]
    fn overlapping_symmetry_stroke_stays_symmetric_and_keeps_centerline_centered() {
        let mut mesh = Mesh::plane(4.0, 40);
        let mut s = settings(SculptBrush::Grab, 0.6);
        s.symmetry_x = true;
        apply_sculpt_stroke(
            &mut mesh,
            Vec3::new(0.2, 0.0, 0.0),
            Vec3::Y,
            Vec3::new(0.3, 0.1, 0.0),
            &s,
        );
        // Vertices that started on x = 0 must remain on x = 0.
        let center_drift = mesh
            .positions
            .iter()
            .zip(Mesh::plane(4.0, 40).positions.iter())
            .filter(|(_, orig)| orig.x.abs() < 1e-5)
            .map(|(after, _)| after.x.abs())
            .fold(0.0f32, f32::max);
        assert!(center_drift < 1e-5, "centerline drifted by {center_drift}");

        // Every displaced vertex must have an exact mirror counterpart across X.
        for &p in &mesh.positions {
            let mirror = Vec3::new(-p.x, p.y, p.z);
            let nearest = mesh
                .positions
                .iter()
                .map(|q| q.distance(mirror))
                .fold(f32::INFINITY, f32::min);
            assert!(nearest < 1e-4, "vertex {p} broke X symmetry (nearest mirror {nearest})");
        }
    }

    #[test]
    fn the_surface_normal_comes_from_the_closest_faces() {
        let mut mesh = Mesh::cube(1.0);
        append(&mut mesh, &transformed(&Mesh::cube(1.0), Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0))));
        let at = |p: Vec3| surface_normal_at(&mesh, p).unwrap();
        assert!(at(Vec3::new(5.1, 0.6, 0.2)).1.distance(Vec3::Y) < 1e-4);
        assert!((at(Vec3::new(5.1, 0.6, 0.2)).0 - 0.1).abs() < 1e-5);
        assert!(at(Vec3::new(4.5, 0.0, 0.0)).1.distance(Vec3::NEG_X) < 1e-4);
        // On an edge: halfway between the two sides.
        assert!(at(Vec3::new(0.5, 0.5, 0.1)).1.distance(Vec3::new(1.0, 1.0, 0.0).normalize()) < 1e-4);
        assert!(surface_normal_at(&Mesh::default(), Vec3::ZERO).is_none());
    }

    /// Close to the middle all mirrored dabs overlap. Together they must not overshoot.
    #[test]
    fn overlapping_mirrored_dabs_never_make_the_surface_rougher() {
        let bump = |m: &Mesh| {
            let near = |p: &&Vec3| p.x.abs() < 0.35 && p.z.abs() < 0.35;
            m.positions.iter().filter(near).map(|p| p.y.abs()).fold(0.0f32, f32::max)
        };
        for brush in [SculptBrush::Smooth, SculptBrush::Flatten] {
            for (symmetry_x, symmetry_z) in [(false, false), (true, false), (true, true)] {
                let mut mesh = Mesh::plane(4.0, 40);
                let mut rng = Rng::new(7);
                for p in &mut mesh.positions {
                    p.y = rng.range(-0.02, 0.02);
                }
                mesh.recalculate_normals();
                let s = SculptSettings { symmetry_x, symmetry_z, ..settings(brush, 0.8) };
                let start = bump(&mesh);
                let mut last = start;
                for _ in 0..5 {
                    apply_sculpt_stroke(&mut mesh, Vec3::new(0.1, 0.0, 0.1), Vec3::Y, Vec3::ZERO, &s);
                    let now = bump(&mesh);
                    // A flattened surface may still tilt a little once it is even.
                    assert!(now <= last + start * 0.05, "{brush:?} x={symmetry_x} z={symmetry_z}: {last} grew to {now}");
                    last = now;
                }
                assert!(last < start * 0.6, "{brush:?} x={symmetry_x} z={symmetry_z}: {start} only became {last}");
            }
        }
        // Nor may pinching turn the surface inside out by pulling vertices past the brush centre.
        let mut mesh = Mesh::plane(4.0, 40);
        let s = SculptSettings { symmetry_x: true, symmetry_z: true, ..settings(SculptBrush::Pinch, 0.8) };
        apply_sculpt_stroke(&mut mesh, Vec3::new(0.001, 0.0, 0.001), Vec3::Y, Vec3::ZERO, &s);
        for (before, after) in Mesh::plane(4.0, 40).positions.iter().zip(mesh.positions.iter()) {
            assert!(before.x * after.x >= -1e-4 && before.z * after.z >= -1e-4, "{before} was pulled to {after}");
        }
    }
}
