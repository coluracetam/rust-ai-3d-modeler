//! Higher-level modeling operations for agents: bevel, mirror, array, lathe, sweep and
//! constructive solid geometry (union / subtract / intersect).
use crate::mesh::Mesh;
use glam::{DMat4, DVec3, Mat4, Quat, Vec2, Vec3};
use std::collections::{HashMap, HashSet};

type QPt = (i32, i32, i32);

/// Signed volume of a closed mesh; negative means faces are wound inside-out.
///
/// A bent face counts as the average of its fans from every corner, not as the triangles it is
/// drawn with: those lie further in on an inside-out mesh, where the two sides of a thin sheet
/// would cross and hide the wrong winding.
pub fn signed_volume(mesh: &Mesh) -> f32 {
    let mut v = 0.0;
    for (fi, f) in mesh.faces.iter().enumerate() {
        if f.len() < 3 {
            continue;
        }
        let corner = |i: usize| mesh.positions[f[i % f.len()]];
        let around: Vec3 = (0..f.len()).map(|i| corner(i).cross(corner(i + 1))).sum();
        v += mesh.face_center(fi).dot(around);
    }
    v / 6.0
}

fn flip_faces(mesh: &mut Mesh) {
    for f in &mut mesh.faces {
        f.reverse();
    }
}

fn finish(mut mesh: Mesh, color: [f32; 3]) -> Mesh {
    mesh.colors = vec![color; mesh.positions.len()].into();
    mesh.recalculate_normals();
    mesh
}

// ---------------------------------------------------------------------------
// Bevel
// ---------------------------------------------------------------------------

/// Chamfer the border of the selected face region by `width`.
///
/// The selected region shrinks inward by `width`, its old border drops by `width` along the
/// region normal (taking neighbouring faces with it), and a chamfer strip joins the two.
/// A width that does not fit is refused, and the message says which one does.
pub fn bevel_selected(mesh: &mut Mesh, width: f32) -> Result<usize, String> {
    let bevel = |width: f32| {
        let mut wide = mesh.clone();
        let edges = bevel_region(&mut wide, width)?;
        Ok::<_, String>((edges, (!folds(mesh, &wide)).then_some(wide)))
    };
    if let (edges, Some(done)) = bevel(width)? {
        *mesh = done;
        return Ok(edges);
    }
    let fits = widest_that_fits(width, |width| bevel(width).is_ok_and(|(_, done)| done.is_some()));
    Err(format!("A bevel of {width} is wider than the faces it cuts into; up to {fits} fits here"))
}

/// The largest width below `too_wide` that `fits`, rounded down to two digits.
pub fn widest_that_fits(too_wide: f32, fits: impl Fn(f32) -> bool) -> String {
    let (mut most, mut not) = (0.0, too_wide);
    for _ in 0..24 {
        let middle = (most + not) * 0.5;
        if fits(middle) { most = middle } else { not = middle }
    }
    let place = most.max(1e-9).log10().floor() as i32 - 1;
    let most = (most / 10f32.powi(place)).floor() * 10f32.powi(place);
    format!("{most:.0$}", (-place).max(0) as usize)
}

/// Whether an edge of a face in `before` turned round in `after`, where the same faces come first.
fn folds(before: &Mesh, after: &Mesh) -> bool {
    before.faces.iter().zip(after.faces.iter()).any(|(old, new)| {
        let edge = |mesh: &Mesh, face: &[usize], i: usize| {
            mesh.positions[face[(i + 1) % face.len()]] - mesh.positions[face[i]]
        };
        (0..old.len()).any(|i| {
            let was = edge(before, old, i);
            was != Vec3::ZERO && was.dot(edge(after, new, i)) <= 1e-4 * was.length_squared()
        })
    })
}

fn bevel_region(mesh: &mut Mesh, width: f32) -> Result<usize, String> {
    if mesh.selected_faces.is_empty() {
        return Err("No faces selected to bevel".into());
    }
    if !(width.is_finite() && width > 0.0) {
        return Err("Bevel width must be positive".into());
    }
    let selected: Vec<usize> = {
        let mut s: Vec<usize> = mesh
            .selected_faces
            .iter()
            .copied()
            .filter(|&f| f < mesh.faces.len() && mesh.faces[f].len() >= 3)
            .collect();
        s.sort_unstable();
        s
    };
    // Weld by position so split-vertex meshes behave like connected ones.
    let grid = mesh.weld_grid(crate::mesh::SELECT_WELD);
    let mut rep: HashMap<QPt, usize> = HashMap::new();
    let weld = |vi: usize, rep: &mut HashMap<QPt, usize>, mesh: &Mesh| -> usize {
        *rep.entry(grid.place(mesh.positions[vi])).or_insert(vi)
    };
    let mut directed = HashSet::new();
    let mut vertex_normal: HashMap<usize, Vec3> = HashMap::new();
    for &fi in &selected {
        let n = mesh.face_normal(fi);
        let face = mesh.faces[fi].clone();
        for i in 0..face.len() {
            let u = weld(face[i], &mut rep, mesh);
            let v = weld(face[(i + 1) % face.len()], &mut rep, mesh);
            if u != v {
                directed.insert((u, v));
            }
            *vertex_normal.entry(u).or_default() += n;
        }
    }
    let mut boundary: Vec<(usize, usize)> = directed
        .iter()
        .copied()
        .filter(|&(u, v)| !directed.contains(&(v, u)))
        .collect();
    boundary.sort_unstable();
    if boundary.is_empty() {
        return Err("The selection has no open border to bevel; select a region, not a whole closed part".into());
    }
    let normal_of = |w: usize| vertex_normal.get(&w).copied().unwrap_or(Vec3::Y).normalize_or(Vec3::Y);

    // Inward offset for every border vertex (mitred at corners).
    let mut inward: HashMap<usize, (Vec3, Vec<Vec3>)> = HashMap::new();
    for &(u, v) in &boundary {
        let d = (mesh.positions[v] - mesh.positions[u]).normalize_or_zero();
        for w in [u, v] {
            let side = normal_of(w).cross(d).normalize_or_zero();
            let e = inward.entry(w).or_default();
            e.0 += side;
            e.1.push(side);
        }
    }
    let mut new_vertex: HashMap<usize, usize> = HashMap::new();
    for (&w, (sum, sides)) in &inward {
        let dir = sum.normalize_or_zero();
        let cos = sides
            .iter()
            .map(|s| dir.dot(*s))
            .fold(1.0_f32, f32::min)
            .max(0.35);
        let p = mesh.positions[w] + dir * (width / cos);
        let color = mesh.colors.get(w).copied().unwrap_or([0.8, 0.8, 0.8]);
        new_vertex.insert(w, mesh.positions.len());
        mesh.positions.push(p);
        mesh.normals.push(normal_of(w));
        mesh.colors.push(color);
    }
    // Selected faces use the inner ring.
    for &fi in &selected {
        for i in 0..mesh.faces[fi].len() {
            let vi = mesh.faces[fi][i];
            if let Some(w) = rep.get(&grid.place(mesh.positions[vi])) {
                if let Some(&nv) = new_vertex.get(w) {
                    mesh.faces[fi][i] = nv;
                }
            }
        }
    }
    // Chamfer strip.
    for &(u, v) in &boundary {
        mesh.faces.push(vec![u, v, new_vertex[&v], new_vertex[&u]]);
    }
    // Drop the old border (and every coincident vertex of neighbouring faces).
    let drops: HashMap<QPt, Vec3> = inward
        .keys()
        .map(|&w| (grid.place(mesh.positions[w]), normal_of(w) * width))
        .collect();
    let new_set: HashSet<usize> = new_vertex.values().copied().collect();
    for vi in 0..mesh.positions.len() {
        if new_set.contains(&vi) {
            continue;
        }
        if let Some(d) = drops.get(&grid.place(mesh.positions[vi])) {
            mesh.positions[vi] -= *d;
        }
    }
    mesh.recalculate_normals();
    Ok(boundary.len())
}

// ---------------------------------------------------------------------------
// Mirror / array
// ---------------------------------------------------------------------------

pub fn axis_index(axis: &str) -> Result<usize, String> {
    match axis.to_lowercase().as_str() {
        "x" => Ok(0),
        "y" => Ok(1),
        "z" => Ok(2),
        other => Err(format!("Unknown axis '{other}'; use x, y or z")),
    }
}

/// A copy of `mesh` reflected across the local plane through the origin normal to `axis`.
pub fn mirrored(mesh: &Mesh, axis: usize) -> Mesh {
    let mut scale = Vec3::ONE;
    scale[axis] = -1.0;
    join_copies(mesh, &[Mat4::from_scale(scale)])
}

/// Numbers points, with one number for all points in the same place.
struct Places {
    /// How far apart two points can be and still be the same one.
    same: f32,
    cells: HashMap<glam::IVec3, u32>,
}

impl Places {
    fn new(same: f32) -> Self {
        Self { same, cells: HashMap::new() }
    }

    /// A point close to the side of its cell is looked for next door too: the halves of a
    /// symmetric part, or two copies that touch, can be a rounding error apart.
    fn at(&mut self, p: Vec3) -> u32 {
        let cell = |shift: Vec3| (p / self.same + shift).round().as_ivec3();
        let near = |i: usize| {
            let side = |bit: usize| if i >> bit & 1 == 0 { 0.05 } else { -0.05 };
            cell(Vec3::new(side(0), side(1), side(2)))
        };
        let next = self.cells.len() as u32;
        let known = (0..8).find_map(|i| self.cells.get(&near(i)).copied());
        known.unwrap_or_else(|| *self.cells.entry(cell(Vec3::ZERO)).or_insert(next))
    }
}

/// A face as the places around it, from the lowest one on, so that equal faces compare equal.
fn ring(places: &mut dyn Iterator<Item = u32>) -> Vec<u32> {
    let mut ring: Vec<u32> = places.collect();
    let first = (0..ring.len()).min_by_key(|&i| ring[i]).unwrap_or(0);
    ring.rotate_left(first);
    ring
}

/// What `add_mirrored_half` did.
#[derive(Debug, PartialEq)]
pub struct MirroredHalf {
    /// Faces the reflection added. None when the part was symmetric already.
    pub added: usize,
    /// Faces of the part that reach across the plane and so run through their own reflection.
    pub crossing: usize,
    /// Edges that more than two faces share now, and did not before.
    pub crowded: usize,
}

/// Adds the reflection of `mesh` across the local plane through the origin normal to `axis`, as
/// one surface where the two halves meet:
/// - the wall that closes a half at the plane is left out, or it would stay inside the result twice
/// - faces that are their own reflection, or have it already, are not doubled
///
/// Keeps the selected faces selected.
pub fn add_mirrored_half(mesh: &mut Mesh, axis: usize) -> MirroredHalf {
    let mut reflection = Vec3::ONE;
    reflection[axis] = -1.0;
    // Points this close are the same one. Far finer than what `check_mesh` tells apart, which would
    // lose small details, and what lies close to the plane where a ball rests on it.
    let (min, max) = mesh.bounds();
    let same = ((max - min).max_element() * 1e-5).max(min.abs().max(max.abs()).max_element() * 2.5e-6);
    let on_plane = |v: usize| mesh.positions[v][axis].abs() <= same;

    let mut places = Places::new(same);
    let here: Vec<u32> = mesh.positions.iter().map(|&p| places.at(p)).collect();
    let there: Vec<u32> = mesh.positions.iter().map(|&p| places.at(p * reflection)).collect();

    let walls = walls_on_plane(mesh, &here, &on_plane);
    let present: HashSet<Vec<u32>> =
        mesh.faces.iter().map(|f| ring(&mut f.iter().map(|&v| here[v]))).collect();

    let mut result = MirroredHalf { added: 0, crossing: 0, crowded: 0 };
    // How many faces use each edge: walls, the other faces of the part, and their reflections.
    let mut users: HashMap<(u32, u32), [u32; 3]> = HashMap::with_capacity(mesh.faces.len() * 4);
    let mut count = |places: &[u32], face: &[usize], kind: usize| {
        for edge in edges(places, face) {
            users.entry(edge).or_default()[kind] += 1;
        }
    };
    let base = mesh.positions.len();
    let mut faces = Vec::with_capacity(mesh.faces.len() * 2);
    let mut copies = Vec::with_capacity(mesh.faces.len());
    let mut selected = HashSet::new();
    for (i, face) in mesh.faces.iter().enumerate() {
        if walls.contains(&i) {
            count(&here, face, 0);
            continue;
        }
        count(&here, face, 1);
        if mesh.selected_faces.contains(&i) {
            selected.insert(faces.len());
        }
        faces.push(face.clone());
        if present.contains(&ring(&mut face.iter().rev().map(|&v| there[v]))) {
            continue;
        }
        count(&there, face, 2);
        copies.push(face.iter().rev().map(|&v| v + base).collect::<Vec<_>>());
        let side = |sign: f32| face.iter().any(|&v| mesh.positions[v][axis] * sign > same);
        result.crossing += usize::from(side(1.0) && side(-1.0));
    }
    result.added = copies.len();
    result.crowded = users.values().filter(|[wall, own, new]| wall + own <= 2 && *new <= 2 && own + new > 2).count();
    if copies.is_empty() && walls.is_empty() {
        return result;
    }
    faces.extend(copies);

    // The two halves meet at exactly the same points.
    let mut positions = mesh.positions.to_vec();
    positions.iter_mut().filter(|p| p[axis].abs() <= same).for_each(|p| p[axis] = 0.0);
    positions.extend_from_within(..);
    positions[base..].iter_mut().for_each(|p| *p *= reflection);
    let mut colors = mesh.colors.to_vec();
    colors.resize(base, [1.0; 3]);
    colors.extend_from_within(..);
    *mesh = mesh_from_parts(positions, colors, faces);
    mesh.compact_unused_vertices();
    mesh.selected_faces = selected;
    result
}

