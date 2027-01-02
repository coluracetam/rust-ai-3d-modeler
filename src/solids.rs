//! Edits that keep a closed part closed: bevelled edges, wall thickness and cuts along a plane.
//!
//! They work on `Joined`, which has one point per place and keeps the colour of every face corner
//! apart, so that painted borders stay crisp.
use crate::mesh::Mesh;
use crate::modeling::widest_that_fits;
use crate::modeling_ops::{inside_ring, polygon_area, rings_cross, triangulate_polygon_with_holes};
use glam::{DMat3, DVec3, Vec2, Vec3};
use std::collections::{HashMap, HashSet};

type Rgb = [f32; 3];
type Edge = (usize, usize);

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array()
}

fn sides(ring: &[usize]) -> impl Iterator<Item = Edge> + '_ {
    (0..ring.len()).map(|i| (ring[i], ring[(i + 1) % ring.len()]))
}

fn either_way((a, b): Edge) -> Edge {
    (a.min(b), a.max(b))
}

#[derive(Clone)]
struct Face {
    at: Vec<usize>,
    colors: Vec<Rgb>,
}

impl Face {
    /// Without corners that repeat the one before; `None` when nothing is left.
    fn new(corners: impl IntoIterator<Item = (usize, Rgb)>) -> Option<Self> {
        let (mut at, mut colors) = (Vec::new(), Vec::new());
        for (v, color) in corners {
            if at.last() != Some(&v) {
                at.push(v);
                colors.push(color);
            }
        }
        while at.len() > 1 && at.first() == at.last() {
            at.pop();
            colors.pop();
        }
        (at.len() >= 3).then_some(Self { at, colors })
    }

    fn color_at(&self, v: usize) -> Rgb {
        self.at.iter().position(|&x| x == v).map_or([1.0; 3], |i| self.colors[i])
    }
}

/// A mesh with one point per place.
struct Joined {
    points: Vec<Vec3>,
    faces: Vec<Face>,
    /// The face of the mesh that each face was.
    source: Vec<usize>,
    /// The point of every vertex of the mesh.
    place: Vec<usize>,
    /// Places closer together than this are the same.
    same: f32,
}

impl Joined {
    fn of(mesh: &Mesh) -> Self {
        let grid = mesh.weld_grid(1e-5);
        let (low, high) = mesh.bounds();
        let reach = low.abs().max(high.abs()).max_element();
        let same = ((high - low).max_element().min(1.0) * 1e-5).max(reach * 2.5e-7);
        let mut first = HashMap::new();
        let mut points = Vec::new();
        let place: Vec<usize> = mesh
            .positions
            .iter()
            .map(|&p| {
                *first.entry(grid.place(p)).or_insert_with(|| {
                    points.push(p);
                    points.len() - 1
                })
            })
            .collect();
        let color = |v: usize| mesh.colors.get(v).copied().unwrap_or([1.0; 3]);
        let (mut faces, mut source) = (Vec::new(), Vec::new());
        for (i, face) in mesh.faces.iter().enumerate() {
            if let Some(face) = Face::new(face.iter().map(|&v| (place[v], color(v)))) {
                faces.push(face);
                source.push(i);
            }
        }
        Self { points, faces, source, place, same }
    }

    fn normal(&self, face: &Face) -> Vec3 {
        area_vector(face.at.iter().map(|&v| self.points[v])).normalize_or_zero()
    }

    /// Puts `faces` over `points` into the mesh. A point whose faces have different colours there
    /// becomes one vertex per colour.
    fn write(mesh: &mut Mesh, points: &[Vec3], faces: Vec<Face>) {
        let mut vertex = HashMap::new();
        let (mut positions, mut colors) = (Vec::new(), Vec::new());
        let faces: Vec<Vec<usize>> = faces
            .into_iter()
            .map(|face| {
                let corners = face.at.into_iter().zip(face.colors);
                corners
                    .map(|(v, color)| {
                        *vertex.entry((v, color.map(f32::to_bits))).or_insert_with(|| {
                            positions.push(points[v]);
                            colors.push(color);
                            positions.len() - 1
                        })
                    })
                    .collect()
            })
            .collect();
        mesh.positions = positions.into();
        mesh.colors = colors.into();
        mesh.faces = faces.into();
        mesh.selected_faces.clear();
        mesh.selected_vertices.clear();
        mesh.selected_edges.clear();
        mesh.recalculate_normals();
        mesh.bump_version();
    }
}

fn area_vector(ring: impl Iterator<Item = Vec3>) -> Vec3 {
    let ring: Vec<Vec3> = ring.collect();
    (1..ring.len().saturating_sub(1)).map(|i| (ring[i] - ring[0]).cross(ring[i + 1] - ring[0])).sum()
}

/// Joins edges into closed rings. Where a ring touches itself it is split there. Also tells
/// whether some edges lead nowhere.
fn rings(edges: &[Edge]) -> (Vec<Vec<usize>>, bool) {
    let mut next: HashMap<usize, Vec<usize>> = HashMap::new();
    for &(a, b) in edges {
        next.entry(a).or_default().push(b);
    }
    let (mut rings, mut loose) = (Vec::new(), false);
    for &(start, _) in edges {
        let mut walk = vec![start];
        while let Some(step) = walk.last().and_then(|v| next.get_mut(v)).and_then(Vec::pop) {
            if let Some(i) = walk.iter().position(|&v| v == step) {
                let ring = walk.split_off(i);
                walk.push(step);
                if ring.len() >= 3 {
                    rings.push(ring);
                }
            } else {
                walk.push(step);
            }
        }
        loose |= walk.len() > 1;
    }
    (rings, loose)
}

