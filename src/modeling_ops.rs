//! Modelling operations exposed to agents beyond the basic kernel: profile extrusion, lofting,
//! bridging, hole filling, welding, deformers, subdivision smoothing, decimation, scattering,
//! per-face painting and mesh health checks.
use crate::mesh::Mesh;
use glam::{Mat4, Quat, Vec2, Vec3};
use std::collections::{HashMap, HashSet};

fn finish(mut mesh: Mesh, color: [f32; 3]) -> Mesh {
    mesh.colors = vec![color; mesh.positions.len()].into();
    mesh.recalculate_normals();
    mesh.bump_version();
    mesh
}

fn flip_faces(mesh: &mut Mesh) {
    for f in &mut mesh.faces {
        f.reverse();
    }
}

/// Make a closed solid face outward.
fn orient_outward(mesh: &mut Mesh) {
    if crate::modeling::signed_volume(mesh) < 0.0 {
        flip_faces(mesh);
    }
}

fn ensure_colors(mesh: &mut Mesh) {
    if mesh.colors.len() != mesh.positions.len() {
        mesh.colors.resize(mesh.positions.len(), [1.0; 3]);
    }
}

// ---------------------------------------------------------------------------
// Polygon triangulation (ear clipping)
// ---------------------------------------------------------------------------

pub fn polygon_area(points: &[Vec2]) -> f32 {
    let n = points.len();
    (0..n)
        .map(|i| points[i].perp_dot(points[(i + 1) % n]))
        .sum::<f32>()
        * 0.5
}

/// Triangulate a simple polygon (convex or concave). Triangles keep the polygon's winding.
pub fn triangulate_polygon(points: &[Vec2]) -> Vec<[usize; 3]> {
    let n = points.len();
    if n < 3 {
        return Vec::new();
    }
    let ccw = polygon_area(points) >= 0.0;
    let mut idx: Vec<usize> = if ccw { (0..n).collect() } else { (0..n).rev().collect() };
    let mut tris = Vec::with_capacity(n - 2);
    let mut guard = 0;
    while idx.len() > 3 && guard < n * n {
        guard += 1;
        let m = idx.len();
        let mut clipped = false;
        for i in 0..m {
            let (a, b, c) = (idx[(i + m - 1) % m], idx[i], idx[(i + 1) % m]);
            let (pa, pb, pc) = (points[a], points[b], points[c]);
            if (pb - pa).perp_dot(pc - pb) <= 1e-12 {
                continue; // reflex or degenerate corner
            }
            let inside = idx.iter().any(|&k| {
                if k == a || k == b || k == c {
                    return false;
                }
                let p = points[k];
                if (p - pa).length_squared() < 1e-12
                    || (p - pb).length_squared() < 1e-12
                    || (p - pc).length_squared() < 1e-12
                {
                    return false;
                }
                (pb - pa).perp_dot(p - pa) >= 0.0
                    && (pc - pb).perp_dot(p - pb) >= 0.0
                    && (pa - pc).perp_dot(p - pc) >= 0.0
            });
            if !inside {
                tris.push([a, b, c]);
                idx.remove(i);
                clipped = true;
                break;
            }
        }
        if !clipped {
            // Degenerate input: fall back to a fan so the cap is still closed.
            break;
        }
    }
    for i in 1..idx.len() - 1 {
        tris.push([idx[0], idx[i], idx[i + 1]]);
    }
    if !ccw {
        for t in &mut tris {
            t.swap(1, 2);
        }
    }
    tris
}