/// The edges of a face as pairs of places, the lower one first, without those too short to have two.
fn edges<'a>(places: &'a [u32], face: &'a [usize]) -> impl Iterator<Item = (u32, u32)> + 'a {
    (0..face.len()).map(move |i| {
        let (a, b) = (places[face[i]], places[face[(i + 1) % face.len()]]);
        (a.min(b), a.max(b))
    }).filter(|(a, b)| a != b)
}

/// The faces in the mirror plane that close a half there. A sheet that lies in the plane and ends
/// there closes nothing, so a face with a free edge is not one, nor are its neighbours in the plane.
fn walls_on_plane(mesh: &Mesh, places: &[u32], on_plane: &dyn Fn(usize) -> bool) -> HashSet<usize> {
    let edges = |f: usize| edges(places, &mesh.faces[f]);
    let mut walls: HashSet<usize> =
        (0..mesh.faces.len()).filter(|&f| mesh.faces[f].iter().all(|&v| on_plane(v))).collect();
    if walls.is_empty() {
        return walls;
    }
    let mut users: HashMap<(u32, u32), Vec<usize>> = walls.iter().flat_map(|&f| edges(f)).map(|e| (e, Vec::new())).collect();
    for f in 0..mesh.faces.len() {
        for e in edges(f) {
            if let Some(faces) = users.get_mut(&e) {
                faces.push(f);
            }
        }
    }
    let mut open: Vec<usize> = walls.iter().copied().filter(|&f| edges(f).any(|e| users[&e].len() < 2)).collect();
    while let Some(f) = open.pop() {
        if walls.remove(&f) {
            open.extend(edges(f).flat_map(|e| &users[&e]).copied().filter(|n| walls.contains(n)));
        }
    }
    walls
}

/// Append `other` (already in this mesh's space) to `mesh`.
pub fn append(mesh: &mut Mesh, other: &Mesh) {
    join(mesh, other);
    mesh.recalculate_normals();
}

/// `append` without working out the normals again, for adding many pieces in a row.
pub fn join(mesh: &mut Mesh, other: &Mesh) {
    let base = mesh.positions.len();
    let v = other.positions.len();
    mesh.positions.extend_from_slice(&other.positions);
    mesh.normals.extend_from_slice(&other.normals);
    mesh.colors.resize(base, [0.8, 0.8, 0.8]);
    let given = other.colors.len().min(v);
    mesh.colors.extend_from_slice(&other.colors[..given]);
    mesh.colors.resize(base + v, [0.8, 0.8, 0.8]);
    mesh.faces
        .extend(other.faces.iter().map(|f| f.iter().map(|i| i + base).collect::<Vec<_>>()));
}

/// Appends `source`, moved by `m`, straight into the target buffers without building a temporary
/// mesh or recalculating normals.
pub fn join_transformed_into(
    positions: &mut Vec<Vec3>,
    colors: &mut Vec<[f32; 3]>,
    faces: &mut Vec<Vec<usize>>,
    source: &Mesh,
    m: Mat4,
    tint: Option<[f32; 3]>,
) {
    let base = positions.len();
    let v = source.positions.len();
    if m == Mat4::IDENTITY {
        positions.extend_from_slice(&source.positions);
    } else {
        positions.extend(source.positions.iter().map(|&p| m.transform_point3(p)));
    }
    let given = source.colors.len().min(v);
    match tint {
        Some(t) => {
            colors.extend(source.colors[..given].iter().map(|c| [c[0] * t[0], c[1] * t[1], c[2] * t[2]]));
            colors.resize(base + v, t);
        }
        None => {
            colors.extend_from_slice(&source.colors[..given]);
            colors.resize(base + v, [1.0, 1.0, 1.0]);
        }
    }
    if m.determinant() < 0.0 {
        faces.extend(source.faces.iter().map(|f| f.iter().rev().map(|&i| i + base).collect()));
    } else {
        faces.extend(source.faces.iter().map(|f| f.iter().map(|&i| i + base).collect()));
    }
}

/// Finishes buffers filled with `join_transformed_into` in one normal pass.
pub fn mesh_from_parts(positions: Vec<Vec3>, colors: Vec<[f32; 3]>, faces: Vec<Vec<usize>>) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.positions = positions.into();
    mesh.colors = colors.into();
    mesh.faces = faces.into();
    mesh.recalculate_normals();
    mesh
}

/// Joins one copy of `source` per transform into a single mesh, with one allocation and one normal
/// pass.
pub fn join_copies(source: &Mesh, transforms: &[Mat4]) -> Mesh {
    let (positions, colors, faces) = copies(source, transforms);
    mesh_from_parts(positions, colors, faces)
}

fn copies(source: &Mesh, transforms: &[Mat4]) -> (Vec<Vec3>, Vec<[f32; 3]>, Vec<Vec<usize>>) {
    let n = transforms.len();
    let mut positions = Vec::with_capacity(source.positions.len() * n);
    let mut colors = Vec::with_capacity(source.positions.len() * n);
    let mut faces = Vec::with_capacity(source.faces.len() * n);
    for &m in transforms {
        join_transformed_into(&mut positions, &mut colors, &mut faces, source, m, None);
    }
    (positions, colors, faces)
}

/// `join_copies` for copies that may stand against each other: two walls in the same place, of
/// different copies and facing each other, are inside the result and are left out, so that solid
/// copies become one solid. Keeps the selected faces of the first copy selected, and tells how many
/// walls there were.
pub fn join_touching_copies(source: &Mesh, transforms: &[Mat4]) -> (Mesh, usize) {
    let (mut positions, colors, mut faces) = copies(source, transforms);
    let (walls, place) = walls_between_copies(source, &positions, &faces);
    if walls.is_empty() {
        let mut mesh = mesh_from_parts(positions, colors, faces);
        mesh.selected_faces = source.selected_faces.clone();
        return (mesh, 0);
    }
    // The copies meet at exactly the same points.
    let mut first = HashMap::new();
    for (p, place) in positions.iter_mut().zip(place) {
        if let Some(place) = place {
            *p = *first.entry(place).or_insert(*p);
        }
    }
    let selected = source.selected_faces.iter().filter(|f| !walls.contains(f));
    let selected = selected.map(|&f| f - walls.iter().filter(|&&w| w < f).count()).collect();
    let mut index = 0;
    faces.retain(|_| {
        index += 1;
        !walls.contains(&(index - 1))
    });
    let mut mesh = mesh_from_parts(positions, colors, faces);
    mesh.compact_unused_vertices();
    mesh.selected_faces = selected;
    (mesh, walls.len())
}

/// Which of the `faces` of several copies of `source` stand against another copy, and the number of
/// the place of each corner that may touch one.
fn walls_between_copies(source: &Mesh, positions: &[Vec3], faces: &[Vec<usize>]) -> (HashSet<usize>, Vec<Option<u32>>) {
    let (corners, sides) = (source.positions.len(), source.faces.len());
    let count = positions.len() / corners.max(1);
    let (min, max) = source.bounds();
    let reach = positions.iter().fold(0.0f32, |far, p| far.max(p.abs().max_element()));
    // As for a mirrored half: far finer than any detail, but above the rounding far from the origin.
    let same = ((max - min).max_element() * 1e-5).max(reach * 2.5e-6);
    let mut walls = HashSet::new();
    let mut place = vec![None; positions.len()];
    // Two sheets back to back are a sheet with two sides, not a wall inside something.
    if !is_closed(source, same) {
        return (walls, place);
    }

    // Only corners where the box around another copy reaches can touch it.
    let boxes: Vec<(Vec3, Vec3)> = (0..count)
        .map(|c| {
            let copy = &positions[c * corners..(c + 1) * corners];
            copy.iter().fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)))
        })
        .map(|(lo, hi)| (lo - same, hi + same))
        .collect();
    let mut places = Places::new(same);
    for c in 0..count {
        let shared: Vec<(Vec3, Vec3)> = (0..count)
            .filter(|&other| other != c)
            .map(|other| (boxes[c].0.max(boxes[other].0), boxes[c].1.min(boxes[other].1)))
            .filter(|(lo, hi)| lo.cmple(*hi).all())
            .collect();
        for v in c * corners..(c + 1) * corners {
            let p = positions[v];
            if shared.iter().any(|(lo, hi)| p.cmpge(*lo).all() && p.cmple(*hi).all()) {
                place[v] = Some(places.at(p));
            }
        }
    }
    let mut found: HashMap<Vec<u32>, Vec<usize>> = HashMap::new();
    for (i, face) in faces.iter().enumerate() {
        if let Some(around) = face.iter().map(|&v| place[v]).collect::<Option<Vec<u32>>>() {
            found.entry(ring(&mut around.into_iter())).or_default().push(i);
        }
    }
    for (around, faces) in &found {
        let back = found.get(&ring(&mut around.iter().rev().copied()));
        // Where copies lie on top of each other there is no telling which wall belongs to which.
        if let (&[one], Some(&[other])) = (&faces[..], back.map(|b| &b[..])) {
            if one / sides != other / sides {
                walls.insert(one);
            }
        }
    }
    (walls, place)
}

/// Whether every edge has a face on both sides.
fn is_closed(mesh: &Mesh, same: f32) -> bool {
    let mut places = Places::new(same);
    let here: Vec<u32> = mesh.positions.iter().map(|&p| places.at(p)).collect();
    let mut users: HashMap<(u32, u32), u32> = HashMap::new();
    for edge in mesh.faces.iter().flat_map(|face| edges(&here, face)) {
        *users.entry(edge).or_default() += 1;
    }
    users.values().all(|&n| n > 1)
}

pub fn transformed(mesh: &Mesh, m: Mat4) -> Mesh {
    join_copies(mesh, &[m])
}

/// Scales the mesh itself, for edits measured at the size a part has in the scene.
pub fn stretch(mesh: &mut Mesh, scale: Vec3) {
    if scale != Vec3::ONE {
        mesh.positions.iter_mut().for_each(|p| *p *= scale);
        mesh.recalculate_normals();
        mesh.bump_version();
    }
}

/// Per-copy step transform for arrays: rotate about the origin, then offset.
pub fn array_step(offset: Vec3, rotation_deg: Vec3, scale: f32) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        Vec3::splat(scale),
        Quat::from_euler(
            glam::EulerRot::XYZ,
            rotation_deg.x.to_radians(),
            rotation_deg.y.to_radians(),
            rotation_deg.z.to_radians(),
        ),
        offset,
    )
}

// ---------------------------------------------------------------------------
// Lathe / sweep
// ---------------------------------------------------------------------------

/// Revolve a profile of `[radius, height]` points around the Y axis.
///
/// With `cap` the result is solid: open ends of the profile are closed towards the axis, and the
/// two cut faces of a part turn too. A profile that ends where it starts is a ring, which needs
/// no ends. A negative angle turns the other way.
pub fn lathe(
    profile: &[Vec2],
    segments: usize,
    angle_deg: f32,
    cap: bool,
    color: [f32; 3],
) -> Result<Mesh, String> {
    if profile.iter().any(|p| !p.is_finite() || p.x < -1e-6) || !angle_deg.is_finite() {
        return Err("Lathe radii must be finite and not negative".into());
    }
    let mut profile = profile.to_vec();
    profile.dedup();
    let looped = profile.len() > 3 && profile[0].distance(profile[profile.len() - 1]) < 1e-6;
    if looped {
        profile.pop();
    }
    if profile.len() < 2 {
        return Err("A lathe profile needs at least two different [radius, height] points".into());
    }
    let segments = segments.clamp(3, 256);
    let full = angle_deg.abs() >= 359.999;
    let angle = angle_deg.abs().clamp(1.0, 360.0).copysign(angle_deg).to_radians();
    let on_axis = |p: &Vec2| p.x < 1e-5;
    if profile.iter().all(on_axis) {
        return Err("At least one lathe profile point must have a radius greater than zero".into());
    }
    if cap && !full && !looped {
        // The ends of a part turn are drawn as part of the profile.
        let (first, last) = (profile[0], profile[profile.len() - 1]);
        if !on_axis(&first) {
            profile.insert(0, Vec2::new(0.0, first.y));
        }
        if !on_axis(&last) {
            profile.push(Vec2::new(0.0, last.y));
        }
    }
    let count = profile.len();
    let columns = if full { segments } else { segments + 1 };
    let mut positions = Vec::new();
    // ring[i][j]: vertex for profile point i at angle step j (poles collapse to one vertex).
    let mut ring: Vec<Vec<usize>> = Vec::new();
    for p in &profile {
        if on_axis(p) {
            let idx = positions.len();
            positions.push(Vec3::new(0.0, p.y, 0.0));
            ring.push(vec![idx; columns]);
        } else {
            let row = (0..columns)
                .map(|j| {
                    let a = angle * j as f32 / segments as f32;
                    positions.push(Vec3::new(p.x * a.cos(), p.y, -p.x * a.sin()));
                    positions.len() - 1
                })
                .collect();
            ring.push(row);
        }
    }
    let mut faces = Vec::new();
    for i in 0..if looped { count } else { count - 1 } {
        let next = (i + 1) % count;
        for j in 0..segments {
            let jn = if full { (j + 1) % columns } else { j + 1 };
            let mut f = vec![ring[i][j], ring[i][jn], ring[next][jn], ring[next][j]];
            f.dedup();
            if f.first() == f.last() && f.len() > 1 {
                f.pop();
            }
            if f.len() >= 3 {
                faces.push(f);
            }
        }
    }
    let closed_end = |i: usize| on_axis(&profile[i]);
    if cap && full && !looped {
        for (i, top) in [(0, false), (count - 1, true)] {
            if !closed_end(i) {
                let mut f: Vec<usize> = ring[i].clone();
                if !top {
                    f.reverse();
                }
                faces.push(f);
            }
        }
    }
    if cap && !full {
        // Bands go down the profile where the turn starts and up it where it ends, so the cut
        // faces go the other way.
        for t in crate::modeling_ops::triangulate_polygon(&profile) {
            faces.push(t.map(|i| ring[i][0]).to_vec());
            faces.push(t.map(|i| ring[i][segments]).into_iter().rev().collect());
        }
    }
    if faces.is_empty() {
        return Err("Lathe profile produced no faces".into());
    }
    let mut mesh = Mesh::new(positions, faces);
    let closed = if full { looped || cap || (closed_end(0) && closed_end(count - 1)) } else { cap };
    let outward = if closed {
        signed_volume(&mesh) >= 0.0
    } else {
        // Open surface: make the widest band face away from the axis.
        let (fi, _) = (0..mesh.faces.len())
            .map(|fi| (fi, Vec2::new(mesh.face_center(fi).x, mesh.face_center(fi).z).length()))
            .fold((0, -1.0), |a, b| if b.1 > a.1 { b } else { a });
        let c = mesh.face_center(fi);
        mesh.face_normal(fi).dot(Vec3::new(c.x, 0.0, c.z)) >= 0.0
    };
    if !outward {
        flip_faces(&mut mesh);
    }
    Ok(finish(mesh, color))
}