/// Draws points on the plane through the origin that faces `normal`, so that what runs
/// counter-clockwise seen from there does so in the drawing.
fn flat(normal: Vec3) -> impl Fn(Vec3) -> Vec2 {
    let helper = if normal.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    let u = helper.cross(normal).normalize_or(Vec3::X);
    let v = normal.cross(u);
    move |p| Vec2::new(p.dot(u), p.dot(v))
}

/// Fills flat rings with triangles: each ring that runs counter-clockwise, without the clockwise
/// ones inside it.
fn fill(rings: &[Vec<usize>], drawn: impl Fn(usize) -> Vec2) -> Option<Vec<[usize; 3]>> {
    let outlines: Vec<Vec<Vec2>> = rings.iter().map(|ring| ring.iter().map(|&v| drawn(v)).collect()).collect();
    let areas: Vec<f32> = outlines.iter().map(|o| polygon_area(o)).collect();
    let mut holes: Vec<Vec<usize>> = vec![Vec::new(); rings.len()];
    for hole in (0..rings.len()).filter(|&i| areas[i] < 0.0) {
        // Of rings inside each other, the smallest one around the hole is the one it is cut from.
        let around = (0..rings.len()).filter(|&i| areas[i] > -areas[hole]);
        let around = around.filter(|&i| inside_ring(outlines[hole][0], &outlines[i]));
        if let Some(i) = around.min_by(|&a, &b| areas[a].total_cmp(&areas[b])) {
            holes[i].push(hole);
        }
    }
    let mut triangles = Vec::new();
    for i in (0..rings.len()).filter(|&i| areas[i] > 0.0) {
        let cut: Vec<Vec<Vec2>> = holes[i].iter().map(|&h| outlines[h].clone()).collect();
        let corners: Vec<usize> = std::iter::once(&i).chain(&holes[i]).flat_map(|&r| rings[r].iter().copied()).collect();
        let found = triangulate_polygon_with_holes(&outlines[i], &cut).ok()?;
        triangles.extend(found.into_iter().map(|t| t.map(|v| corners[v])));
    }
    Some(triangles)
}

// ---------------------------------------------------------------------------
// Bevelled edges
// ---------------------------------------------------------------------------

/// The faces around a point between two bevelled edges. They share one corner, which moves away
/// from the point by `shift` for a bevel one metre wide.
struct Sector {
    point: usize,
    shift: Vec3,
}

struct Bevel<'a> {
    joined: &'a Joined,
    normals: Vec<Vec3>,
    /// The face on the left of every edge.
    left: HashMap<Edge, usize>,
    /// The edges to bevel, each once.
    sharp: Vec<Edge>,
    /// How many of them meet in a point.
    meeting: HashMap<usize, usize>,
    sectors: Vec<Sector>,
    sector_of: HashMap<(usize, usize), usize>,
    /// Flat areas made of several faces, and the area of each face.
    areas: Vec<Vec<usize>>,
    area_of: Vec<usize>,
}

/// Gives the sharp edges of a part a flat (`segments` 1) or round bevel of `width`: those where the
/// surface turns by `angle_deg` or more, or only the ones along the selected faces. A closed part
/// stays closed. Returns how many edges there were.
pub fn bevel_edges(
    mesh: &mut Mesh,
    width: f32,
    segments: usize,
    angle_deg: f32,
    selected_only: bool,
) -> Result<usize, String> {
    if !(width.is_finite() && width > 0.0) {
        return Err("Bevel width must be positive".into());
    }
    if selected_only && mesh.selected_faces.is_empty() {
        return Err("No faces are selected whose edges could be bevelled".into());
    }
    let joined = Joined::of(mesh);
    let wanted = |face: usize| !selected_only || mesh.selected_faces.contains(&joined.source[face]);
    let bevel = Bevel::plan(&joined, angle_deg, wanted)?;
    let Some((points, faces, done)) = bevel.cut(width, segments.clamp(1, 6)) else {
        let fits = widest_that_fits(width, |width| bevel.cut(width, 1).is_some());
        return Err(format!("A bevel of {width} is wider than the faces it cuts into; up to {fits} fits here"));
    };
    if done == 0 {
        return Err("The edges found end in the middle of a surface, so there is nothing to bevel between them. Select the faces around a whole edge loop".into());
    }
    Joined::write(mesh, &points, faces);
    Ok(done)
}

