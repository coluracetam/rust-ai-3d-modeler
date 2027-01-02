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

fn polygon_area(points: &[Vec2]) -> f32 {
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

/// Bridge holes into an outer polygon (all vertices indexed into `all_pts` = outer followed by each hole)
/// and ear-clip the resulting simple polygon. Outer must be CCW, holes CW.
pub fn triangulate_polygon_with_holes(
    outer: &[Vec2],
    holes: &[Vec<Vec2>],
) -> Result<(Vec<Vec2>, Vec<[usize; 3]>), String> {
    if outer.len() < 3 {
        return Err("outer polygon needs at least 3 points".into());
    }
    if holes.is_empty() {
        let tris = triangulate_polygon(outer);
        return Ok((outer.to_vec(), tris));
    }

    // Build flat vertex list: outer (normalized CCW), then each hole (normalized CW).
    let mut pts: Vec<Vec2> = if polygon_area(outer) >= 0.0 {
        outer.to_vec()
    } else {
        outer.iter().rev().copied().collect()
    };
    let mut poly: Vec<usize> = (0..pts.len()).collect();

    let mut hole_rings: Vec<Vec<usize>> = Vec::with_capacity(holes.len());
    for hole in holes {
        let mut h = hole.clone();
        if h.len() >= 2 && h[0].distance(*h.last().unwrap()) < 1e-6 {
            h.pop();
        }
        if h.len() < 3 {
            return Err("each hole needs at least 3 points".into());
        }
        if polygon_area(&h) > 0.0 {
            h.reverse();
        }
        let base = pts.len();
        pts.extend_from_slice(&h);
        hole_rings.push((base..pts.len()).collect());
    }

    // Process holes from rightmost maximum-X vertex to leftmost so earlier bridges never block later holes.
    let mut order: Vec<(usize, usize, f32)> = hole_rings
        .iter()
        .enumerate()
        .map(|(hi, ring)| {
            let (best_pos, best_x) = ring
                .iter()
                .enumerate()
                .map(|(pos, &vi)| (pos, pts[vi].x))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .unwrap();
            (hi, best_pos, best_x)
        })
        .collect();
    order.sort_by(|a, b| b.2.total_cmp(&a.2));

    let point_in_tri = |p: Vec2, a: Vec2, b: Vec2, c: Vec2| -> bool {
        let d1 = (b - a).perp_dot(p - a);
        let d2 = (c - b).perp_dot(p - b);
        let d3 = (a - c).perp_dot(p - c);
        let has_neg = d1 < -1e-9 || d2 < -1e-9 || d3 < -1e-9;
        let has_pos = d1 > 1e-9 || d2 > 1e-9 || d3 > 1e-9;
        !(has_neg && has_pos)
    };

    for (hi, m_pos, _) in order {
        let hole = &hole_rings[hi];
        let m_idx = hole[m_pos];
        let m = pts[m_idx];

        // Cast +X ray from m to find closest intersection with the current outer polygon.
        let n = poly.len();
        let mut best_x = f32::INFINITY;
        let mut best_edge: Option<(usize, usize)> = None;
        for i in 0..n {
            let j = (i + 1) % n;
            let a = pts[poly[i]];
            let b = pts[poly[j]];
            if (a.y <= m.y && b.y > m.y) || (b.y <= m.y && a.y > m.y) {
                let t = (m.y - a.y) / (b.y - a.y);
                let ix = a.x + t * (b.x - a.x);
                if ix >= m.x - 1e-6 && ix < best_x {
                    best_x = ix;
                    best_edge = Some((i, j));
                }
            }
        }
        let Some((ei, ej)) = best_edge else {
            return Err("hole is not strictly inside the outer profile".into());
        };
        let inter = Vec2::new(best_x, m.y);
        let (ai, bi) = (poly[ei], poly[ej]);
        let mut p_pos = if pts[ai].x >= pts[bi].x { ei } else { ej };
        let p_cand = pts[poly[p_pos]];

        // Check if any reflex vertex of `poly` lies inside triangle (m, inter, p_cand).
        if (p_cand - inter).length_squared() > 1e-10 {
            let mut best_angle = f32::INFINITY;
            let mut best_dist = f32::INFINITY;
            let mut found_reflex: Option<usize> = None;
            for i in 0..n {
                let vi = poly[i];
                if vi == poly[p_pos] || vi == m_idx {
                    continue;
                }
                let r = pts[vi];
                if !point_in_tri(r, m, inter, p_cand) {
                    continue;
                }
                let prev = pts[poly[(i + n - 1) % n]];
                let next = pts[poly[(i + 1) % n]];
                if (r - prev).perp_dot(next - r) < 1e-9 {
                    let d = r - m;
                    let ang = d.y.abs().atan2(d.x.max(1e-9));
                    let dist = d.length_squared();
                    if ang < best_angle - 1e-6 || ((ang - best_angle).abs() <= 1e-6 && dist < best_dist) {
                        best_angle = ang;
                        best_dist = dist;
                        found_reflex = Some(i);
                    }
                }
            }
            if let Some(ri) = found_reflex {
                p_pos = ri;
            }
        }

        // Splice hole ring into `poly` at `p_pos`: ..., P, M, hole[m_pos+1..], M, P, ...
        let mut new_poly = Vec::with_capacity(poly.len() + hole.len() + 2);
        new_poly.extend_from_slice(&poly[..=p_pos]);
        for k in 0..hole.len() {
            new_poly.push(hole[(m_pos + k) % hole.len()]);
        }
        new_poly.push(m_idx);
        new_poly.push(poly[p_pos]);
        new_poly.extend_from_slice(&poly[p_pos + 1..]);
        poly = new_poly;
    }

    // Ear-clip `poly` while remapping back to original indices in `pts`.
    let ring_pts: Vec<Vec2> = poly.iter().map(|&vi| pts[vi]).collect();
    let local_tris = triangulate_polygon(&ring_pts);
    let mut tris = Vec::with_capacity(local_tris.len());
    for t in local_tris {
        let [a, b, c] = [poly[t[0]], poly[t[1]], poly[t[2]]];
        if a != b && b != c && c != a {
            tris.push([a, b, c]);
        }
    }
    Ok((pts, tris))
}

/// Offset a 2D closed ring inward (positive `dist` for CCW outer, negative for CW hole)
/// using mitered edge normals clamped against acute spikes.
fn offset_ring_2d(ring: &[Vec2], dist: f32) -> Vec<Vec2> {
    let n = ring.len();
    if n < 3 || dist.abs() < 1e-7 {
        return ring.to_vec();
    }
    let ccw = polygon_area(ring) >= 0.0;
    let sign = if ccw { 1.0 } else { -1.0 };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let prev = ring[(i + n - 1) % n];
        let cur = ring[i];
        let next = ring[(i + 1) % n];
        let e0 = (cur - prev).normalize_or_zero();
        let e1 = (next - cur).normalize_or_zero();
        let n0 = Vec2::new(-e0.y, e0.x) * sign;
        let n1 = Vec2::new(-e1.y, e1.x) * sign;
        let bis = (n0 + n1).normalize_or(n0);
        let denom = bis.dot(n0).max(0.35);
        let step = (dist / denom).clamp(-dist.abs() * 2.5, dist.abs() * 2.5);
        out.push(cur + bis * step);
    }
    out
}