/// Sweep a closed 2D cross-section along a 3D path using rotation-minimising frames.
///
/// At a corner the section is cut along the mitre, so that the straight pieces on both sides
/// keep their full width. An `end_scale` of 0 ends in a point.
pub fn sweep(
    path: &[Vec3],
    section: &[Vec2],
    closed_path: bool,
    cap: bool,
    twist_deg: f32,
    end_scale: f32,
    color: [f32; 3],
) -> Result<Mesh, String> {
    sweep_scaled(path, section, closed_path, cap, twist_deg, end_scale, &[], color)
}

/// Gives the path a point at every `t` (a share of its length), and returns where its points are.
fn add_stops(path: &mut Vec<Vec3>, closed: bool, stops: impl Iterator<Item = f32>) -> Vec<f32> {
    let mut length = vec![0.0f32];
    for i in 1..path.len() + usize::from(closed) {
        length.push(length[i - 1] + path[i - 1].distance(path[i % path.len()]));
    }
    let total = length[length.len() - 1];
    for at in stops.map(|t| t * total) {
        let next = length.partition_point(|&l| l < at);
        let close = |i: usize| (length[i] - at).abs() < total * 1e-4;
        if next == 0 || next == length.len() || close(next) || close(next - 1) {
            continue;
        }
        let t = (at - length[next - 1]) / (length[next] - length[next - 1]);
        let point = path[next - 1].lerp(path[next % path.len()], t);
        path.insert(next, point);
        length.insert(next, at);
    }
    length.truncate(path.len());
    length.into_iter().map(|l| l / total).collect()
}

/// `sweep` with a size for the section at some places: `(t, scale)` pairs, where `t` is the share of
/// the path's length. In between the size changes evenly.
#[allow(clippy::too_many_arguments)]
pub fn sweep_scaled(
    path: &[Vec3],
    section: &[Vec2],
    closed_path: bool,
    cap: bool,
    twist_deg: f32,
    end_scale: f32,
    scale_curve: &[(f32, f32)],
    color: [f32; 3],
) -> Result<Mesh, String> {
    if path.len() < 2 {
        return Err("A sweep path needs at least two points".into());
    }
    if section.len() < 3 {
        return Err("A sweep profile needs at least three points".into());
    }
    if path.iter().any(|p| !p.is_finite()) || section.iter().any(|p| !p.is_finite()) {
        return Err("Sweep points must be finite".into());
    }
    // Points in the same place have no direction between them.
    let mut path = path.to_vec();
    path.dedup_by(|b, a| a.distance(*b) < 1e-6);
    if closed_path && path.len() > 1 && path[0].distance(path[path.len() - 1]) < 1e-6 {
        path.pop();
    }
    let n = path.len();
    if n < 2 || (closed_path && n < 3) {
        return Err(format!("A {} needs at least {} different points",
            if closed_path { "closed sweep path" } else { "sweep path" }, if closed_path { 3 } else { 2 }));
    }
    let mut scales = scale_curve.to_vec();
    scales.sort_by(|a, b| a.0.total_cmp(&b.0));
    for &(t, scale) in &scales {
        if !(0.0..=1.0).contains(&t) || !(scale >= 0.0 && scale.is_finite()) {
            return Err(format!("scale_curve has [{t}, {scale}]; the first number goes from 0 to 1, the second is 0 or more"));
        }
        if scale < 1e-6 && (closed_path || (t > 0.0 && t < 1.0)) {
            return Err("In scale_curve only the two ends of an open path can be 0, which makes a point".into());
        }
    }
    let scale_at = |t: f32| match scales.iter().position(|key| key.0 >= t) {
        Some(0) => scales[0].1,
        None => scales[scales.len() - 1].1,
        Some(i) => {
            let ((t0, s0), (t1, s1)) = (scales[i - 1], scales[i]);
            s0 + (s1 - s0) * (t - t0) / (t1 - t0)
        }
    };
    if closed_path && !scales.is_empty() && (scale_at(0.0) - scale_at(1.0)).abs() > 1e-4 {
        return Err("On a closed path scale_curve must end at the scale it starts with".into());
    }
    // Every size that is given needs a section of its own.
    let stops = (!scales.is_empty()).then(|| add_stops(&mut path, closed_path, scales.iter().map(|key| key.0)));
    let n = path.len();
    let direction = |i: usize| (path[(i + 1) % n] - path[i]).normalize();
    // The directions into and out of a point; at the ends of an open path they are the same.
    let around = |i: usize| match i {
        0 if !closed_path => (direction(0), direction(0)),
        i if !closed_path && i == n - 1 => (direction(n - 2), direction(n - 2)),
        i => (direction((i + n - 1) % n), direction(i)),
    };
    let tangent = |i: usize| {
        let (into, out) = around(i);
        (into + out).try_normalize().unwrap_or(into)
    };
    // Parallel transport: turn the frame with the path, first onto the straight piece, then on.
    let carried = |normal: Vec3, i: usize| {
        let (from, along, to) = (tangent(i), direction(i), tangent((i + 1) % n));
        let normal = Quat::from_rotation_arc(along, to) * (Quat::from_rotation_arc(from, along) * normal);
        (normal - to * normal.dot(to)).normalize_or(normal)
    };
    let t0 = tangent(0);
    let helper = if t0.dot(Vec3::Y).abs() > 0.9 { Vec3::X } else { Vec3::Y };
    let first = t0.cross(helper).normalize();
    // A loop that leaves its plane comes back turned; every point takes a share of undoing that.
    let turned = if closed_path {
        let back = (0..n).fold(first, carried);
        t0.dot(first.cross(back)).atan2(first.dot(back))
    } else {
        0.0
    };
    let mut normal = first;
    let mut positions = Vec::new();
    let mut pointed = false;
    let m = section.len();
    for i in 0..n {
        let t = tangent(i);
        if i > 0 {
            normal = carried(normal, i - 1);
        }
        let frac = stops.as_ref().map_or(i as f32 / (n - 1) as f32, |stops| stops[i]);
        let s = if scales.is_empty() { 1.0 + (end_scale - 1.0) * frac } else { scale_at(frac) };
        pointed |= s.abs() < 1e-6;
        let twist = (twist_deg * frac).to_radians() - turned * i as f32 / n as f32;
        let u = Quat::from_axis_angle(t, twist) * normal;
        let v = t.cross(u);
        // The mitre is longer than the section is wide; very sharp corners are cut short.
        let (into, out) = around(i);
        let bend = (out - into).normalize_or_zero();
        let longer = 1.0 / t.dot(out).max(0.35) - 1.0;
        for p in section {
            let offset = u * p.x + v * p.y;
            positions.push(path[i] + (offset + bend * offset.dot(bend) * longer) * s);
        }
    }
    let rows = if closed_path { n } else { n - 1 };
    let mut faces = Vec::new();
    for i in 0..rows {
        let a = i * m;
        let b = ((i + 1) % n) * m;
        for k in 0..m {
            let kn = (k + 1) % m;
            faces.push(vec![a + k, a + kn, b + kn, b + k]);
        }
    }
    if cap && !closed_path {
        let turn = |k: usize| (section[(k + 1) % m] - section[k]).perp_dot(section[(k + 2) % m] - section[(k + 1) % m]);
        let convex = (0..m).all(|k| turn(k) >= 0.0) || (0..m).all(|k| turn(k) <= 0.0);
        // One face can only show a section without inner corners.
        let caps = if convex { vec![(0..m).collect()] } else { crate::modeling_ops::triangulate_polygon(section).iter().map(|t| t.to_vec()).collect() };
        for cap in caps {
            faces.push(cap.iter().rev().copied().collect());
            faces.push(cap.iter().map(|k| (n - 1) * m + k).collect());
        }
    }
    let mut mesh = Mesh::new(positions, faces);
    let outward = if closed_path || cap {
        signed_volume(&mesh) >= 0.0
    } else {
        let c = mesh.face_center(0);
        mesh.face_normal(0).dot(c - path[0]) >= 0.0
    };
    if !outward {
        flip_faces(&mut mesh);
    }
    if pointed {
        // A section at the end is a single point, so its cap and one side of its faces are empty.
        crate::modeling_ops::weld(&mut mesh, 1e-6);
    }
    Ok(finish(mesh, color))
}