impl<'a> Bevel<'a> {
    fn plan(joined: &'a Joined, angle_deg: f32, wanted: impl Fn(usize) -> bool) -> Result<Self, String> {
        let normals: Vec<Vec3> = joined.faces.iter().map(|f| joined.normal(f)).collect();
        let (mut left, mut crowded) = (HashMap::new(), HashSet::new());
        for (i, face) in joined.faces.iter().enumerate() {
            for edge in sides(&face.at) {
                if left.insert(edge, i).is_some() {
                    crowded.insert(either_way(edge));
                }
            }
        }
        // Faces of one plane always stay together.
        let limit = angle_deg.clamp(0.5, 179.0).to_radians().cos() + 1e-5;
        let mut sharp: Vec<Edge> = left
            .iter()
            .filter(|((a, b), _)| a < b)
            .filter_map(|(&edge, &one)| Some((edge, one, *left.get(&(edge.1, edge.0))?)))
            .filter(|&(edge, one, other)| {
                !crowded.contains(&edge) && (wanted(one) || wanted(other)) && normals[one].dot(normals[other]) <= limit
            })
            .map(|(edge, ..)| edge)
            .collect();
        sharp.sort_unstable();
        if sharp.is_empty() {
            return Err(format!("No edge turns by {angle_deg} degrees or more, so there is nothing to bevel; lower `angle_deg`"));
        }
        let mut meeting: HashMap<usize, usize> = HashMap::new();
        for &(a, b) in &sharp {
            *meeting.entry(a).or_default() += 1;
            *meeting.entry(b).or_default() += 1;
        }
        let (areas, area_of) = flat_areas(joined, &normals, &left);
        let mut bevel =
            Self { joined, normals, left, sharp, meeting, sectors: Vec::new(), sector_of: HashMap::new(), areas, area_of };
        bevel.find_sectors();
        Ok(bevel)
    }

    fn find_sectors(&mut self) {
        let sharp: HashSet<Edge> = self.sharp.iter().copied().collect();
        let mut around: HashMap<usize, Vec<usize>> = HashMap::new();
        for (i, face) in self.joined.faces.iter().enumerate() {
            for &v in face.at.iter().filter(|v| self.meeting.contains_key(v)) {
                around.entry(v).or_default().push(i);
            }
        }
        let mut corners: Vec<usize> = around.keys().copied().collect();
        corners.sort_unstable();
        for v in corners {
            for &seed in &around[&v] {
                if self.sector_of.contains_key(&(seed, v)) {
                    continue;
                }
                let id = self.sectors.len();
                // The directions into the sector from the bevelled edges beside it, and along its open border.
                let (mut inward, mut border, mut beside) = (Vec::new(), Vec::new(), HashSet::new());
                let mut queue = vec![seed];
                self.sector_of.insert((seed, v), id);
                while let Some(f) = queue.pop() {
                    for edge in sides(&self.joined.faces[f].at).filter(|&(a, b)| a == v || b == v) {
                        let along = (self.joined.points[edge.1] - self.joined.points[edge.0]).normalize_or_zero();
                        if sharp.contains(&either_way(edge)) {
                            inward.push(self.normals[f].cross(along).normalize_or_zero());
                            beside.insert(either_way(edge));
                        } else if let Some(&next) = self.left.get(&(edge.1, edge.0)) {
                            if let std::collections::hash_map::Entry::Vacant(e) = self.sector_of.entry((next, v)) {
                                e.insert(id);
                                queue.push(next);
                            }
                        } else {
                            border.push(if edge.0 == v { along } else { -along });
                        }
                    }
                }
                let shift = match inward[..] {
                    // Between two edges: as far from one as from the other.
                    [a, b] if beside.len() == 2 => (a + b) / (1.0 + a.dot(b)).max(0.2),
                    // At the rim of an open surface: along the rim.
                    [a] => border.iter().find(|b| b.dot(a) > 0.1).map_or(a, |b| *b / b.dot(a)),
                    // A single edge that ends here runs out to a point.
                    _ => Vec3::ZERO,
                };
                self.sectors.push(Sector { point: v, shift });
            }
        }
    }

