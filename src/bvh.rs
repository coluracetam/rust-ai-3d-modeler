//! Bounding volume hierarchy over a part's triangles: closest point, ray and inside / outside
//! queries. Used by the texture baker and by the voxel tools.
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
