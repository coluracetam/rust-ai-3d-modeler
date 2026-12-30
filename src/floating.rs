//! Finds parts that hang in the air: those that neither stand on the ground nor touch, through any
//! number of other parts, something that does.
use crate::bvh::{Bvh, Winding};
use crate::scene::Scene;
use glam::Vec3;
use serde_json::{Value, json};
use std::cell::OnceCell;

/// Parts that touch each other but nothing that stands on the ground.
pub struct Floating {
    /// Indices of the parts.
    pub parts: Vec<usize>,
    /// How far the lowest of them is above the ground.
    pub height: f32,
    /// The closest other part and the distance to it. `None` when there is no other part, and past
    /// `MOST_LISTED`.
    pub nearest: Option<(usize, f32)>,
}

/// A visible part in world space.
struct Body {
    part: usize,
    min: Vec3,
    max: Vec3,
    positions: Vec<Vec3>,
    tris: Vec<[u32; 3]>,
    /// Built when another part comes close.
    bvh: OnceCell<Bvh>,
}

impl Body {
    /// Parts closer than this look like they touch: 1% of the size of the smaller one.
    fn reach(&self, other: &Body) -> f32 {
        let size = |body: &Body| (body.max - body.min).length();
        (size(self).min(size(other)) * 0.01).max(1e-4)
    }

    fn box_gap(&self, other: &Body) -> f32 {
        (self.min - other.max).max(other.min - self.max).max(Vec3::ZERO).length()
    }

    fn bvh(&self) -> &Bvh {
        self.bvh.get_or_init(|| Bvh::new(&self.positions, &self.tris))
    }

    fn gap(&self, other: &Body, enough: f32, limit: f32) -> Option<f32> {
        self.bvh().gap(&self.positions, other.bvh(), &other.positions, enough, limit)
    }

    fn box_holds(&self, other: &Body) -> bool {
        self.min.cmple(other.min).all() && self.max.cmpge(other.max).all()
    }
}

fn bodies(scene: &Scene) -> Vec<Body> {
    let visible = scene.objects.iter().enumerate().filter(|(_, o)| o.visible);
    visible
        .filter_map(|(part, o)| {
            let model = o.transform.matrix();
            let positions: Vec<Vec3> = o.mesh.positions.iter().map(|&p| model.transform_point3(p)).collect();
            let faces = o.mesh.faces.iter();
            let tris: Vec<[u32; 3]> =
                faces.flat_map(|f| o.mesh.face_triangles(f).map(|t| t.map(|i| f[i] as u32))).collect();
            // Only corners that a face uses are part of the shape.
            let mut corners = tris.iter().flatten().map(|&v| positions[v as usize]);
            let first = corners.next()?;
            let (min, max) = corners.fold((first, first), |(min, max), p| (min.min(p), max.max(p)));
            Some(Body { part, min, max, positions, tris, bvh: OnceCell::new() })
        })
        .collect()
}

/// Sets of things that hold on to each other.
struct Joined(Vec<usize>);

impl Joined {
    fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.root(a), self.root(b));
        self.0[a] = b;
    }
}

/// Every set of parts that hangs in the air, in the order of the scene.
pub fn find(scene: &Scene) -> Vec<Floating> {
    let bodies = bodies(scene);
    // A model that starts above 0 stands on its own lowest point.
    let ground = bodies.iter().map(|b| b.min.y).fold(f32::INFINITY, f32::min).max(0.0);
    let earth = bodies.len();
    let mut joined = Joined((0..=earth).collect());
    for (i, body) in bodies.iter().enumerate() {
        if body.min.y <= ground + body.reach(body) {
            joined.join(i, earth);
        }
    }

    let mut enclosed = Vec::new();
    for (i, a) in bodies.iter().enumerate() {
        for (j, b) in bodies.iter().enumerate().skip(i + 1) {
            let reach = a.reach(b);
            if a.box_gap(b) > reach || joined.root(i) == joined.root(j) {
                continue;
            }
            if a.gap(b, reach, reach).is_some() {
                joined.join(i, j);
            } else if a.box_holds(b) {
                enclosed.push((i, j));
            } else if b.box_holds(a) {
                enclosed.push((j, i));
            }
        }
    }
    // A part buried in a solid one touches nothing, but it does not hang in the air either.
    enclosed.sort_unstable();
    for inside in enclosed.chunk_by(|a, b| a.0 == b.0) {
        let shell = &bodies[inside[0].0];
        let winding = Winding::new(shell.bvh(), &shell.positions);
        for &(outer, inner) in inside {
            let body = &bodies[inner];
            if winding.at(body.positions[body.tris[0][0] as usize]).abs() > 0.5 {
                joined.join(outer, inner);
            }
        }
    }

    let mut sets: Vec<(usize, Vec<usize>)> = Vec::new();
    for i in 0..bodies.len() {
        let root = joined.root(i);
        if root == joined.root(earth) {
            continue;
        }
        match sets.iter_mut().find(|(r, _)| *r == root) {
            Some((_, set)) => set.push(i),
            None => sets.push((root, vec![i])),
        }
    }
    let describe = |(place, (_, set)): (usize, (usize, Vec<usize>))| {
        let mut nearest = None;
        let mut others: Vec<(f32, usize, usize)> = Vec::new();
        if place < MOST_LISTED {
            for (j, other) in bodies.iter().enumerate().filter(|(j, _)| !set.contains(j)) {
                others.extend(set.iter().map(|&i| (bodies[i].box_gap(other), i, j)));
            }
        }
        others.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut limit = f32::INFINITY;
        for (box_gap, i, j) in others {
            if box_gap >= limit {
                break;
            }
            if let Some(gap) = bodies[i].gap(&bodies[j], 0.0, limit) {
                (nearest, limit) = (Some((bodies[j].part, gap)), gap);
            }
        }
        Floating {
            height: set.iter().map(|&i| bodies[i].min.y).fold(f32::INFINITY, f32::min) - ground,
            parts: set.into_iter().map(|i| bodies[i].part).collect(),
            nearest,
        }
    };
    sets.into_iter().enumerate().map(describe).collect()
}