/// Whether `p` is inside a closed ring.
pub fn inside_ring(p: Vec2, ring: &[Vec2]) -> bool {
    let crosses = |i: usize| {
        let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
        (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x
    };
    (0..ring.len()).filter(|&i| crosses(i)).count() % 2 == 1
}

/// Whether sides of these rings cross each other or themselves.
pub fn rings_cross(rings: &[Vec<Vec2>]) -> bool {
    let side = |ring: usize, i: usize| (rings[ring][i], rings[ring][(i + 1) % rings[ring].len()]);
    let all: Vec<(Vec2, Vec2)> = (0..rings.len()).flat_map(|r| (0..rings[r].len()).map(move |i| (r, i))).map(|(r, i)| side(r, i)).collect();
    let cross = |&(a, b): &(Vec2, Vec2), &(c, d): &(Vec2, Vec2)| {
        let apart = a.max(b).cmplt(c.min(d)).any() || c.max(d).cmplt(a.min(b)).any();
        !apart
            && (b - a).perp_dot(c - a) * (b - a).perp_dot(d - a) < 0.0
            && (d - c).perp_dot(a - c) * (d - c).perp_dot(b - c) < 0.0
    };
    all.iter().enumerate().any(|(i, one)| all[i + 1..].iter().any(|other| cross(one, other)))
}

/// Refuses holes that are not inside `outer`, or that touch it or each other.
fn check_holes(outer: &[Vec2], holes: &[Vec<Vec2>]) -> Result<(), String> {
    let (low, high) = outer.iter().fold((outer[0], outer[0]), |(low, high), &p| (low.min(p), high.max(p)));
    let touching = (high - low).max_element() * 1e-5;
    let near = |p: Vec2, ring: &[Vec2]| {
        (0..ring.len()).any(|i| {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            let t = ((p - a).dot(b - a) / (b - a).length_squared().max(1e-20)).clamp(0.0, 1.0);
            p.distance(a.lerp(b, t)) < touching
        })
    };
    let meet = |a: &[Vec2], b: &[Vec2]| {
        a.iter().any(|&p| near(p, b)) || b.iter().any(|&p| near(p, a)) || rings_cross(&[a.to_vec(), b.to_vec()])
    };
    for (i, hole) in holes.iter().enumerate() {
        if meet(hole, outer) {
            return Err(format!("Hole {} touches the edge of the outline; draw an opening at the edge as part of the outline", i + 1));
        }
        if !inside_ring(hole[0], outer) {
            return Err(format!("Hole {} is outside the outline", i + 1));
        }
        for (k, other) in holes[..i].iter().enumerate() {
            if meet(hole, other) || inside_ring(hole[0], other) || inside_ring(other[0], hole) {
                return Err(format!("Holes {} and {} overlap", k + 1, i + 1));
            }
        }
    }
    Ok(())
}

/// Triangulates a polygon with holes, in any winding. The numbers in the triangles count through
/// the outer ring and then through each hole; the triangles run counter-clockwise.
pub fn triangulate_polygon_with_holes(outer: &[Vec2], holes: &[Vec<Vec2>]) -> Result<Vec<[usize; 3]>, String> {
    let points: Vec<Vec2> = outer.iter().chain(holes.iter().flatten()).copied().collect();
    // The outer ring counter-clockwise, holes clockwise.
    let ring = |first: usize, points: &[Vec2], ccw: bool| -> Vec<usize> {
        let ring = first..first + points.len();
        if (polygon_area(points) >= 0.0) == ccw { ring.collect() } else { ring.rev().collect() }
    };
    let mut around = ring(0, outer, true);
    let mut first = outer.len();
    let mut cuts: Vec<Vec<usize>> = Vec::new();
    for hole in holes {
        let mut hole_ring = ring(first, hole, false);
        // Starts at its rightmost point.
        let right = (0..hole_ring.len()).max_by(|&a, &b| points[hole_ring[a]].x.total_cmp(&points[hole_ring[b]].x));
        hole_ring.rotate_left(right.ok_or("A hole has no points")?);
        cuts.push(hole_ring);
        first += hole.len();
    }
    // From right to left, so that the way to the outer ring only crosses holes already joined to it.
    cuts.sort_by(|a, b| points[b[0]].x.total_cmp(&points[a[0]].x));
    for hole in cuts {
        let at = bridge_to(&points, &around, points[hole[0]]).ok_or("A hole is not inside the outline")?;
        let back = [hole[0], around[at]];
        around.splice(at + 1..at + 1, hole.iter().copied().chain(back));
    }
    let outline: Vec<Vec2> = around.iter().map(|&v| points[v]).collect();
    Ok(triangulate_polygon(&outline).into_iter().map(|t| t.map(|i| around[i])).filter(|[a, b, c]| a != b && b != c && c != a).collect())
}

/// Where in the ring `around` (counter-clockwise) a straight line from `m`, a point inside it, can go
/// without crossing it.
fn bridge_to(points: &[Vec2], around: &[usize], m: Vec2) -> Option<usize> {
    let n = around.len();
    let at = |i: usize| points[around[i % n]];
    // The first side to the right of the point.
    let mut hit: Option<(f32, usize)> = None;
    for i in 0..n {
        let (a, b) = (at(i), at(i + 1));
        // The inside is on the left, so the side goes up.
        if a.y <= m.y && b.y > m.y {
            let x = a.x + (m.y - a.y) / (b.y - a.y) * (b.x - a.x);
            if x >= m.x && hit.is_none_or(|(nearest, _)| x < nearest) {
                hit = Some((x, i));
            }
        }
    }
    let (x, side) = hit?;
    let seen = Vec2::new(x, m.y);
    // The corner belongs to the ring more than once after a bridge; only one of them looks at `m`.
    let looks_at = |i: usize| {
        let (before, here, next) = (at(i + n - 1), at(i), at(i + 1));
        let (left_of_in, left_of_out) = ((here - before).perp_dot(m - here) >= 0.0, (next - here).perp_dot(m - here) >= 0.0);
        if (here - before).perp_dot(next - here) >= 0.0 { left_of_in && left_of_out } else { left_of_in || left_of_out }
    };
    let end = if at(side).x > at(side + 1).x { side } else { (side + 1) % n };
    let corner = at(end);
    // A corner of the ring inside this triangle is in the way; the one at the flattest angle is free.
    let (a, b, c) = if corner.y < m.y { (m, corner, seen) } else { (m, seen, corner) };
    let between = |p: Vec2| (b - a).perp_dot(p - a) >= 0.0 && (c - b).perp_dot(p - b) >= 0.0 && (a - c).perp_dot(p - c) >= 0.0;
    let slope = |i: usize| (at(i).y - m.y).abs() / (at(i).x - m.x).max(1e-12);
    let in_the_way = (0..n).filter(|&i| at(i) != corner && at(i).x > m.x && between(at(i)) && looks_at(i));
    let nearest = |&i: &usize, &k: &usize| {
        slope(i).total_cmp(&slope(k)).then(at(i).distance_squared(m).total_cmp(&at(k).distance_squared(m)))
    };
    in_the_way.min_by(nearest).or_else(|| (0..n).find(|&i| at(i) == corner && looks_at(i))).or(Some(end))
}

/// A closed ring moved inwards by `dist`, or outwards where it runs clockwise (the edge of a hole).
fn inset_ring(ring: &[Vec2], dist: f32) -> Vec<Vec2> {
    let n = ring.len();
    let side = |i: usize| (ring[(i + 1) % n] - ring[i % n]).normalize_or_zero().perp();
    let corner = |i: usize| {
        let (a, b) = (side(i + n - 1), side(i));
        // Mitred; the point of a spike is cut short.
        ring[i] + (a + b) / (1.0 + a.dot(b)).max(0.25) * dist
    };
    (0..n).map(corner).collect()
}

// ---------------------------------------------------------------------------
// Generators
// ---------------------------------------------------------------------------

/// Extrude a 2D outline (`[x, z]` points on the ground plane) upward along Y by `height`.
/// `top_scale` tapers the top about the outline's centroid; `twist_deg` rotates it.
#[cfg(test)]
pub fn extrude_profile(
    profile: &[Vec2],
    height: f32,
    top_scale: f32,
    twist_deg: f32,
    segments: usize,
    cap: bool,
    color: [f32; 3],
) -> Result<Mesh, String> {
    extrude_with_holes(profile, &[], height, top_scale, twist_deg, segments, cap, 0.0, 1, color)
}

/// `extrude_profile` with `holes` cut through, and the edges at the top and bottom bevelled by
/// `bevel`, flat with one of `bevel_segments` and round with more.
#[allow(clippy::too_many_arguments)]
pub fn extrude_with_holes(
    profile: &[Vec2],
    holes: &[Vec<Vec2>],
    height: f32,
    top_scale: f32,
    twist_deg: f32,
    segments: usize,
    cap: bool,
    bevel: f32,
    bevel_segments: usize,
    color: [f32; 3],
) -> Result<Mesh, String> {
    if !height.is_finite() || height.abs() < 1e-6 {
        return Err("height must be finite and not zero".into());
    }
    // The outline runs counter-clockwise and holes clockwise, so that the solid is on the left.
    let ring = |points: &[Vec2], what: &str, ccw: bool| {
        let mut ring = points.to_vec();
        if ring.len() >= 2 && ring[0].distance(ring[ring.len() - 1]) < 1e-6 {
            ring.pop();
        }
        if ring.len() < 3 {
            return Err(format!("{what} needs at least 3 [x, z] points"));
        }
        if ring.iter().any(|p| !p.is_finite()) {
            return Err(format!("The points of {what} must be finite"));
        }
        let area = polygon_area(&ring);
        if area.abs() < 1e-9 {
            return Err(format!("{what} has no area"));
        }
        if (area > 0.0) != ccw {
            ring.reverse();
        }
        Ok(ring)
    };
    let mut rings = vec![ring(profile, "profile", true)?];
    for (i, hole) in holes.iter().enumerate() {
        rings.push(ring(hole, &format!("Hole {}", i + 1), false)?);
    }
    check_holes(&rings[0], &rings[1..])?;
    if !(bevel.is_finite() && bevel >= 0.0) {
        return Err("bevel_size must be 0 or more".into());
    }
    if bevel > 0.0 && !cap {
        return Err("bevel_size rounds the edges of the caps, so it needs cap: true".into());
    }
    let fits = |bevel: f32| {
        let inset: Vec<Vec<Vec2>> = rings.iter().map(|ring| inset_ring(ring, bevel)).collect();
        let side = |ring: &[Vec2], i: usize| ring[(i + 1) % ring.len()] - ring[i];
        let turned = |(was, now): (&Vec<Vec2>, &Vec<Vec2>)| (0..was.len()).any(|i| side(was, i).dot(side(now, i)) <= 0.0);
        // Some of the height is left for the walls.
        bevel * 2.0 < height.abs() * 0.999 && !rings.iter().zip(&inset).any(turned)
            && !rings_cross(&inset[..1])
            && check_holes(&inset[0], &inset[1..]).is_ok()
    };
    if bevel > 0.0 && !fits(bevel) {
        if rings_cross(&rings[..1]) {
            return Err("The profile crosses itself, so its edges cannot be bevelled".into());
        }
        let most = crate::modeling::widest_that_fits(bevel, fits);
        return Err(format!("A bevel_size of {bevel} is too large for this profile and height; up to {most} fits here"));
    }

    // The cross-sections from bottom to top: how far up they are (0 to 1) and how far inwards.
    let segments = segments.clamp(if twist_deg.abs() > 1e-3 { 2 } else { 1 }, 256);
    let share = bevel / height.abs();
    let mut slices: Vec<(f32, f32)> =
        (0..=segments).map(|s| (share + (1.0 - 2.0 * share) * s as f32 / segments as f32, 0.0)).collect();
    if bevel > 0.0 {
        let steps = bevel_segments.clamp(1, 8);
        let curve = (1..=steps).map(|s| (std::f32::consts::FRAC_PI_2 * s as f32 / steps as f32).sin_cos());
        for (sin, cos) in curve {
            slices.push((1.0 - share + share * sin, bevel * (1.0 - cos)));
            slices.insert(0, (share - share * sin, bevel * (1.0 - cos)));
        }
    }

    let centroid = rings[0].iter().copied().sum::<Vec2>() / rings[0].len() as f32;
    let per_slice: usize = rings.iter().map(Vec::len).sum();
    let mut positions = Vec::with_capacity(per_slice * slices.len());
    for &(t, inwards) in &slices {
        let scale = 1.0 + (top_scale - 1.0) * t;
        let (sin, cos) = (twist_deg.to_radians() * t).sin_cos();
        for p in rings.iter().flat_map(|ring| if inwards > 0.0 { inset_ring(ring, inwards) } else { ring.clone() }) {
            let d = (p - centroid) * scale;
            let r = Vec2::new(d.x * cos - d.y * sin, d.x * sin + d.y * cos) + centroid;
            positions.push(Vec3::new(r.x, height * t, r.y));
        }
    }
    let mut faces = Vec::new();
    for s in 0..slices.len() - 1 {
        let mut first = s * per_slice;
        for n in rings.iter().map(Vec::len) {
            for i in 0..n {
                let (a, b) = (first + i, first + (i + 1) % n);
                faces.push(vec![a, b, b + per_slice, a + per_slice]);
            }
            first += n;
        }
    }
    if cap {
        let inset: Vec<Vec<Vec2>> = rings.iter().map(|ring| inset_ring(ring, bevel)).collect();
        let top = (slices.len() - 1) * per_slice;
        for t in triangulate_polygon_with_holes(&inset[0], &inset[1..])? {
            // Opposite to the side walls along every shared edge.
            faces.push(vec![t[0], t[2], t[1]]);
            faces.push(t.map(|v| top + v).to_vec());
        }
    }
    let mut mesh = Mesh::new(positions, faces);
    if cap {
        orient_outward(&mut mesh);
    } else if height > 0.0 {
        flip_faces(&mut mesh);
    }
    if top_scale.abs() < 1e-6 {
        // It ends in a point, where the cap and one side of every face are empty.
        weld(&mut mesh, 1e-6);
    }
    Ok(finish(mesh, color))
}

/// Skin a surface through a series of cross-sections, each a ring of the same number of points.
pub fn loft(
    sections: &[Vec<Vec3>],
    cap: bool,
    closed: bool,
    color: [f32; 3],
) -> Result<Mesh, String> {
    if sections.len() < 2 {
        return Err("loft needs at least 2 sections".into());
    }
    let n = sections[0].len();
    if n < 3 {
        return Err("each section needs at least 3 points".into());
    }
    if sections.iter().any(|s| s.len() != n) {
        return Err(format!(
            "every section must have the same number of points (the first has {n})"
        ));
    }
    if sections.iter().flatten().any(|p| !p.is_finite()) {
        return Err("section points must be finite [x, y, z] triples".into());
    }
    let count = sections.len();
    let positions: Vec<Vec3> = sections.iter().flatten().copied().collect();
    let mut faces = Vec::new();
    let spans = if closed { count } else { count - 1 };
    for s in 0..spans {
        let next = (s + 1) % count;
        for i in 0..n {
            let j = (i + 1) % n;
            faces.push(vec![s * n + i, s * n + j, next * n + j, next * n + i]);
        }
    }
    let mut mesh = Mesh::new(positions, faces);
    if cap && !closed {
        for (s, reverse) in [(0, true), (count - 1, false)] {
            let ring: Vec<usize> = (0..n).map(|i| s * n + i).collect();
            let centre = ring.iter().map(|&i| mesh.positions[i]).sum::<Vec3>() / n as f32;
            let c = mesh.positions.len();
            mesh.positions.push(centre);
            for i in 0..n {
                let (a, b) = (ring[i], ring[(i + 1) % n]);
                mesh.faces.push(if reverse { vec![c, b, a] } else { vec![c, a, b] });
            }
        }
    }
    if closed || cap {
        orient_outward(&mut mesh);
    }
    Ok(finish(mesh, color))
}

// ---------------------------------------------------------------------------
// Topology edits
// ---------------------------------------------------------------------------

/// Merge vertices closer than `tolerance` and drop faces that collapse. Returns vertices removed.
pub fn weld(mesh: &mut Mesh, tolerance: f32) -> usize {
    let tol = tolerance.max(1e-6);
    let key = |p: Vec3| {
        (
            (p.x / tol).round() as i64,
            (p.y / tol).round() as i64,
            (p.z / tol).round() as i64,
        )
    };
    ensure_colors(mesh);
    let before = mesh.positions.len();
    let mut map: HashMap<(i64, i64, i64), usize> = HashMap::new();
    let mut remap = vec![0usize; before];
    let mut positions = Vec::new();
    let mut color_sums: Vec<Vec3> = Vec::new();
    let mut counts: Vec<u32> = Vec::new();
    for (i, &p) in mesh.positions.iter().enumerate() {
        let id = *map.entry(key(p)).or_insert_with(|| {
            positions.push(p);
            color_sums.push(Vec3::ZERO);
            counts.push(0);
            positions.len() - 1
        });
        color_sums[id] += Vec3::from_array(mesh.colors[i]);
        counts[id] += 1;
        remap[i] = id;
    }
    let colors: Vec<[f32; 3]> = color_sums
        .into_iter()
        .zip(counts)
        .map(|(sum, n)| (sum / n as f32).to_array())
        .collect();
    let mut selected = HashSet::new();
    let mut faces = Vec::with_capacity(mesh.faces.len());
    for (fi, face) in mesh.faces.iter().enumerate() {
        let mut f: Vec<usize> = Vec::with_capacity(face.len());
        for &vi in face {
            let v = remap[vi];
            if f.last() != Some(&v) {
                f.push(v);
            }
        }
        if f.len() > 1 && f.first() == f.last() {
            f.pop();
        }
        if f.len() >= 3 {
            if mesh.selected_faces.contains(&fi) {
                selected.insert(faces.len());
            }
            faces.push(f);
        }
    }
    mesh.positions = positions.into();
    mesh.colors = colors.into();
    mesh.faces = faces.into();
    mesh.selected_faces = selected;
    mesh.selected_vertices.clear();
    mesh.selected_edges.clear();
    mesh.recalculate_normals();
    mesh.bump_version();
    before - mesh.positions.len()
}

/// Close open boundaries with new faces. Returns how many holes were filled.
pub fn fill_holes(mesh: &mut Mesh) -> usize {
    // Skip welding (which merges painted split corners) when the mesh already has no open edges.
    let grid = mesh.weld_grid(crate::mesh::CHECK_WELD);
    let mut pos_edges: HashMap<((i32, i32, i32), (i32, i32, i32)), usize> = HashMap::new();
    for face in &mesh.faces {
        for i in 0..face.len() {
            let (a, b) = (grid.place(mesh.positions[face[i]]), grid.place(mesh.positions[face[(i + 1) % face.len()]]));
            if a != b {
                *pos_edges.entry(if a <= b { (a, b) } else { (b, a) }).or_default() += 1;
            }
        }
    }
    if !pos_edges.values().any(|&c| c == 1) {
        return 0;
    }
    weld(mesh, 1e-5);
    let mut directed: HashSet<(usize, usize)> = HashSet::new();
    for face in &mesh.faces {
        for i in 0..face.len() {
            directed.insert((face[i], face[(i + 1) % face.len()]));
        }
    }
    // A boundary edge a->b has no partner b->a; the cap runs the other way round.
    let mut next: HashMap<usize, usize> = HashMap::new();
    for &(a, b) in &directed {
        if !directed.contains(&(b, a)) {
            next.insert(b, a);
        }
    }
    ensure_colors(mesh);
    let mut filled = 0;
    let mut visited: HashSet<usize> = HashSet::new();
    let mut starts: Vec<usize> = next.keys().copied().collect();
    starts.sort_unstable();
    for start in starts {
        if visited.contains(&start) {
            continue;
        }
        let mut ring = vec![start];
        visited.insert(start);
        let mut cur = start;
        let mut closed = false;
        while let Some(&n) = next.get(&cur) {
            if n == start {
                closed = true;
                break;
            }
            if !visited.insert(n) {
                break;
            }
            ring.push(n);
            cur = n;
        }
        if !closed || ring.len() < 3 {
            continue;
        }
        if ring.len() <= 4 {
            mesh.faces.push(ring);
        } else {
            let centre = ring.iter().map(|&i| mesh.positions[i]).sum::<Vec3>() / ring.len() as f32;
            let colour = mesh.colors[ring[0]];
            let c = mesh.positions.len();
            mesh.positions.push(centre);
            mesh.colors.push(colour);
            for i in 0..ring.len() {
                mesh.faces.push(vec![c, ring[i], ring[(i + 1) % ring.len()]]);
            }
        }
        filled += 1;
    }
    mesh.recalculate_normals();
    mesh.bump_version();
    filled
}

/// Replace two selected faces (same vertex count) with a tube of quads joining them.
pub fn bridge_selected(mesh: &mut Mesh) -> Result<usize, String> {
    let mut sel: Vec<usize> = mesh.selected_faces.iter().copied().collect();
    sel.sort_unstable();
    if sel.len() != 2 {
        return Err(format!(
            "bridge needs exactly 2 selected faces (got {}); select the two faces that should be joined",
            sel.len()
        ));
    }
    if sel[0] >= mesh.faces.len() || sel[1] >= mesh.faces.len() {
        return Err("selected face index is out of range".into());
    }
    let a = mesh.faces[sel[0]].clone();
    let b = mesh.faces[sel[1]].clone();
    if a.len() < 3 || b.len() < 3 {
        return Err("bridge needs two faces with at least 3 corners".into());
    }
    if a.len() != b.len() {
        return Err(format!(
            "bridge needs two faces with the same number of corners ({} vs {})",
            a.len(),
            b.len()
        ));
    }
    let grid = mesh.weld_grid(crate::mesh::CHECK_WELD);
    let a_pts: HashSet<_> = a.iter().map(|&vi| grid.place(mesh.positions[vi])).collect();
    if b.iter().any(|&vi| a_pts.contains(&grid.place(mesh.positions[vi]))) {
        return Err("cannot bridge faces that share a corner; select two separate faces".into());
    }
    let n = a.len();
    let b_rev: Vec<usize> = b.iter().rev().copied().collect();
    let cost = |k: usize| -> f32 {
        (0..n)
            .map(|i| mesh.positions[a[i]].distance(mesh.positions[b_rev[(i + k) % n]]))
            .sum()
    };
    let best = (0..n)
        .min_by(|&x, &y| cost(x).total_cmp(&cost(y)))
        .unwrap_or(0);
    // Remove the higher index first so the lower one stays valid.
    mesh.faces.remove(sel[1]);
    mesh.faces.remove(sel[0]);
    mesh.selected_faces.clear();
    for i in 0..n {
        let j = (i + 1) % n;
        mesh.faces.push(vec![a[i], a[j], b_rev[(j + best) % n], b_rev[(i + best) % n]]);
        mesh.selected_faces.insert(mesh.faces.len() - 1);
    }
    mesh.recalculate_normals();
    mesh.bump_version();
    Ok(n)
}

/// One or more rounds of Catmull-Clark subdivision: quads everywhere, rounded form.
pub fn subdivide_smooth(mesh: &mut Mesh, levels: usize) -> Result<(), String> {
    weld(mesh, 1e-5);
    for _ in 0..levels.clamp(1, 4) {
        if mesh.faces.len() > 400_000 {
            return Err("mesh is too dense to subdivide again".into());
        }
        catmull_clark_once(mesh);
    }
    mesh.selected_faces.clear();
    mesh.recalculate_normals();
    mesh.bump_version();
    Ok(())
}

fn catmull_clark_once(mesh: &mut Mesh) {
    ensure_colors(mesh);
    let vcount = mesh.positions.len();
    let col = |c: [f32; 3]| Vec3::from_array(c);
    let face_pts: Vec<(Vec3, Vec3)> = mesh
        .faces
        .iter()
        .map(|f| {
            let n = f.len() as f32;
            (
                f.iter().map(|&i| mesh.positions[i]).sum::<Vec3>() / n,
                f.iter().map(|&i| col(mesh.colors[i])).sum::<Vec3>() / n,
            )
        })
        .collect();
    let mut edge_faces: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut vert_faces: Vec<Vec<usize>> = vec![Vec::new(); vcount];
    for (fi, f) in mesh.faces.iter().enumerate() {
        for i in 0..f.len() {
            let (a, b) = (f[i], f[(i + 1) % f.len()]);
            edge_faces.entry(Mesh::canonical_edge(a, b)).or_default().push(fi);
            vert_faces[f[i]].push(fi);
        }
    }
    let mut positions = mesh.positions.clone();
    let mut colors: Vec<Vec3> = mesh.colors.iter().map(|&c| col(c)).collect();
    let face_base = positions.len();
    for (p, c) in &face_pts {
        positions.push(*p);
        colors.push(*c);
    }
    let mut edge_index: HashMap<(usize, usize), usize> = HashMap::new();
    let mut vert_edges: Vec<Vec<(usize, bool)>> = vec![Vec::new(); vcount]; // (other end, boundary)
    let mut keys: Vec<(usize, usize)> = edge_faces.keys().copied().collect();
    keys.sort_unstable();
    for key in keys {
        let adj = &edge_faces[&key];
        let (a, b) = key;
        let mid = (mesh.positions[a] + mesh.positions[b]) * 0.5;
        let boundary = adj.len() != 2;
        let p = if boundary {
            mid
        } else {
            (mesh.positions[a] + mesh.positions[b] + face_pts[adj[0]].0 + face_pts[adj[1]].0) * 0.25
        };
        edge_index.insert(key, positions.len());
        positions.push(p);
        colors.push((col(mesh.colors[a]) + col(mesh.colors[b])) * 0.5);
        vert_edges[a].push((b, boundary));
        vert_edges[b].push((a, boundary));
    }
    for v in 0..vcount {
        let edges = &vert_edges[v];
        if edges.is_empty() {
            continue;
        }
        let p = mesh.positions[v];
        let boundary: Vec<usize> = edges.iter().filter(|e| e.1).map(|e| e.0).collect();
        positions[v] = if boundary.len() >= 2 {
            p * 0.75 + (mesh.positions[boundary[0]] + mesh.positions[boundary[1]]) * 0.125
        } else {
            let n = edges.len() as f32;
            let f = vert_faces[v].iter().map(|&fi| face_pts[fi].0).sum::<Vec3>()
                / vert_faces[v].len().max(1) as f32;
            let r = edges
                .iter()
                .map(|e| (p + mesh.positions[e.0]) * 0.5)
                .sum::<Vec3>()
                / n;
            (f + r * 2.0 + p * (n - 3.0)) / n
        };
    }
    let mut faces = Vec::with_capacity(mesh.faces.iter().map(|f| f.len()).sum());
    for (fi, f) in mesh.faces.iter().enumerate() {
        let n = f.len();
        for i in 0..n {
            let (prev, cur, next) = (f[(i + n - 1) % n], f[i], f[(i + 1) % n]);
            faces.push(vec![
                cur,
                edge_index[&Mesh::canonical_edge(cur, next)],
                face_base + fi,
                edge_index[&Mesh::canonical_edge(prev, cur)],
            ]);
        }
    }
    mesh.positions = positions;
    mesh.colors = colors.into_iter().map(|c| c.to_array()).collect();
    mesh.faces = faces.into();
}

/// Reduce a part to about `target` triangles while keeping its shape and paint. A part that has no
/// more than that is left alone.
pub fn decimate(mesh: &mut Mesh, target: usize) -> crate::bake::Simplified {
    let triangles = mesh.faces.iter().map(|f| f.len().saturating_sub(2)).sum::<usize>();
    let target = target.max(4);
    if triangles <= target {
        return crate::bake::Simplified { mesh: mesh.clone(), triangles_before: triangles, triangles, faithful: 0 };
    }
    let result = crate::bake::simplify(mesh, target);
    *mesh = result.mesh.clone();
    result
}

/// Relax the selected faces' vertices toward their neighbours (whole mesh when nothing is selected).
pub fn smooth_vertices(mesh: &mut Mesh, strength: f32, iterations: usize) {
    let grid = mesh.weld_grid(crate::mesh::CHECK_WELD);
    let key = |p: Vec3| grid.place(p);
    let targets: HashSet<usize> = if mesh.selected_faces.is_empty() {
        (0..mesh.positions.len()).collect()
    } else {
        // Move split vertices that share a corner with the selection so hard/painted edges stay closed.
        let selected_keys: HashSet<(i32, i32, i32)> = mesh
            .selected_faces
            .iter()
            .filter_map(|&f| mesh.faces.get(f))
            .flatten()
            .map(|&v| key(mesh.positions[v]))
            .collect();
        (0..mesh.positions.len())
            .filter(|&v| selected_keys.contains(&key(mesh.positions[v])))
            .collect()
    };
    for _ in 0..iterations.clamp(1, 50) {
        // Neighbours by welded position, so split vertices move together.
        let mut neighbours: HashMap<(i32, i32, i32), (Vec3, f32)> = HashMap::new();
        for face in &mesh.faces {
            let n = face.len();
            for i in 0..n {
                let (a, b) = (mesh.positions[face[i]], mesh.positions[face[(i + 1) % n]]);
                let ea = neighbours.entry(key(a)).or_insert((Vec3::ZERO, 0.0));
                ea.0 += b;
                ea.1 += 1.0;
                let eb = neighbours.entry(key(b)).or_insert((Vec3::ZERO, 0.0));
                eb.0 += a;
                eb.1 += 1.0;
            }
        }
        let old = mesh.positions.clone();
        for &vi in &targets {
            if let Some((sum, count)) = neighbours.get(&key(old[vi])) {
                if *count > 0.0 {
                    mesh.positions[vi] = old[vi].lerp(*sum / *count, strength.clamp(0.0, 1.0));
                }
            }
        }
    }
    mesh.recalculate_normals();
    mesh.bump_version();
}

// ---------------------------------------------------------------------------
// Deterministic 3D noise (used by displace deformer and procedural scripting)
// ---------------------------------------------------------------------------

fn hash_u32(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7FEB_352D);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846C_A68B);
    x ^= x >> 16;
    x
}