    /// The bevelled part, or `None` when the faces are too small for that width.
    fn cut(&self, width: f32, segments: usize) -> Option<(Vec<Vec3>, Vec<Face>, usize)> {
        let old = &self.joined.points;
        // Every sector gets a point after the old ones.
        let mut points = old.clone();
        points.extend(self.sectors.iter().map(|s| old[s.point] + s.shift * width));
        let moved = |face: usize, v: usize| self.sector_of.get(&(face, v)).map_or(v, |s| old.len() + s);
        let mut colors: HashMap<usize, Rgb> = HashMap::new();
        for (&(face, v), &s) in &self.sector_of {
            colors.entry(old.len() + s).or_insert_with(|| self.joined.faces[face].color_at(v));
        }

        let mut faces = self.moved_faces(&points, &moved)?;

        let mut rows: HashMap<Edge, Vec<usize>> = HashMap::new();
        let mut corner: HashMap<usize, Vec<Edge>> = HashMap::new();
        let mut done = 0;
        for &(u, v) in &self.sharp {
            let (one, other) = (self.left[&(u, v)], self.left[&(v, u)]);
            let along = (old[v] - old[u]).normalize_or_zero();
            let mut row = |at: usize| -> Vec<usize> {
                let (from, to) = (moved(one, at), moved(other, at));
                if from == to {
                    return vec![from; segments + 1];
                }
                // Two edges that follow each other share the row between them. Where more meet,
                // each ends across itself, and the gap in the middle is closed below.
                let shared = self.meeting[&at] == 2;
                if let Some(row) = rows.get(&(to, from)).filter(|_| shared) {
                    return row.iter().rev().copied().collect();
                }
                let (a, b) = (points[from], points[to]);
                let apex = if shared { old[at] } else { old[at] + along * along.dot((a + b) * 0.5 - old[at]) };
                // A conic with this weight is the arc of a circle that touches both faces.
                let weight = (a.distance(b) / (a.distance(apex) + b.distance(apex)).max(1e-9)).min(1.0);
                let (left, right) = (self.joined.faces[one].color_at(at), self.joined.faces[other].color_at(at));
                let mut row = vec![from];
                for s in 1..segments {
                    let t = s as f32 / segments as f32;
                    let (p, q, r) = ((1.0 - t) * (1.0 - t), 2.0 * weight * t * (1.0 - t), t * t);
                    colors.insert(points.len(), mix(left, right, t));
                    row.push(points.len());
                    points.push((a * p + apex * q + b * r) / (p + q + r));
                }
                row.push(to);
                rows.insert((from, to), row.clone());
                row
            };
            let (near, far) = (row(u), row(v));
            done += usize::from(near[0] != near[segments] || far[0] != far[segments]);
            let color = |at: usize, s: usize| {
                let (left, right) = (self.joined.faces[one].color_at(at), self.joined.faces[other].color_at(at));
                mix(left, right, s as f32 / segments as f32)
            };
            for s in 0..segments {
                let strip = [(far[s], color(v, s)), (near[s], color(u, s)), (near[s + 1], color(u, s + 1)), (far[s + 1], color(v, s + 1))];
                faces.extend(Face::new(strip));
                // The corners run against the strips that end there.
                corner.entry(u).or_default().push((near[s + 1], near[s]));
                corner.entry(v).or_default().push((far[s], far[s + 1]));
            }
        }

        let mut corners: Vec<(usize, Vec<Edge>)> = corner.into_iter().filter(|(v, _)| self.meeting[v] > 2).collect();
        corners.sort_unstable_by_key(|(v, _)| *v);
        for (v, mut edges) in corners {
            edges.retain(|(a, b)| a != b);
            for ring in rings(&edges).0 {
                if segments == 1 && ring.len() <= 4 {
                    faces.extend(Face::new(ring.iter().map(|&p| (p, colors[&p]))));
                    continue;
                }
                let share = 1.0 / ring.len() as f32;
                let middle = ring.iter().map(|&p| points[p]).sum::<Vec3>() * share;
                let color = (ring.iter().map(|p| Vec3::from_array(colors[p])).sum::<Vec3>() * share).to_array();
                // For three round edges of a box this lies on the ball that fits between them.
                points.push(if segments == 1 { middle } else { middle.lerp(old[v], 0.3) });
                let top = (points.len() - 1, color);
                faces.extend(sides(&ring).filter_map(|(a, b)| Face::new([top, (a, colors[&a]), (b, colors[&b])])));
            }
        }
        Some((points, faces, done))
    }

    /// The faces there were, with their new corners. `None` when one of them turned inside out.
    fn moved_faces(&self, points: &[Vec3], moved: &impl Fn(usize, usize) -> usize) -> Option<Vec<Face>> {
        let old = &self.joined.points;
        let mut faces = Vec::with_capacity(self.joined.faces.len());
        for (area, members) in self.areas.iter().enumerate() {
            let inside = |edge: Edge| self.left.get(&(edge.1, edge.0)).is_some_and(|&f| self.area_of[f] == area);
            let mut border = Vec::new();
            for &f in members {
                for edge in sides(&self.joined.faces[f].at).filter(|&edge| !inside(edge)) {
                    let (a, b) = (moved(f, edge.0), moved(f, edge.1));
                    let was = old[edge.1] - old[edge.0];
                    if was.dot(points[b] - points[a]) <= 1e-4 * was.length_squared() {
                        return None;
                    }
                    border.push((a, b));
                }
            }
            let normal = self.normals[members[0]];
            let drawn = flat(normal);
            let (outline, _) = rings(&border);
            if outline.len() > 1 || outline.iter().any(|ring| ring.len() > 4) {
                let rings: Vec<Vec<Vec2>> = outline.iter().map(|r| r.iter().map(|&v| drawn(points[v])).collect()).collect();
                if rings_cross(&rings) {
                    return None;
                }
            }
            let renewed = members.iter().map(|&f| {
                let face = &self.joined.faces[f];
                Face::new(face.at.iter().zip(&face.colors).map(|(&v, &color)| (moved(f, v), color)))
            });
            let renewed: Vec<Face> = renewed.flatten().collect();
            let turned = |f: &Face| {
                let ring = f.at.iter().map(|&v| points[v]);
                area_vector(ring).dot(normal) < 0.0
            };
            if members.len() == 1 || !renewed.iter().any(turned) {
                faces.extend(renewed);
                continue;
            }
            // Edges inside a flat area only serve to fill it, and can be drawn again.
            let mut color = HashMap::new();
            for face in &renewed {
                face.at.iter().zip(&face.colors).for_each(|(&v, &c)| {
                    color.entry(v).or_insert(c);
                });
            }
            let triangles = fill(&outline, |v| drawn(points[v]))?;
            faces.extend(triangles.into_iter().filter_map(|t| Face::new(t.map(|v| (v, color[&v])))));
        }
        Some(faces)
    }
}

/// Groups neighbouring faces that lie in one plane. Returns the groups and the group of each face.
fn flat_areas(joined: &Joined, normals: &[Vec3], left: &HashMap<Edge, usize>) -> (Vec<Vec<usize>>, Vec<usize>) {
    let mut area_of = vec![usize::MAX; joined.faces.len()];
    let mut areas = Vec::new();
    for seed in 0..joined.faces.len() {
        if area_of[seed] != usize::MAX {
            continue;
        }
        area_of[seed] = areas.len();
        let (mut members, mut next) = (vec![seed], 0);
        while let Some(&f) = members.get(next) {
            next += 1;
            for (a, b) in sides(&joined.faces[f].at) {
                if let Some(&g) = left.get(&(b, a))
                    && area_of[g] == usize::MAX
                    && normals[g].dot(normals[seed]) > 1.0 - 1e-6
                {
                    area_of[g] = areas.len();
                    members.push(g);
                }
            }
        }
        areas.push(members);
    }
    (areas, area_of)
}