pub fn circle_section(radius: f32, sides: usize) -> Vec<Vec2> {
    let sides = sides.clamp(3, 128);
    (0..sides)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / sides as f32;
            Vec2::new(a.cos(), a.sin()) * radius
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Constructive solid geometry (BSP, after Evan Wallace's csg.js)
// ---------------------------------------------------------------------------

/// How far from a plane a point still counts as on it, in solver units (see `Frame`).
const EPS: f64 = 1e-5;
/// Points closer than this are the same point. Larger than `EPS`, because a point within `EPS`
/// of two planes can end up further than that from where they cross.
const WELD: f64 = 4.0 * EPS;
/// The widest crack that is taken for a seam and capped, instead of a hole in the input.
const HAIRLINE: f64 = 100.0 * WELD;

/// The space the solver works in: world space moved to the parts and scaled so they are about
/// two units across. Tolerances then follow the size of the parts, so a 2 cm bracket is cut as
/// precisely as a 2 m one. Large scenes are only scaled down by half, which keeps `EPS` at
/// 0.02 mm or less in the world.
struct Frame {
    to_solver: DMat4,
}

impl Frame {
    fn new((a_lo, a_hi): (Vec3, Vec3), (b_lo, b_hi): (Vec3, Vec3)) -> Frame {
        let (lo, hi) = (a_lo.min(b_lo).as_dvec3(), a_hi.max(b_hi).as_dvec3());
        let extent = (hi - lo).max_element().max(1e-9);
        let scale = (2.0 / extent).max(0.5);
        Frame {
            to_solver: DMat4::from_scale(DVec3::splat(scale))
                * DMat4::from_translation(-(lo + hi) * 0.5),
        }
    }
}

#[derive(Clone, Copy)]
struct CVert {
    pos: DVec3,
    color: [f32; 3],
}

impl CVert {
    fn lerp(&self, o: &CVert, at: f64) -> CVert {
        let t = at as f32;
        CVert {
            pos: self.pos.lerp(o.pos, at),
            color: [
                self.color[0] + (o.color[0] - self.color[0]) * t,
                self.color[1] + (o.color[1] - self.color[1]) * t,
                self.color[2] + (o.color[2] - self.color[2]) * t,
            ],
        }
    }
}

#[derive(Clone, Copy)]
struct Plane {
    n: DVec3,
    w: f64,
}

impl Plane {
    fn from_points(a: DVec3, b: DVec3, c: DVec3) -> Option<Plane> {
        let n = (b - a).cross(c - a);
        (n.length_squared() > 1e-20).then(|| {
            let n = n.normalize();
            Plane { n, w: n.dot(a) }
        })
    }
    fn flip(&mut self) {
        self.n = -self.n;
        self.w = -self.w;
    }
}

#[derive(Clone)]
struct Poly {
    verts: Vec<CVert>,
    plane: Plane,
    /// The input face this is a piece of (pieces of one flat face can be joined again).
    source: u32,
}

impl Poly {
    fn new(verts: Vec<CVert>, source: u32) -> Option<Poly> {
        let plane = Plane::from_points(verts[0].pos, verts[1].pos, verts[2].pos)?;
        Some(Poly { verts, plane, source })
    }
    fn flip(&mut self) {
        self.verts.reverse();
        self.plane.flip();
    }
    /// The colour at a point on the outline: that of the corner there, or between two corners.
    fn color_at(&self, p: DVec3) -> [f32; 3] {
        let first = self.verts[0].color;
        if self.verts.iter().all(|v| v.color == first) {
            return first;
        }
        let mut best = (f64::MAX, first);
        for (i, a) in self.verts.iter().enumerate() {
            let b = &self.verts[(i + 1) % self.verts.len()];
            let side = b.pos - a.pos;
            let t = ((p - a.pos).dot(side) / side.length_squared().max(1e-300)).clamp(0.0, 1.0);
            let on_side = a.lerp(b, t);
            let distance = on_side.pos.distance_squared(p);
            if distance < best.0 {
                best = (distance, on_side.color);
            }
        }
        best.1
    }
}

/// Classify and split `poly` by `plane` into the four output lists.
fn split(
    plane: &Plane,
    poly: Poly,
    cofront: &mut Vec<Poly>,
    coback: &mut Vec<Poly>,
    front: &mut Vec<Poly>,
    back: &mut Vec<Poly>,
) {
    const COPLANAR: u8 = 0;
    const FRONT: u8 = 1;
    const BACK: u8 = 2;
    let mut kind = 0u8;
    let types: Vec<u8> = poly
        .verts
        .iter()
        .map(|v| {
            let t = plane.n.dot(v.pos) - plane.w;
            let k = if t < -EPS {
                BACK
            } else if t > EPS {
                FRONT
            } else {
                COPLANAR
            };
            kind |= k;
            k
        })
        .collect();
    match kind {
        COPLANAR => {
            if plane.n.dot(poly.plane.n) > 0.0 {
                cofront.push(poly)
            } else {
                coback.push(poly)
            }
        }
        FRONT => front.push(poly),
        BACK => back.push(poly),
        _ => {
            let (mut f, mut b) = (Vec::new(), Vec::new());
            let len = poly.verts.len();
            for i in 0..len {
                let j = (i + 1) % len;
                let (ti, tj) = (types[i], types[j]);
                let (vi, vj) = (&poly.verts[i], &poly.verts[j]);
                if ti != BACK {
                    f.push(*vi);
                }
                if ti != FRONT {
                    b.push(*vi);
                }
                if (ti | tj) == (FRONT | BACK) {
                    let t = (plane.w - plane.n.dot(vi.pos)) / plane.n.dot(vj.pos - vi.pos);
                    let v = vi.lerp(vj, t);
                    f.push(v);
                    b.push(v);
                }
            }
            if f.len() >= 3 {
                front.push(Poly {
                    verts: f,
                    plane: poly.plane,
                    source: poly.source,
                });
            }
            if b.len() >= 3 {
                back.push(Poly {
                    verts: b,
                    plane: poly.plane,
                    source: poly.source,
                });
            }
        }
    }
}

#[derive(Default)]
struct Node {
    plane: Option<Plane>,
    front: Option<Box<Node>>,
    back: Option<Box<Node>>,
}

impl Node {
    fn new(polys: Vec<Poly>, work: &mut usize) -> Option<Node> {
        let mut n = Node::default();
        n.build(polys, work)?;
        Some(n)
    }

    fn clip_polys(&self, polys: Vec<Poly>) -> Vec<Poly> {
        let Some(plane) = &self.plane else {
            return polys;
        };
        let (mut front, mut back) = (Vec::new(), Vec::new());
        for p in polys {
            let (mut cf, mut cb) = (Vec::new(), Vec::new());
            split(plane, p, &mut cf, &mut cb, &mut front, &mut back);
            front.extend(cf);
            back.extend(cb);
        }
        let mut front = match &self.front {
            Some(f) => f.clip_polys(front),
            None => front,
        };
        let back = match &self.back {
            Some(b) => b.clip_polys(back),
            None => Vec::new(),
        };
        front.extend(back);
        front
    }

    /// `None` when `work` runs out, which counts the polygons sorted so far.
    fn build(&mut self, polys: Vec<Poly>, work: &mut usize) -> Option<()> {
        *work = work.checked_sub(polys.len())?;
        // The lists of this level are gone before the next one starts. A curved part makes a tree
        // as deep as it has faces, so keeping them would take memory with the square of that.
        let mut polys = polys.into_iter();
        // The polygon that gives the plane lies on it by definition. Sorting it as well would
        // never end where the numbers are too large to tell.
        let plane = match self.plane {
            Some(plane) => plane,
            None => *self.plane.insert(polys.next()?.plane),
        };
        let (mut front, mut back) = (Vec::new(), Vec::new());
        let (mut cf, mut cb) = (Vec::new(), Vec::new());
        for p in polys {
            split(&plane, p, &mut cf, &mut cb, &mut front, &mut back);
        }
        drop((cf, cb));
        if !front.is_empty() {
            self.front.get_or_insert_with(Default::default).build(front, work)?;
        }
        if !back.is_empty() {
            self.back.get_or_insert_with(Default::default).build(back, work)?;
        }
        Some(())
    }
}

/// Parts with more polygons than this are taken apart into cells before they are cut.
const DENSE: usize = 256;
/// Cells are halved until they hold about this many polygons.
const CELL: usize = 24;
/// Polygons one boolean may sort before it gives up: some seconds of work.
const MAX_WORK: usize = 100_000_000;

/// A closed part to cut polygons with.
struct Solid {
    polys: Vec<Poly>,
    /// The whole part as one tree, unless it is dense.
    tree: Option<Node>,
}

impl Solid {
    fn new(polys: Vec<Poly>, work: &mut usize) -> Option<Solid> {
        if polys.len() > DENSE {
            return Some(Solid { polys, tree: None });
        }
        let tree = Node::new(polys, work)?;
        Some(Solid { polys: Vec::new(), tree: Some(tree) })
    }

    /// `polys` without what lies inside the part.
    fn clip(&self, polys: Vec<Poly>, work: &mut usize) -> Option<Vec<Poly>> {
        match &self.tree {
            Some(tree) => Some(tree.clip_polys(polys)),
            None => {
                let mut kept = Vec::new();
                clip_in_cells(self.polys.clone(), polys, &mut kept, work)?;
                Some(kept)
            }
        }
    }
}

/// Adds to `kept` what of `polys` is outside the part with the surface `solid`.
///
/// One tree for a dense part is as deep as it has faces, and every plane cuts faces far away. So
/// the space is halved until a cell holds few faces, and each cell gets a tree of its own. The
/// surface is cut along the cells too: a tree tells inside from outside by the surface next to a
/// place, and that has to be the surface in the same cell.
fn clip_in_cells(solid: Vec<Poly>, polys: Vec<Poly>, kept: &mut Vec<Poly>, work: &mut usize) -> Option<()> {
    if polys.is_empty() {
        return Some(());
    }
    *work = work.checked_sub(solid.len() + polys.len())?;
    let Some(plane) = (solid.len() > CELL).then(|| halving_plane(&solid, &polys)).flatten() else {
        kept.extend(Node::new(solid, work)?.clip_polys(polys));
        return Some(());
    };
    let halve = |list: Vec<Poly>| {
        let (mut on, mut front, mut back) = (Vec::new(), Vec::new(), Vec::new());
        let mut also_on = Vec::new();
        for p in list {
            split(&plane, p, &mut on, &mut also_on, &mut front, &mut back);
        }
        [front, back]
    };
    let ([solid_front, solid_back], [front, back]) = (halve(solid), halve(polys));
    clip_in_cells(solid_front, front, kept, work)?;
    clip_in_cells(solid_back, back, kept, work)
}

/// A plane across the longest side of `solid` with about half of it on either side. No polygon
/// lies in the plane, because it would belong to both halves. `None` when that does not help.
fn halving_plane(solid: &[Poly], polys: &[Poly]) -> Option<Plane> {
    let (lo, hi) = polys_bounds(solid);
    let size = hi - lo;
    let axis = (0..3).max_by(|&i, &j| size[i].total_cmp(&size[j]))?;
    let span = |p: &Poly| {
        p.verts.iter().fold((f64::MAX, f64::MIN), |(lo, hi), v| (lo.min(v.pos[axis]), hi.max(v.pos[axis])))
    };
    let spans: Vec<(f64, f64)> = solid.iter().map(span).collect();
    let mut middles: Vec<f64> = spans.iter().map(|(lo, hi)| (lo + hi) * 0.5).collect();
    let half = middles.len() / 2;
    let middle = *middles.select_nth_unstable_by(half, f64::total_cmp).1;
    [0.0, 0.004, -0.004, 0.011, -0.011, 0.023, -0.023].into_iter().find_map(|aside| {
        let at = middle + aside * size[axis];
        let beside = |&(lo, hi): &(f64, f64)| hi - at > 4.0 * EPS || at - lo > 4.0 * EPS;
        if !spans.iter().all(beside) || !polys.iter().all(|p| beside(&span(p))) {
            return None;
        }
        let front = spans.iter().filter(|(_, hi)| *hi > at + EPS).count();
        let back = spans.iter().filter(|(lo, _)| *lo < at - EPS).count();
        let most = solid.len() * 9 / 10;
        (front.min(back) > 0 && front.max(back) <= most).then(|| Plane { n: DVec3::AXES[axis], w: at })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BooleanOp {
    Union,
    Subtract,
    Intersect,
}

impl BooleanOp {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.to_lowercase().as_str() {
            "union" | "add" => Ok(Self::Union),
            "subtract" | "difference" | "cut" => Ok(Self::Subtract),
            "intersect" | "intersection" => Ok(Self::Intersect),
            other => Err(format!(
                "Unknown boolean operation '{other}'; use union, subtract or intersect"
            )),
        }
    }
}

/// The triangles of a mesh, numbered by the face they come from starting at `first_source`.
fn to_polys(mesh: &Mesh, m: DMat4, fallback: [f32; 3], first_source: u32) -> Vec<Poly> {
    let pos: Vec<DVec3> = mesh.positions.iter().map(|p| m.transform_point3(p.as_dvec3())).collect();
    let flip = m.determinant() < 0.0;
    let mut out: Vec<Poly> = Vec::new();
    let mut next_source = first_source;
    for f in &mesh.faces {
        if f.len() < 3 || f.iter().any(|&i| i >= pos.len()) {
            continue;
        }
        let v = |i: usize| CVert {
            pos: pos[f[i]],
            color: mesh.colors.get(f[i]).copied().unwrap_or(fallback),
        };
        // Fan-triangulate so non-planar quads cannot confuse the splitter. The triangles of a
        // flat face in one colour count as one source; bent or shaded ones stay apart.
        let first = out.len();
        let one_colour = (1..f.len()).all(|i| v(i).color == v(0).color);
        for corners in mesh.face_triangles(f) {
            let mut tri = corners.map(v).to_vec();
            if flip {
                tri.reverse();
            }
            if let Some(p) = Poly::new(tri, next_source) {
                let flat = out.get(first).is_none_or(|start| {
                    start.plane.n.dot(p.plane.n) > 0.0
                        && p.verts.iter().all(|v| (start.plane.n.dot(v.pos) - start.plane.w).abs() < EPS)
                });
                if out.len() > first && !(one_colour && flat) {
                    next_source += 1;
                }
                out.push(Poly { source: next_source, ..p });
            }
        }
        next_source += 1;
    }
    out
}

fn poly_bounds(p: &Poly) -> (DVec3, DVec3) {
    p.verts
        .iter()
        .fold((DVec3::MAX, DVec3::MIN), |(lo, hi), v| {
            (lo.min(v.pos), hi.max(v.pos))
        })
}

fn polys_bounds(polys: &[Poly]) -> (DVec3, DVec3) {
    polys
        .iter()
        .map(poly_bounds)
        .fold((DVec3::MAX, DVec3::MIN), |(lo, hi), (a, b)| {
            (lo.min(a), hi.max(b))
        })
}

fn flipped(mut polys: Vec<Poly>) -> Vec<Poly> {
    for p in &mut polys {
        p.flip();
    }
    polys
}

/// Polygons whose bounds touch `(lo, hi)`, and the rest (which lie outside that box).
fn split_by_box(polys: Vec<Poly>, (lo, hi): (DVec3, DVec3)) -> (Vec<Poly>, Vec<Poly>) {
    let (lo, hi) = (lo - 10.0 * EPS, hi + 10.0 * EPS);
    polys.into_iter().partition(|p| {
        let (a, b) = poly_bounds(p);
        a.cmple(hi).all() && b.cmpge(lo).all()
    })
}

/// BSP boolean (after csg.js), restricted to the overlap region.
///
/// Trees are built from every polygon so inside/outside tests stay exact, but only polygons
/// inside the other solid's bounding box are clipped; everything else is certainly outside the
/// other solid and is kept or dropped whole. The result is gathered directly instead of being
/// merged into one tree, which would split it further. Both keep the face count close to the
/// inputs instead of dicing whole meshes along every plane of the other part.
///
/// `None` when the parts are too intricate to finish in `MAX_WORK`.
fn csg(a: Vec<Poly>, b: Vec<Poly>, op: BooleanOp) -> Option<Vec<Poly>> {
    let mut work = MAX_WORK;
    let work = &mut work;
    let a_box = polys_bounds(&a);
    let b_box = polys_bounds(&b);
    let (a_all, b_all) = (a.clone(), b.clone());
    let (a_near, a_far) = split_by_box(a, b_box);
    let (b_near, b_far) = split_by_box(b, a_box);
    let mut out = Vec::new();
    match op {
        BooleanOp::Union => {
            let (a_solid, b_solid) = (Solid::new(a_all, work)?, Solid::new(b_all, work)?);
            out.extend(b_solid.clip(a_near, work)?);
            out.extend(a_far);
            // Parts of B outside A, minus faces coplanar with A's surface (no duplicates).
            let b1 = a_solid.clip(b_near, work)?;
            out.extend(flipped(a_solid.clip(flipped(b1), work)?));
            out.extend(b_far);
        }
        BooleanOp::Subtract => {
            let (a_inv, b_solid) = (Solid::new(flipped(a_all), work)?, Solid::new(b_all, work)?);
            out.extend(flipped(b_solid.clip(flipped(a_near), work)?));
            out.extend(a_far);
            let b1 = a_inv.clip(b_near, work)?;
            let b2 = flipped(a_inv.clip(flipped(b1), work)?);
            out.extend(flipped(b2));
        }
        BooleanOp::Intersect => {
            let (a_inv, b_inv) = (Solid::new(flipped(a_all), work)?, Solid::new(flipped(b_all), work)?);
            let b1 = a_inv.clip(b_near, work)?;
            let a1 = b_inv.clip(flipped(a_near), work)?;
            let b2 = a_inv.clip(flipped(b1), work)?;
            out.extend(flipped(a1));
            out.extend(flipped(b2));
        }
    }
    Some(out)
}

fn world_bounds(mesh: &Mesh, m: Mat4) -> Option<(Vec3, Vec3)> {
    let mut it = mesh.positions.iter().map(|p| m.transform_point3(*p));
    let first = it.next()?;
    Some(it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p))))
}

/// Combine `target` (with world matrix `target_m`) and `tool` (with `tool_m`). The result is in
/// the target's local space. Closed parts give a closed result: neighbouring faces share their
/// edges exactly. Vertices are shared unless the two parts' colours meet there.
///
/// When the parts' bounding boxes do not overlap no splitting is needed: a union simply joins
/// the meshes with their original faces, and a subtraction leaves the target unchanged.
pub fn boolean(
    target: &Mesh,
    target_m: Mat4,
    tool: &Mesh,
    tool_m: Mat4,
    op: BooleanOp,
    tool_color: [f32; 3],
) -> Result<Mesh, String> {
    let (Some(a_box), Some(b_box)) = (world_bounds(target, target_m), world_bounds(tool, tool_m))
    else {
        return Err("Both parts need faces for a boolean".into());
    };
    {
        let ((a_lo, a_hi), (b_lo, b_hi)) = (a_box, b_box);
        let gap = 1e-4;
        let disjoint = (a_hi + gap).cmplt(b_lo).any() || (b_hi + gap).cmplt(a_lo).any();
        if disjoint {
            return match op {
                BooleanOp::Union => {
                    let verts = target.positions.len() + tool.positions.len();
                    let faces = target.faces.len() + tool.faces.len();
                    let mut positions = Vec::with_capacity(verts);
                    let mut colors = Vec::with_capacity(verts);
                    let mut out_faces = Vec::with_capacity(faces);
                    join_transformed_into(&mut positions, &mut colors, &mut out_faces, target, Mat4::IDENTITY, None);
                    let before = colors.len();
                    join_transformed_into(
                        &mut positions,
                        &mut colors,
                        &mut out_faces,
                        tool,
                        target_m.inverse() * tool_m,
                        None,
                    );
                    if tool.colors.len() < tool.positions.len() {
                        colors[before..].fill(tool_color);
                    }
                    Ok(mesh_from_parts(positions, colors, out_faces))
                }
                BooleanOp::Subtract => Err(NOTHING_TO_CUT.into()),
                BooleanOp::Intersect => {
                    Err("The parts do not overlap, so their intersection is empty".into())
                }
            };
        }
    }
    let to_solver = Frame::new(a_box, b_box).to_solver;
    let target_to_solver = to_solver * target_m.as_dmat4();
    let a = to_polys(target, target_to_solver, [0.8, 0.8, 0.8], 0);
    let b = to_polys(tool, to_solver * tool_m.as_dmat4(), tool_color, a.len() as u32);
    if a.is_empty() || b.is_empty() {
        return Err("Both parts need faces for a boolean".into());
    }
    let (whole, cutter) = (extent(&a), extent(&b));
    // BSP recursion depth grows with polygon count; give it a large stack.
    let polys = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || csg(a, b, op))
        .map_err(|e| e.to_string())?
        .join()
        .map_err(|_| "Boolean failed".to_string())?
        .ok_or("These parts are too dense or too far apart in size to combine; thin them with edit_mesh decimate first")?;
    if polys.is_empty() {
        return Err("The boolean produced no geometry (the parts may not overlap as expected)".into());
    }
    if op == BooleanOp::Subtract {
        let left = extent(&polys);
        // Measured against the tool, so a small hole in a large part counts.
        let same = |before: f64, after: f64, tool: f64| {
            (before - after).abs() <= (1e-6 * tool.abs()).max(1e-13 * before.abs())
        };
        if same(whole.0, left.0, cutter.0) && same(whole.1, left.1, cutter.1) {
            return Err(NOTHING_TO_CUT.into());
        }
    }
    let solids = || {
        [(target, target_to_solver), (tool, to_solver * tool_m.as_dmat4())].iter().all(|&(mesh, m)| {
            let polys = to_polys(mesh, m, tool_color, 0);
            open_sides(weld_corners(&polys).1.iter().map(|o| o.ring.as_slice())).is_empty()
        })
    };
    let mut mesh = stitch(&polys, target_to_solver.inverse(), solids);
    if mesh.faces.is_empty() {
        return Err("The boolean produced no geometry (the parts may not overlap as expected)".into());
    }
    mesh.recalculate_normals();
    Ok(mesh)
}