fn value_noise_3d(p: Vec3, seed: u32) -> f32 {
    let i = p.floor();
    let f = p - i;
    let u = f * f * (Vec3::splat(3.0) - f * 2.0);
    let corner = |dx: i32, dy: i32, dz: i32| -> f32 {
        let h = hash_u32(
            ((i.x as i32).wrapping_add(dx) as u32).wrapping_mul(374_761_393)
                ^ ((i.y as i32).wrapping_add(dy) as u32).wrapping_mul(668_265_263)
                ^ ((i.z as i32).wrapping_add(dz) as u32).wrapping_mul(2_147_483_647)
                ^ seed.wrapping_mul(1_597_334_677),
        );
        (h as f32 / u32::MAX as f32) * 2.0 - 1.0
    };
    let lerp = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let c000 = corner(0, 0, 0);
    let c100 = corner(1, 0, 0);
    let c010 = corner(0, 1, 0);
    let c110 = corner(1, 1, 0);
    let c001 = corner(0, 0, 1);
    let c101 = corner(1, 0, 1);
    let c011 = corner(0, 1, 1);
    let c111 = corner(1, 1, 1);
    let x00 = lerp(c000, c100, u.x);
    let x10 = lerp(c010, c110, u.x);
    let x01 = lerp(c001, c101, u.x);
    let x11 = lerp(c011, c111, u.x);
    let y0 = lerp(x00, x10, u.y);
    let y1 = lerp(x01, x11, u.y);
    lerp(y0, y1, u.z)
}