// ---------------------------------------------------------------------------
// Generators
// ---------------------------------------------------------------------------

/// Extrude a 2D outline (`[x, z]` points on the ground plane) upward along Y by `height`.
/// `top_scale` tapers the top about the outline's centroid; `twist_deg` rotates it.
pub fn extrude_profile(
    profile: &[Vec2],
    height: f32,
    top_scale: f32,
    twist_deg: f32,
    segments: usize,
    cap: bool,
    color: [f32; 3],
) -> Result<Mesh, String> {
    extrude_profile_ex(
        profile,
        &[],
        height,
        top_scale,
        twist_deg,
        segments,
        cap,
        0.0,
        1,
        color,
    )
}

/// Extended 2D extrusion supporting inner `holes` and top/bottom cap bevels (`bevel_size`, `bevel_segments`).
#[allow(clippy::too_many_arguments)]
pub fn extrude_profile_ex(
    profile: &[Vec2],
    holes: &[Vec<Vec2>],
    height: f32,
    top_scale: f32,
    twist_deg: f32,
    segments: usize,
    cap: bool,
    bevel_size: f32,
    bevel_segments: usize,
    color: [f32; 3],
) -> Result<Mesh, String> {
    let clean_ring = |pts: &[Vec2]| -> Vec<Vec2> {
        let mut out = pts.to_vec();
        if out.len() >= 2 && out[0].distance(*out.last().unwrap()) < 1e-6 {
            out.pop();
        }
        out
    };
    let mut outer = clean_ring(profile);
    if outer.len() < 3 {
        return Err("profile needs at least 3 [x, z] points".into());
    }
    if outer.iter().any(|p| !p.is_finite()) || !height.is_finite() || height.abs() < 1e-6 {
        return Err("profile points and height must be finite, and height non-zero".into());
    }
    if polygon_area(&outer).abs() < 1e-9 {
        return Err("profile has no area".into());
    }
    if polygon_area(&outer) < 0.0 {
        outer.reverse();
    }

    let mut clean_holes: Vec<Vec<Vec2>> = Vec::with_capacity(holes.len());
    for h in holes {
        let mut hr = clean_ring(h);
        if hr.len() < 3 || hr.iter().any(|p| !p.is_finite()) {
            return Err("each hole needs at least 3 finite [x, z] points".into());
        }
        if polygon_area(&hr).abs() < 1e-9 {
            return Err("hole has no area".into());
        }
        if polygon_area(&hr) > 0.0 {
            hr.reverse();
        }
        clean_holes.push(hr);
    }

    // Build slice specs along Y: (y_height, t_0_1, inset_amount).
    let abs_h = height.abs();
    let bev = if cap && bevel_size.is_finite() && bevel_size > 1e-5 {
        bevel_size.min(abs_h * 0.42)
    } else {
        0.0
    };
    let bev_segs = bevel_segments.clamp(1, 8);
    let mid_segs = if twist_deg.abs() > 1e-3 {
        segments.clamp(2, 256)
    } else {
        segments.clamp(1, 256)
    };

    let mut slices: Vec<(f32, f32)> = Vec::new(); // (t_height_frac, inset)
    if bev > 0.0 {
        let bev_frac = bev / abs_h;
        // Bottom bevel: from inset=bev at t=0 to inset=0 at t=bev_frac.
        for s in 0..bev_segs {
            let a = std::f32::consts::FRAC_PI_2 * s as f32 / bev_segs as f32;
            let (dy, ins) = if bev_segs == 1 {
                (0.0, bev)
            } else {
                (bev * (1.0 - a.cos()), bev * (1.0 - a.sin()))
            };
            slices.push((dy / abs_h, ins));
        }
        // Middle body spans from t=bev_frac to t=1-bev_frac.
        for s in 0..=mid_segs {
            let frac = s as f32 / mid_segs as f32;
            let t = bev_frac + (1.0 - 2.0 * bev_frac) * frac;
            slices.push((t, 0.0));
        }
        // Top bevel: from t=1-bev_frac (already pushed) to t=1.0 with inset=bev.
        for s in 1..=bev_segs {
            let a = std::f32::consts::FRAC_PI_2 * s as f32 / bev_segs as f32;
            let (dy, ins) = if bev_segs == 1 {
                (bev, bev)
            } else {
                (bev * a.sin(), bev * (1.0 - a.cos()))
            };
            slices.push((1.0 - bev_frac + dy / abs_h, ins));
        }
    } else {
        for s in 0..=mid_segs {
            slices.push((s as f32 / mid_segs as f32, 0.0));
        }
    }

    // All rings in consistent order: ring 0 = outer (CCW), rings 1.. = holes (CW).
    let mut base_rings: Vec<Vec<Vec2>> = Vec::with_capacity(1 + clean_holes.len());
    base_rings.push(outer.clone());
    base_rings.extend(clean_holes.iter().cloned());
    let ring_lens: Vec<usize> = base_rings.iter().map(|r| r.len()).collect();
    let per_slice: usize = ring_lens.iter().sum();

    let centroid = outer.iter().copied().sum::<Vec2>() / outer.len() as f32;
    let mut positions = Vec::with_capacity(per_slice * slices.len());
    for &(t, inset) in &slices {
        let scale = 1.0 + (top_scale - 1.0) * t;
        let (sin, cos) = (twist_deg.to_radians() * t).sin_cos();
        for (ri, ring) in base_rings.iter().enumerate() {
            // Outer ring insets inward (+inset); hole rings offset outward (-inset) so holes widen slightly at the bevel.
            let adj = if inset > 0.0 {
                offset_ring_2d(ring, if ri == 0 { inset } else { -inset })
            } else {
                ring.clone()
            };
            for p in adj {
                let d = (p - centroid) * scale;
                let r = Vec2::new(d.x * cos - d.y * sin, d.x * sin + d.y * cos) + centroid;
                positions.push(Vec3::new(r.x, height * t, r.y));
            }
        }
    }

    let mut faces = Vec::new();
    let num_slices = slices.len();
    for s in 0..num_slices - 1 {
        let mut ring_off = 0;
        for &len in &ring_lens {
            for i in 0..len {
                let j = (i + 1) % len;
                let a = s * per_slice + ring_off + i;
                let b = s * per_slice + ring_off + j;
                let c = (s + 1) * per_slice + ring_off + j;
                let d = (s + 1) * per_slice + ring_off + i;
                faces.push(vec![a, b, c, d]);
            }
            ring_off += len;
        }
    }

    if cap {
        // Triangulate using the inset cap profile when beveled so concavity/holes stay consistent.
        let cap_outer = if bev > 0.0 {
            offset_ring_2d(&outer, bev)
        } else {
            outer.clone()
        };
        let cap_holes: Vec<Vec<Vec2>> = clean_holes
            .iter()
            .map(|h| if bev > 0.0 { offset_ring_2d(h, -bev) } else { h.clone() })
            .collect();
        let (_, cap_tris) = triangulate_polygon_with_holes(&cap_outer, &cap_holes)?;
        let top_base = (num_slices - 1) * per_slice;
        for t in cap_tris {
            faces.push(vec![t[0], t[2], t[1]]);
            faces.push(vec![top_base + t[0], top_base + t[1], top_base + t[2]]);
        }
    }

    let mut mesh = Mesh::new(positions, faces);
    if cap {
        orient_outward(&mut mesh);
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
    let mut colors = Vec::new();
    for (i, &p) in mesh.positions.iter().enumerate() {
        let id = *map.entry(key(p)).or_insert_with(|| {
            positions.push(p);
            colors.push(mesh.colors[i]);
            positions.len() - 1
        });
        remap[i] = id;
    }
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
    let a = mesh.faces[sel[0]].clone();
    let b = mesh.faces[sel[1]].clone();
    if a.len() != b.len() {
        return Err(format!(
            "bridge needs two faces with the same number of corners ({} vs {})",
            a.len(),
            b.len()
        ));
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
    for _ in 0..levels.clamp(1, 4) {
        if mesh.faces.len() > 400_000 {
            return Err("mesh is too dense to subdivide again".into());
        }
        weld(mesh, 1e-5);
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

/// Reduce detail by merging vertices that fall in the same grid cell.
/// `ratio` is the fraction of vertices to keep (0.05..1.0). Returns (faces before, faces after).
pub fn decimate(mesh: &mut Mesh, ratio: f32) -> (usize, usize) {
    let before = mesh.faces.len();
    weld(mesh, 1e-5);
    let target = ((mesh.positions.len() as f32) * ratio.clamp(0.02, 1.0)).max(4.0);
    let area: f32 = (0..mesh.faces.len()).map(|i| mesh.face_area(i)).sum();
    if area <= 0.0 || ratio >= 0.999 {
        return (before, mesh.faces.len());
    }
    let mut cell = (area / target).sqrt();
    // Clustering removes more than the estimate on curved parts; tighten until close.
    for _ in 0..6 {
        let mut probe = mesh.clone();
        cluster(&mut probe, cell);
        if (probe.positions.len() as f32) >= target * 0.8 {
            *mesh = probe;
            mesh.recalculate_normals();
            mesh.bump_version();
            return (before, mesh.faces.len());
        }
        cell *= 0.75;
    }
    cluster(mesh, cell);
    mesh.recalculate_normals();
    mesh.bump_version();
    (before, mesh.faces.len())
}

fn cluster(mesh: &mut Mesh, cell: f32) {
    ensure_colors(mesh);
    let key = |p: Vec3| {
        (
            (p.x / cell).floor() as i64,
            (p.y / cell).floor() as i64,
            (p.z / cell).floor() as i64,
        )
    };
    let mut cells: HashMap<(i64, i64, i64), usize> = HashMap::new();
    let mut sums: Vec<(Vec3, Vec3, f32)> = Vec::new();
    let mut remap = vec![0usize; mesh.positions.len()];
    for (i, &p) in mesh.positions.iter().enumerate() {
        let id = *cells.entry(key(p)).or_insert_with(|| {
            sums.push((Vec3::ZERO, Vec3::ZERO, 0.0));
            sums.len() - 1
        });
        sums[id].0 += p;
        sums[id].1 += Vec3::from_array(mesh.colors[i]);
        sums[id].2 += 1.0;
        remap[i] = id;
    }
    let mut seen: HashSet<Vec<usize>> = HashSet::new();
    let mut faces = Vec::new();
    for face in &mesh.faces {
        let mut f: Vec<usize> = Vec::new();
        for &vi in face {
            let v = remap[vi];
            if !f.contains(&v) {
                f.push(v);
            }
        }
        if f.len() < 3 {
            continue;
        }
        let mut sorted = f.clone();
        sorted.sort_unstable();
        if seen.insert(sorted) {
            faces.push(f);
        }
    }
    mesh.positions = sums.iter().map(|s| s.0 / s.2).collect();
    mesh.colors = sums.iter().map(|s| (s.1 / s.2).to_array()).collect();
    mesh.faces = faces.into();
    mesh.selected_faces.clear();
    mesh.selected_vertices.clear();
    mesh.selected_edges.clear();
}

/// Relax the selected faces' vertices toward their neighbours (whole mesh when nothing is selected).
pub fn smooth_vertices(mesh: &mut Mesh, strength: f32, iterations: usize) {
    let targets: HashSet<usize> = if mesh.selected_faces.is_empty() {
        (0..mesh.positions.len()).collect()
    } else {
        mesh.selected_faces
            .iter()
            .filter_map(|&f| mesh.faces.get(f))
            .flatten()
            .copied()
            .collect()
    };
    let key = |p: Vec3| ((p.x * 2000.0).round() as i64, (p.y * 2000.0).round() as i64, (p.z * 2000.0).round() as i64);
    for _ in 0..iterations.clamp(1, 50) {
        // Neighbours by welded position, so split vertices move together.
        let mut neighbours: HashMap<(i64, i64, i64), (Vec3, f32)> = HashMap::new();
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
// Multi-segment edge bevel, solidify, and bisect
// ---------------------------------------------------------------------------

/// Bevel sharp edges (dihedral angle >= `angle_deg`) or edges of selected faces with
/// `segments` (1 = flat chamfer, 2..=6 = rounded fillet). Uses sector partitioning around
/// every vertex so closed manifold solids stay watertight.
pub fn bevel_edges(
    mesh: &mut Mesh,
    width: f32,
    segments: usize,
    angle_deg: f32,
    selected_only: bool,
) -> Result<usize, String> {
    if !(width.is_finite() && width > 0.0) {
        return Err("bevel width must be positive".into());
    }
    let segments = segments.clamp(1, 6);
    weld(mesh, 1e-5);
    ensure_colors(mesh);

    // Map directed half-edge (u, v) -> face index, and undirected edge -> incident faces.
    let mut half_edge: HashMap<(usize, usize), usize> = HashMap::new();
    let mut edge_faces: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut vert_faces: Vec<Vec<usize>> = vec![Vec::new(); mesh.positions.len()];
    for (fi, face) in mesh.faces.iter().enumerate() {
        let n = face.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let (u, v) = (face[i], face[(i + 1) % n]);
            half_edge.insert((u, v), fi);
            edge_faces.entry(Mesh::canonical_edge(u, v)).or_default().push(fi);
            vert_faces[u].push(fi);
        }
    }

    let face_normals: Vec<Vec3> = (0..mesh.faces.len()).map(|fi| mesh.face_normal(fi)).collect();
    let cos_thresh = angle_deg.clamp(0.0, 180.0).to_radians().cos();
    let use_sel = selected_only && !mesh.selected_faces.is_empty();

    let mut beveled: HashSet<(usize, usize)> = HashSet::new();
    for (&edge, adj) in &edge_faces {
        if adj.len() != 2 {
            continue;
        }
        let (f0, f1) = (adj[0], adj[1]);
        if use_sel
            && !mesh.selected_faces.contains(&f0)
            && !mesh.selected_faces.contains(&f1)
        {
            continue;
        }
        let dot = face_normals[f0].dot(face_normals[f1]).clamp(-1.0, 1.0);
        if dot <= cos_thresh + 1e-5 {
            beveled.insert(edge);
        }
    }
    if beveled.is_empty() {
        return Ok(0);
    }

    // For every vertex v, partition its incident faces into sectors separated by beveled edges.
    // Two incident faces sharing a non-beveled edge belong to the same sector and therefore share
    // the exact same corner vertex at v (preventing cracks on smooth edges!).
    let vcount = mesh.positions.len();
    let mut new_positions: Vec<Vec3> = Vec::new();
    let mut new_colors: Vec<[f32; 3]> = Vec::new();
    let mut face_corner: HashMap<(usize, usize), usize> = HashMap::new(); // (fi, orig_v) -> new_vi
    let mut vert_bevel_degree = vec![0usize; vcount];

    for &(u, v) in &beveled {
        vert_bevel_degree[u] += 1;
        vert_bevel_degree[v] += 1;
    }

    // Helper: compute offset for a face `fi` at vertex `v` given which of its two edges at `v` are beveled.
    let face_inset_pos = |fi: usize, v: usize| -> Vec3 {
        let face = &mesh.faces[fi];
        let n = face.len();
        let pos = face.iter().position(|&x| x == v).unwrap();
        let prev = face[(pos + n - 1) % n];
        let next = face[(pos + 1) % n];
        let pv = mesh.positions[v];
        let ep = mesh.positions[prev] - pv;
        let en = mesh.positions[next] - pv;
        let lp = ep.length();
        let ln = en.length();
        let dp = ep.normalize_or_zero();
        let dn = en.normalize_or_zero();
        let bp = beveled.contains(&Mesh::canonical_edge(prev, v));
        let bn = beveled.contains(&Mesh::canonical_edge(v, next));
        let fnrm = face_normals[fi];
        let sin_a = dp.cross(dn).length().max(0.25);
        match (bp, bn) {
            (true, true) => {
                // Inward edge normals inside the face plane.
                let in_p = fnrm.cross(-dp).normalize_or_zero();
                let in_n = fnrm.cross(dn).normalize_or_zero();
                let bis = (in_p + in_n).normalize_or_zero();
                let denom = bis.dot(in_p).max(0.35);
                let max_d = lp.min(ln) * 0.42;
                let step = (width / denom).min(max_d);
                pv + bis * step
            }
            (true, false) => {
                let step = (width / sin_a).min(ln * 0.42);
                pv + dn * step
            }
            (false, true) => {
                let step = (width / sin_a).min(lp * 0.42);
                pv + dp * step
            }
            (false, false) => pv,
        }
    };

    for v in 0..vcount {
        let deg = vert_bevel_degree[v];
        if deg <= 1 {
            // Untouched vertex (or single beveled edge tapering cleanly to v).
            let ni = new_positions.len();
            new_positions.push(mesh.positions[v]);
            new_colors.push(mesh.colors[v]);
            for &fi in &vert_faces[v] {
                face_corner.insert((fi, v), ni);
            }
            continue;
        }
        // Build connected components (sectors) of vert_faces[v] across non-beveled edges incident to v.
        let incident = &vert_faces[v];
        let mut visited: HashSet<usize> = HashSet::new();
        for &seed in incident {
            if !visited.insert(seed) {
                continue;
            }
            let mut sector = vec![seed];
            let mut queue = vec![seed];
            while let Some(fi) = queue.pop() {
                let face = &mesh.faces[fi];
                let n = face.len();
                let idx = face.iter().position(|&x| x == v).unwrap();
                let prev = face[(idx + n - 1) % n];
                let next = face[(idx + 1) % n];
                for other_v in [prev, next] {
                    let e = Mesh::canonical_edge(v, other_v);
                    if beveled.contains(&e) {
                        continue;
                    }
                    if let Some(adj) = edge_faces.get(&e) {
                        for &nf in adj {
                            if visited.insert(nf) {
                                sector.push(nf);
                                queue.push(nf);
                            }
                        }
                    }
                }
            }
            // Average the inset positions of faces in this sector that actually touch a beveled edge at v.
            let mut sum = Vec3::ZERO;
            let mut count = 0.0_f32;
            for &fi in &sector {
                let face = &mesh.faces[fi];
                let n = face.len();
                let idx = face.iter().position(|&x| x == v).unwrap();
                let bp = beveled.contains(&Mesh::canonical_edge(face[(idx + n - 1) % n], v));
                let bn = beveled.contains(&Mesh::canonical_edge(v, face[(idx + 1) % n]));
                if bp || bn {
                    sum += face_inset_pos(fi, v);
                    count += 1.0;
                }
            }
            let pos = if count > 0.0 {
                sum / count
            } else {
                mesh.positions[v]
            };
            let ni = new_positions.len();
            new_positions.push(pos);
            new_colors.push(mesh.colors[v]);
            for &fi in &sector {
                face_corner.insert((fi, v), ni);
            }
        }
    }

    // 1) Rebuild all original faces with their inset corners.
    let mut new_faces: Vec<Vec<usize>> = Vec::with_capacity(mesh.faces.len() + beveled.len() * segments);
    for (fi, face) in mesh.faces.iter().enumerate() {
        let mut nf: Vec<usize> = face.iter().map(|&v| face_corner[&(fi, v)]).collect();
        nf.dedup();
        if nf.len() > 1 && nf.first() == nf.last() {
            nf.pop();
        }
        if nf.len() >= 3 {
            new_faces.push(nf);
        }
    }

    // 2) Build bevel strips for every beveled edge, and record exact directed corner-ring edges at each endpoint.
    let mut corner_next: HashMap<usize, HashMap<usize, usize>> = HashMap::new(); // orig_v -> (from_vi -> to_vi)
    let mut beveled_sorted: Vec<(usize, usize)> = beveled.iter().copied().collect();
    beveled_sorted.sort_unstable();

    for &(u, v) in &beveled_sorted {
        let (Some(&f_left), Some(&f_right)) = (half_edge.get(&(u, v)), half_edge.get(&(v, u))) else {
            continue;
        };
        let a0 = face_corner[&(f_left, u)];
        let a1 = face_corner[&(f_left, v)];
        let b0 = face_corner[&(f_right, u)];
        let b1 = face_corner[&(f_right, v)];

        let pu_orig = mesh.positions[u];
        let pv_orig = mesh.positions[v];
        let pa0 = new_positions[a0];
        let pb0 = new_positions[b0];
        let pa1 = new_positions[a1];
        let pb1 = new_positions[b1];

        let mut row_u = Vec::with_capacity(segments + 1);
        let mut row_v = Vec::with_capacity(segments + 1);
        row_u.push(a0);
        row_v.push(a1);
        for s in 1..segments {
            let t = s as f32 / segments as f32;
            let om = 1.0 - t;
            // Quadratic Bezier fillet through the original sharp edge vertex.
            if a0 == b0 {
                row_u.push(a0);
            } else {
                let p = pa0 * (om * om) + pu_orig * (2.0 * om * t) + pb0 * (t * t);
                let c = (Vec3::from_array(new_colors[a0]).lerp(Vec3::from_array(new_colors[b0]), t)).to_array();
                row_u.push(new_positions.len());
                new_positions.push(p);
                new_colors.push(c);
            }
            if a1 == b1 {
                row_v.push(a1);
            } else {
                let p = pa1 * (om * om) + pv_orig * (2.0 * om * t) + pb1 * (t * t);
                let c = (Vec3::from_array(new_colors[a1]).lerp(Vec3::from_array(new_colors[b1]), t)).to_array();
                row_v.push(new_positions.len());
                new_positions.push(p);
                new_colors.push(c);
            }
        }
        row_u.push(b0);
        row_v.push(b1);

        for s in 0..segments {
            let mut q = vec![row_v[s], row_u[s], row_u[s + 1], row_v[s + 1]];
            q.dedup();
            if q.len() > 1 && q.first() == q.last() {
                q.pop();
            }
            if q.len() >= 3 {
                new_faces.push(q);
            }
            // Strip edge at u goes row_u[s] -> row_u[s+1], so corner ring at u goes row_u[s+1] -> row_u[s].
            if row_u[s] != row_u[s + 1] {
                corner_next.entry(u).or_default().insert(row_u[s + 1], row_u[s]);
            }
            // Strip edge at v goes row_v[s+1] -> row_v[s], so corner ring at v goes row_v[s] -> row_v[s+1].
            if row_v[s] != row_v[s + 1] {
                corner_next.entry(v).or_default().insert(row_v[s], row_v[s + 1]);
            }
        }
    }

    // 3) Cap every vertex with >= 3 beveled edges by chaining its exact directed corner boundary.
    let mut corner_verts: Vec<usize> = corner_next.keys().copied().collect();
    corner_verts.sort_unstable();
    for v in corner_verts {
        if vert_bevel_degree[v] < 3 {
            continue;
        }
        let map = &corner_next[&v];
        let mut visited: HashSet<usize> = HashSet::new();
        let mut starts: Vec<usize> = map.keys().copied().collect();
        starts.sort_unstable();
        for start in starts {
            if visited.contains(&start) {
                continue;
            }
            let mut ring = vec![start];
            visited.insert(start);
            let mut cur = start;
            let mut closed = false;
            while let Some(&nxt) = map.get(&cur) {
                if nxt == start {
                    closed = true;
                    break;
                }
                if !visited.insert(nxt) {
                    break;
                }
                ring.push(nxt);
                cur = nxt;
            }
            if !closed || ring.len() < 3 {
                continue;
            }
            if segments == 1 && ring.len() <= 4 {
                new_faces.push(ring);
            } else {
                let avg = ring.iter().map(|&i| new_positions[i]).sum::<Vec3>() / ring.len() as f32;
                let apex_pos = if segments == 1 {
                    avg
                } else {
                    avg.lerp(mesh.positions[v], 0.38)
                };
                let apex = new_positions.len();
                new_positions.push(apex_pos);
                new_colors.push(mesh.colors[v]);
                for i in 0..ring.len() {
                    new_faces.push(vec![apex, ring[i], ring[(i + 1) % ring.len()]]);
                }
            }
        }
    }

    mesh.positions = new_positions.into();
    mesh.colors = new_colors.into();
    mesh.faces = new_faces.into();
    mesh.selected_faces.clear();
    mesh.selected_vertices.clear();
    mesh.selected_edges.clear();
    mesh.recalculate_normals();
    mesh.bump_version();
    Ok(beveled.len())
}

/// Give an open surface (or selected faces) wall `thickness`.
/// `offset` in `-1..=1`: -1 pushes inward only, 0 centers on the surface, +1 pushes outward only.
pub fn solidify(mesh: &mut Mesh, thickness: f32, offset: f32, selected_only: bool) -> Result<usize, String> {
    if !(thickness.is_finite() && thickness > 1e-6) {
        return Err("solidify thickness must be positive".into());
    }
    weld(mesh, 1e-5);
    ensure_colors(mesh);

    let targets: HashSet<usize> = if selected_only && !mesh.selected_faces.is_empty() {
        mesh.selected_faces
            .iter()
            .copied()
            .filter(|&f| f < mesh.faces.len())
            .collect()
    } else {
        (0..mesh.faces.len()).collect()
    };
    if targets.is_empty() {
        return Err("mesh has no faces to solidify".into());
    }

    // Area-weighted vertex normals across targeted faces.
    let mut vnorm = vec![Vec3::ZERO; mesh.positions.len()];
    for &fi in &targets {
        let face = &mesh.faces[fi];
        let n = mesh.face_normal(fi) * mesh.face_area(fi).max(1e-6);
        for &vi in face {
            vnorm[vi] += n;
        }
    }
    for n in &mut vnorm {
        *n = n.normalize_or(Vec3::Y);
    }

    let off = offset.clamp(-1.0, 1.0);
    let outer_shift = thickness * (off + 1.0) * 0.5;
    let inner_shift = thickness * (off - 1.0) * 0.5;

    // Collect directed edges of targeted faces to detect open rims.
    let mut directed: HashSet<(usize, usize)> = HashSet::new();
    let mut used_verts: HashSet<usize> = HashSet::new();
    for &fi in &targets {
        let f = &mesh.faces[fi];
        for i in 0..f.len() {
            used_verts.insert(f[i]);
            directed.insert((f[i], f[(i + 1) % f.len()]));
        }
    }

    // Build outer & inner vertex tables for targeted vertices.
    let mut outer_map: HashMap<usize, usize> = HashMap::new();
    let mut inner_map: HashMap<usize, usize> = HashMap::new();
    let mut positions = mesh.positions.to_vec();
    let mut colors = mesh.colors.to_vec();

    let mut used_sorted: Vec<usize> = used_verts.into_iter().collect();
    used_sorted.sort_unstable();
    let full_mesh = targets.len() == mesh.faces.len();
    for vi in used_sorted {
        let p = mesh.positions[vi];
        let n = vnorm[vi];
        let c = mesh.colors[vi];
        let oi = if full_mesh {
            positions[vi] = p + n * outer_shift;
            vi
        } else {
            let idx = positions.len();
            positions.push(p + n * outer_shift);
            colors.push(c);
            idx
        };
        let ii = positions.len();
        positions.push(p + n * inner_shift);
        colors.push(c);
        outer_map.insert(vi, oi);
        inner_map.insert(vi, ii);
    }

    let mut faces: Vec<Vec<usize>> = if full_mesh {
        Vec::with_capacity(mesh.faces.len() * 2)
    } else {
        mesh.faces
            .iter()
            .enumerate()
            .filter(|(fi, _)| !targets.contains(fi))
            .map(|(_, f)| f.clone())
            .collect()
    };

    let mut target_list: Vec<usize> = targets.iter().copied().collect();
    target_list.sort_unstable();
    for fi in target_list {
        let f = &mesh.faces[fi];
        // Outer shell preserves winding; inner shell reverses winding.
        faces.push(f.iter().map(|&v| outer_map[&v]).collect());
        faces.push(f.iter().rev().map(|&v| inner_map[&v]).collect());
    }

    // Stitch every open boundary edge (u -> v) where (v -> u) is absent.
    let mut boundary: Vec<(usize, usize)> = directed
        .iter()
        .copied()
        .filter(|&(u, v)| !directed.contains(&(v, u)))
        .collect();
    boundary.sort_unstable();
    let rim_count = boundary.len();
    for (u, v) in boundary {
        // Outer face has u -> v, inner face has v -> u; rim quad opposes both:
        // outer(v) -> outer(u) -> inner(u) -> inner(v).
        faces.push(vec![outer_map[&v], outer_map[&u], inner_map[&u], inner_map[&v]]);
    }

    mesh.positions = positions.into();
    mesh.colors = colors.into();
    mesh.faces = faces.into();
    mesh.selected_faces.clear();
    mesh.selected_vertices.clear();
    mesh.selected_edges.clear();
    if full_mesh && check_mesh(mesh).inside_out {
        flip_faces(mesh);
    }
    mesh.recalculate_normals();
    mesh.bump_version();
    Ok(rim_count)
}

/// Slice a mesh along a plane `(plane_point, plane_normal)` in local space.
/// Optionally removes the positive side (`clear_outer`) or negative side (`clear_inner`),
/// and caps the cut cross-section when `fill` is true and one side is removed.
/// Returns `(faces_before, faces_after, cut_edges)`.
pub fn bisect_mesh(
    mesh: &mut Mesh,
    plane_point: Vec3,
    plane_normal: Vec3,
    clear_inner: bool,
    clear_outer: bool,
    fill: bool,
) -> Result<(usize, usize, usize), String> {
    let n = plane_normal.normalize_or_zero();
    if !plane_point.is_finite() || n.length_squared() < 0.5 {
        return Err("bisect needs a finite plane_point and non-zero plane_normal".into());
    }
    if clear_inner && clear_outer {
        return Err("cannot set both clear_inner and clear_outer".into());
    }
    weld(mesh, 1e-5);
    ensure_colors(mesh);
    let before = mesh.faces.len();
    const PLANE_EPS: f32 = 1e-5;

    let mut positions = mesh.positions.to_vec();
    let mut colors = mesh.colors.to_vec();
    let dist = |p: Vec3| (p - plane_point).dot(n);
    let mut edge_cut: HashMap<(usize, usize), usize> = HashMap::new();

    let mut cut_vertex = |a: usize, b: usize, da: f32, db: f32, positions: &mut Vec<Vec3>, colors: &mut Vec<[f32; 3]>| -> usize {
        let key = Mesh::canonical_edge(a, b);
        if let Some(&idx) = edge_cut.get(&key) {
            return idx;
        }
        let t = (da / (da - db)).clamp(0.0, 1.0);
        let p = positions[a].lerp(positions[b], t);
        let c = Vec3::from_array(colors[a]).lerp(Vec3::from_array(colors[b]), t).to_array();
        let idx = positions.len();
        positions.push(p);
        colors.push(c);
        edge_cut.insert(key, idx);
        idx
    };

    let mut new_faces: Vec<Vec<usize>> = Vec::with_capacity(mesh.faces.len());

    for face in &mesh.faces {
        if face.len() < 3 {
            continue;
        }
        let ds: Vec<f32> = face.iter().map(|&vi| dist(positions[vi])).collect();
        let any_pos = ds.iter().any(|&d| d > PLANE_EPS);
        let any_neg = ds.iter().any(|&d| d < -PLANE_EPS);
        if !any_pos && !any_neg {
            // Coplanar face: keep unless both sides are cleared (already rejected).
            if !clear_outer || !clear_inner {
                new_faces.push(face.clone());
            }
            continue;
        }
        if !any_neg {
            if !clear_outer {
                new_faces.push(face.clone());
            }
            continue;
        }
        if !any_pos {
            if !clear_inner {
                new_faces.push(face.clone());
            }
            continue;
        }

        // Straddling face: clip into positive side (d >= 0) and negative side (d <= 0).
        let mut pos_poly = Vec::new();
        let mut neg_poly = Vec::new();
        let m = face.len();
        for i in 0..m {
            let (a, b) = (face[i], face[(i + 1) % m]);
            let (da, db) = (ds[i], ds[(i + 1) % m]);
            if da >= -PLANE_EPS {
                pos_poly.push(a);
            }
            if da <= PLANE_EPS {
                neg_poly.push(a);
            }
            if (da > PLANE_EPS && db < -PLANE_EPS) || (da < -PLANE_EPS && db > PLANE_EPS) {
                let c = cut_vertex(a, b, da, db, &mut positions, &mut colors);
                pos_poly.push(c);
                neg_poly.push(c);
            }
        }
        let dedup_ring = |mut r: Vec<usize>| -> Vec<usize> {
            r.dedup();
            while r.len() > 1 && r.first() == r.last() {
                r.pop();
            }
            r
        };
        let pos_poly = dedup_ring(pos_poly);
        let neg_poly = dedup_ring(neg_poly);

        if !clear_outer && pos_poly.len() >= 3 {
            new_faces.push(pos_poly);
        }
        if !clear_inner && neg_poly.len() >= 3 {
            new_faces.push(neg_poly);
        }
    }

    // Collect every open boundary edge lying on the cut plane (handles both clipped straddling
    // faces and unclipped faces that happened to touch the cut plane along an original edge).
    let mut directed: HashSet<(usize, usize)> = HashSet::new();
    for f in &new_faces {
        for i in 0..f.len() {
            directed.insert((f[i], f[(i + 1) % f.len()]));
        }
    }
    let mut cut_segments: Vec<(usize, usize)> = directed
        .iter()
        .copied()
        .filter(|&(u, v)| {
            !directed.contains(&(v, u))
                && dist(positions[u]).abs() <= 1e-4
                && dist(positions[v]).abs() <= 1e-4
        })
        .collect();
    cut_segments.sort_unstable();
    let cut_count = cut_segments.len();
    if fill && (clear_inner ^ clear_outer) && !cut_segments.is_empty() {
        // Chain directed boundary edges (reversed, so cap opposes the kept faces' cut edges).
        let mut next_map: HashMap<usize, Vec<usize>> = HashMap::new();
        for &(u, v) in &cut_segments {
            next_map.entry(v).or_default().push(u);
        }
        let mut loops: Vec<Vec<usize>> = Vec::new();
        let mut used: HashSet<(usize, usize)> = HashSet::new();
        let mut keys: Vec<usize> = next_map.keys().copied().collect();
        keys.sort_unstable();
        for start in keys {
            let Some(nbrs) = next_map.get(&start) else { continue };
            for &first_next in nbrs {
                if used.contains(&(start, first_next)) {
                    continue;
                }
                let mut ring = vec![start];
                used.insert((start, first_next));
                let mut cur = first_next;
                let mut closed = false;
                while ring.len() <= cut_segments.len() + 1 {
                    if cur == start {
                        closed = true;
                        break;
                    }
                    ring.push(cur);
                    let nxt = next_map
                        .get(&cur)
                        .and_then(|v| v.iter().copied().find(|&cand| !used.contains(&(cur, cand))));
                    let Some(nxt) = nxt else { break };
                    used.insert((cur, nxt));
                    cur = nxt;
                }
                if closed && ring.len() >= 3 {
                    loops.push(ring);
                }
            }
        }

        // Project loops onto an orthonormal basis (u, v) in the cut plane such that u × v = cap_normal.
        let cap_normal = if clear_outer { n } else { -n };
        let helper = if cap_normal.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
        let basis_u = helper.cross(cap_normal).normalize();
        let basis_v = cap_normal.cross(basis_u).normalize();
        let project = |vi: usize| -> Vec2 {
            let d = positions[vi] - plane_point;
            Vec2::new(d.dot(basis_u), d.dot(basis_v))
        };

        // Group outer loops (positive 2D area) with any enclosed hole loops (negative 2D area).
        let loop_2d: Vec<Vec<Vec2>> = loops.iter().map(|r| r.iter().map(|&vi| project(vi)).collect()).collect();
        let areas: Vec<f32> = loop_2d.iter().map(|p| polygon_area(p)).collect();
        let mut assigned_hole = vec![false; loops.len()];
        let point_in_poly = |pt: Vec2, poly: &[Vec2]| -> bool {
            let mut inside = false;
            let n = poly.len();
            for i in 0..n {
                let (a, b) = (poly[i], poly[(i + 1) % n]);
                if ((a.y > pt.y) != (b.y > pt.y))
                    && (pt.x < (b.x - a.x) * (pt.y - a.y) / (b.y - a.y) + a.x)
                {
                    inside = !inside;
                }
            }
            inside
        };

        for (oi, outer_ring) in loops.iter().enumerate() {
            if areas[oi] <= 1e-9 {
                continue;
            }
            let mut hole_2d: Vec<Vec<Vec2>> = Vec::new();
            let mut flat_indices: Vec<usize> = outer_ring.clone();
            for (hi, hole_ring) in loops.iter().enumerate() {
                if hi == oi || assigned_hole[hi] || areas[hi] >= -1e-9 {
                    continue;
                }
                if point_in_poly(loop_2d[hi][0], &loop_2d[oi]) {
                    assigned_hole[hi] = true;
                    hole_2d.push(loop_2d[hi].clone());
                    flat_indices.extend_from_slice(hole_ring);
                }
            }
            if let Ok((_, tris)) = triangulate_polygon_with_holes(&loop_2d[oi], &hole_2d) {
                for t in tris {
                    let tri = vec![flat_indices[t[0]], flat_indices[t[1]], flat_indices[t[2]]];
                    let a = positions[tri[0]];
                    let tri_n = (positions[tri[1]] - a).cross(positions[tri[2]] - a);
                    if tri_n.dot(cap_normal) < 0.0 {
                        new_faces.push(vec![tri[0], tri[2], tri[1]]);
                    } else {
                        new_faces.push(tri);
                    }
                }
            }
        }
    }

    mesh.positions = positions.into();
    mesh.colors = colors.into();
    mesh.faces = new_faces.into();
    mesh.selected_faces.clear();
    mesh.selected_vertices.clear();
    mesh.selected_edges.clear();
    weld(mesh, 1e-5);
    Ok((before, mesh.faces.len(), cut_count))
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
            ((i.x as i32 + dx) as u32).wrapping_mul(374_761_393)
                ^ ((i.y as i32 + dy) as u32).wrapping_mul(668_265_263)
                ^ ((i.z as i32 + dz) as u32).wrapping_mul(2_147_483_647)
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
        let set: HashSet<usize> = mesh
            .selected_faces
            .iter()
            .filter_map(|&f| mesh.faces.get(f))
            .flatten()
            .copied()
            .collect();
        let mut v: Vec<usize> = set.into_iter().collect();
        v.sort_unstable();
        v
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
            // Compute welded vertex normals so split vertices never tear apart under displacement.
            let key = |p: Vec3| {
                (
                    (p.x * 2000.0).round() as i64,
                    (p.y * 2000.0).round() as i64,
                    (p.z * 2000.0).round() as i64,
                )
            };
            let mut norm_map: HashMap<(i64, i64, i64), Vec3> = HashMap::new();
            for (fi, face) in mesh.faces.iter().enumerate() {
                let fnrm = mesh.face_normal(fi) * mesh.face_area(fi).max(1e-6);
                for &vi in face {
                    *norm_map.entry(key(mesh.positions[vi])).or_default() += fnrm;
                }
            }
            let old = mesh.positions.clone();
            for &i in &targets {
                let p = old[i];
                let dir = norm_map
                    .get(&key(p))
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
        let n = normal_mat
            .transform_vector3(surface.face_normal(fi))
            .normalize_or_zero();
        if opts.min_normal_y.is_some_and(|m| n.y < m) {
            continue;
        }
        let p0 = model.transform_point3(surface.positions[face[0]]);
        for i in 1..face.len() - 1 {
            let p1 = model.transform_point3(surface.positions[face[i]]);
            let p2 = model.transform_point3(surface.positions[face[i + 1]]);
            let area = (p1 - p0).cross(p2 - p0).length() * 0.5;
            if area > 1e-10 {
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
        let align = if opts.align_to_normal {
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
    let key = |p: Vec3| ((p.x * 2000.0).round() as i64, (p.y * 2000.0).round() as i64, (p.z * 2000.0).round() as i64);
    let mut edges: HashMap<((i64, i64, i64), (i64, i64, i64)), usize> = HashMap::new();
    let mut directed: HashMap<((i64, i64, i64), (i64, i64, i64)), usize> = HashMap::new();
    let mut degenerate = 0;
    for (fi, face) in mesh.faces.iter().enumerate() {
        if face.len() < 3 || mesh.face_area(fi) < 1e-10 {
            degenerate += 1;
            continue;
        }
        for i in 0..face.len() {
            let (a, b) = (key(mesh.positions[face[i]]), key(mesh.positions[face[(i + 1) % face.len()]]));
            if a == b {
                continue;
            }
            *edges.entry(if a <= b { (a, b) } else { (b, a) }).or_default() += 1;
            *directed.entry((a, b)).or_default() += 1;
        }
    }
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
        inconsistent_edges: directed.values().filter(|&&c| c > 1).count(),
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
        let (before, after) = decimate(&mut sphere, 0.3);
        assert!(after < before && after > 20, "{before} -> {after}");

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
        let m = extrude_profile_ex(&outer, &[hole_a.clone(), hole_b.clone()], 1.0, 1.0, 0.0, 1, true, 0.0, 1, [0.8; 3]).unwrap();
        let r = check_mesh(&m);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "{r:?}");
        assert!((r.signed_volume - 14.2).abs() < 1e-2, "vol={}", r.signed_volume);

        // With smooth 2-segment cap bevel and holes.
        let mb = extrude_profile_ex(&outer, &[hole_a, hole_b], 1.0, 1.0, 0.0, 1, true, 0.1, 2, [0.8; 3]).unwrap();
        let rb = check_mesh(&mb);
        assert!(rb.watertight && !rb.inside_out && rb.inconsistent_edges == 0, "{rb:?}");
        assert!(rb.signed_volume > 12.0 && rb.signed_volume < 14.2, "vol={}", rb.signed_volume);
    }

    #[test]
    fn bevel_edges_keeps_solids_watertight_across_segments() {
        for segs in [1usize, 2, 3] {
            let mut cube = Mesh::cube(2.0);
            let n = bevel_edges(&mut cube, 0.15, segs, 30.0, false).unwrap();
            assert_eq!(n, 12);
            let r = check_mesh(&cube);
            assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "cube segs={segs}: {r:?}");
            assert!(r.signed_volume > 6.5 && r.signed_volume < 8.0, "vol={}", r.signed_volume);
        }

        // Cylinder: only top/bottom rims are sharp (side edges are 22.5 deg < 35 deg).
        let mut cyl = Mesh::cylinder(1.0, 2.0, 16);
        let rim = bevel_edges(&mut cyl, 0.08, 2, 35.0, false).unwrap();
        assert_eq!(rim, 32);
        let r = check_mesh(&cyl);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "cyl: {r:?}");
    }

    #[test]
    fn solidify_closes_open_surfaces() {
        let mut plane = Mesh::plane(2.0, 3);
        assert!(!check_mesh(&plane).watertight);
        let rim = solidify(&mut plane, 0.2, 0.0, false).unwrap();
        assert!(rim > 0);
        let r = check_mesh(&plane);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "{r:?}");
        assert!((r.signed_volume - 2.0 * 2.0 * 0.2).abs() < 1e-2, "vol={}", r.signed_volume);
    }

    #[test]
    fn bisect_mesh_slices_and_caps_cleanly() {
        let mut cube = Mesh::cube(2.0);
        let (_, _, cuts) = bisect_mesh(&mut cube, Vec3::ZERO, Vec3::new(1.0, 1.0, 0.0), false, true, true).unwrap();
        assert!(cuts >= 4);
        let r = check_mesh(&cube);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "{r:?}");
        assert!((r.signed_volume - 4.0).abs() < 0.05, "half cube vol={}", r.signed_volume);

        // Slice a hollow prism with a hole: cap must preserve the hole!
        let outer = [
            Vec2::new(-2.0, -2.0),
            Vec2::new(2.0, -2.0),
            Vec2::new(2.0, 2.0),
            Vec2::new(-2.0, 2.0),
        ];
        let hole = vec![
            Vec2::new(-1.0, -1.0),
            Vec2::new(1.0, -1.0),
            Vec2::new(1.0, 1.0),
            Vec2::new(-1.0, 1.0),
        ];
        let mut hollow = extrude_profile_ex(&outer, &[hole], 2.0, 1.0, 0.0, 1, true, 0.0, 1, [0.8; 3]).unwrap();
        bisect_mesh(&mut hollow, Vec3::new(0.0, 1.0, 0.0), Vec3::Y, false, true, true).unwrap();
        let rh = check_mesh(&hollow);
        assert!(rh.watertight && !rh.inside_out && rh.inconsistent_edges == 0, "{rh:?}");
        // Cross section area = 16 - 4 = 12, remaining height = 1.0 => vol = 12.0.
        assert!((rh.signed_volume - 12.0).abs() < 0.05, "hollow vol={}", rh.signed_volume);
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