pub(crate) const NOTHING_TO_CUT: &str =
    "The tool part does not reach into the target, so there is nothing to cut. measure tells how far apart they are";

/// The volume inside the polygons and the area they cover. A cut changes at least one of them.
fn extent(polys: &[Poly]) -> (f64, f64) {
    let triangles = polys.iter().flat_map(|poly| {
        let at = |i: usize| poly.verts[i].pos;
        (1..poly.verts.len().max(2) - 1).map(move |i| (at(0), at(i), at(i + 1)))
    });
    triangles.fold((0.0, 0.0), |(volume, area), (a, b, c)| {
        (volume + a.dot(b.cross(c)) / 6.0, area + (b - a).cross(c - a).length() * 0.5)
    })
}

/// One polygon while its seams are being closed: corners as indices into the welded points.
struct Outline<'a> {
    ring: Vec<u32>,
    poly: &'a Poly,
}

/// Every side of an outline as (from, to).
fn sides(ring: &[u32]) -> impl Iterator<Item = (u32, u32)> + '_ {
    (0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()]))
}

/// Sides that no neighbour runs back along, and how many times over: the seams, or real holes.
type OpenSides = HashMap<(u32, u32), i32>;

fn open_sides<'a>(rings: impl Iterator<Item = &'a [u32]>) -> OpenSides {
    let mut open = OpenSides::new();
    for ring in rings {
        for (a, b) in sides(ring) {
            *open.entry((a, b)).or_default() += 1;
            *open.entry((b, a)).or_default() -= 1;
        }
    }
    open.retain(|_, n| *n > 0);
    open
}

/// Join the loose polygons of a boolean into one mesh whose neighbouring faces share their edges.
///
/// The solver cuts each polygon on its own, so where one side of an edge was cut and the other
/// was not, a corner touches the middle of its neighbour's edge. That leaves a seam: a hairline
/// crack in renders and an open edge to every tool that walks the surface. Here corners are
/// welded, slivers thinner than the weld distance are dropped, and each corner lying on a
/// neighbour's edge is added to that edge. Pieces of the same input face are then joined again,
/// so the result is not much heavier than the parts.
///
/// Where surfaces graze each other the solver's error is stretched along the cut, so whatever is
/// still open is tried again with a wider tolerance, and a gap left after that is capped if it
/// cannot be a hole of the input: it is a hairline, or `solids` says the input had no holes.
fn stitch(polys: &[Poly], to_local: DMat4, solids: impl FnOnce() -> bool) -> Mesh {
    let (points, mut outlines) = weld_corners(polys);
    outlines.retain(|o| !is_sliver(&points, &o.ring, WELD));
    for tolerance in [WELD, 10.0 * WELD] {
        let open = open_sides(outlines.iter().map(|o| o.ring.as_slice()));
        if open.is_empty() {
            break;
        }
        let corners = LooseCorners::new(&points, &open);
        outlines = outlines
            .into_iter()
            .flat_map(|o| {
                if !sides(&o.ring).any(|side| open.contains_key(&side)) {
                    return vec![o];
                }
                let mut ring = Vec::with_capacity(o.ring.len());
                for (a, b) in sides(&o.ring) {
                    ring.push(a);
                    if open.contains_key(&(a, b)) {
                        ring.extend(corners.on_side(a, b, tolerance));
                    }
                }
                let poly = o.poly;
                split_where_touching(ring).into_iter().map(|ring| Outline { ring, poly }).collect()
            })
            .collect();
    }

    rejoin_pieces(&points, &mut outlines);

    let mut mesh = Mesh::default();
    let mut index: HashMap<(u32, [i32; 3]), usize> = HashMap::new();
    let mut vertex = |mesh: &mut Mesh, v: u32, color: [f32; 3]| {
        let shade = color.map(|c| (c * 1000.0).round() as i32);
        *index.entry((v, shade)).or_insert_with(|| {
            mesh.positions.push(to_local.transform_point3(points[v as usize]).as_vec3());
            mesh.colors.push(color);
            mesh.positions.len() - 1
        })
    };
    let mut color_of: HashMap<u32, [f32; 3]> = HashMap::new();
    for Outline { ring, poly } in &outlines {
        let at: Vec<DVec3> = ring.iter().map(|&v| points[v as usize]).collect();
        let vertices: Vec<usize> = ring
            .iter()
            .zip(&at)
            .map(|(&v, &p)| {
                let color = poly.color_at(p);
                color_of.insert(v, color);
                vertex(&mut mesh, v, color)
            })
            .collect();
        for face in split_straight_corners(&at, poly.plane.n) {
            mesh.faces.push(face.into_iter().map(|i| vertices[i]).collect());
        }
    }
    let mut gaps: Vec<Vec<u32>> = open_loops(&open_sides(outlines.iter().map(|o| o.ring.as_slice())))
        .into_iter()
        .filter(|ring| ring.len() >= 3)
        .collect();
    if !gaps.iter().all(|ring| is_sliver(&points, ring, HAIRLINE)) && !solids() {
        gaps.retain(|ring| is_sliver(&points, ring, HAIRLINE));
    }
    for ring in &gaps {
        let at: Vec<DVec3> = ring.iter().map(|&v| points[v as usize]).collect();
        let normal = (1..at.len() - 1).map(|i| (at[i] - at[0]).cross(at[i + 1] - at[0])).sum::<DVec3>();
        let vertices: Vec<usize> = ring.iter().map(|&v| vertex(&mut mesh, v, color_of[&v])).collect();
        for face in split_straight_corners(&at, normal.normalize_or_zero()) {
            mesh.faces.push(face.into_iter().map(|i| vertices[i]).collect());
        }
    }
    if to_local.determinant() < 0.0 {
        flip_faces(&mut mesh);
    }
    mesh
}