/// Deterministic 3D fractal Brownian motion noise in roughly `[-1, 1]`.
pub fn fbm_noise_3d(p: Vec3, octaves: usize, seed: u64) -> f32 {
    let octs = octaves.clamp(1, 8);
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut freq = 1.0_f32;
    let mut norm = 0.0_f32;
    let base_seed = (seed ^ (seed >> 32)) as u32;
    for o in 0..octs {
        sum += value_noise_3d(p * freq, base_seed.wrapping_add(o as u32 * 97)) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

fn bernstein(n: usize, i: usize, t: f32) -> f32 {
    let mut comb = 1.0_f32;
    for k in 0..i {
        comb *= (n - k) as f32 / (k + 1) as f32;
    }
    comb * t.powi(i as i32) * (1.0 - t).powi((n - i) as i32)
}

// ---------------------------------------------------------------------------
// Deformers
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Deform {
    /// Curve the part along `axis` by a total angle, curling toward `toward`.
    Bend { angle_deg: f32, toward: usize },
    /// Rotate progressively around `axis` by a total angle.
    Twist { angle_deg: f32 },
    /// Scale the cross-section from 1 at the start of `axis` to `factor` at the end.
    Taper { factor: f32 },
    /// Displace vertices along welded normals using deterministic 3D fBm noise.
    Displace {
        amplitude: f32,
        frequency: f32,
        octaves: usize,
        seed: u64,
    },
    /// 3D Free-Form Deformation (Bernstein-Bezier cage) over the target bounding box.
    /// `res` is `[nx, ny, nz]` (each 2..=5) and `deltas` has `nx * ny * nz` entries indexed `i + nx * (j + ny * k)`.
    Lattice { res: [usize; 3], deltas: Vec<Vec3> },
}

/// Deform the selected faces' vertices (the whole mesh when nothing is selected) in local space.
pub fn deform(mesh: &mut Mesh, axis: usize, kind: Deform) -> Result<usize, String> {
    let targets: Vec<usize> = if mesh.selected_faces.is_empty() {
        (0..mesh.positions.len()).collect()
    } else {
        // Include coincident split corners so deforming part of a cube or painted mesh stays watertight.
        let grid = mesh.weld_grid(crate::mesh::CHECK_WELD);
        let selected_keys: HashSet<(i32, i32, i32)> = mesh
            .selected_faces
            .iter()
            .filter_map(|&f| mesh.faces.get(f))
            .flatten()
            .map(|&v| grid.place(mesh.positions[v]))
            .collect();
        (0..mesh.positions.len())
            .filter(|&v| selected_keys.contains(&grid.place(mesh.positions[v])))
            .collect()
    };
    if targets.is_empty() {
        return Err("nothing to deform".into());
    }
    let mut min = Vec3::splat(f32::MAX);
    let mut max = Vec3::splat(f32::MIN);
    for &i in &targets {
        min = min.min(mesh.positions[i]);
        max = max.max(mesh.positions[i]);
    }
    let is_axis_op = matches!(kind, Deform::Bend { .. } | Deform::Twist { .. } | Deform::Taper { .. });
    let length = max[axis] - min[axis];
    if is_axis_op && length < 1e-6 {
        return Err("the part has no extent along that axis".into());
    }
    let centre = (min + max) * 0.5;
    let (u, v) = ((axis + 1) % 3, (axis + 2) % 3);
    match kind {
        Deform::Twist { angle_deg } => {
            for &i in &targets {
                let p = mesh.positions[i];
                let t = (p[axis] - min[axis]) / length;
                let (sin, cos) = (angle_deg.to_radians() * t).sin_cos();
                let (du, dv) = (p[u] - centre[u], p[v] - centre[v]);
                let mut q = p;
                q[u] = centre[u] + du * cos - dv * sin;
                q[v] = centre[v] + du * sin + dv * cos;
                mesh.positions[i] = q;
            }
        }
        Deform::Taper { factor } => {
            for &i in &targets {
                let p = mesh.positions[i];
                let t = (p[axis] - min[axis]) / length;
                let s = 1.0 + (factor - 1.0) * t;
                let mut q = p;
                q[u] = centre[u] + (p[u] - centre[u]) * s;
                q[v] = centre[v] + (p[v] - centre[v]) * s;
                mesh.positions[i] = q;
            }
        }
        Deform::Bend { angle_deg, toward } => {
            if toward == axis || toward > 2 {
                return Err("bend 'toward' must be a different axis from 'axis'".into());
            }
            let angle = angle_deg.to_radians();
            if angle.abs() < 1e-4 {
                return Ok(0);
            }
            let radius = length / angle;
            for &i in &targets {
                let p = mesh.positions[i];
                let a = (p[axis] - min[axis]) / radius;
                let offset = radius - (p[toward] - centre[toward]);
                let mut q = p;
                q[axis] = min[axis] + offset * a.sin();
                q[toward] = centre[toward] + radius - offset * a.cos();
                mesh.positions[i] = q;
            }
        }
        Deform::Displace {
            amplitude,
            frequency,
            octaves,
            seed,
        } => {
            // Vertices in the same place move together, so that nothing tears.
            let grid = mesh.weld_grid(1e-5);
            let mut norm_map: HashMap<(i32, i32, i32), Vec3> = HashMap::new();
            for (fi, face) in mesh.faces.iter().enumerate() {
                let area = mesh.face_area_vector(fi);
                for &vi in face {
                    *norm_map.entry(grid.place(mesh.positions[vi])).or_default() += area;
                }
            }
            let old = mesh.positions.clone();
            for &i in &targets {
                let p = old[i];
                let dir = norm_map
                    .get(&grid.place(p))
                    .copied()
                    .unwrap_or(Vec3::Y)
                    .normalize_or(Vec3::Y);
                let n = fbm_noise_3d(p * frequency, octaves, seed);
                mesh.positions[i] = p + dir * (n * amplitude);
            }
        }
        Deform::Lattice { res, deltas } => {
            let [nx, ny, nz] = res;
            if !(2..=5).contains(&nx) || !(2..=5).contains(&ny) || !(2..=5).contains(&nz) {
                return Err("lattice resolution must be between 2 and 5 on each axis".into());
            }
            if deltas.len() != nx * ny * nz {
                return Err(format!(
                    "lattice expected {} offsets ({nx}x{ny}x{nz}), got {}",
                    nx * ny * nz,
                    deltas.len()
                ));
            }
            let extent = (max - min).max(Vec3::splat(1e-6));
            for &vi in &targets {
                let p = mesh.positions[vi];
                let uvw = ((p - min) / extent).clamp(Vec3::ZERO, Vec3::ONE);
                let bx: Vec<f32> = (0..nx).map(|i| bernstein(nx - 1, i, uvw.x)).collect();
                let by: Vec<f32> = (0..ny).map(|j| bernstein(ny - 1, j, uvw.y)).collect();
                let bz: Vec<f32> = (0..nz).map(|k| bernstein(nz - 1, k, uvw.z)).collect();
                let mut shift = Vec3::ZERO;
                for k in 0..nz {
                    for j in 0..ny {
                        let byz = by[j] * bz[k];
                        for i in 0..nx {
                            shift += deltas[i + nx * (j + ny * k)] * (bx[i] * byz);
                        }
                    }
                }
                mesh.positions[vi] = p + shift;
            }
        }
    }
    mesh.recalculate_normals();
    mesh.bump_version();
    Ok(targets.len())
}

// ---------------------------------------------------------------------------
// Scatter
// ---------------------------------------------------------------------------

/// Small deterministic generator so a seed always gives the same scatter.
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }
    pub fn next_f32(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 40) as f32) / ((1u64 << 24) as f32)
    }
    pub fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }
}

