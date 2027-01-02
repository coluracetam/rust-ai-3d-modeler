//! Bounding volume hierarchy over a part's triangles: closest point, ray, inside / outside and
//! part to part queries. Used by the texture baker, the voxel tools and the search for floating
//! parts.
use glam::Vec3;

/// Barycentric coordinates of the point of triangle `abc` closest to `p`.
pub fn closest_bary(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> [f32; 3] {
    let (ab, ac, ap) = (b - a, c - a, p - a);
    let (d1, d2) = (ab.dot(ap), ac.dot(ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = p - b;
    let (d3, d4) = (ab.dot(bp), ac.dot(bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let result = (|| {
        let vc = d1 * d4 - d3 * d2;
        if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            let v = d1 / (d1 - d3);
            return [1.0 - v, v, 0.0];
        }
        let cp = p - c;
        let (d5, d6) = (ab.dot(cp), ac.dot(cp));
        if d6 >= 0.0 && d5 <= d6 {
            return [0.0, 0.0, 1.0];
        }
        let vb = d5 * d2 - d1 * d6;
        if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            let w = d2 / (d2 - d6);
            return [1.0 - w, 0.0, w];
        }
        let va = d3 * d6 - d5 * d4;
        if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
            let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
            return [0.0, 1.0 - w, w];
        }
        let denom = 1.0 / (va + vb + vc);
        let (v, w) = (vb * denom, vc * denom);
        [1.0 - v - w, v, w]
    })();
    if result.iter().all(|x| x.is_finite()) { result } else { [1.0, 0.0, 0.0] }
}

/// Whether the segment from `p` to `q` goes through triangle `abc`.
fn pierces(p: Vec3, q: Vec3, [a, b, c]: [Vec3; 3]) -> bool {
    let normal = (b - a).cross(c - a);
    // Looking at the side of each end first keeps rounding out of it: along a segment that runs
    // beside the triangle, the place where it meets the plane is noise and can be anywhere.
    let (from, to) = (normal.dot(p - a), normal.dot(q - a));
    if (from > 0.0 && to > 0.0) || (from < 0.0 && to < 0.0) || from == to {
        return false;
    }
    let at = p + (q - p) * (from / (from - to));
    let within = |a: Vec3, b: Vec3| (b - a).cross(at - a).dot(normal) >= 0.0;
    within(a, b) && within(b, c) && within(c, a)
}

/// Squared distance between the segments `p1 q1` and `p2 q2`.
fn segment_gap(p1: Vec3, q1: Vec3, p2: Vec3, q2: Vec3) -> f32 {
    let (d1, d2, r) = (q1 - p1, q2 - p2, p1 - p2);
    let (a, e, f) = (d1.length_squared(), d2.length_squared(), d2.dot(r));
    let share = |n: f32, d: f32| if d > 0.0 { (n / d).clamp(0.0, 1.0) } else { 0.0 };
    let (b, c) = (d1.dot(d2), d1.dot(r));
    // Closest place on the first line, then on the second, then on the first again in case the
    // second one ended earlier.
    let mut s = share(b * f - c * e, a * e - b * b);
    let t = share(b * s + f, e);
    s = share(b * t - c, a);
    (p1 + d1 * s).distance_squared(p2 + d2 * t)
}

/// Squared distance between two triangles, 0 where they cross.
fn triangle_gap(s: [Vec3; 3], t: [Vec3; 3]) -> f32 {
    let edges = |[a, b, c]: [Vec3; 3]| [(a, b), (b, c), (c, a)];
    if edges(s).iter().any(|&(p, q)| pierces(p, q, t)) || edges(t).iter().any(|&(p, q)| pierces(p, q, s)) {
        return 0.0;
    }
    let to_face = |p: Vec3, [a, b, c]: [Vec3; 3]| {
        let bary = closest_bary(p, a, b, c);
        p.distance_squared(a * bary[0] + b * bary[1] + c * bary[2])
    };
    let mut gap = f32::INFINITY;
    for i in 0..3 {
        gap = gap.min(to_face(s[i], t)).min(to_face(t[i], s));
    }
    for (p1, q1) in edges(s) {
        for (p2, q2) in edges(t) {
            gap = gap.min(segment_gap(p1, q1, p2, q2));
        }
    }
    gap
}

#[derive(Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// Leaf: first triangle. Inner node: index of the second child (the first follows it).
    a: u32,
    /// Leaf: triangle count. Inner node: 0.
    count: u32,
}

/// Bounding volume hierarchy over triangles, for closest-point and ray queries.
pub struct Bvh {
    nodes: Vec<Node>,
    /// Triangles in leaf order.
    tris: Vec<[u32; 3]>,
    /// Original index of each triangle in leaf order.
    order: Vec<u32>,
}

impl Bvh {
    const LEAF: usize = 8;

    pub fn new(positions: &[Vec3], tris: &[[u32; 3]]) -> Self {
        let centroids: Vec<Vec3> = tris
            .iter()
            .map(|t| (positions[t[0] as usize] + positions[t[1] as usize] + positions[t[2] as usize]) / 3.0)
            .collect();
        let mut order: Vec<u32> = (0..tris.len() as u32).collect();
        let mut nodes = Vec::with_capacity(tris.len() / 3 + 1);
        if !order.is_empty() {
            Self::build(positions, tris, &centroids, &mut order, 0, &mut nodes);
        }
        Self { nodes, tris: order.iter().map(|&i| tris[i as usize]).collect(), order }
    }

    fn build(
        positions: &[Vec3],
        tris: &[[u32; 3]],
        centroids: &[Vec3],
        order: &mut [u32],
        first: usize,
        nodes: &mut Vec<Node>,
    ) {
        let (mut min, mut max) = (Vec3::splat(f32::INFINITY), Vec3::splat(f32::NEG_INFINITY));
        let (mut cmin, mut cmax) = (min, max);
        for &t in order.iter() {
            for &v in &tris[t as usize] {
                min = min.min(positions[v as usize]);
                max = max.max(positions[v as usize]);
            }
            cmin = cmin.min(centroids[t as usize]);
            cmax = cmax.max(centroids[t as usize]);
        }
        let index = nodes.len();
        nodes.push(Node { min, max, a: first as u32, count: order.len() as u32 });
        let spread = cmax - cmin;
        if order.len() <= Self::LEAF || spread.max_element() <= 0.0 {
            return;
        }
        let axis = if spread.x >= spread.y && spread.x >= spread.z {
            0
        } else if spread.y >= spread.z {
            1
        } else {
            2
        };
        let half = order.len() / 2;
        order.select_nth_unstable_by(half, |&a, &b| {
            centroids[a as usize][axis].total_cmp(&centroids[b as usize][axis])
        });
        let (left, right) = order.split_at_mut(half);
        Self::build(positions, tris, centroids, left, first, nodes);
        nodes[index].a = nodes.len() as u32;
        nodes[index].count = 0;
        Self::build(positions, tris, centroids, right, first + half, nodes);
    }

    /// The triangle closest to `p` and the barycentric coordinates of the closest point.
    /// Surfaces facing away from `normal` count as twice as far, so the outside of a thin
    /// sheet is not painted with its inside.
    pub fn closest(&self, positions: &[Vec3], p: Vec3, normal: Vec3) -> Option<(usize, [f32; 3])> {
        if self.nodes.is_empty() {
            return None;
        }
        let box_distance = |node: &Node| (p - p.clamp(node.min, node.max)).length_squared();
        let mut best = f32::INFINITY;
        let mut hit = None;
        let mut stack = [(0u32, 0.0f32); 64];
        let mut top = 1;
        stack[0] = (0, box_distance(&self.nodes[0]));
        while top > 0 {
            top -= 1;
            let (index, distance) = stack[top];
            if distance >= best {
                continue;
            }
            let node = &self.nodes[index as usize];
            if node.count > 0 {
                for i in node.a as usize..(node.a + node.count) as usize {
                    let tri = self.tris[i];
                    let [a, b, c] = tri.map(|v| positions[v as usize]);
                    let bary = closest_bary(p, a, b, c);
                    let q = a * bary[0] + b * bary[1] + c * bary[2];
                    let mut d = (p - q).length_squared();
                    if (b - a).cross(c - a).dot(normal) < 0.0 {
                        d = d * 4.0 + 1e-12;
                    }
                    if d < best {
                        best = d;
                        hit = Some((self.order[i] as usize, bary));
                    }
                }
                continue;
            }
            let (left, right) = (index + 1, node.a);
            let (dl, dr) = (box_distance(&self.nodes[left as usize]), box_distance(&self.nodes[right as usize]));
            // The nearer child is pushed last so it is visited first.
            let (near, far) = if dl <= dr { ((left, dl), (right, dr)) } else { ((right, dr), (left, dl)) };
            if top + 2 <= stack.len() {
                stack[top] = far;
                stack[top + 1] = near;
                top += 2;
            }
        }
        hit
    }

    /// The distance between this surface and `other`, 0 where they cross. `None` when it is more
    /// than `limit`. Stops looking at the first place that is no further than `enough`.
    pub fn gap(&self, positions: &[Vec3], other: &Bvh, other_positions: &[Vec3], enough: f32, limit: f32) -> Option<f32> {
        if self.nodes.is_empty() || other.nodes.is_empty() {
            return None;
        }
        let between = |a: &Node, b: &Node| (a.min - b.max).max(b.min - a.max).max(Vec3::ZERO).length_squared();
        let size = |n: &Node| (n.max - n.min).length_squared();
        let mut best = limit * limit;
        let mut found = false;
        let mut stack = vec![(0u32, 0u32, between(&self.nodes[0], &other.nodes[0]))];
        while let Some((i, j, distance)) = stack.pop() {
            if distance > best || (found && distance == best) {
                continue;
            }
            let (a, b) = (&self.nodes[i as usize], &other.nodes[j as usize]);
            if a.count > 0 && b.count > 0 {
                for s in &self.tris[a.a as usize..(a.a + a.count) as usize] {
                    let s = s.map(|v| positions[v as usize]);
                    for t in &other.tris[b.a as usize..(b.a + b.count) as usize] {
                        let gap = triangle_gap(s, t.map(|v| other_positions[v as usize]));
                        if gap <= best {
                            (best, found) = (gap, true);
                            if best <= enough * enough {
                                return Some(best.sqrt());
                            }
                        }
                    }
                }
                continue;
            }
            // Open the larger box, and look into the nearer half of it first.
            let halves = if b.count > 0 || (a.count == 0 && size(a) >= size(b)) {
                [(i + 1, j), (a.a, j)]
            } else {
                [(i, j + 1), (i, b.a)]
            };
            let mut next = halves.map(|(i, j)| (i, j, between(&self.nodes[i as usize], &other.nodes[j as usize])));
            if next[0].2 < next[1].2 {
                next.swap(0, 1);
            }
            stack.extend(next);
        }
        found.then(|| best.sqrt())
    }

    /// Whether a ray from `origin` along `direction` meets any triangle, from either side.
    pub fn blocked(&self, positions: &[Vec3], origin: Vec3, direction: Vec3) -> bool {
        if self.nodes.is_empty() {
            return false;
        }
        let inverse = direction.recip();
        // Distance at which the ray enters a node's box, or infinity when it misses.
        let entry = |node: &Node| {
            let mut near = 0.0f32;
            let mut far = f32::INFINITY;
            for k in 0..3 {
                let d = direction[k];
                let o = origin[k];
                if d == 0.0 {
                    if o < node.min[k] || o > node.max[k] {
                        return f32::INFINITY;
                    }
                } else {
                    let mut t0 = (node.min[k] - o) * inverse[k];
                    let mut t1 = (node.max[k] - o) * inverse[k];
                    if t0 > t1 {
                        std::mem::swap(&mut t0, &mut t1);
                    }
                    near = near.max(t0);
                    far = far.min(t1);
                    if far < near {
                        return f32::INFINITY;
                    }
                }
            }
            near
        };
        if entry(&self.nodes[0]).is_infinite() {
            return false;
        }
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let index = stack[top];
            let node = &self.nodes[index as usize];
            if node.count > 0 {
                for tri in &self.tris[node.a as usize..(node.a + node.count) as usize] {
                    let [a, b, c] = tri.map(|v| positions[v as usize]);
                    let (e1, e2) = (b - a, c - a);
                    let h = direction.cross(e2);
                    let det = e1.dot(h);
                    if det.abs() < 1e-20 {
                        continue;
                    }
                    let s = origin - a;
                    let u = s.dot(h) / det;
                    if !(0.0..=1.0).contains(&u) {
                        continue;
                    }
                    let q = s.cross(e1);
                    let v = direction.dot(q) / det;
                    if v < 0.0 || u + v > 1.0 {
                        continue;
                    }
                    if e2.dot(q) / det > 0.0 {
                        return true;
                    }
                }
                continue;
            }
            // Nearest box first: what hides a surface is usually right next to it.
            let (left, right) = (index + 1, node.a);
            let (tl, tr) = (entry(&self.nodes[left as usize]), entry(&self.nodes[right as usize]));
            let (near, far, t_far) = if tl <= tr { (left, right, tr) } else { (right, left, tl) };
            if top + 2 <= stack.len() {
                if t_far.is_finite() {
                    stack[top] = far;
                    top += 1;
                }
                if tl.min(tr).is_finite() {
                    stack[top] = near;
                    top += 1;
                }
            }
        }
        false
    }
}