/// Undo cuts the result does not need: join neighbouring pieces of one input face where the
/// joined outline stays convex, then drop corners that ended up in the middle of a straight side
/// on both sides of it. Neighbours keep sharing their edges throughout.
fn rejoin_pieces(points: &[DVec3], outlines: &mut Vec<Outline>) {
    // Twice the area of a corner, against the weld distance: below 0 the corner turns inward.
    let turn = |a: u32, b: u32, c: u32, normal: DVec3| {
        let [a, b, c] = [a, b, c].map(|v| points[v as usize]);
        ((b - a).cross(c - a).dot(normal), WELD * a.distance(c))
    };
    let mut owner: HashMap<(u32, u32), usize> = HashMap::new();
    for (i, o) in outlines.iter().enumerate() {
        for side in sides(&o.ring) {
            // A side used twice the same way round is ambiguous; leave such pieces alone.
            owner.entry(side).and_modify(|at| *at = usize::MAX).or_insert(i);
        }
    }
    let mut queue: Vec<usize> = (0..outlines.len()).collect();
    while let Some(i) = queue.pop() {
        let ring = &outlines[i].ring;
        let (source, normal) = (outlines[i].poly.source, outlines[i].poly.plane.n);
        let joined = sides(ring).enumerate().find_map(|(at, (a, b))| {
            let other = *owner.get(&(b, a))?;
            if other == i || other == usize::MAX || outlines[other].poly.source != source {
                return None;
            }
            let theirs = &outlines[other].ring;
            let (n, m) = (ring.len(), theirs.len());
            let start = theirs.iter().position(|&v| v == b)?;
            // The two may share several sides in a row; all of them go.
            let mut after = 0;
            while after + 2 < n.min(m) && ring[(at + 2 + after) % n] == theirs[(start + m - 1 - after) % m] {
                after += 1;
            }
            let mut before = 0;
            while before + after + 2 < n.min(m) && ring[(at + n - 1 - before) % n] == theirs[(start + 2 + before) % m] {
                before += 1;
            }
            let shared = after + before + 1;
            let mine = (0..n + 1 - shared).map(|k| ring[(at + 1 + after + k) % n]);
            let rest = (0..m - 1 - shared).map(|k| theirs[(start + 2 + before + k) % m]);
            let whole: Vec<u32> = mine.chain(rest).collect();
            let distinct: HashSet<u32> = whole.iter().copied().collect();
            let k = whole.len();
            let convex = |c: usize| {
                let (area, limit) = turn(whole[(c + k - 1) % k], whole[c], whole[(c + 1) % k], normal);
                area >= -limit
            };
            (k >= 3 && distinct.len() == k && convex(0) && convex(n - shared)).then_some((other, whole))
        });
        let Some((other, whole)) = joined else { continue };
        for gone in [i, other] {
            for side in sides(&outlines[gone].ring) {
                if owner.get(&side) == Some(&gone) {
                    owner.remove(&side);
                }
            }
        }
        for side in sides(&whole) {
            owner.insert(side, i);
        }
        outlines[i].ring = whole;
        outlines[other].ring.clear();
        queue.push(i);
    }
    outlines.retain(|o| !o.ring.is_empty());

    // (outline, corner before, corner after) for every outline through a point.
    let mut uses: HashMap<u32, Vec<(usize, u32, u32)>> = HashMap::new();
    for (i, o) in outlines.iter().enumerate() {
        let n = o.ring.len();
        for (k, &v) in o.ring.iter().enumerate() {
            uses.entry(v).or_default().push((i, o.ring[(k + n - 1) % n], o.ring[(k + 1) % n]));
        }
    }
    let unneeded: HashSet<u32> = uses
        .iter()
        .filter(|(v, uses)| {
            let [(i, before, after), (j, theirs_before, theirs_after)] = uses[..] else { return false };
            let straight = |i: usize| {
                let (area, limit) = turn(before, **v, after, outlines[i].poly.plane.n);
                area.abs() <= limit
            };
            before == theirs_after && after == theirs_before && straight(i) && straight(j)
        })
        .map(|(&v, _)| v)
        .collect();
    // An outline must keep three corners that make a face.
    let mut keep: HashSet<u32> = HashSet::new();
    for o in outlines.iter() {
        let left: Vec<u32> = o.ring.iter().copied().filter(|v| !unneeded.contains(v)).collect();
        if is_sliver(points, &left, WELD) {
            keep.extend(&o.ring);
        }
    }
    for o in outlines.iter_mut() {
        o.ring.retain(|v| !unneeded.contains(v) || keep.contains(v));
    }
}

/// The corners of open sides, sorted along the widest axis so that a side only has to look at
/// the corners beside it.
struct LooseCorners<'a> {
    points: &'a [DVec3],
    axis: usize,
    sorted: Vec<u32>,
}

impl<'a> LooseCorners<'a> {
    fn new(points: &'a [DVec3], open: &OpenSides) -> Self {
        let mut sorted: Vec<u32> = open.keys().flat_map(|&(a, b)| [a, b]).collect();
        let (lo, hi) = sorted.iter().fold((DVec3::MAX, DVec3::MIN), |(lo, hi), &v| {
            (lo.min(points[v as usize]), hi.max(points[v as usize]))
        });
        let axis = (0..3).max_by(|&i, &j| (hi - lo)[i].total_cmp(&(hi - lo)[j])).unwrap_or(0);
        let along = |v: u32| points[v as usize][axis];
        sorted.sort_unstable_by(|&a, &b| along(a).total_cmp(&along(b)).then(a.cmp(&b)));
        sorted.dedup();
        Self { points, axis, sorted }
    }

    /// Corners within `tolerance` of the side from `a` to `b`, in order along it.
    fn on_side(&self, a: u32, b: u32, tolerance: f64) -> Vec<u32> {
        let along = |v: u32| self.points[v as usize][self.axis];
        let (pa, pb) = (self.points[a as usize], self.points[b as usize]);
        let length = pa.distance(pb);
        let direction = (pb - pa) / length;
        let from = self.sorted.partition_point(|&v| along(v) < along(a).min(along(b)) - tolerance);
        let mut found: Vec<(f64, u32)> = self.sorted[from..]
            .iter()
            .take_while(|&&v| along(v) <= along(a).max(along(b)) + tolerance)
            .filter(|&&v| v != a && v != b)
            .filter_map(|&v| {
                let offset = self.points[v as usize] - pa;
                let t = offset.dot(direction);
                let beside = (offset - direction * t).length() < tolerance;
                (beside && t > 0.0 && t < length).then_some((t, v))
            })
            .collect();
        found.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        found.into_iter().map(|(_, v)| v).collect()
    }
}

/// Closed loops that run back along every open side, which is the outline of the missing face.
fn open_loops(open: &OpenSides) -> Vec<Vec<u32>> {
    let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut sorted: Vec<(u32, u32)> =
        open.iter().flat_map(|(&side, &n)| std::iter::repeat_n(side, n as usize)).collect();
    sorted.sort_unstable();
    for &(a, b) in &sorted {
        next.entry(b).or_default().push(a);
    }
    let mut loops = Vec::new();
    for &(_, start) in &sorted {
        let mut path = vec![start];
        while let Some(to) = next.get_mut(path.last().unwrap()).and_then(Vec::pop) {
            // Back at a corner already on the path: that part is a loop of its own.
            if let Some(at) = path.iter().position(|&v| v == to) {
                loops.push(path.split_off(at));
            }
            path.push(to);
        }
    }
    loops
}

/// Near a needle-sharp tip one corner can lie on both sides of it, and the outline then passes
/// through it twice. Separate the loops that meet there; one with only two corners is a spike
/// without width, whose two edges cancel out, so it is dropped.
fn split_where_touching(mut outline: Vec<u32>) -> Vec<Vec<u32>> {
    let mut loops = Vec::new();
    while let Some((first, second)) = (0..outline.len()).find_map(|i| {
        let next = (i + 1..outline.len()).find(|&j| outline[j] == outline[i])?;
        Some((i, next))
    }) {
        let inner: Vec<_> = outline.drain(first..second).collect();
        loops.extend(split_where_touching(inner));
    }
    if outline.len() >= 3 {
        loops.push(outline);
    }
    loops
}

/// The distinct corner points, and every polygon as a ring of indices into them.
fn weld_corners(polys: &[Poly]) -> (Vec<DVec3>, Vec<Outline<'_>>) {
    let cell = |p: DVec3| (p / WELD).floor().as_i64vec3();
    let mut points: Vec<DVec3> = Vec::new();
    let mut cells: HashMap<glam::I64Vec3, Vec<u32>> = HashMap::new();
    let mut weld = |p: DVec3| -> u32 {
        let home = cell(p);
        let near = (0..27).find_map(|i| {
            let beside = home + glam::I64Vec3::new(i % 3 - 1, i / 3 % 3 - 1, i / 9 - 1);
            cells.get(&beside)?.iter().copied().find(|&v| points[v as usize].distance(p) < WELD)
        });
        near.unwrap_or_else(|| {
            points.push(p);
            cells.entry(home).or_default().push(points.len() as u32 - 1);
            points.len() as u32 - 1
        })
    };
    let outlines = polys
        .iter()
        .map(|poly| {
            let mut ring: Vec<u32> = poly.verts.iter().map(|v| weld(v.pos)).collect();
            ring.dedup();
            if ring.len() > 1 && ring.first() == ring.last() {
                ring.pop();
            }
            Outline { ring, poly }
        })
        .collect();
    (points, outlines)
}

/// True when a ring is a line rather than a face: all of it lies within `width` of its longest
/// side.
fn is_sliver(points: &[DVec3], ring: &[u32], width: f64) -> bool {
    if ring.len() < 3 {
        return true;
    }
    let at = |i: usize| points[ring[i % ring.len()] as usize];
    let longest = (0..ring.len())
        .max_by(|&i, &j| at(i).distance_squared(at(i + 1)).total_cmp(&at(j).distance_squared(at(j + 1))))
        .unwrap_or(0);
    let start = at(longest);
    let direction = (at(longest + 1) - start).normalize_or_zero();
    (0..ring.len()).all(|i| (at(i) - start).reject_from_normalized(direction).length() < width)
}