pub struct ScatterOptions {
    pub count: usize,
    pub seed: u64,
    pub align_to_normal: bool,
    pub random_yaw: bool,
    pub scale_min: f32,
    pub scale_max: f32,
    pub offset: f32,
    /// Skip faces whose world normal points below this Y value (e.g. 0.5 = only upward faces).
    pub min_normal_y: Option<f32>,
}

/// World-space transforms for copies spread over a surface, weighted by area.
/// `faces` limits the surface to those faces; empty means all of it.
pub fn scatter_transforms(
    surface: &Mesh,
    model: Mat4,
    faces: &HashSet<usize>,
    opts: &ScatterOptions,
) -> Vec<Mat4> {
    let normal_mat = model.inverse().transpose();
    let mut tris: Vec<([Vec3; 3], Vec3)> = Vec::new();
    let mut cumulative: Vec<f32> = Vec::new();
    let mut total = 0.0;
    for (fi, face) in surface.faces.iter().enumerate() {
        if face.len() < 3 || (!faces.is_empty() && !faces.contains(&fi)) {
            continue;
        }
        let face_n = normal_mat
            .transform_vector3(surface.face_normal(fi))
            .normalize_or_zero();
        for corners in surface.face_triangles(face) {
            let [p0, p1, p2] = corners.map(|c| model.transform_point3(surface.positions[face[c]]));
            let cross = (p1 - p0).cross(p2 - p0);
            let area = cross.length() * 0.5;
            if area > 1e-10 {
                let n = if face_n.length_squared() > 0.5 {
                    face_n
                } else {
                    cross.normalize_or(Vec3::Y)
                };
                if opts.min_normal_y.is_some_and(|m| n.y < m) {
                    continue;
                }
                total += area;
                cumulative.push(total);
                tris.push(([p0, p1, p2], n));
            }
        }
    }
    if tris.is_empty() {
        return Vec::new();
    }
    let mut rng = Rng::new(opts.seed);
    let mut out = Vec::with_capacity(opts.count);
    for _ in 0..opts.count {
        let pick = rng.next_f32() * total;
        let i = cumulative.partition_point(|&c| c < pick).min(tris.len() - 1);
        let ([a, b, c], n) = tris[i];
        let (mut u, mut v) = (rng.next_f32(), rng.next_f32());
        if u + v > 1.0 {
            u = 1.0 - u;
            v = 1.0 - v;
        }
        let point = a + (b - a) * u + (c - a) * v + n * opts.offset;
        let align = if opts.align_to_normal && n.length_squared() > 0.5 {
            Quat::from_rotation_arc(Vec3::Y, n)
        } else {
            Quat::IDENTITY
        };
        let yaw = if opts.random_yaw {
            Quat::from_rotation_y(rng.range(0.0, std::f32::consts::TAU))
        } else {
            Quat::IDENTITY
        };
        let scale = rng.range(opts.scale_min, opts.scale_max.max(opts.scale_min));
        out.push(Mat4::from_scale_rotation_translation(
            Vec3::splat(scale),
            align * yaw,
            point,
        ));
    }
    out
}

// ---------------------------------------------------------------------------
// Per-face colour
// ---------------------------------------------------------------------------

/// Give `faces` their own vertex colour. Vertices shared with other faces are split so the
/// colour boundary stays crisp. `vertex_color` is in vertex-colour space (it multiplies the
/// part's base colour when rendered). Returns the number of faces painted.
pub fn paint_faces(mesh: &mut Mesh, faces: &HashSet<usize>, vertex_color: [f32; 3], blend: f32) -> usize {
    ensure_colors(mesh);
    if mesh.normals.len() != mesh.positions.len() {
        mesh.recalculate_normals();
    }
    let mut used_outside: HashSet<usize> = HashSet::new();
    for (fi, face) in mesh.faces.iter().enumerate() {
        if !faces.contains(&fi) {
            used_outside.extend(face.iter().copied());
        }
    }
    let mut split: HashMap<usize, usize> = HashMap::new();
    let mut painted_verts: HashSet<usize> = HashSet::new();
    let mut painted = 0;
    let mut indices: Vec<usize> = faces.iter().copied().filter(|&f| f < mesh.faces.len()).collect();
    indices.sort_unstable();
    for fi in indices {
        painted += 1;
        for slot in 0..mesh.faces[fi].len() {
            let vi = mesh.faces[fi][slot];
            let target = if used_outside.contains(&vi) {
                *split.entry(vi).or_insert_with(|| {
                    let (p, n, c) = (mesh.positions[vi], mesh.normals[vi], mesh.colors[vi]);
                    mesh.positions.push(p);
                    mesh.normals.push(n);
                    mesh.colors.push(c);
                    mesh.positions.len() - 1
                })
            } else {
                vi
            };
            mesh.faces[fi][slot] = target;
            painted_verts.insert(target);
        }
    }
    let t = blend.clamp(0.0, 1.0);
    for vi in painted_verts {
        let old = Vec3::from_array(mesh.colors[vi]);
        mesh.colors[vi] = old.lerp(Vec3::from_array(vertex_color), t).to_array();
    }
    mesh.bump_version();
    painted
}