/// A node seen from far away: its triangles summed into one flat patch.
struct Patch {
    centre: Vec3,
    /// Sum of the triangles' normals, each as long as the triangle's area.
    normal: Vec3,
    radius: f32,
}

/// Generalised winding numbers over a `Bvh`: how many times the surface wraps around a point.
/// About 1 inside a closed part, 2 where two closed pieces overlap and 0 outside. It changes
/// smoothly across holes, so a part does not have to be watertight.
pub struct Winding<'a> {
    bvh: &'a Bvh,
    positions: &'a [Vec3],
    /// One per node.
    patches: Vec<Patch>,
}

impl<'a> Winding<'a> {
    /// Nodes further away than this many times their radius count as one patch.
    const FAR: f32 = 2.5;

    pub fn new(bvh: &'a Bvh, positions: &'a [Vec3]) -> Self {
        // Children come after their parent, so going backwards finds them finished.
        let mut sums = vec![(Vec3::ZERO, Vec3::ZERO, 0.0f32); bvh.nodes.len()];
        for (i, node) in bvh.nodes.iter().enumerate().rev() {
            sums[i] = if node.count > 0 {
                let mut sum = (Vec3::ZERO, Vec3::ZERO, 0.0);
                for tri in &bvh.tris[node.a as usize..(node.a + node.count) as usize] {
                    let [a, b, c] = tri.map(|v| positions[v as usize]);
                    let normal = (b - a).cross(c - a) * 0.5;
                    let area = normal.length();
                    sum = (sum.0 + (a + b + c) / 3.0 * area, sum.1 + normal, sum.2 + area);
                }
                sum
            } else {
                let (l, r) = (sums[i + 1], sums[node.a as usize]);
                (l.0 + r.0, l.1 + r.1, l.2 + r.2)
            };
        }
        let patches = bvh
            .nodes
            .iter()
            .zip(sums)
            .map(|(node, (weighted, normal, area))| {
                let centre = if area > 0.0 { weighted / area } else { (node.min + node.max) * 0.5 };
                Patch { centre, normal, radius: (centre - node.min).max(node.max - centre).length() }
            })
            .collect();
        Self { bvh, positions, patches }
    }