// ---------------------------------------------------------------------------
// Wall thickness
// ---------------------------------------------------------------------------

/// How far a point goes so that each of the planes with these `normals` through it moves by 1.
fn even_step(normals: &[Vec3]) -> Vec3 {
    let (mut planes, mut moved) = (DMat3::from_diagonal(DVec3::splat(1e-5)), DVec3::ZERO);
    for n in normals {
        let n = n.as_dvec3();
        planes += DMat3::from_cols(n * n.x, n * n.y, n * n.z);
        moved += n;
    }
    let step = (planes.inverse() * moved).as_vec3();
    let plain = moved.as_vec3().normalize_or(Vec3::Y);
    // A spike would go on for ever.
    if step.is_finite() && step.length() > 0.5 { step.clamp_length_max(4.0) } else { plain }
}

/// Gives a surface, or only its selected faces, walls of `thickness`, also measured across corners.
/// `offset` says on which side: -1 behind the surface, 0 half on each side, 1 in front of it.
/// Returns how many open edges the walls close.
pub fn solidify(mesh: &mut Mesh, thickness: f32, offset: f32, selected_only: bool) -> Result<usize, String> {
    if !(thickness.is_finite() && thickness > 1e-6) {
        return Err("Wall thickness must be positive".into());
    }
    if selected_only && mesh.selected_faces.is_empty() {
        return Err("No faces are selected to give walls to".into());
    }
    let joined = Joined::of(mesh);
    let wanted = |i: usize| !selected_only || mesh.selected_faces.contains(&joined.source[i]);
    let (walls, rest): (Vec<usize>, Vec<usize>) = (0..joined.faces.len()).partition(|&i| wanted(i));
    if walls.is_empty() {
        return Err("The part has no faces to give walls to".into());
    }
    let mut around: HashMap<usize, Vec<Vec3>> = HashMap::new();
    for &i in &walls {
        let normal = joined.normal(&joined.faces[i]);
        for &v in &joined.faces[i].at {
            let normals = around.entry(v).or_default();
            // Triangles of one plane count once.
            if normal != Vec3::ZERO && normals.iter().all(|n| n.dot(normal) < 0.9999) {
                normals.push(normal);
            }
        }
    }
    let offset = offset.clamp(-1.0, 1.0);
    let mut points = joined.points.clone();
    let mut layers: HashMap<usize, Edge> = HashMap::new();
    let mut used: Vec<usize> = around.keys().copied().collect();
    used.sort_unstable();
    for v in used {
        let step = even_step(&around[&v]) * thickness;
        layers.insert(v, (points.len(), points.len() + 1));
        points.push(joined.points[v] + step * (offset + 1.0) * 0.5);
        points.push(joined.points[v] + step * (offset - 1.0) * 0.5);
    }
    let edges: HashSet<Edge> = walls.iter().flat_map(|&i| sides(&joined.faces[i].at)).collect();
    let mut faces: Vec<Face> = rest.iter().map(|&i| joined.faces[i].clone()).collect();
    let mut rim = 0;
    for &i in &walls {
        let face = &joined.faces[i];
        let corners = || face.at.iter().zip(&face.colors);
        faces.extend(Face::new(corners().map(|(v, &color)| (layers[v].0, color))));
        faces.extend(Face::new(corners().rev().map(|(v, &color)| (layers[v].1, color))));
        for (a, b) in sides(&face.at).filter(|&(a, b)| !edges.contains(&(b, a))) {
            let (ca, cb) = (face.color_at(a), face.color_at(b));
            faces.extend(Face::new([(layers[&b].0, cb), (layers[&a].0, ca), (layers[&a].1, ca), (layers[&b].1, cb)]));
            rim += 1;
        }
    }
    Joined::write(mesh, &points, faces);
    Ok(rim)
}

// ---------------------------------------------------------------------------
// Cuts along a plane
// ---------------------------------------------------------------------------

/// What `bisect` did.
#[derive(Debug)]
pub struct Cut {
    pub faces_before: usize,
    pub faces: usize,
    /// The cut could not be closed, because the part was open there.
    pub open: bool,
}