// ---------------------------------------------------------------------------
// Health checks
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone)]
pub struct MeshReport {
    pub boundary_edges: usize,
    pub non_manifold_edges: usize,
    pub degenerate_faces: usize,
    pub components: usize,
    pub signed_volume: f32,
    pub watertight: bool,
    pub inside_out: bool,
    /// Edges whose two faces run the same way round (one of them is flipped).
    pub inconsistent_edges: usize,
}

pub fn check_mesh(mesh: &Mesh) -> MeshReport {
    let grid = mesh.weld_grid(crate::mesh::CHECK_WELD);
    let key = |p: Vec3| grid.place(p);
    let mut edges: HashMap<((i32, i32, i32), (i32, i32, i32)), usize> = HashMap::new();
    let mut directed: HashMap<((i32, i32, i32), (i32, i32, i32)), usize> = HashMap::new();
    let mut degenerate = 0;
    let (min, max) = mesh.bounds();
    let empty = 1e-10 * (max - min).max_element().min(1.0).powi(2);
    for (fi, face) in mesh.faces.iter().enumerate() {
        if face.len() < 3 || mesh.face_area(fi) <= empty {
            degenerate += 1;
        }
        // A face too thin to have an area still joins its neighbours, unless welding turns it
        // into a line.
        let mut ring: Vec<_> = face.iter().map(|&v| key(mesh.positions[v])).collect();
        ring.dedup();
        while ring.len() > 1 && ring.first() == ring.last() {
            ring.pop();
        }
        if ring.len() < 3 {
            continue;
        }
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            *edges.entry(if a <= b { (a, b) } else { (b, a) }).or_default() += 1;
            *directed.entry((a, b)).or_default() += 1;
        }
    }
    // Neighbours that face the same way run along their edge in opposite directions. Where solid
    // pieces touch, more than two faces share it, and as many run one way as the other.
    let flipped = |a, b| {
        let along = |a, b| directed.get(&(a, b)).copied().unwrap_or(0);
        let (there, back) = (along(a, b), along(b, a));
        there.abs_diff(back) > (there + back) % 2
    };
    let boundary = edges.values().filter(|&&c| c == 1).count();
    let non_manifold = edges.values().filter(|&&c| c > 2).count();
    let mut probe = mesh.clone();
    probe.selected_faces = (0..mesh.faces.len()).collect();
    let components = probe.selected_components().len();
    let volume = crate::modeling::signed_volume(mesh);
    let watertight = boundary == 0 && non_manifold == 0 && !mesh.faces.is_empty();
    MeshReport {
        boundary_edges: boundary,
        non_manifold_edges: non_manifold,
        degenerate_faces: degenerate,
        components,
        signed_volume: volume,
        watertight,
        inside_out: watertight && volume < 0.0,
        inconsistent_edges: edges.keys().filter(|&&(a, b)| flipped(a, b)).count(),
    }
}