    pub fn at(&self, p: Vec3) -> f32 {
        if self.patches.is_empty() {
            return 0.0;
        }
        let mut solid_angle = 0.0;
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let index = stack[top];
            let node = &self.bvh.nodes[index as usize];
            let patch = &self.patches[index as usize];
            let away = patch.centre - p;
            let distance = away.length();
            if distance > patch.radius * Self::FAR {
                solid_angle += away.dot(patch.normal) / (distance * distance * distance);
            } else if node.count > 0 || top + 2 > stack.len() {
                for tri in &self.bvh.tris[node.a as usize..(node.a + node.count) as usize] {
                    let [a, b, c] = tri.map(|v| self.positions[v as usize] - p);
                    let (la, lb, lc) = (a.length(), b.length(), c.length());
                    let above = a.dot(b.cross(c));
                    let below = la * lb * lc + a.dot(b) * lc + b.dot(c) * la + c.dot(a) * lb;
                    solid_angle += 2.0 * above.atan2(below);
                }
            } else {
                stack[top] = index + 1;
                stack[top + 1] = node.a;
                top += 2;
            }
        }
        solid_angle / (4.0 * std::f32::consts::PI)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Numbers between -1 and 1 that are the same on every run.
    fn noise(seed: &mut u32) -> f32 {
        *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*seed >> 8) as f32 / (1u32 << 23) as f32 - 1.0
    }

    fn triangle(seed: &mut u32, size: f32) -> [Vec3; 3] {
        let mut point = |by: f32| Vec3::new(noise(seed), noise(seed), noise(seed)) * by;
        let middle = point(1.0);
        [middle + point(size), middle + point(size), middle + point(size)]
    }

    #[test]
    fn triangle_distance_matches_a_dense_sampling() {
        let steps = 40;
        let samples = |[a, b, c]: [Vec3; 3]| {
            let at = move |i: usize, j: usize| a + (b - a) * (i as f32 / steps as f32) + (c - a) * (j as f32 / steps as f32);
            (0..=steps).flat_map(move |i| (0..=steps - i).map(move |j| at(i, j)))
        };
        let (mut seed, mut crossing) = (7, 0);
        for _ in 0..400 {
            let (s, t) = (triangle(&mut seed, 1.6), triangle(&mut seed, 1.6));
            let gap = triangle_gap(s, t).sqrt();
            // Closest place on `t` for points spread over `s`: never closer, and close to the best.
            let to_t = |p: Vec3| {
                let bary = closest_bary(p, t[0], t[1], t[2]);
                p.distance(t[0] * bary[0] + t[1] * bary[1] + t[2] * bary[2])
            };
            let sampled = samples(s).map(to_t).fold(f32::INFINITY, f32::min);
            let spacing = (s[1] - s[0]).length().max((s[2] - s[0]).length()) / steps as f32;
            assert!(gap <= sampled + 1e-5 && sampled <= gap + spacing, "{gap} against {sampled}");
            crossing += usize::from(gap == 0.0);
        }
        assert!((20..380).contains(&crossing), "both kinds are covered: {crossing}");
    }

    #[test]
    fn boxes_turned_together_keep_their_distance() {
        let cube = Mesh::cube(1.8);
        let tris = triangles(&cube);
        for step in 0..360 {
            let turn = glam::Quat::from_euler(glam::EulerRot::XYZ, 0.0, (step as f32).to_radians(), (step / 90) as f32);
            let place = |at: Vec3| cube.positions.iter().map(|&p| turn * (p + at)).collect::<Vec<_>>();
            let (low, high) = (place(Vec3::ZERO), place(Vec3::new(0.3, 2.0, 0.0)));
            let gap = Bvh::new(&low, &tris).gap(&low, &Bvh::new(&high, &tris), &high, 0.0, f32::INFINITY);
            assert!((gap.unwrap() - 0.2).abs() < 1e-4, "{gap:?} after {step} degrees");
        }
    }

    #[test]
    fn surface_distance_matches_comparing_every_triangle() {
        let mut seed = 99;
        for apart in [0.0, 1.5, 4.0] {
            let mut cloud = |shift: Vec3| {
                let positions: Vec<Vec3> = (0..150).flat_map(|_| triangle(&mut seed, 0.15)).map(|p| p + shift).collect();
                let tris: Vec<[u32; 3]> = (0..150).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect();
                (Bvh::new(&positions, &tris), positions)
            };
            let ((a, at), (b, bt)) = (cloud(Vec3::ZERO), cloud(Vec3::X * apart));
            let all = |p: &[Vec3]| p.chunks(3).map(|t| [t[0], t[1], t[2]]).collect::<Vec<_>>();
            let pairs = all(&at).into_iter().flat_map(|s| all(&bt).into_iter().map(move |t| triangle_gap(s, t)));
            let exact = pairs.fold(f32::INFINITY, f32::min).sqrt();

            let gap = |enough: f32, limit: f32| a.gap(&at, &b, &bt, enough, limit);
            assert!((gap(0.0, f32::INFINITY).unwrap() - exact).abs() < 1e-6, "{apart}");
            assert_eq!(b.gap(&bt, &a, &at, 0.0, f32::INFINITY), gap(0.0, f32::INFINITY), "the same from both sides");
            assert!(gap(exact + 0.5, f32::INFINITY).unwrap() <= exact + 0.5);
            if exact > 0.0 {
                assert_eq!(gap(0.0, exact * 0.99), None, "nothing within the limit");
            }
        }
    }
    use crate::mesh::Mesh;

    fn triangles(mesh: &Mesh) -> Vec<[u32; 3]> {
        mesh.faces.iter().flat_map(|f| mesh.face_triangles(f).map(|t| t.map(|c| f[c] as u32))).collect()
    }

    #[test]
    fn winding_tells_inside_from_outside_with_overlaps_and_holes() {
        // Two overlapping balls, dense enough for the far approximation to matter.
        let mut mesh = Mesh::sphere(1.0, 24, 32);
        let other = crate::modeling::transformed(&mesh, glam::Mat4::from_translation(Vec3::X));
        crate::modeling::append(&mut mesh, &other);
        let bvh = Bvh::new(&mesh.positions, &triangles(&mesh));
        let winding = Winding::new(&bvh, &mesh.positions);
        for (p, expected) in [
            (Vec3::new(-0.5, 0.0, 0.0), 1.0),
            (Vec3::new(0.5, 0.1, 0.0), 2.0),
            (Vec3::new(1.5, 0.0, 0.2), 1.0),
            (Vec3::new(0.5, 1.2, 0.0), 0.0),
            (Vec3::new(40.0, 0.0, 0.0), 0.0),
        ] {
            let found = winding.at(p);
            assert!((found - expected).abs() < 0.05, "{p}: {found}, expected {expected}");
        }

        // A box without its lid still has an inside.
        let mut open = Mesh::cube(1.0);
        let lid = (0..open.faces.len()).max_by(|&a, &b| open.face_center(a).y.total_cmp(&open.face_center(b).y)).unwrap();
        open.faces.remove(lid);
        let bvh = Bvh::new(&open.positions, &triangles(&open));
        let winding = Winding::new(&bvh, &open.positions);
        assert!(winding.at(Vec3::new(0.0, -0.2, 0.0)) > 0.5);
        assert!(winding.at(Vec3::new(0.0, 0.8, 0.0)).abs() < 0.5);
    }

    #[test]
    fn blocked_detects_axis_aligned_ray_on_box_slab_boundary() {
        let mut cube = Mesh::cube(1.0);
        for p in &mut cube.positions {
            *p += Vec3::splat(0.5); // [0, 1]^3
        }
        let bvh = Bvh::new(&cube.positions, &triangles(&cube));
        // Ray parallel to X lying directly on y = 0.0 (the AABB min slab) or y = 1.0 (max slab).
        assert!(bvh.blocked(&cube.positions, Vec3::new(-1.0, 0.0, 0.5), Vec3::X));
        assert!(bvh.blocked(&cube.positions, Vec3::new(-1.0, 1.0, 0.5), Vec3::X));
        assert!(!bvh.blocked(&cube.positions, Vec3::new(-1.0, -0.1, 0.5), Vec3::X));
    }
}