/// Sets listed by `check_mesh`, and parts named for each.
const MOST_LISTED: usize = 30;

/// `find`'s answer for an agent.
pub fn report(scene: &Scene, floating: &[Floating]) -> Vec<Value> {
    let part = |i: usize| json!({ "object_id": scene.objects[i].id, "name": scene.objects[i].name });
    let listed = floating.iter().take(MOST_LISTED).map(|set| {
        json!({
            "parts": set.parts.iter().take(MOST_LISTED).map(|&i| part(i)).collect::<Vec<_>>(),
            "part_count": set.parts.len(),
            "above_ground": set.height,
            "nearest": set.nearest.map(|(i, _)| part(i)),
            "gap": set.nearest.map(|(_, gap)| gap),
        })
    });
    listed.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Mesh;

    fn add(scene: &mut Scene, name: &str, mesh: Mesh, at: [f32; 3]) -> usize {
        let i = scene.add_mesh_object(name, mesh, [0.5; 3]);
        scene.objects[i].transform.translation = at.into();
        i
    }

    fn names(scene: &Scene) -> Vec<Vec<&str>> {
        find(scene).iter().map(|f| f.parts.iter().map(|&i| scene.objects[i].name.as_str()).collect()).collect()
    }

    /// An open corner: two walls and nothing in between.
    fn bracket() -> Mesh {
        let outline = [[0.0, 0.0], [4.0, 0.0], [4.0, 0.2], [0.2, 0.2], [0.2, 4.0], [0.0, 4.0]].map(glam::Vec2::from);
        crate::modeling_ops::extrude_profile(&outline, 1.0, 1.0, 0.0, 1, true, [1.0; 3]).unwrap()
    }

    #[test]
    fn a_part_in_the_open_corner_of_another_floats() {
        let mut scene = Scene::empty();
        let wall = add(&mut scene, "Bracket", bracket(), [0.0; 3]);
        add(&mut scene, "Block", Mesh::cube(0.3), [3.0, 0.5, 3.0]);
        let found = find(&scene);
        assert_eq!(names(&scene), [["Block"]]);
        // From the corner of the block to the inner sides of the walls, both at 0.2.
        let (nearest, gap) = found[0].nearest.unwrap();
        assert_eq!(nearest, wall);
        assert!((gap - 2.65).abs() < 1e-4, "{gap}");
        assert!((found[0].height - 0.35).abs() < 1e-5);

        // Pushed against the wall it is held.
        scene.objects[1].transform.translation = Vec3::new(3.0, 0.5, 0.35);
        assert!(names(&scene).is_empty());
    }

    #[test]
    fn a_part_beside_another_floats_whichever_way_both_are_turned() {
        for degrees in 0..360 {
            let mut scene = Scene::empty();
            let turn = glam::Quat::from_rotation_y((degrees as f32).to_radians());
            // The boxes around them overlap at most angles.
            for (name, at) in [("Post", Vec3::new(0.0, 0.5, 0.0)), ("Crate", Vec3::new(1.2, 1.0, 0.0))] {
                let i = add(&mut scene, name, Mesh::cube(1.0), (turn * at).into());
                scene.objects[i].transform.rotation_deg.y = degrees as f32;
            }
            assert_eq!(names(&scene), [["Crate"]], "after {degrees} degrees");
            let gap = find(&scene)[0].nearest.unwrap().1;
            assert!((gap - 0.2).abs() < 1e-4, "{gap} after {degrees} degrees");
        }
    }

    #[test]
    fn parts_that_only_hold_each_other_float_together() {
        let mut scene = Scene::empty();
        add(&mut scene, "Box on the ground", Mesh::cube(1.0), [0.0, 0.5, 0.0]);
        add(&mut scene, "A", Mesh::cube(1.0), [0.0, 5.0, 0.0]);
        add(&mut scene, "B", Mesh::cube(1.0), [1.0, 5.0, 0.0]);
        assert_eq!(names(&scene), [["A", "B"]]);
        // A pole between them and the box holds both, also through each other.
        let pole = add(&mut scene, "Pole", Mesh::cylinder(0.1, 3.5, 12), [0.0, 2.75, 0.0]);
        assert!(names(&scene).is_empty());
        scene.objects[pole].visible = false;
        assert_eq!(names(&scene), [["A", "B"]], "a hidden part holds nothing");
    }

    #[test]
    fn buried_parts_are_held_and_parts_in_a_hollow_are_not() {
        let mut scene = Scene::empty();
        add(&mut scene, "Rock", Mesh::sphere(2.0, 24, 24), [0.0, 2.0, 0.0]);
        add(&mut scene, "Ore", Mesh::cube(0.2), [0.0, 2.0, 0.0]);
        assert!(names(&scene).is_empty());

        // A cup with walls: the ball is in its box, but not in its material.
        let cup = [[0.0, 0.0], [1.0, 0.0], [1.0, 2.0], [0.9, 2.0], [0.9, 0.1], [0.0, 0.1]].map(glam::Vec2::from);
        add(&mut scene, "Cup", crate::modeling::lathe(&cup, 24, 360.0, true, [1.0; 3]).unwrap(), [10.0, 0.0, 0.0]);
        let ball = add(&mut scene, "Ball", Mesh::sphere(0.2, 12, 12), [10.0, 1.0, 0.0]);
        assert_eq!(names(&scene), [["Ball"]]);
        scene.objects[ball].transform.translation.y = 0.3;
        assert!(names(&scene).is_empty());
    }

    #[test]
    fn the_ground_is_where_the_model_starts() {
        // Alone above the ground, a part is just not placed yet.
        let mut scene = Scene::empty();
        assert!(names(&scene).is_empty());
        add(&mut scene, "Prop", Mesh::cube(1.0), [0.0, 9.0, 0.0]);
        assert!(names(&scene).is_empty());
        // Below 0 counts as standing, for roots and foundations.
        add(&mut scene, "Root", Mesh::cube(1.0), [0.0, -3.0, 0.0]);
        assert_eq!(names(&scene), [["Prop"]]);
        // A turned and stretched part touches with the shape it has in the scene.
        let beam = add(&mut scene, "Beam", Mesh::cube(1.0), [0.0, 3.0, 0.0]);
        let to = &mut scene.objects[beam].transform;
        (to.rotation_deg, to.scale) = (Vec3::new(0.0, 0.0, 90.0), Vec3::new(11.0, 0.2, 0.2));
        assert!(names(&scene).is_empty());
    }

    #[test]
    fn a_gap_that_can_be_seen_counts() {
        for size in [0.05, 1.0, 40.0] {
            let mut scene = Scene::empty();
            add(&mut scene, "Table", Mesh::cube(size), [0.0, size * 0.5, 0.0]);
            let cup = add(&mut scene, "Cup", Mesh::cube(size), [0.0, size * 1.505, 0.0]);
            assert!(names(&scene).is_empty(), "size {size}");
            scene.objects[cup].transform.translation.y = size * 1.55;
            assert_eq!(names(&scene), [["Cup"]], "size {size}");
        }
    }

    #[test]
    fn check_mesh_says_what_floats_and_how_far() {
        let mut e = crate::comment_loop_tests::Editor::new();
        e.scene = Scene::empty();
        add(&mut e.scene, "Floor", Mesh::cube(1.0), [0.0, 0.5, 0.0]);
        for i in 0..40 {
            add(&mut e.scene, &format!("Leaf {i}"), Mesh::cube(0.1), [i as f32, 3.0, 0.0]);
        }
        let answer = e.call("check_mesh", json!({}));
        assert!(answer.message.contains("40 floating"), "{}", answer.message);
        let listed = answer.data["floating_parts"].as_array().unwrap();
        assert_eq!(listed.len(), MOST_LISTED);
        assert_eq!(listed[0]["parts"][0]["name"], "Leaf 0");
        assert_eq!(listed[0]["nearest"]["name"], "Leaf 1");
        assert!((listed[0]["gap"].as_f64().unwrap() - 0.9).abs() < 1e-4);
        assert!((listed[0]["above_ground"].as_f64().unwrap() - 2.95).abs() < 1e-4);
    }
}