/// Extract a compacted standalone mesh containing only `keep_faces` (preserving colors & winding).
pub fn extract_submesh(mesh: &Mesh, keep_faces: &HashSet<usize>) -> Mesh {
    let mut remap: HashMap<usize, usize> = HashMap::new();
    let mut positions = Vec::new();
    let mut colors = Vec::new();
    let mut faces = Vec::new();
    let mut ordered: Vec<usize> = keep_faces.iter().copied().filter(|&f| f < mesh.faces.len()).collect();
    ordered.sort_unstable();
    for fi in ordered {
        let mut nf = Vec::with_capacity(mesh.faces[fi].len());
        for &vi in &mesh.faces[fi] {
            let ni = *remap.entry(vi).or_insert_with(|| {
                let idx = positions.len();
                positions.push(mesh.positions[vi]);
                colors.push(mesh.colors.get(vi).copied().unwrap_or([1.0; 3]));
                idx
            });
            nf.push(ni);
        }
        faces.push(nf);
    }
    let mut out = Mesh::new(positions, faces);
    out.colors = colors.into();
    out.recalculate_normals();
    out.bump_version();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closed(mesh: &Mesh) -> bool {
        let r = check_mesh(mesh);
        r.watertight && !r.inside_out && r.inconsistent_edges == 0
    }

    #[test]
    fn solids_that_touch_are_not_called_flipped() {
        // Two boxes against each other, then four around one edge.
        for spots in [&[[0.0, 0.0], [1.0, 0.0]][..], &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]] {
            let moves: Vec<_> = spots.iter().map(|&[x, z]| glam::Mat4::from_translation(Vec3::new(x, 0.0, z))).collect();
            let mut mesh = crate::modeling::join_copies(&Mesh::cube(1.0), &moves);
            let report = check_mesh(&mesh);
            assert!(report.non_manifold_edges > 0 && report.inconsistent_edges == 0, "{report:?}");
            // One flipped side is still found, also on the edges where the boxes meet.
            for face in 0..mesh.faces.len() {
                mesh.faces[face].reverse();
                assert_eq!(check_mesh(&mesh).inconsistent_edges, 4, "side {face}");
                mesh.faces[face].reverse();
            }
        }
    }

    #[test]
    fn extruded_concave_profile_is_a_closed_outward_solid() {
        // An L shape: concave, so the caps need real triangulation.
        let l = [
            Vec2::new(0.0, 0.0),
            Vec2::new(2.0, 0.0),
            Vec2::new(2.0, 1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(1.0, 2.0),
            Vec2::new(0.0, 2.0),
        ];
        let mesh = extrude_profile(&l, 1.5, 1.0, 0.0, 1, true, [0.8; 3]).unwrap();
        assert!(closed(&mesh));
        assert!((crate::modeling::signed_volume(&mesh) - 3.0 * 1.5).abs() < 1e-3);
        // Clockwise input gives the same solid.
        let rev: Vec<Vec2> = l.iter().rev().copied().collect();
        let mesh = extrude_profile(&rev, 1.5, 1.0, 0.0, 1, true, [0.8; 3]).unwrap();
        assert!(closed(&mesh));
        assert!(extrude_profile(&l[..2], 1.0, 1.0, 0.0, 1, true, [0.8; 3]).is_err());
        let twisted = extrude_profile(&l, 2.0, 0.5, 90.0, 8, true, [0.8; 3]).unwrap();
        assert!(closed(&twisted));
    }

    #[test]
    fn loft_between_rings_is_closed() {
        let ring = |y: f32, r: f32| -> Vec<Vec3> {
            (0..8)
                .map(|i| {
                    let a = i as f32 / 8.0 * std::f32::consts::TAU;
                    Vec3::new(a.cos() * r, y, a.sin() * r)
                })
                .collect()
        };
        let mesh = loft(&[ring(0.0, 1.0), ring(1.0, 0.6), ring(2.0, 0.9)], true, false, [0.8; 3]).unwrap();
        assert!(closed(&mesh));
        assert!(loft(&[ring(0.0, 1.0), ring(1.0, 1.0)[..5].to_vec()], true, false, [0.8; 3]).is_err());
    }

    /// Corners closer than 0.5 mm counted as one when checking and closer than 2 mm when
    /// selecting, whatever the size of the part, so small parts looked broken or grown together.
    #[test]
    fn small_parts_behave_like_large_ones() {
        // Two rings that almost touch, a ball with a missing face, and a block with fine detail.
        let mut rings = Mesh::torus(1.0, 0.3, 24, 12);
        let other = crate::modeling::transformed(&rings, glam::Mat4::from_translation(Vec3::Y * 0.61));
        crate::modeling::append(&mut rings, &other);
        let mut ball = Mesh::sphere(1.0, 32, 64);
        ball.selected_faces.insert(300);
        ball.delete_selected(crate::mesh::EditElementMode::Face);
        let mut block = Mesh::cube(1.0);
        (0..4).for_each(|_| { block.subdivide_or_loop_cut(); });
        for large in [rings, ball, block] {
            let facts = |scale: f32| {
                let mut mesh = large.clone();
                mesh.positions.iter_mut().for_each(|p| *p *= scale);
                let report = check_mesh(&mesh);
                let piece = mesh.compute_connected_component(5).len();
                let surface = mesh.compute_smart_surface(5, 30.0).len();
                mesh.selected_faces = [5].into();
                mesh.grow_selection();
                let grown = mesh.selected_faces.len();
                crate::modeling::bevel_selected(&mut mesh, 0.004 * scale).unwrap();
                let bevelled = check_mesh(&mesh);
                let volume = (bevelled.signed_volume / scale.powi(3) * 1000.0).round();
                (
                    (report.boundary_edges, report.non_manifold_edges, report.degenerate_faces, report.components),
                    (piece, surface, grown),
                    (bevelled.boundary_edges, bevelled.non_manifold_edges, volume),
                )
            };
            let expected = facts(1.0);
            for scale in [0.1, 0.01, 0.001] {
                assert_eq!(facts(scale), expected, "at {scale}");
            }
        }
    }

    #[test]
    fn weld_fill_and_bridge_repair_topology() {
        let mut cube = Mesh::cube(1.0);
        cube.selected_faces.insert(0);
        cube.delete_selected(crate::mesh::EditElementMode::Face);
        assert!(!check_mesh(&cube).watertight);
        assert_eq!(fill_holes(&mut cube), 1);
        assert!(closed(&cube));

        // Two cubes facing each other along X, joined through their facing sides.
        let mut a = Mesh::cube(1.0);
        let b = crate::modeling::transformed(&Mesh::cube(1.0), Mat4::from_translation(Vec3::new(3.0, 0.0, 0.0)));
        crate::modeling::append(&mut a, &b);
        let pick = |m: &Mesh, x: f32, nx: f32| {
            (0..m.faces.len())
                .find(|&f| (m.face_center(f).x - x).abs() < 1e-3 && m.face_normal(f).x * nx > 0.9)
                .unwrap()
        };
        let (fa, fb) = (pick(&a, 0.5, 1.0), pick(&a, 2.5, -1.0));
        a.selected_faces = [fa, fb].into_iter().collect();
        assert_eq!(bridge_selected(&mut a).unwrap(), 4);
        weld(&mut a, 1e-4);
        let r = check_mesh(&a);
        assert!(r.watertight && !r.inside_out && r.components == 1, "{r:?}");
    }

    #[test]
    fn subdivision_decimation_and_deformers_keep_solids_valid() {
        let mut cube = Mesh::cube(2.0);
        subdivide_smooth(&mut cube, 2).unwrap();
        assert_eq!(cube.faces.len(), 6 * 16);
        assert!(closed(&cube));
        // Smoothing rounds the cube toward a ball of radius ~0.88: volume well below 8.
        let v = crate::modeling::signed_volume(&cube);
        assert!(v > 2.4 && v < 4.5, "{v}");

        let mut sphere = Mesh::sphere(1.0, 24, 32);
        let result = decimate(&mut sphere, 400);
        assert!(result.triangles <= 400 && result.triangles > 380, "{}", result.triangles);

        let mut bar = extrude_profile(
            &[Vec2::new(-0.2, -0.2), Vec2::new(0.2, -0.2), Vec2::new(0.2, 0.2), Vec2::new(-0.2, 0.2)],
            4.0, 1.0, 0.0, 16, true, [0.8; 3],
        )
        .unwrap();
        let volume = crate::modeling::signed_volume(&bar);
        deform(&mut bar, 1, Deform::Twist { angle_deg: 180.0 }).unwrap();
        assert!((crate::modeling::signed_volume(&bar) - volume).abs() < 0.05);
        deform(&mut bar, 1, Deform::Bend { angle_deg: 90.0, toward: 0 }).unwrap();
        let (lo, hi) = bar.bounds();
        // A quarter-circle bend of a 4-long bar reaches about 4 / (pi/2) sideways.
        assert!(hi.x - lo.x > 2.0 && hi.y - lo.y < 3.2, "{lo} {hi}");
        assert!(closed(&bar));
        deform(&mut bar, 1, Deform::Taper { factor: 0.5 }).unwrap();
        assert!(deform(&mut bar, 1, Deform::Bend { angle_deg: 45.0, toward: 1 }).is_err());
    }

    #[test]
    fn painting_faces_splits_shared_vertices_only_where_needed() {
        let mut plane = Mesh::plane(2.0, 2);
        let verts = plane.positions.len();
        let faces: HashSet<usize> = [0].into_iter().collect();
        assert_eq!(paint_faces(&mut plane, &faces, [1.0, 0.0, 0.0], 1.0), 1);
        assert!(plane.positions.len() > verts);
        assert_eq!(plane.face_color(0), [1.0, 0.0, 0.0]);
        assert_eq!(plane.face_color(1), [1.0, 1.0, 1.0]);
        assert_eq!(plane.colors.len(), plane.positions.len());
    }

    #[test]
    fn scatter_is_deterministic_and_stays_on_the_surface() {
        let plane = Mesh::plane(4.0, 2);
        let opts = ScatterOptions {
            count: 50,
            seed: 7,
            align_to_normal: true,
            random_yaw: true,
            scale_min: 0.5,
            scale_max: 1.5,
            offset: 0.0,
            min_normal_y: None,
        };
        let a = scatter_transforms(&plane, Mat4::IDENTITY, &HashSet::new(), &opts);
        let b = scatter_transforms(&plane, Mat4::IDENTITY, &HashSet::new(), &opts);
        assert_eq!(a.len(), 50);
        assert_eq!(a, b);
        for m in &a {
            let p = m.transform_point3(Vec3::ZERO);
            assert!(p.y.abs() < 1e-4 && p.x.abs() <= 2.001 && p.z.abs() <= 2.001);
        }
    }

    #[test]
    fn extrude_with_holes_and_cap_bevel_is_watertight() {
        let outer = [
            Vec2::new(-2.0, -2.0),
            Vec2::new(2.0, -2.0),
            Vec2::new(2.0, 2.0),
            Vec2::new(-2.0, 2.0),
        ];
        let hole_a = vec![
            Vec2::new(-1.2, -0.5),
            Vec2::new(-0.3, -0.5),
            Vec2::new(-0.3, 0.5),
            Vec2::new(-1.2, 0.5),
        ];
        let hole_b = vec![
            Vec2::new(0.3, -0.5),
            Vec2::new(1.2, -0.5),
            Vec2::new(1.2, 0.5),
            Vec2::new(0.3, 0.5),
        ];
        // Square 4x4 = 16 minus two 0.9x1.0 holes = 14.2, times height 1.0.
        let m = extrude_with_holes(&outer, &[hole_a.clone(), hole_b.clone()], 1.0, 1.0, 0.0, 1, true, 0.0, 1, [0.8; 3]).unwrap();
        let r = check_mesh(&m);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "{r:?}");
        assert!((r.signed_volume - 14.2).abs() < 1e-2, "vol={}", r.signed_volume);

        // With smooth 2-segment cap bevel and holes.
        let mb = extrude_with_holes(&outer, &[hole_a, hole_b], 1.0, 1.0, 0.0, 1, true, 0.1, 2, [0.8; 3]).unwrap();
        let rb = check_mesh(&mb);
        assert!(rb.watertight && !rb.inside_out && rb.inconsistent_edges == 0, "{rb:?}");
        assert!(rb.signed_volume > 12.0 && rb.signed_volume < 14.2, "vol={}", rb.signed_volume);
    }

    #[test]
    fn extrude_refuses_what_it_cannot_make() {
        let square = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]].map(Vec2::from);
        let hole = |x: f32, y: f32, size: f32| square.map(|p| p * size * 0.5 + Vec2::new(x, y)).to_vec();
        let make = |holes: &[Vec<Vec2>], bevel: f32| {
            extrude_with_holes(&square, holes, 0.5, 1.0, 0.0, 1, true, bevel, 2, [1.0; 3]).map(|_| ())
        };
        for (holes, bevel, wanted) in [
            (vec![hole(1.0, 0.0, 0.5)], 0.0, "Hole 1 touches the edge"),
            // A door drawn as a hole that reaches the floor.
            (vec![hole(0.0, -0.75, 0.5)], 0.0, "Hole 1 touches the edge"),
            (vec![hole(3.0, 0.0, 0.5)], 0.0, "Hole 1 is outside"),
            (vec![hole(0.0, 0.0, 1.0), hole(0.1, 0.1, 0.2)], 0.0, "Holes 1 and 2 overlap"),
            (vec![hole(-0.4, 0.0, 0.6), hole(0.1, 0.0, 0.6)], 0.0, "Holes 1 and 2 overlap"),
            (vec![], 0.3, "up to 0.24 fits"),
            (vec![hole(0.0, 0.0, 1.8)], 0.2, "up to 0.049 fits"),
        ] {
            let said = make(&holes, bevel).unwrap_err();
            assert!(said.contains(wanted), "{said}");
        }
        assert!(make(&[hole(-0.4, 0.0, 0.6), hole(0.4, 0.0, 0.6)], 0.05).is_ok());
    }

    #[test]
    fn caps_cover_exactly_the_profile_around_any_holes() {
        let mut rng = Rng::new(7);
        for round in 0..300 {
            // A star-shaped outline with a grid of holes, some in every row at the same height.
            let n = 5 + round % 14;
            let outer: Vec<Vec2> = (0..n)
                .map(|i| Vec2::from_angle(std::f32::consts::TAU * i as f32 / n as f32) * (2.5 + 2.0 * rng.next_f32()))
                .collect();
            let mut holes: Vec<Vec<Vec2>> = Vec::new();
            for (x, y) in (-2..=2).flat_map(|x| (-2..=2).map(move |y| (x as f32, y as f32))) {
                let sides = 3 + (rng.next_f32() * 6.0) as usize;
                let (size, turn) = (0.15 + 0.3 * rng.next_f32(), if round % 2 == 0 { 0.0 } else { rng.next_f32() });
                let corner = |i: usize| Vec2::from_angle(turn + std::f32::consts::TAU * i as f32 / sides as f32) * size + Vec2::new(x, y);
                let hole: Vec<Vec2> = (0..sides).map(corner).collect();
                if rng.next_f32() < 0.7 && check_holes(&outer, std::slice::from_ref(&hole)).is_ok() {
                    holes.push(hole);
                }
            }
            let made = extrude_with_holes(&outer, &holes, 1.0, 1.0, 0.0, 1, true, 0.0, 1, [1.0; 3]).unwrap();
            let report = check_mesh(&made);
            let area = polygon_area(&outer) - holes.iter().map(|h| polygon_area(h)).sum::<f32>();
            assert!(report.watertight && report.inconsistent_edges == 0, "round {round}: {report:?}");
            assert!((report.signed_volume - area).abs() < 1e-3, "round {round}: {} {area}", report.signed_volume);
            // No triangle of the cap may be turned over, which the volume alone would not show.
            let covered: f32 = (0..made.faces.len()).filter(|&f| made.face_center(f).y > 0.999).map(|f| made.face_area(f)).sum();
            assert!((covered - area).abs() < 1e-3, "round {round}: {covered} {area}");
        }
    }

    #[test]
    fn displace_and_lattice_deformers_keep_solids_valid() {
        let mut sphere = Mesh::sphere(1.0, 12, 16);
        deform(
            &mut sphere,
            1,
            Deform::Displace {
                amplitude: 0.15,
                frequency: 2.0,
                octaves: 3,
                seed: 42,
            },
        )
        .unwrap();
        assert!(closed(&sphere));

        let mut cube = Mesh::cube(2.0);
        subdivide_smooth(&mut cube, 1).unwrap();
        let mut deltas = vec![Vec3::ZERO; 8];
        // Pull the +Y top corners outward & up.
        for k in 0..2 {
            for i in 0..2 {
                deltas[i + 2 * (1 + 2 * k)] = Vec3::new(0.0, 0.5, 0.0);
            }
        }
        deform(&mut cube, 1, Deform::Lattice { res: [2, 2, 2], deltas }).unwrap();
        let (_, hi) = cube.bounds();
        assert!(hi.y > 1.2);
        assert!(closed(&cube));
    }
}