/// Split a convex outline that has corners along a straight side into triangles with an area.
/// Faces are drawn and measured as a fan from their first corner, which such a corner would
/// turn into empty triangles. Outlines without one stay a single face.
fn split_straight_corners(at: &[DVec3], normal: DVec3) -> Vec<Vec<usize>> {
    let area = |a: usize, b: usize, c: usize| (at[b] - at[a]).cross(at[c] - at[a]).dot(normal);
    // Height of the triangle over its longest side, relative to that side: 0 for a line.
    let shape = |a: usize, b: usize, c: usize| {
        let longest = at[a]
            .distance_squared(at[b])
            .max(at[b].distance_squared(at[c]))
            .max(at[c].distance_squared(at[a]));
        area(a, b, c) / longest.max(1e-300)
    };
    let mut ring: Vec<usize> = (0..at.len()).collect();
    let around = |ring: &[usize], i: usize| {
        let n = ring.len();
        (ring[(i + n - 1) % n], ring[i], ring[(i + 1) % n])
    };
    let straight = |ring: &[usize], i: usize| {
        let (a, b, c) = around(ring, i);
        let side = at[c] - at[a];
        area(a, b, c) <= WELD * side.length()
    };
    if !(0..ring.len()).any(|i| straight(&ring, i)) {
        return vec![ring];
    }
    let mut faces = Vec::with_capacity(ring.len() - 2);
    while ring.len() > 3 {
        // Cut off the best-shaped corner, judging what it leaves behind as well: an outline
        // whose other corners all lie on one line must not lose the only one that does not.
        let score = |i: usize| {
            let (a, b, c) = around(&ring, i);
            let rest: f64 = (0..ring.len())
                .filter(|&k| k != i)
                .map(|k| ring[k])
                .filter(|&k| k != a && k != c)
                .map(|k| shape(a, c, k))
                .fold(0.0, f64::max);
            shape(a, b, c).min(rest)
        };
        let best = (0..ring.len()).max_by(|&i, &j| score(i).total_cmp(&score(j))).unwrap_or(0);
        let (a, b, c) = around(&ring, best);
        faces.push(vec![a, b, c]);
        ring.remove(best);
    }
    faces.push(ring);
    faces
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, tol: f32) -> bool {
        (a - b).abs() <= tol
    }

    #[test]
    fn a_thin_bent_sheet_is_noticed_when_inside_out() {
        const CELLS: usize = 4;
        const THICKNESS: f32 = 0.002;
        let row = CELLS + 1;
        // Each cell bends by eight times the thickness.
        let top = (0..row * row).map(|i| {
            let [x, z] = [i / row, i % row].map(|k| k as f32 / CELLS as f32 - 0.5);
            Vec3::new(x, 0.5 * x * z, z)
        });
        let mut positions: Vec<Vec3> = top.collect();
        positions.extend(positions.clone().iter().map(|p| *p - Vec3::Y * THICKNESS));
        let under = row * row;
        let rim: Vec<usize> = (0..CELLS)
            .map(|i| i * row)
            .chain((0..CELLS).map(|j| CELLS * row + j))
            .chain((1..=CELLS).rev().map(|i| i * row + CELLS))
            .chain((1..=CELLS).rev())
            .collect();
        for turn in 0..4 {
            let mut faces = Vec::new();
            for a in (0..CELLS * CELLS).map(|i| (i / CELLS) * row + i % CELLS) {
                let cell = [a, a + 1, a + row + 1, a + row];
                let mut below: Vec<usize> = cell.iter().rev().map(|v| v + under).collect();
                below.rotate_left(turn);
                faces.extend([cell.to_vec(), below]);
            }
            for (i, &a) in rim.iter().enumerate() {
                let b = rim[(i + 1) % rim.len()];
                faces.push(vec![a, b, b + under, a + under]);
            }
            let mut mesh = Mesh::new(positions.clone(), faces);
            let report = crate::modeling_ops::check_mesh(&mesh);
            assert!(report.watertight && !report.inside_out && report.inconsistent_edges == 0, "{report:?}");
            assert!(approx(report.signed_volume, THICKNESS, 1e-5), "turn {turn}: {}", report.signed_volume);
            flip_faces(&mut mesh);
            let report = crate::modeling_ops::check_mesh(&mesh);
            assert!(report.watertight && report.inside_out, "turn {turn}: {report:?}");
            assert!(approx(report.signed_volume, -THICKNESS, 1e-5), "turn {turn}: {}", report.signed_volume);
        }
    }

    #[test]
    fn subtract_union_intersect_volumes() {
        let a = Mesh::cube(2.0);
        let b = Mesh::cube(2.0);
        let shift = Mat4::from_translation(Vec3::new(1.0, 0.0, 0.0));
        let sub = boolean(&a, Mat4::IDENTITY, &b, shift, BooleanOp::Subtract, [1.0; 3]).unwrap();
        assert!(approx(signed_volume(&sub), 4.0, 1e-3), "{}", signed_volume(&sub));
        let uni = boolean(&a, Mat4::IDENTITY, &b, shift, BooleanOp::Union, [1.0; 3]).unwrap();
        assert!(approx(signed_volume(&uni), 12.0, 1e-3), "{}", signed_volume(&uni));
        let int = boolean(&a, Mat4::IDENTITY, &b, shift, BooleanOp::Intersect, [1.0; 3]).unwrap();
        assert!(approx(signed_volume(&int), 4.0, 1e-3), "{}", signed_volume(&int));
        // Result is expressed in the target's local space.
        let moved = Mat4::from_translation(Vec3::new(5.0, 0.0, 0.0));
        let sub2 = boolean(&a, moved, &b, moved * shift, BooleanOp::Subtract, [1.0; 3]).unwrap();
        assert!(approx(signed_volume(&sub2), 4.0, 1e-3));
    }

    #[test]
    fn curved_boolean_volumes_are_consistent() {
        let a = Mesh::sphere(1.0, 16, 24);
        let b = Mesh::cube(1.2);
        let m = Mat4::from_translation(Vec3::new(0.7, 0.2, 0.1));
        let va = signed_volume(&a);
        let vb = signed_volume(&b);
        let u = signed_volume(&boolean(&a, Mat4::IDENTITY, &b, m, BooleanOp::Union, [1.0; 3]).unwrap());
        let i = signed_volume(&boolean(&a, Mat4::IDENTITY, &b, m, BooleanOp::Intersect, [1.0; 3]).unwrap());
        let s = signed_volume(&boolean(&a, Mat4::IDENTITY, &b, m, BooleanOp::Subtract, [1.0; 3]).unwrap());
        assert!(i > 0.1 && i < vb, "{i}");
        assert!(approx(u + i, va + vb, 2e-3), "{u} + {i} vs {}", va + vb);
        assert!(approx(s, va - i, 2e-3), "{s} vs {}", va - i);
    }

    /// Edges that no neighbouring face runs back along, comparing positions exactly, and faces
    /// without an area. Both are 0 for a solid.
    fn seams(mesh: &Mesh) -> (usize, usize) {
        let mut balance: HashMap<([u32; 3], [u32; 3]), i32> = HashMap::new();
        let mut flat = 0;
        for (fi, face) in mesh.faces.iter().enumerate() {
            flat += usize::from(mesh.face_normal(fi) == Vec3::ZERO);
            for i in 0..face.len() {
                let [a, b] = [face[i], face[(i + 1) % face.len()]]
                    .map(|v| mesh.positions[v].to_array().map(|x| (x + 0.0).to_bits()));
                *balance.entry((a, b)).or_default() += 1;
                *balance.entry((b, a)).or_default() -= 1;
            }
        }
        (balance.values().filter(|&&n| n > 0).count(), flat)
    }

    #[test]
    fn booleans_of_solids_have_no_seams() {
        // The two cases that used to leave 169 and 45 open edges.
        let cube = Mesh::cube(2.0);
        let drill = Mesh::cylinder(0.4, 3.0, 32);
        let cut = boolean(&cube, Mat4::IDENTITY, &drill, Mat4::IDENTITY, BooleanOp::Subtract, [1.0; 3]).unwrap();
        assert_eq!(seams(&cut), (0, 0));
        let report = crate::modeling_ops::check_mesh(&cut);
        assert!(report.watertight && !report.inside_out && report.degenerate_faces == 0, "{report:?}");
        let at = Mat4::from_translation(Vec3::new(1.0, 0.5, 0.7));
        let joined = boolean(&cube, Mat4::IDENTITY, &cube, at, BooleanOp::Union, [1.0; 3]).unwrap();
        assert_eq!(seams(&joined), (0, 0));
        assert!(approx(signed_volume(&joined), 16.0 - 1.0 * 1.5 * 1.3, 1e-4));
    }

    /// Many shapes, angles and sizes: every result is closed and the volumes add up.
    #[test]
    fn booleans_stay_closed_at_any_angle_and_size() {
        let shapes = [
            Mesh::cube(1.0),
            Mesh::cylinder(0.5, 1.2, 20),
            Mesh::sphere(0.6, 10, 14),
            Mesh::torus(0.5, 0.2, 16, 10),
        ];
        const ROUNDS: usize = 144;
        let check = |round: usize| -> Option<String> {
            let mut seed = (round as u32 + 1).wrapping_mul(2_654_435_761);
            let mut random = || {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            };
            let (a, b) = (&shapes[round % 4], &shapes[round / 4 % 4]);
            let size = [0.01, 1.0, 40.0][round % 3];
            // Every fourth pair is axis-aligned and flush, where faces are coplanar.
            let turn = if round % 4 == 3 {
                Quat::IDENTITY
            } else {
                Quat::from_euler(glam::EulerRot::XYZ, random() * 6.0, random() * 6.0, random() * 6.0)
            };
            let offset = if round % 4 == 3 { Vec3::new(0.5, 0.0, 0.25) } else { Vec3::new(random(), random(), random()) };
            let place = Mat4::from_scale(Vec3::splat(size));
            let place_b = place * Mat4::from_rotation_translation(turn, offset);
            let volume = |op| match boolean(a, place, b, place_b, op, [0.5; 3]) {
                Ok(mesh) => {
                    let found = seams(&mesh);
                    (signed_volume(&mesh), found)
                }
                Err(_) => (0.0, (0, 0)),
            };
            let (union, open_u) = volume(BooleanOp::Union);
            let (cut, open_s) = volume(BooleanOp::Subtract);
            let (common, open_i) = volume(BooleanOp::Intersect);
            let (va, vb) = (signed_volume(a), signed_volume(b));
            let sums = approx(union + common, va + vb, 2e-3) && approx(cut + common, va, 2e-3);
            ([open_u, open_s, open_i] != [(0, 0); 3] || !sums).then(|| {
                format!(
                    "round {round} size {size}: union {open_u:?} subtract {open_s:?} intersect {open_i:?} volumes {va} {vb} -> {union} {cut} {common}"
                )
            })
        };
        let threads = 6;
        let failures: Vec<String> = std::thread::scope(|scope| {
            let workers: Vec<_> = (0..threads)
                .map(|t| scope.spawn(move || (t..ROUNDS).step_by(threads).filter_map(check).collect::<Vec<_>>()))
                .collect();
            workers.into_iter().flat_map(|w| w.join().unwrap()).collect()
        });
        assert!(failures.is_empty(), "{} failed:\n{}", failures.len(), failures.join("\n"));
    }

    /// Where the parts have different colours, the colour changes at the seam, not across it.
    #[test]
    fn boolean_keeps_each_parts_colour() {
        let mut cube = Mesh::cube(2.0);
        cube.colors = vec![[1.0, 0.0, 0.0]; 8].into();
        let mut drill = Mesh::cylinder(0.4, 3.0, 16);
        drill.colors = vec![[0.0, 0.0, 1.0]; drill.positions.len()].into();
        let cut = boolean(&cube, Mat4::IDENTITY, &drill, Mat4::IDENTITY, BooleanOp::Subtract, [1.0; 3]).unwrap();
        for face in cut.faces.iter() {
            let radius = |v: usize| Vec2::new(cut.positions[v].x, cut.positions[v].z).length();
            let bore = face.iter().all(|&v| radius(v) < 0.41) && {
                let ys: Vec<f32> = face.iter().map(|&v| cut.positions[v].y).collect();
                ys.iter().any(|y| (y - ys[0]).abs() > 1e-3)
            };
            let expected = if bore { [0.0, 0.0, 1.0] } else { [1.0, 0.0, 0.0] };
            assert!(face.iter().all(|&v| cut.colors[v] == expected), "{bore} {face:?}");
        }
    }

    #[test]
    fn overlap_only_clipping_limits_fragments() {
        // A finely tessellated column cut at the top: faces far from the cutter stay whole.
        let col = lathe(&[Vec2::new(0.0, 0.0), Vec2::new(0.2, 0.0), Vec2::new(0.2, 2.0), Vec2::new(0.0, 2.0)], 24, 360.0, true, [1.0; 3]).unwrap();
        let cutter = Mat4::from_rotation_translation(Quat::from_rotation_z(0.4), Vec3::new(0.0, 2.1, 0.0));
        let cut = boolean(&col, Mat4::IDENTITY, &Mesh::cube(0.6), cutter, BooleanOp::Subtract, [1.0; 3]).unwrap();
        assert!(signed_volume(&cut) < signed_volume(&col));
        assert!(cut.faces.len() < col.faces.len() * 6, "{} faces from {}", cut.faces.len(), col.faces.len());
    }

    #[test]
    fn disjoint_booleans_keep_original_faces() {
        let a = Mesh::cube(1.0);
        let far = Mat4::from_translation(Vec3::new(3.0, 0.0, 0.0));
        let joined = boolean(&a, Mat4::IDENTITY, &a, far, BooleanOp::Union, [1.0; 3]).unwrap();
        assert_eq!(joined.faces.len(), a.faces.len() * 2, "no CSG splitting");
        assert!(approx(signed_volume(&joined), 2.0, 1e-4));
        assert!(joined.positions.iter().any(|p| (p.x - 3.5).abs() < 1e-4));
        // A target with its own transform receives the tool in its local space.
        let moved = Mat4::from_translation(Vec3::new(0.0, 5.0, 0.0));
        let joined = boolean(&a, moved, &a, far, BooleanOp::Union, [1.0; 3]).unwrap();
        assert!(joined.positions.iter().any(|p| (p.y + 5.5).abs() < 1e-4));
        for op in [BooleanOp::Subtract, BooleanOp::Intersect] {
            assert!(boolean(&a, Mat4::IDENTITY, &a, far, op, [1.0; 3]).is_err());
        }
    }

    #[test]
    fn bevel_chamfers_a_cube_top() {
        let mut m = Mesh::cube(2.0);
        let top = (0..m.faces.len())
            .find(|&f| m.face_normal(f).y > 0.9)
            .unwrap();
        m.selected_faces.insert(top);
        let before = signed_volume(&m);
        bevel_selected(&mut m, 0.2).unwrap();
        let after = signed_volume(&m);
        // A 45° chamfer of width w on all four top edges of a 2-unit cube removes
        // 4 * (w²/2 * 2) minus the corner overlap; the volume must drop but stay close.
        assert!(after < before && after > before - 0.5, "{before} -> {after}");
        let max_y = m.positions.iter().map(|p| p.y).fold(f32::MIN, f32::max);
        assert!(approx(max_y, 1.0, 1e-4));
        let top_face = &m.faces[top];
        assert!(top_face.iter().all(|&i| m.positions[i].x.abs() <= 0.8 + 1e-4));
    }

    /// A bevel wider than the part once blew a 1 m cube up to 118 cubic metres.
    #[test]
    fn bevels_that_do_not_fit_are_refused() {
        let mut cube = Mesh::cube(1.0);
        cube.selected_faces.insert(0);
        for width in [0.5, 0.8, 5.0] {
            let untouched = cube.positions.to_vec();
            let error = bevel_selected(&mut cube, width).unwrap_err();
            assert!(error.contains("up to 0.49 fits"), "{error}");
            assert_eq!(cube.positions[..], untouched[..]);
        }
        bevel_selected(&mut cube, 0.49).unwrap();
        assert!(signed_volume(&cube) < 1.0);
    }

    #[test]
    fn lathe_and_sweep_are_closed_and_outward() {
        let vase = lathe(
            &[Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(0.6, 1.0), Vec2::new(0.0, 1.2)],
            24,
            360.0,
            true,
            [1.0; 3],
        )
        .unwrap();
        assert!(signed_volume(&vase) > 0.5);
        let cyl = lathe(&[Vec2::new(1.0, 0.0), Vec2::new(1.0, 2.0)], 64, 360.0, true, [1.0; 3]).unwrap();
        assert!(approx(signed_volume(&cyl), std::f32::consts::PI * 2.0, 0.05), "{}", signed_volume(&cyl));
        let tube = sweep(
            &[Vec3::ZERO, Vec3::new(0.0, 1.0, 0.0), Vec3::new(1.0, 2.0, 0.0)],
            &circle_section(0.1, 12),
            false,
            true,
            0.0,
            1.0,
            [1.0; 3],
        )
        .unwrap();
        assert!(signed_volume(&tube) > 0.0);
        let ring = sweep(
            &(0..16)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / 16.0;
                    Vec3::new(a.cos(), 0.0, a.sin())
                })
                .collect::<Vec<_>>(),
            &circle_section(0.2, 8),
            true,
            false,
            0.0,
            1.0,
            [1.0; 3],
        )
        .unwrap();
        assert!(signed_volume(&ring) > 0.0);
    }

    /// Whether every edge has one face on each side, by position.
    fn closed(mesh: &Mesh) -> bool {
        let report = crate::modeling_ops::check_mesh(mesh);
        report.boundary_edges == 0 && report.non_manifold_edges == 0
            && report.inconsistent_edges == 0 && report.degenerate_faces == 0
    }

    #[test]
    fn part_turns_and_rings_are_solid() {
        let tau = std::f32::consts::TAU;
        let cup = [Vec2::new(0.5, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.5, 1.0)];
        let whole = signed_volume(&lathe(&cup, 64, 360.0, true, [1.0; 3]).unwrap());
        // Up to the axis, for either order of the points and either way round.
        for angle in [90.0, 180.0, 270.0, -90.0] {
            for profile in [cup.to_vec(), cup.iter().rev().copied().collect()] {
                let part = lathe(&profile, 64, angle, true, [1.0; 3]).unwrap();
                assert!(closed(&part), "{angle}");
                let expected = whole * angle.abs() / 360.0;
                assert!((signed_volume(&part) - expected).abs() < 0.01 * expected, "{angle}: {}", signed_volume(&part));
                // The turn starts at +X and goes on towards -Z.
                let (min, _) = part.bounds();
                assert!(angle != 90.0 || min.z < -0.99);
                assert!(angle != -90.0 || min.z > -0.01);
            }
        }
        // Back to its first point: a square ring, with its hole.
        let mut ring = cup.to_vec();
        ring.push(cup[0]);
        for angle in [360.0, 120.0] {
            let part = lathe(&ring, 64, angle, true, [1.0; 3]).unwrap();
            assert!(closed(&part), "{angle}");
            let expected = tau * 0.75 * 0.5 * angle / 360.0;
            assert!((signed_volume(&part) - expected).abs() < 0.01 * expected, "{angle}: {}", signed_volume(&part));
        }
        // Without caps it stays a thin wall.
        let wall = lathe(&[Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0)], 8, 90.0, false, [1.0; 3]).unwrap();
        assert_eq!(wall.faces.len(), 8);
    }

    #[test]
    fn sweeps_keep_their_width_at_corners() {
        let square = [Vec2::new(-0.1, -0.1), Vec2::new(0.1, -0.1), Vec2::new(0.1, 0.1), Vec2::new(-0.1, 0.1)];
        let sweep = |path: &[[f32; 3]], closed: bool, end: f32| {
            let path: Vec<Vec3> = path.iter().map(|&p| p.into()).collect();
            super::sweep(&path, &square, closed, true, 0.0, end, [1.0; 3]).unwrap()
        };
        // A 2 m square frame of 0.2 m bars; the outer and inner corners make up for each other.
        let frame = sweep(&[[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [2.0, 0.0, 2.0], [0.0, 0.0, 2.0]], true, 1.0);
        assert!(closed(&frame));
        assert!((signed_volume(&frame) - 8.0 * 0.04).abs() < 1e-4, "{}", signed_volume(&frame));
        // Repeated points change nothing.
        let again = sweep(&[[0.0; 3], [0.0; 3], [2.0, 0.0, 0.0], [2.0, 0.0, 2.0], [2.0, 0.0, 2.0], [0.0, 0.0, 2.0], [0.0; 3]], true, 1.0);
        assert_eq!(again.positions[..], frame.positions[..]);
        // Corners in three directions: the bars stay square and do not twist.
        let pipe = sweep(&[[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0], [3.0, 1.0, 1.0]], false, 1.0);
        assert!(closed(&pipe));
        assert!((signed_volume(&pipe) - 5.0 * 0.04).abs() < 1e-4, "{}", signed_volume(&pipe));
        // A loop that leaves its plane closes without a twist in its last bar.
        let bent = sweep(&[[0.0; 3], [2.0, 0.0, 0.0], [2.0, 1.0, 2.0], [0.0, 0.0, 2.0]], true, 1.0);
        assert!(closed(&bent) && (signed_volume(&bent) - 8.472 * 0.04).abs() < 0.005, "{}", signed_volume(&bent));
        // A spike ends in one point.
        let spike = sweep(&[[0.0; 3], [0.0, 1.0, 0.0]], false, 0.0);
        assert!(closed(&spike));
        assert_eq!((spike.positions.len(), spike.faces.len()), (5, 5));
        assert!((signed_volume(&spike) - 0.04 / 3.0).abs() < 1e-5);
        let still = super::sweep(&[Vec3::ONE; 3], &square, false, true, 0.0, 1.0, [1.0; 3]);
        assert!(still.unwrap_err().contains("2 different points"));
    }

    #[test]
    fn a_mirrored_half_becomes_one_closed_part() {
        for axis in 0..3 {
            let moved = |mesh: &Mesh, by: f32| {
                let mut offset = Vec3::ZERO;
                offset[axis] = by;
                transformed(mesh, Mat4::from_translation(offset))
            };
            // A half that is closed at the mirror plane, with every face selected in turn.
            for f in 0..6 {
                let mut half = moved(&Mesh::cube(1.0), 0.5);
                let (center, is_wall) = (half.face_center(f), half.face_center(f)[axis].abs() < 1e-6);
                half.selected_faces.insert(f);
                assert_eq!(add_mirrored_half(&mut half, axis), MirroredHalf { added: 5, crossing: 0, crowded: 0 });
                assert!(closed(&half) && crate::modeling_ops::check_mesh(&half).components == 1);
                assert!((signed_volume(&half) - 2.0).abs() < 1e-5);
                let kept: Vec<Vec3> = half.selected_faces.iter().map(|&f| half.face_center(f)).collect();
                assert_eq!(kept, if is_wall { vec![] } else { vec![center] });
            }
            // The same with a ball cut in half, whose wall has many corners.
            let ball = Mesh::sphere(1.0, 16, 24);
            let half = boolean(&ball, Mat4::IDENTITY, &moved(&Mesh::cube(4.0), -2.0), Mat4::IDENTITY, BooleanOp::Subtract, [1.0; 3]).unwrap();
            let mut whole = half.clone();
            let result = add_mirrored_half(&mut whole, axis);
            assert!(closed(&whole) && (result.crossing, result.crowded) == (0, 0), "{result:?} {:?}", crate::modeling_ops::check_mesh(&whole));
            assert!((signed_volume(&whole) - 2.0 * signed_volume(&half)).abs() < 1e-4);
        }
    }

    #[test]
    fn mirroring_does_not_double_what_is_symmetric() {
        for mesh in [Mesh::cube(1.0), Mesh::sphere(0.7, 16, 24), Mesh::cylinder(0.3, 1.0, 12), Mesh::torus(0.5, 0.2, 24, 12)] {
            for axis in 0..3 {
                let mut same = mesh.clone();
                assert_eq!(add_mirrored_half(&mut same, axis), MirroredHalf { added: 0, crossing: 0, crowded: 0 });
                assert_eq!((&same.positions, &same.faces), (&mesh.positions, &mesh.faces));
            }
        }
        // Only the handle is new.
        let mut mug = Mesh::cylinder(0.3, 1.0, 12);
        let sides = mug.faces.len();
        append(&mut mug, &transformed(&Mesh::cube(0.2), Mat4::from_translation(Vec3::new(0.5, 0.0, 0.0))));
        assert_eq!(add_mirrored_half(&mut mug, 0), MirroredHalf { added: 6, crossing: 0, crowded: 0 });
        assert!(closed(&mug) && mug.faces.len() == sides + 12 && crate::modeling_ops::check_mesh(&mug).components == 3);
    }

    #[test]
    fn mirroring_keeps_sheets_and_counts_faces_that_cross() {
        // An angled sheet: one side lies in the mirror plane but closes nothing there.
        let corners = [[0.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 1.0, 1.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0]];
        let mut sheet = Mesh::new(corners.map(Vec3::from_array).to_vec(), vec![vec![0, 1, 2, 3], vec![0, 3, 5, 4]]);
        // Its fold is the one edge that all four faces share now.
        assert_eq!(add_mirrored_half(&mut sheet, 0), MirroredHalf { added: 2, crossing: 0, crowded: 1 });
        assert_eq!(sheet.faces.len(), 4);
        // A cube that is not in the middle: four of its sides run through their reflections.
        let mut cube = transformed(&Mesh::cube(1.0), Mat4::from_translation(Vec3::new(0.25, 0.0, 0.0)));
        assert_eq!(add_mirrored_half(&mut cube, 0), MirroredHalf { added: 6, crossing: 4, crowded: 0 });
        // A ball with details finer than `check_mesh` tells apart loses none of them, not even
        // where it rests on the plane.
        let ball = Mesh::sphere(1.0, 300, 100);
        for (height, added) in [(2.0, ball.faces.len()), (1.0, ball.faces.len()), (0.0, 0)] {
            let mut balls = transformed(&ball, Mat4::from_translation(Vec3::new(0.0, height, 0.0)));
            assert_eq!(add_mirrored_half(&mut balls, 1), MirroredHalf { added, crossing: 0, crowded: 0 });
            assert_eq!(balls.faces.len(), ball.faces.len() + added);
        }
        // Triangles that meet at the plane do not cross it, but these are split differently on
        // each side, so both halves cover the same square.
        let corners = [[-1.0, 0.0, 0.0], [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 1.0], [0.0, 0.0, 1.0], [1.0, 0.0, 1.0]];
        let split = vec![vec![0, 3, 1], vec![1, 3, 4], vec![1, 4, 2], vec![2, 4, 5]];
        let same = vec![vec![0, 3, 1], vec![1, 3, 4], vec![1, 5, 2], vec![1, 4, 5]];
        let result = |faces| add_mirrored_half(&mut Mesh::new(corners.map(Vec3::from_array).to_vec(), faces), 0);
        assert!(result(split).crowded > 0);
        assert_eq!(result(same), MirroredHalf { added: 0, crossing: 0, crowded: 0 });
    }

    #[test]
    fn mirror_keeps_volume_positive() {
        let mut m = Mesh::cube(1.0);
        for p in &mut m.positions {
            p.x += 2.0;
        }
        let r = mirrored(&m, 0);
        assert!(signed_volume(&r) > 0.0);
        assert!(r.positions.iter().all(|p| p.x < 0.0));
    }

    /// A ball with waves on it: curved both ways, like a sculpted part. In triangles, because the
    /// volume under a bent face depends on how it is split.
    fn wavy_ball(rings: usize) -> Mesh {
        let mut ball = Mesh::sphere(1.0, rings, rings * 2);
        for p in ball.positions.iter_mut() {
            *p *= 1.0 + 0.12 * (p.x * 9.0).sin() * (p.y * 8.0).cos() * (p.z * 7.0 + 1.0).sin();
        }
        let triangles = ball.faces.iter().flat_map(|f| ball.face_triangles(f).map(|t| t.map(|c| f[c]).to_vec()));
        Mesh::new(ball.positions.to_vec(), triangles.collect())
    }

    #[test]
    fn dense_curved_parts_are_cut_without_running_away() {
        let volume = |m: &Mesh| crate::modeling_ops::check_mesh(m).signed_volume;
        let whole = wavy_ball(70);
        assert!(whole.faces.len() > 18_000);
        let ball = volume(&whole);
        let slanted = Mat4::from_rotation_translation(glam::Quat::from_rotation_y(0.4), Vec3::new(0.7, 0.35, 0.2));
        for (tool, at) in [(Mesh::cube(1.0), slanted), (wavy_ball(40), Mat4::from_translation(Vec3::new(0.9, 0.2, 0.1)))] {
            let started = std::time::Instant::now();
            let faces = whole.faces.len() + tool.faces.len();
            let run = |op| {
                let cut = boolean(&whole, Mat4::IDENTITY, &tool, at, op, [1.0; 3]).unwrap();
                let report = crate::modeling_ops::check_mesh(&cut);
                assert!(report.watertight && !report.inside_out, "{op:?}: {report:?}");
                // The cells must not show: only the faces along the cut are new.
                assert!(cut.faces.len() < faces * 11 / 10, "{op:?}: {} from {faces}", cut.faces.len());
                volume(&cut)
            };
            let [joined, left, common] = [BooleanOp::Union, BooleanOp::Subtract, BooleanOp::Intersect].map(run);
            assert!((joined + common - ball - volume(&tool)).abs() < 1e-3, "{joined} {common} {ball}");
            assert!((left + common - ball).abs() < 1e-3, "{left} {common} {ball}");
            assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
        }
    }

    /// Coordinates this large are too coarse for the solver's tolerances: a polygon can seem to lie
    /// beside its own plane. Any answer will do, as long as there is one.
    #[test]
    fn parts_too_large_to_calculate_with_do_not_hang() {
        let sheet = Mesh::plane(255.0, 16);
        let stretched = Mat4::from_scale(Vec3::new(1e12, 255.0, 255.0));
        let turned = Mat4::from_rotation_z(0.3) * stretched;
        let _ = boolean(&sheet, turned, &wavy_ball(12), Mat4::from_scale(Vec3::splat(80.0)), BooleanOp::Subtract, [1.0; 3]);
    }

    #[test]
    fn boolean_on_negatively_scaled_target_keeps_outward_winding() {
        let target = Mesh::cube(2.0);
        let target_m = Mat4::from_scale(Vec3::new(-1.0, 1.0, 1.0));
        let tool1 = Mesh::cube(1.0);
        let tool1_m = Mat4::from_translation(Vec3::new(0.8, 0.0, 0.0));
        let first = boolean(&target, target_m, &tool1, tool1_m, BooleanOp::Subtract, [1.0; 3]).unwrap();
        let r1 = crate::modeling_ops::check_mesh(&first);
        assert!(r1.watertight && !r1.inside_out, "first cut inside out: {r1:?}");
        assert!((r1.signed_volume - 7.3).abs() < 0.05, "unexpected volume {}", r1.signed_volume);

        // A second cut on the same negatively-scaled part must keep cutting, not invert.
        let tool2 = Mesh::cube(1.0);
        let tool2_m = Mat4::from_translation(Vec3::new(-0.8, 0.0, 0.0));
        let second = boolean(&first, target_m, &tool2, tool2_m, BooleanOp::Subtract, [1.0; 3]).unwrap();
        let r2 = crate::modeling_ops::check_mesh(&second);
        assert!(r2.watertight && !r2.inside_out, "second cut inside out: {r2:?}");
        assert!((r2.signed_volume - 6.6).abs() < 0.05, "unexpected volume {}", r2.signed_volume);
    }

    #[test]
    fn lathe_rejects_on_axis_profile_instead_of_panicking() {
        let on_axis = [Vec2::new(0.0, 0.0), Vec2::new(0.0, 1.0)];
        assert!(lathe(&on_axis, 16, 180.0, false, [1.0; 3]).is_err());
        assert!(lathe(&on_axis, 16, 360.0, true, [1.0; 3]).is_err());
    }
}