/// Cuts a part along the plane through `point` that faces `normal`, and takes away what is in front
/// of it (`clear_outer`) or behind it (`clear_inner`). `close` puts a face over the cut.
pub fn bisect(
    mesh: &mut Mesh,
    point: Vec3,
    normal: Vec3,
    clear_inner: bool,
    clear_outer: bool,
    close: bool,
) -> Result<Cut, String> {
    let normal = normal.normalize_or_zero();
    if !point.is_finite() || normal == Vec3::ZERO {
        return Err("bisect needs a finite plane_point and a plane_normal that is not zero".into());
    }
    if clear_inner && clear_outer {
        return Err("clear_inner and clear_outer together would leave nothing; pass one of them".into());
    }
    let joined = Joined::of(mesh);
    let height = |p: Vec3| (p - point).dot(normal);
    let mut points = joined.points.clone();
    let heights: Vec<f32> = points.iter().map(|&p| height(p)).collect();
    let near = joined.same;
    let (keeps_front, keeps_back) = (!clear_outer, !clear_inner);

    let mut on_edge: HashMap<Edge, usize> = HashMap::new();
    let (mut kept, mut crossed, mut dropped) = (Vec::new(), false, false);
    for (face, &source) in joined.faces.iter().zip(&joined.source) {
        let front = face.at.iter().any(|&v| heights[v] > near);
        let back = face.at.iter().any(|&v| heights[v] < -near);
        if !(front && back) {
            // A face in the plane closes the side it does not look at.
            let in_front = if front || back { front } else { joined.normal(face).dot(normal) < 0.0 };
            if if in_front { keeps_front } else { keeps_back } {
                kept.push(face.clone());
            } else {
                dropped = true;
            }
            continue;
        }
        crossed = true;
        // A face with many corners may cross the plane more than once; its triangles do not.
        let pieces: Vec<Face> = if face.at.len() > 4 {
            let color = |v: usize| mesh.colors.get(v).copied().unwrap_or([1.0; 3]);
            let triangles = mesh.face_triangles(&mesh.faces[source]);
            triangles.filter_map(|t| Face::new(t.map(|v| (joined.place[v], color(v))))).collect()
        } else {
            vec![face.clone()]
        };
        for piece in pieces {
            let (mut before, mut behind) = (Vec::new(), Vec::new());
            for i in 0..piece.at.len() {
                let j = (i + 1) % piece.at.len();
                let (a, b) = (piece.at[i], piece.at[j]);
                let (ha, hb) = (heights[a], heights[b]);
                if ha >= -near {
                    before.push((a, piece.colors[i]));
                }
                if ha <= near {
                    behind.push((a, piece.colors[i]));
                }
                if (ha > near && hb < -near) || (ha < -near && hb > near) {
                    let t = ha / (ha - hb);
                    // Worked out the same way round for both faces beside the edge.
                    let at = *on_edge.entry(either_way((a, b))).or_insert_with(|| {
                        let (a, b) = either_way((a, b));
                        points.push(points[a].lerp(points[b], heights[a] / (heights[a] - heights[b])));
                        points.len() - 1
                    });
                    let color = mix(piece.colors[i], piece.colors[j], t);
                    before.push((at, color));
                    behind.push((at, color));
                }
            }
            for (part, keeps) in [(before, keeps_front), (behind, keeps_back)] {
                if let Some(part) = Face::new(part) {
                    if keeps { kept.push(part) } else { dropped = true }
                }
            }
        }
    }
    if kept.is_empty() {
        return Err("The plane does not cut the part, and everything on that side would be taken away".into());
    }
    if !crossed && !dropped {
        return Err("The plane does not cut the part; plane_point and plane_normal are in its local space".into());
    }

    let mut open = false;
    if clear_inner || clear_outer {
        let edges: HashSet<Edge> = kept.iter().flat_map(|f| sides(&f.at)).collect();
        let in_plane = |v: usize| height(points[v]).abs() <= near * 4.0;
        let mut rim: Vec<Edge> = edges
            .iter()
            .filter(|&&(a, b)| !edges.contains(&(b, a)) && in_plane(a) && in_plane(b))
            .map(|&(a, b)| (b, a))
            .collect();
        rim.sort_unstable();
        if close && !rim.is_empty() {
            let drawn = flat(if clear_outer { normal } else { -normal });
            let (outline, loose) = rings(&rim);
            let triangles = fill(&outline, |v| drawn(points[v] - point));
            open = loose || triangles.is_none();
            // One colour for the cut: what its border has on average.
            let on_rim: HashSet<usize> = rim.iter().map(|edge| edge.0).collect();
            let corners = kept.iter().flat_map(|f| f.at.iter().zip(&f.colors));
            let colors: Vec<Vec3> = corners.filter(|(v, _)| on_rim.contains(v)).map(|(_, &c)| c.into()).collect();
            let color = (colors.iter().sum::<Vec3>() / colors.len().max(1) as f32).to_array();
            let caps = triangles.into_iter().flatten().filter_map(|t| Face::new(t.map(|v| (v, color))));
            kept.extend(caps.collect::<Vec<_>>());
        }
    }
    let cut = Cut { faces_before: mesh.faces.len(), faces: kept.len(), open };
    Joined::write(mesh, &points, kept);
    Ok(cut)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::curves::sample_2d_shape;
    use crate::modeling::{append, signed_volume, transformed};
    use crate::modeling_ops::{check_mesh, extrude_profile, extrude_with_holes, paint_faces};
    use glam::Mat4;
    use serde_json::{Value, json};

    fn shape(spec: Value) -> Vec<Vec2> {
        sample_2d_shape(&spec).unwrap()
    }

    fn solid(mesh: &Mesh, what: &str) -> f32 {
        let r = check_mesh(mesh);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "{what}: {r:?}");
        r.signed_volume
    }

    fn close(a: f32, b: f32, what: &str) {
        assert!((a - b).abs() < 1e-3 * b.abs().max(1.0), "{what}: {a} instead of {b}");
    }

    fn l_shape(size: f32) -> Mesh {
        let l = [[0., 0.], [3., 0.], [3., 1.], [1., 1.], [1., 3.], [0., 3.]].map(|[x, y]| Vec2::new(x, y) * size);
        extrude_profile(&l, size, 1.0, 0.0, 1, true, [1.0; 3]).unwrap()
    }

    /// A box without its lid.
    fn open_box(size: Vec3) -> Mesh {
        let mut mesh = transformed(&Mesh::cube(1.0), Mat4::from_scale(size));
        let lid = (0..mesh.faces.len()).find(|&f| mesh.face_normal(f).y > 0.9).unwrap();
        mesh.faces.remove(lid);
        mesh
    }

    #[test]
    fn bevelled_solids_stay_closed() {
        let gear = shape(json!({"type": "gear", "teeth": 10, "outer_radius": 1.0, "inner_radius": 0.75}));
        let hole = shape(json!({"type": "circle", "radius": 0.3}));
        let gear = extrude_with_holes(&gear, &[hole], 0.4, 1.0, 0.0, 1, true, 0.0, 1, [1.0; 3]).unwrap();
        for (what, part, width, edges) in [
            ("cube", Mesh::cube(2.0), 0.15, 12),
            ("small cube", Mesh::cube(0.01), 0.001, 12),
            ("cylinder", Mesh::cylinder(1.0, 2.0, 16), 0.08, 32),
            ("L", l_shape(1.0), 0.1, 18),
            ("gear", gear, 0.02, 10 * 4 * 2 + 10 * 4 + 48),
        ] {
            let before = signed_volume(&part);
            let mut last = 0.0;
            for segments in 1..=4 {
                let mut part = part.clone();
                let done = bevel_edges(&mut part, width, segments, 25.0, false).unwrap();
                assert_eq!(done, edges, "{what}");
                let after = solid(&part, &format!("{what} with {segments}"));
                // Rounder bevels take less away.
                assert!(after < before && after > before * 0.85 && after > last, "{what}: {before} {after} {last}");
                last = after;
            }
        }
    }

    #[test]
    fn a_bevel_has_the_same_width_everywhere() {
        // The top of an L is filled with triangles, which must not show in the bevel.
        let mut part = l_shape(1.0);
        bevel_edges(&mut part, 0.1, 1, 30.0, false).unwrap();
        let l = [[0., 0.], [3., 0.], [3., 1.], [1., 1.], [1., 3.], [0., 3.]].map(Vec2::from);
        let border = |p: Vec2| {
            let away = |i: usize| {
                let (a, b) = (l[i], l[(i + 1) % 6]);
                p.distance(a.lerp(b, ((p - a).dot(b - a) / (b - a).length_squared()).clamp(0.0, 1.0)))
            };
            (0..6).map(away).fold(f32::MAX, f32::min)
        };
        let top: Vec<Vec2> = part.positions.iter().filter(|p| p.y > 0.9999).map(|p| Vec2::new(p.x, p.z)).collect();
        assert!(top.len() >= 6);
        // At the inner corner the bevel runs around the corner point, at its full width.
        assert!(top.iter().all(|&p| border(p) > 0.0999 && border(p) < 0.1415), "{top:?}");
    }

    #[test]
    fn a_round_edge_is_an_arc() {
        let mut part = Mesh::cube(2.0);
        bevel_edges(&mut part, 0.5, 4, 30.0, false).unwrap();
        for p in part.positions.iter() {
            // Every point of the rounding is half a metre from the box inside.
            let inside = p.clamp(Vec3::splat(-0.5), Vec3::splat(0.5));
            assert!((p.distance(inside) - 0.5).abs() < 0.03, "{p}");
        }
    }

    #[test]
    fn only_the_edges_of_selected_faces_are_bevelled() {
        let mut part = Mesh::cube(2.0);
        let top = (0..6).find(|&f| part.face_normal(f).y > 0.9).unwrap();
        part.selected_faces.insert(top);
        assert_eq!(bevel_edges(&mut part, 0.2, 2, 30.0, true).unwrap(), 4);
        solid(&part, "rounded top");
        assert!(part.positions.iter().filter(|p| p.y < -0.99).all(|p| p.x.abs() > 0.99 && p.z.abs() > 0.99));
    }

    #[test]
    fn open_surfaces_are_bevelled_up_to_their_rim() {
        let mut part = open_box(Vec3::splat(2.0));
        assert_eq!(bevel_edges(&mut part, 0.2, 1, 30.0, false).unwrap(), 8);
        let report = check_mesh(&part);
        // Only the rim is open: four sides and four bevels.
        assert_eq!((report.boundary_edges, report.inconsistent_edges), (8, 0));
        assert!(part.positions.iter().all(|p| p.y < 1.0001));
    }

    #[test]
    fn bevels_that_cannot_be_made_are_refused() {
        for (mut part, width, angle, wanted) in [
            (Mesh::cube(2.0), 1.2, 30.0, "up to 0.9"),
            // The arm of the L is one metre wide, its edges are longer.
            (l_shape(1.0), 0.6, 30.0, "up to 0.49"),
            (Mesh::cube(2.0), 0.1, 100.0, "nothing to bevel"),
            (Mesh::cube(2.0), -0.1, 30.0, "must be positive"),
        ] {
            let before = part.faces.len();
            let said = bevel_edges(&mut part, width, 2, angle, false).unwrap_err();
            assert!(said.contains(wanted), "{said}");
            assert_eq!(part.faces.len(), before);
        }
    }

    #[test]
    fn walls_have_the_same_thickness_at_corners() {
        for (offset, outer, inner) in [(-1.0, [2.0, 1.0, 3.0], [1.8, 0.9, 2.8]), (1.0, [2.2, 1.1, 3.2], [2.0, 1.0, 3.0])] {
            let mut part = open_box(Vec3::new(2.0, 1.0, 3.0));
            assert_eq!(solidify(&mut part, 0.1, offset, false).unwrap(), 4);
            let volume = |[x, y, z]: [f32; 3]| x * y * z;
            close(solid(&part, "box"), volume(outer) - volume(inner), "box");
        }
        let mut plate = Mesh::plane(2.0, 3);
        solidify(&mut plate, 0.2, 0.0, false).unwrap();
        close(solid(&plate, "plate"), 0.8, "plate");
        // A ball has no corners: its walls are as thick as asked.
        let mut ball = Mesh::sphere(1.0, 24, 48);
        solidify(&mut ball, 0.1, -1.0, false).unwrap();
        let shell = 4.0 / 3.0 * std::f32::consts::PI * (1.0 - 0.9f32.powi(3));
        assert!((solid(&ball, "ball") / shell - 1.0).abs() < 0.03);
    }

    #[test]
    fn cuts_are_closed() {
        let mut cube = Mesh::cube(2.0);
        bisect(&mut cube, Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0), false, true, true).unwrap();
        close(solid(&cube, "half a cube"), 4.0, "half a cube");

        // Two pipes inside each other, cut across and along.
        let pipe = |outer: f32, inner: f32| {
            let circle = |r: f32| shape(json!({"type": "circle", "radius": r}));
            extrude_with_holes(&circle(outer), &[circle(inner)], 2.0, 1.0, 0.0, 1, true, 0.0, 1, [1.0; 3]).unwrap()
        };
        let mut pipes = pipe(1.0, 0.8);
        append(&mut pipes, &pipe(0.5, 0.3));
        let whole = signed_volume(&pipes);
        for normal in [Vec3::Y, Vec3::X, Vec3::new(0.3, 1.0, 0.2)] {
            let mut parts = 0.0;
            for front in [true, false] {
                let mut half = pipes.clone();
                let cut = bisect(&mut half, Vec3::new(0.0, 1.0, 0.0), normal, front, !front, true).unwrap();
                assert!(!cut.open);
                parts += solid(&half, &format!("pipes along {normal}"));
            }
            close(parts, whole, "both halves");
        }

        // Along faces that are there already, and through a part of 1 cm.
        let mut low = Mesh::cube(2.0);
        bisect(&mut low, Vec3::ZERO, Vec3::Y, false, false, false).unwrap();
        bisect(&mut low, Vec3::ZERO, Vec3::Y, false, true, true).unwrap();
        close(solid(&low, "cut twice"), 4.0, "cut twice");
        let mut small = Mesh::cylinder(0.005, 0.01, 12);
        let whole = signed_volume(&small);
        bisect(&mut small, Vec3::ZERO, Vec3::Y, true, false, true).unwrap();
        assert!((solid(&small, "small") / whole - 0.5).abs() < 1e-3);
    }

    #[test]
    fn cuts_that_miss_are_refused() {
        for (below, clear_inner, clear_outer, wanted) in [
            (-5.0, false, true, "everything on that side"),
            (5.0, false, true, "does not cut"),
            (5.0, false, false, "does not cut"),
            (0.0, true, true, "leave nothing"),
        ] {
            let mut part = Mesh::cube(2.0);
            let said = bisect(&mut part, Vec3::Y * below, Vec3::Y, clear_inner, clear_outer, true).unwrap_err();
            assert!(said.contains(wanted), "{said}");
            assert_eq!(part.faces.len(), 6);
        }
        let mut sheet = Mesh::plane(2.0, 2);
        assert!(!bisect(&mut sheet, Vec3::ZERO, Vec3::X, false, true, false).unwrap().open);
        let mut bowl = open_box(Vec3::ONE);
        assert!(bisect(&mut bowl, Vec3::ZERO, Vec3::X, false, true, true).unwrap().open);
    }

    #[test]
    fn painted_faces_keep_crisp_borders() {
        let (red, white) = ([1.0, 0.0, 0.0], [1.0; 3]);
        let painted = || {
            let mut part = Mesh::cube(2.0);
            part.colors = vec![white; part.positions.len()].into();
            let top = (0..6).find(|&f| part.face_normal(f).y > 0.9).unwrap();
            paint_faces(&mut part, &[top].into(), red, 1.0);
            part
        };
        type Edit = fn(&mut Mesh);
        let edits: [(&str, Edit); 3] = [
            ("bevel", |m| assert!(bevel_edges(m, 0.1, 1, 30.0, false).is_ok())),
            ("walls", |m| assert!(solidify(m, 0.1, -1.0, false).is_ok())),
            ("cut", |m| assert!(bisect(m, Vec3::ZERO, Vec3::X, false, true, false).is_ok())),
        ];
        for (what, edit) in edits {
            let mut part = painted();
            edit(&mut part);
            for (i, face) in part.faces.iter().enumerate() {
                let n = part.face_normal(i);
                let wanted = match n.y {
                    y if y.abs() > 0.99 && (part.face_center(i).y - 1.0).abs() < 1e-3 => red,
                    y if y.abs() < 0.01 => white,
                    _ => continue,
                };
                assert!(face.iter().all(|&v| part.colors[v] == wanted), "{what}: face {i} towards {n}");
            }
        }
    }
}