#[cfg(test)]
mod decimate_tests {
    use super::*;
    use crate::modeling::signed_volume;

    fn triangles(mesh: &Mesh) -> usize {
        mesh.faces.iter().map(|f| f.len() - 2).sum()
    }

    fn dense_box() -> Mesh {
        let mut mesh = Mesh::cube(1.0);
        for _ in 0..4 {
            mesh.selected_faces = (0..mesh.faces.len()).collect();
            mesh.subdivide_or_loop_cut();
        }
        mesh
    }

    #[test]
    fn decimation_keeps_the_shape_and_stays_closed() {
        for (name, mesh, tolerance) in [
            ("box", dense_box(), 1e-4),
            ("ball", Mesh::sphere(1.0, 48, 64), 0.01),
            ("torus", Mesh::torus(1.0, 0.3, 64, 32), 0.02),
        ] {
            let target = triangles(&mesh) / 10;
            let mut thin = mesh.clone();
            let result = decimate(&mut thin, target);
            assert_eq!(result.triangles, triangles(&thin));
            assert!(result.triangles <= target && result.triangles > target * 9 / 10, "{name}: {}", result.triangles);
            assert!(result.faithful < target, "{name}: {}", result.faithful);
            let report = check_mesh(&thin);
            assert!(report.watertight && report.inconsistent_edges == 0, "{name}: {report:?}");
            assert!((signed_volume(&thin) / signed_volume(&mesh) - 1.0).abs() < tolerance, "{name}");
        }
        // Nothing to do: the part and its quads are left alone.
        let mut cube = Mesh::cube(1.0);
        decimate(&mut cube, 12);
        assert_eq!(cube.faces.len(), 6);
    }

    #[test]
    fn decimation_goes_below_what_the_shape_needs_only_when_asked() {
        let mut ball = Mesh::sphere(1.0, 48, 64);
        let result = decimate(&mut ball, 40);
        assert!(result.triangles <= 40 && result.triangles < result.faithful, "{} {}", result.triangles, result.faithful);
        assert!(check_mesh(&ball).watertight);
    }

    #[test]
    fn decimation_keeps_painted_borders_crisp_and_gradients_close() {
        let area = |mesh: &Mesh, colour: [f32; 3]| -> f32 {
            let same = |c: [f32; 3]| Vec3::from_array(c).distance(Vec3::from_array(colour)) < 0.01;
            (0..mesh.faces.len()).filter(|&f| mesh.faces[f].iter().all(|&v| same(mesh.colors[v]))).map(|f| mesh.face_area(f)).sum()
        };
        let red = [1.0, 0.0, 0.0];
        let mut banded = dense_box();
        let band: HashSet<usize> = (0..banded.faces.len()).filter(|&f| banded.face_center(f).y.abs() < 0.13).collect();
        paint_faces(&mut banded, &band, red, 1.0);
        let before = area(&banded, red);
        decimate(&mut banded, 100);
        assert!((area(&banded, red) - before).abs() < 1e-3, "{before} -> {}", area(&banded, red));
        assert!((area(&banded, red) + area(&banded, [1.0; 3]) - 6.0).abs() < 1e-3, "no blended faces in between");

        let shade = |p: Vec3| p.y * 0.5 + 0.5;
        let mut ball = Mesh::sphere(1.0, 48, 64);
        let colors: Vec<[f32; 3]> = ball.positions.iter().map(|&p| [shade(p); 3]).collect();
        ball.colors = colors.into();
        decimate(&mut ball, 600);
        let worst = ball.positions.iter().zip(ball.colors.iter()).map(|(&p, c)| (c[0] - shade(p)).abs()).fold(0.0, f32::max);
        assert!(worst < 0.06, "{worst}");
        // One vertex per place: a gradient is not split into facets.
        assert_eq!(weld(&mut ball.clone(), 1e-5), 0);
    }

    #[test]
    fn fill_holes_weld_smooth_and_deform_preserve_paint_and_stay_closed() {
        let mut cube = Mesh::cube(1.0);
        let red = [1.0, 0.0, 0.0];
        let blue = [0.0, 0.0, 1.0];
        paint_faces(&mut cube, &HashSet::from([0]), red, 1.0);
        paint_faces(&mut cube, &HashSet::from([1]), blue, 1.0);

        // Already-closed painted mesh: fill_holes does nothing and keeps split vertex colors intact.
        let colors_before = cube.colors.clone();
        assert_eq!(fill_holes(&mut cube), 0);
        assert_eq!(cube.colors, colors_before);

        // Partial-selection smooth and deform keep a split-vertex cube watertight.
        let mut subdivided = dense_box();
        let top: HashSet<usize> = (0..subdivided.faces.len())
            .filter(|&f| subdivided.face_center(f).y > 0.2)
            .collect();
        subdivided.selected_faces = top;
        smooth_vertices(&mut subdivided, 0.5, 2);
        let r = check_mesh(&subdivided);
        assert!(r.watertight && r.boundary_edges == 0, "smooth cracked mesh: {r:?}");
        deform(&mut subdivided, 1, Deform::Taper { factor: 0.6 }).unwrap();
        let r = check_mesh(&subdivided);
        assert!(r.watertight && r.boundary_edges == 0, "deform cracked mesh: {r:?}");

        // Weld averages merged colors instead of arbitrarily dropping all but the first.
        let mut two_colors = Mesh::cube(1.0);
        paint_faces(&mut two_colors, &HashSet::from([0, 1, 2]), [1.0, 0.0, 0.0], 1.0);
        paint_faces(&mut two_colors, &HashSet::from([3, 4, 5]), [0.0, 0.0, 1.0], 1.0);
        weld(&mut two_colors, 1e-4);
        assert!(two_colors.colors.iter().any(|c| c[0] > 0.1 && c[2] > 0.1), "expected blended corner colors");
    }

    #[test]
    fn open_extrude_faces_outward_like_capped_extrude() {
        let ccw = [Vec2::new(0.0, 0.0), Vec2::new(1.0, 0.0), Vec2::new(1.0, 1.0), Vec2::new(0.0, 1.0)];
        let cw = [Vec2::new(0.0, 0.0), Vec2::new(0.0, 1.0), Vec2::new(1.0, 1.0), Vec2::new(1.0, 0.0)];
        for (outline, height) in [(&ccw[..], 1.0), (&ccw[..], -1.0), (&cw[..], 1.0), (&cw[..], -1.0)] {
            let open = extrude_profile(outline, height, 1.0, 0.0, 1, false, [1.0; 3]).unwrap();
            let capped = extrude_profile(outline, height, 1.0, 0.0, 1, true, [1.0; 3]).unwrap();
            let center = Vec3::new(0.5, height * 0.5, 0.5);
            for fi in 0..open.faces.len() {
                let outward = (open.face_center(fi) - center).normalize();
                assert!(
                    open.face_normal(fi).dot(outward) > 0.99,
                    "open extrude face {fi} points inward for height={height}: normal={:?}",
                    open.face_normal(fi)
                );
                assert!(
                    open.face_normal(fi).distance(capped.face_normal(fi)) < 1e-5,
                    "open and capped extrude normals disagree on face {fi}"
                );
            }
        }
    }

    #[test]
    fn scatter_handles_collinear_first_vertices_without_panic() {
        // Quad whose first three vertices are collinear; area > 0 along -Y.
        let surface = Mesh::new(
            vec![
                Vec3::new(0.0, 0.0, 0.0),
                Vec3::new(0.5, 0.0, 0.0),
                Vec3::new(1.0, 0.0, 0.0),
                Vec3::new(0.0, 0.0, 1.0),
            ],
            vec![vec![0, 1, 2, 3]],
        );
        assert!((surface.face_normal(0) - Vec3::NEG_Y).length() < 1e-5);
        let opts = ScatterOptions {
            count: 8,
            seed: 42,
            align_to_normal: true,
            random_yaw: false,
            scale_min: 1.0,
            scale_max: 1.0,
            offset: 0.0,
            min_normal_y: None,
        };
        let transforms = scatter_transforms(&surface, Mat4::IDENTITY, &HashSet::new(), &opts);
        assert_eq!(transforms.len(), 8);
        for m in transforms {
            let (scale, rot, _) = m.to_scale_rotation_translation();
            assert!((scale.x - 1.0).abs() < 1e-4 && rot.is_normalized());
        }
    }
}
