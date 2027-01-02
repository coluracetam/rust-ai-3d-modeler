//! Shapes built from a tree of simple solids that can melt into each other (`add_sdf_mesh`): bodies, cushions,
//! handles, rocks. Every node knows how far a point is from its surface (a signed distance field, negative inside).
//! The tree is sampled into a `VoxelGrid`, and the vertices of its mesh are then moved onto the exact surface.
use crate::bake::parallel_map;
use crate::curves::{CurveMode, sample_curve_3d};
use crate::mesh::Mesh;
use crate::modeling_ops::{fbm_noise_3d, smooth_vertices};
use crate::tool_check::closest;
use crate::voxel::{VoxelGrid, VoxelMeshingMode};
use glam::{EulerRot, Quat, Vec2, Vec3};
use serde_json::{Map, Value};

/// Every `op` and its fields: `name = 1` is 1 when left out, `name?` can be left out, and any other is needed.
pub const OPS: &[(&str, &str)] = &[
    ("sphere", "radius = 0.5, center?"),
    ("box", "size = [1, 1, 1], radius = 0, center?, rotation_deg?"),
    ("capsule", "a, b, radius = 0.15"),
    ("cylinder", "radius = 0.5, height = 1, round = 0, center?, rotation_deg?"),
    ("cone", "radius_bottom = 0.5, radius_top = 0, height = 1, round = 0, center?, rotation_deg?"),
    ("torus", "major_radius = 0.5, minor_radius = 0.15, center?, rotation_deg?"),
    ("ellipsoid", "radii, center?, rotation_deg?"),
    ("spline_tube", "points, radius = 0.15 or radii with one per point"),
    ("plane", "point?, normal = [0, 1, 0]; solid on the side away from the normal, to cut with"),
    ("union", "children, smooth_k = 0"),
    ("intersect", "children, smooth_k = 0"),
    ("subtract", "base, cutter, smooth_k = 0"),
    ("transform", "child, position?, rotation_deg?, scale?"),
    ("mirror", "child, x, y, z; adds the mirror image across x = 0 unless other axes are given"),
    ("shell", "child, thickness = 0.06; the skin only, half inside and half outside"),
    ("round", "child, radius = 0.06; grows it with round edges"),
    ("displace", "child, amplitude = 0.06, frequency = 3, octaves = 3, seed = 1; bumps"),
    ("twist", "child, angle_per_unit_deg, axis = \"y\""),
];

const DEFAULT_RESOLUTION: usize = 48;
/// Empty voxels around the shape, so that its surface is closed.
const PAD: usize = 2;
/// How often a solid may be looked at for one mesh. This many take a few seconds.
const MAX_LOOKS: usize = 1_500_000_000;
const MAX_DEPTH: usize = 64;
/// Steps between two points of a spline tube.
const TUBE_STEPS: usize = 6;

type Color = Option<Vec3>;

enum Solid {
    Sphere(f32),
    Box { half: Vec3, radius: f32 },
    Cylinder { radius: f32, half: f32, round: f32 },
    Cone { bottom: f32, top: f32, half: f32, round: f32 },
    Torus { major: f32, minor: f32 },
    Ellipsoid(Vec3),
    /// Points with the radius there.
    Tube(Vec<(Vec3, f32)>),
    Plane(Vec3),
}

enum Node {
    Solid { solid: Solid, place: Place, color: Color },
    Union(Vec<Node>, f32),
    Intersect(Vec<Node>, f32),
    Subtract { base: Box<Node>, cutter: Box<Node>, blend: f32 },
    Transform { child: Box<Node>, place: Place, scale: Vec3 },
    Mirror { child: Box<Node>, axes: [bool; 3] },
    Shell { child: Box<Node>, thickness: f32 },
    Round { child: Box<Node>, radius: f32 },
    Displace { child: Box<Node>, amplitude: f32, frequency: f32, octaves: usize, seed: u64 },
    Twist { child: Box<Node>, axis: Vec3, angle: f32 },
}

#[derive(Clone, Copy)]
struct Place {
    center: Vec3,
    turn: Quat,
}

impl Place {
    /// The point as the thing that is placed here sees it.
    fn inside(&self, p: Vec3) -> Vec3 {
        self.turn.inverse() * (p - self.center)
    }

    /// The box around a turned and moved box.
    fn around(&self, (lo, hi): (Vec3, Vec3)) -> (Vec3, Vec3) {
        let axes = glam::Mat3::from_quat(self.turn);
        let half = (hi - lo) * 0.5;
        let reach = axes.x_axis.abs() * half.x + axes.y_axis.abs() * half.y + axes.z_axis.abs() * half.z;
        let center = self.center + self.turn * ((lo + hi) * 0.5);
        (center - reach, center + reach)
    }
}

// ------------------------------------------------------------------------------------------ reading

/// The fields of one node. Those that were read are known; `done` refuses any other.
struct Fields<'a> {
    /// Where the node is, such as `sdf.children[1]`.
    at: &'a str,
    op: &'a str,
    map: &'a Map<String, Value>,
    known: Vec<&'static str>,
}

impl<'a> Fields<'a> {
    fn get(&mut self, key: &'static str) -> Option<&'a Value> {
        self.known.push(key);
        self.map.get(key).filter(|value| !value.is_null())
    }

    fn wrong<T>(&self, key: &str, wanted: &str) -> Result<T, String> {
        let got = match self.map.get(key) {
            Some(value) => format!(", not {}", value.to_string().chars().take(60).collect::<String>()),
            None => String::new(),
        };
        Err(format!("`{}.{key}` of this {} must be {wanted}{got}", self.at, self.op))
    }

    fn numbers<const N: usize>(&mut self, key: &'static str, default: Option<[f32; N]>) -> Result<[f32; N], String> {
        let wanted = if N == 1 { "a number".to_string() } else { format!("{N} numbers") };
        let Some(value) = self.get(key) else {
            return default.map_or_else(|| Err(format!("`{}` is a {} and needs `{key}` ({wanted})", self.at, self.op)), Ok);
        };
        numbers(value).map_or_else(|| self.wrong(key, &wanted), Ok)
    }

    fn number(&mut self, key: &'static str, default: Option<f32>) -> Result<f32, String> {
        Ok(self.numbers(key, default.map(|n| [n]))?[0])
    }

    fn size(&mut self, key: &'static str, default: f32) -> Result<f32, String> {
        let n = self.number(key, Some(default))?;
        if n > 0.0 { Ok(n) } else { self.wrong(key, "more than 0") }
    }

    /// A size from 0 to `most`.
    fn up_to(&mut self, key: &'static str, default: f32, most: f32, why: &str) -> Result<f32, String> {
        let n = self.number(key, Some(default))?;
        if (0.0..=most * 1.0001).contains(&n) { Ok(n.min(most)) } else { self.wrong(key, &format!("from 0 to {most}{why}")) }
    }

    fn vector(&mut self, key: &'static str, default: Option<Vec3>) -> Result<Vec3, String> {
        Ok(self.numbers(key, default.map(|v| v.to_array()))?.into())
    }

    fn place(&mut self, center: &'static str) -> Result<Place, String> {
        let center = self.vector(center, Some(Vec3::ZERO))?;
        let turn = self.vector("rotation_deg", Some(Vec3::ZERO))?;
        let turn = Quat::from_euler(EulerRot::XYZ, turn.x.to_radians(), turn.y.to_radians(), turn.z.to_radians());
        Ok(Place { center, turn })
    }

    fn color(&mut self) -> Result<Color, String> {
        if self.get("color").is_none() {
            return Ok(None);
        }
        let color = self.vector("color", None)?;
        if color.min_element() < 0.0 || color.max_element() > 1.0 {
            return self.wrong("color", "3 numbers from 0 to 1");
        }
        Ok(Some(color))
    }

    fn node(&mut self, key: &'static str, depth: usize) -> Result<Box<Node>, String> {
        let Some(value) = self.get(key) else {
            return Err(format!("`{}` is a {} and needs `{key}`", self.at, self.op));
        };
        Ok(Box::new(Node::read(value, &format!("{}.{key}", self.at), depth + 1)?))
    }

    fn nodes(&mut self, depth: usize) -> Result<Vec<Node>, String> {
        let list = self.get("children").and_then(Value::as_array).filter(|list| !list.is_empty());
        let Some(list) = list else { return self.wrong("children", "a list of at least one node") };
        list.iter().enumerate().map(|(i, value)| Node::read(value, &format!("{}.children[{i}]", self.at), depth + 1)).collect()
    }

    fn done(self) -> Result<(), String> {
        let Some(key) = self.map.keys().find(|key| *key != "op" && !self.known.contains(&key.as_str())) else { return Ok(()) };
        Err(match closest(key, self.known.iter().copied()) {
            Some(near) => format!("`{}` is a {} and has no `{key}`; did you mean `{near}`?", self.at, self.op),
            None => format!("`{}` is a {} and has no `{key}`. It takes {}", self.at, self.op, self.known.join(", ")),
        })
    }
}

/// `N` numbers of a size that the grid can hold. One number need not be in a list.
fn numbers<const N: usize>(value: &Value) -> Option<[f32; N]> {
    let list = if N == 1 { std::slice::from_ref(value) } else { value.as_array()? };
    let mut out = [0.0; N];
    if list.len() != N {
        return None;
    }
    for (slot, n) in out.iter_mut().zip(list) {
        *slot = n.as_f64().filter(|n| n.abs() <= 1e6)? as f32;
    }
    Some(out)
}

impl Node {
    fn read(value: &Value, at: &str, depth: usize) -> Result<Self, String> {
        if depth > MAX_DEPTH {
            return Err(format!("`sdf` has more than {MAX_DEPTH} nodes inside each other"));
        }
        let names = || OPS.iter().map(|(op, _)| *op);
        let Some(map) = value.as_object() else { return Err(format!("`{at}` must be a node such as {{\"op\": \"sphere\", \"radius\": 0.5}}")) };
        let Some(op) = map.get("op").and_then(Value::as_str) else {
            return Err(format!("`{at}` needs `op`, one of {}", names().collect::<Vec<_>>().join(", ")));
        };
        let mut f = Fields { at, op, map, known: Vec::new() };
        let plain = Place { center: Vec3::ZERO, turn: Quat::IDENTITY };
        let node = match op {
            "sphere" => {
                let solid = Solid::Sphere(f.size("radius", 0.5)?);
                Node::Solid { solid, place: Place { center: f.vector("center", Some(Vec3::ZERO))?, ..plain }, color: f.color()? }
            }
            "box" => {
                let half = f.vector("size", Some(Vec3::ONE))? * 0.5;
                if half.min_element() <= 0.0 {
                    return f.wrong("size", "3 numbers above 0");
                }
                let radius = f.up_to("radius", 0.0, half.min_element(), ", half of the shortest side")?;
                Node::Solid { solid: Solid::Box { half, radius }, place: f.place("center")?, color: f.color()? }
            }
            "capsule" => {
                let (a, b, radius) = (f.vector("a", None)?, f.vector("b", None)?, f.size("radius", 0.15)?);
                Node::Solid { solid: Solid::Tube(vec![(a, radius), (b, radius)]), place: plain, color: f.color()? }
            }
            "cylinder" => {
                let (radius, half) = (f.size("radius", 0.5)?, f.size("height", 1.0)? * 0.5);
                let round = f.up_to("round", 0.0, radius.min(half), ", the radius or half of the height")?;
                Node::Solid { solid: Solid::Cylinder { radius, half, round }, place: f.place("center")?, color: f.color()? }
            }
            "cone" => {
                let bottom = f.up_to("radius_bottom", 0.5, 1e6, "")?;
                let top = f.up_to("radius_top", 0.0, 1e6, "")?;
                if bottom.max(top) <= 0.0 {
                    return f.wrong("radius_bottom", "more than 0 when `radius_top` is 0");
                }
                let half = f.size("height", 1.0)? * 0.5;
                let round = f.up_to("round", 0.0, bottom.max(top).min(half), ", the larger radius or half of the height")?;
                Node::Solid { solid: Solid::Cone { bottom, top, half, round }, place: f.place("center")?, color: f.color()? }
            }
            "torus" => {
                let (major, minor) = (f.size("major_radius", 0.5)?, f.size("minor_radius", 0.15)?);
                Node::Solid { solid: Solid::Torus { major, minor }, place: f.place("center")?, color: f.color()? }
            }
            "ellipsoid" => {
                let radii = f.vector("radii", None)?;
                if radii.min_element() <= 0.0 {
                    return f.wrong("radii", "3 numbers above 0");
                }
                Node::Solid { solid: Solid::Ellipsoid(radii), place: f.place("center")?, color: f.color()? }
            }
            "spline_tube" => Node::Solid { solid: tube(&mut f)?, place: plain, color: f.color()? },
            "plane" => {
                let Some(normal) = f.vector("normal", Some(Vec3::Y))?.try_normalize() else {
                    return f.wrong("normal", "a direction");
                };
                let place = Place { center: f.vector("point", Some(Vec3::ZERO))?, ..plain };
                Node::Solid { solid: Solid::Plane(normal), place, color: f.color()? }
            }
            "union" => Node::Union(f.nodes(depth)?, f.up_to("smooth_k", 0.0, 1e6, "")?),
            "intersect" => Node::Intersect(f.nodes(depth)?, f.up_to("smooth_k", 0.0, 1e6, "")?),
            "subtract" => {
                let (base, cutter) = (f.node("base", depth)?, f.node("cutter", depth)?);
                Node::Subtract { base, cutter, blend: f.up_to("smooth_k", 0.0, 1e6, "")? }
            }
            "transform" => {
                let (child, place) = (f.node("child", depth)?, f.place("position")?);
                let scale = f.vector("scale", Some(Vec3::ONE))?;
                if scale.abs().min_element() < 1e-4 {
                    return f.wrong("scale", "3 numbers that are not 0");
                }
                Node::Transform { child, place, scale }
            }
            "mirror" => {
                let child = f.node("child", depth)?;
                let mut given = [None; 3];
                for (axis, key) in ["x", "y", "z"].into_iter().enumerate() {
                    given[axis] = match f.get(key).map(Value::as_bool) {
                        Some(None) => return f.wrong(key, "true or false"),
                        flag => flag.flatten(),
                    };
                }
                // Across x = 0 unless it says something else.
                let axes = if given == [None; 3] { [true, false, false] } else { given.map(|axis| axis == Some(true)) };
                if axes == [false; 3] {
                    return Err(format!("`{at}` mirrors nothing; set `x`, `y` or `z` to true"));
                }
                Node::Mirror { child, axes }
            }
            "shell" => Node::Shell { child: f.node("child", depth)?, thickness: f.size("thickness", 0.06)? },
            "round" => Node::Round { child: f.node("child", depth)?, radius: f.size("radius", 0.06)? },
            "displace" => {
                let (child, amplitude) = (f.node("child", depth)?, f.size("amplitude", 0.06)?);
                let frequency = f.size("frequency", 3.0)?;
                let octaves = f.number("octaves", Some(3.0))?;
                if octaves.fract() != 0.0 || !(1.0..=8.0).contains(&octaves) {
                    return f.wrong("octaves", "a whole number from 1 to 8");
                }
                let seed = match f.get("seed").map(Value::as_u64) {
                    Some(None) => return f.wrong("seed", "a whole number that is not negative"),
                    seed => seed.flatten().unwrap_or(1),
                };
                Node::Displace { child, amplitude, frequency, octaves: octaves as usize, seed }
            }
            "twist" => {
                let (child, angle) = (f.node("child", depth)?, f.number("angle_per_unit_deg", None)?.to_radians());
                let axis = match f.get("axis").map_or(Some("y"), Value::as_str) {
                    Some("x") => Vec3::X,
                    Some("y") => Vec3::Y,
                    Some("z") => Vec3::Z,
                    _ => return f.wrong("axis", "\"x\", \"y\" or \"z\""),
                };
                Node::Twist { child, axis, angle }
            }
            _ => {
                let near = closest(op, names()).map_or_else(|| format!("Use one of {}", names().collect::<Vec<_>>().join(", ")), |near| format!("Did you mean `{near}`?"));
                return Err(format!("`{at}.op` is `{op}`, which does not exist. {near}"));
            }
        };
        f.done()?;
        Ok(node)
    }
}

/// A tube with a smooth run through its points.
fn tube(f: &mut Fields) -> Result<Solid, String> {
    let wanted = "a list of 2 to 256 points of 3 numbers";
    let Some(list) = f.get("points").and_then(Value::as_array).filter(|list| (2..=256).contains(&list.len())) else {
        return f.wrong("points", wanted);
    };
    let Some(points) = list.iter().map(|p| numbers::<3>(p).map(Vec3::from)).collect::<Option<Vec<_>>>() else {
        return f.wrong("points", wanted);
    };
    let radius = f.size("radius", 0.15)?;
    let radii = match f.get("radii") {
        None => vec![radius; points.len()],
        Some(_) if f.map.contains_key("radius") => return f.wrong("radii", "left out, or `radius` must be"),
        Some(radii) => {
            let radii = radii.as_array().into_iter().flatten().map(|r| numbers::<1>(r).map(|r| r[0])).collect::<Option<Vec<_>>>();
            match radii.filter(|radii| radii.len() == points.len() && radii.iter().all(|r| *r >= 0.0) && radii.iter().any(|r| *r > 0.0)) {
                Some(radii) => radii,
                None => return f.wrong("radii", &format!("{} numbers from 0, one for each point", points.len())),
            }
        }
    };
    let steps = if points.len() > 2 { TUBE_STEPS } else { 1 };
    let run = sample_curve_3d(&points, CurveMode::CatmullRom, steps, false)?;
    let along = |i: usize| {
        let (from, t) = (i / steps, (i % steps) as f32 / steps as f32);
        radii[from] + (radii[(from + 1).min(radii.len() - 1)] - radii[from]) * t
    };
    Ok(Solid::Tube(run.into_iter().enumerate().map(|(i, p)| (p, along(i))).collect()))
}

// ---------------------------------------------------------------------------------------- distances

/// The smaller of two distances, rounded where they are less than `k` apart, and how much the second counts there.
fn smooth_min(a: f32, b: f32, k: f32) -> (f32, f32) {
    if k <= 1e-6 {
        return if a <= b { (a, 0.0) } else { (b, 1.0) };
    }
    let h = (k - (a - b).abs()).max(0.0) / k;
    (a.min(b) - h * h * k * 0.25, if a < b { 0.5 * h } else { 1.0 - 0.5 * h })
}

fn smooth_max(a: f32, b: f32, k: f32) -> (f32, f32) {
    let (d, share) = smooth_min(-a, -b, k);
    (-d, share)
}

/// Something without a colour takes that of what it touches.
fn mix(a: Color, b: Color, share: f32) -> Color {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.lerp(b, share)),
        (a, b) => a.or(b),
    }
}

fn box_distance(p: Vec3, half: Vec3, radius: f32) -> f32 {
    let q = p.abs() - (half - radius);
    q.max(Vec3::ZERO).length() + q.max_element().min(0.0) - radius
}

/// Two balls and what a skin around both holds.
fn round_cone(p: Vec3, (a, ra): (Vec3, f32), (b, rb): (Vec3, f32)) -> f32 {
    let (ab, slope) = (b - a, ra - rb);
    let length2 = ab.length_squared();
    let flank2 = length2 - slope * slope;
    if flank2 <= 1e-12 {
        // One ball is inside the other.
        return if ra > rb { p.distance(a) - ra } else { p.distance(b) - rb };
    }
    let pa = p - a;
    let y = pa.dot(ab);
    let z = y - length2;
    let x2 = (pa * length2 - ab * y).length_squared();
    let (y2, z2) = (y * y * length2, z * z * length2);
    let k = slope.signum() * slope * slope * x2;
    if z.signum() * flank2 * z2 > k {
        (x2 + z2).sqrt() / length2 - rb
    } else if y.signum() * flank2 * y2 < k {
        (x2 + y2).sqrt() / length2 - ra
    } else {
        ((x2 * flank2 / length2).sqrt() + y * slope) / length2 - ra
    }
}

fn cone_distance(p: Vec2, bottom: f32, top: f32, half: f32) -> f32 {
    let (k1, k2) = (Vec2::new(top, half), Vec2::new(top - bottom, 2.0 * half));
    let cap = Vec2::new(p.x - p.x.min(if p.y < 0.0 { bottom } else { top }), p.y.abs() - half);
    let side = p - k1 + k2 * ((k1 - p).dot(k2) / k2.length_squared()).clamp(0.0, 1.0);
    let sign = if side.x < 0.0 && cap.y < 0.0 { -1.0 } else { 1.0 };
    sign * cap.length_squared().min(side.length_squared()).sqrt()
}

impl Solid {
    fn distance(&self, p: Vec3) -> f32 {
        let ring = || Vec2::new(p.x, p.z).length();
        match self {
            Solid::Sphere(radius) => p.length() - radius,
            Solid::Box { half, radius } => box_distance(p, *half, *radius),
            Solid::Cylinder { radius, half, round } => {
                let d = Vec2::new(ring() - (radius - round), p.y.abs() - (half - round));
                d.max_element().min(0.0) + d.max(Vec2::ZERO).length() - round
            }
            Solid::Cone { bottom, top, half, round } => {
                let small = |radius: &f32| (radius - round).max(0.0);
                cone_distance(Vec2::new(ring(), p.y), small(bottom), small(top), (half - round).max(1e-6)) - round
            }
            Solid::Torus { major, minor } => Vec2::new(ring() - major, p.y).length() - minor,
            Solid::Ellipsoid(radii) => {
                // Not the exact distance, but the surface is where it should be.
                let (k0, k1) = ((p / *radii).length(), (p / (*radii * *radii)).length());
                if k0 < 1e-6 { -radii.min_element() } else { k0 * (k0 - 1.0) / k1 }
            }
            Solid::Tube(points) => points.windows(2).map(|ends| round_cone(p, ends[0], ends[1])).fold(f32::INFINITY, f32::min),
            Solid::Plane(normal) => p.dot(*normal),
        }
    }

    fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let reach = match self {
            Solid::Sphere(radius) => Vec3::splat(*radius),
            Solid::Box { half, .. } => *half,
            Solid::Cylinder { radius, half, .. } => Vec3::new(*radius, *half, *radius),
            Solid::Cone { bottom, top, half, .. } => Vec3::new(bottom.max(*top), *half, bottom.max(*top)),
            Solid::Torus { major, minor } => Vec3::new(major + minor, *minor, major + minor),
            Solid::Ellipsoid(radii) => *radii,
            Solid::Tube(points) => {
                return points.iter().map(|(p, r)| (*p - *r, *p + *r)).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
            }
            Solid::Plane(_) => return None,
        };
        Some((-reach, reach))
    }

    fn thinnest(&self) -> f32 {
        match self {
            Solid::Sphere(radius) => radius * 2.0,
            Solid::Box { half, .. } => half.min_element() * 2.0,
            Solid::Cylinder { radius, half, .. } => radius.min(*half) * 2.0,
            Solid::Cone { bottom, top, half, .. } => bottom.max(*top).min(*half) * 2.0,
            Solid::Torus { minor, .. } => minor * 2.0,
            Solid::Ellipsoid(radii) => radii.min_element() * 2.0,
            Solid::Tube(points) => points.iter().map(|(_, radius)| radius * 2.0).fold(0.0, f32::max),
            Solid::Plane(_) => f32::INFINITY,
        }
    }
}

/// `p` and its images across the chosen axes.
fn images(p: Vec3, axes: [bool; 3]) -> impl Iterator<Item = Vec3> {
    let chosen = (0..3).fold(0, |bits, axis| bits | (usize::from(axes[axis]) << axis));
    let flip = move |bits: usize| Vec3::from_array([0, 1, 2].map(|axis| if bits >> axis & 1 == 1 { -p[axis] } else { p[axis] }));
    (0..8).filter(move |bits| bits & !chosen == 0).map(flip)
}

impl Node {
    /// How far `p` is from the surface, negative inside, and the colour there.
    fn at(&self, p: Vec3) -> (f32, Color) {
        match self {
            Node::Solid { solid, place, color } => (solid.distance(place.inside(p)), *color),
            Node::Union(nodes, blend) | Node::Intersect(nodes, blend) => {
                let join = if matches!(self, Node::Union(..)) { smooth_min } else { smooth_max };
                let (mut d, mut color) = nodes[0].at(p);
                for node in &nodes[1..] {
                    let (other, its_color) = node.at(p);
                    let (joined, share) = join(d, other, *blend);
                    (d, color) = (joined, mix(color, its_color, share));
                }
                (d, color)
            }
            Node::Subtract { base, cutter, blend } => {
                let ((d, color), (cut, its_color)) = (base.at(p), cutter.at(p));
                let (d, share) = smooth_max(d, -cut, *blend);
                (d, mix(color, its_color, share))
            }
            Node::Transform { child, place, scale } => {
                let (d, color) = child.at(place.inside(p) / *scale);
                (d * scale.abs().min_element(), color)
            }
            Node::Mirror { child, axes } => {
                let images = images(p, *axes).map(|p| child.at(p));
                images.reduce(|a, b| if a.0 <= b.0 { a } else { b }).unwrap_or((f32::INFINITY, None))
            }
            Node::Shell { child, thickness } => {
                let (d, color) = child.at(p);
                (d.abs() - thickness * 0.5, color)
            }
            Node::Round { child, radius } => {
                let (d, color) = child.at(p);
                (d - radius, color)
            }
            Node::Displace { child, amplitude, frequency, octaves, seed } => {
                let (d, color) = child.at(p);
                (d + fbm_noise_3d(p * *frequency, *octaves, *seed) * amplitude, color)
            }
            Node::Twist { child, axis, angle } => child.at(Quat::from_axis_angle(*axis, -angle * p.dot(*axis)) * p),
        }
    }

    /// A box around the shape. Blending and growing can reach a little past it.
    fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let grow = |(lo, hi): (Vec3, Vec3), by: f32| (lo - by, hi + by);
        match self {
            Node::Solid { solid, place, .. } => solid.bounds().map(|bounds| place.around(bounds)),
            Node::Union(nodes, blend) => {
                let all = nodes.iter().filter_map(Node::bounds).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)));
                all.map(|bounds| grow(bounds, blend * 0.25))
            }
            Node::Intersect(nodes, _) => nodes.iter().filter_map(Node::bounds).reduce(|a, b| (a.0.max(b.0), a.1.min(b.1))),
            Node::Subtract { base, .. } => base.bounds(),
            Node::Transform { child, place, scale } => {
                let (a, b) = child.bounds()?;
                let (a, b) = (a * *scale, b * *scale);
                Some(place.around((a.min(b), a.max(b))))
            }
            Node::Mirror { child, axes } => {
                let (lo, hi) = child.bounds()?;
                let (ends, others) = (images(lo, *axes), images(hi, *axes));
                ends.zip(others).map(|(a, b)| (a.min(b), a.max(b))).reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
            }
            Node::Shell { child, thickness } => child.bounds().map(|bounds| grow(bounds, thickness * 0.5)),
            Node::Round { child, radius } => child.bounds().map(|bounds| grow(bounds, *radius)),
            Node::Displace { child, amplitude, .. } => child.bounds().map(|bounds| grow(bounds, *amplitude)),
            Node::Twist { child, axis, .. } => {
                let (lo, hi) = child.bounds()?;
                let reach = lo.abs().max(hi.abs()) * (Vec3::ONE - *axis);
                let out = Vec3::splat(reach.length()) * (Vec3::ONE - *axis);
                Some((lo * *axis - out, hi * *axis + out))
            }
        }
    }

    /// The thinnest solid in it, which the grid may be too coarse for.
    fn thinnest(&self) -> f32 {
        match self {
            Node::Solid { solid, .. } => solid.thinnest(),
            Node::Union(nodes, _) | Node::Intersect(nodes, _) => nodes.iter().map(Node::thinnest).fold(f32::INFINITY, f32::min),
            Node::Subtract { base, cutter, .. } => base.thinnest().min(cutter.thinnest()),
            Node::Transform { child, scale, .. } => child.thinnest() * scale.abs().min_element(),
            Node::Shell { thickness, .. } => *thickness,
            Node::Round { child, radius } => child.thinnest() + radius * 2.0,
            Node::Mirror { child, .. } | Node::Displace { child, .. } | Node::Twist { child, .. } => child.thinnest(),
        }
    }

    /// How many solids `at` looks at.
    fn looks(&self) -> usize {
        match self {
            Node::Solid { solid: Solid::Tube(points), .. } => points.len() - 1,
            Node::Solid { .. } => 1,
            Node::Union(nodes, _) | Node::Intersect(nodes, _) => nodes.iter().map(Node::looks).fold(0, usize::saturating_add),
            Node::Subtract { base, cutter, .. } => base.looks().saturating_add(cutter.looks()),
            Node::Mirror { child, axes } => child.looks().saturating_mul(images(Vec3::ZERO, *axes).count()),
            Node::Displace { child, octaves, .. } => child.looks().saturating_add(*octaves),
            Node::Transform { child, .. } | Node::Shell { child, .. } | Node::Round { child, .. } | Node::Twist { child, .. } => child.looks(),
        }
    }
}

// -------------------------------------------------------------------------------------------- meshing

fn sample(tree: &Node, (lo, hi): (Vec3, Vec3), voxel_size: f32) -> VoxelGrid {
    let dims = (hi - lo).to_array().map(|s| (s / voxel_size).ceil().max(1.0) as usize + 2 * PAD);
    let mut grid = VoxelGrid {
        dims,
        voxel_size,
        sdf: Default::default(),
        colors: Default::default(),
        meshing_mode: VoxelMeshingMode::SmoothSurfaceNets,
        center: (lo + hi) * 0.5,
    };
    let layers: Vec<usize> = (0..dims[2]).collect();
    let layer = |_, &z: &usize| {
        let cells = (0..dims[1]).flat_map(|y| (0..dims[0]).map(move |x| (x, y)));
        cells.map(|(x, y)| tree.at(grid.cell_pos(x, y, z)).0).collect::<Vec<f32>>()
    };
    let sdf: Vec<f32> = parallel_map(&layers, layer).into_iter().flatten().collect();
    grid.sdf = sdf.into();
    grid
}

/// Which sides of the grid the shape reaches, below and above. It is cut off there.
fn cut_sides(grid: &VoxelGrid) -> (Vec3, Vec3) {
    let (mut below, mut above) = (Vec3::ZERO, Vec3::ZERO);
    let dims = grid.dims;
    for (i, _) in grid.sdf.iter().enumerate().filter(|(_, d)| **d < 0.0) {
        let cell = [i % dims[0], i / dims[0] % dims[1], i / dims[0] / dims[1]];
        for axis in 0..3 {
            if cell[axis] < PAD {
                below[axis] = 1.0;
            }
            if cell[axis] >= dims[axis] - PAD {
                above[axis] = 1.0;
            }
        }
    }
    (below, above)
}

/// The shape in voxels, with empty ones all around.
fn whole(tree: &Node, mut bounds: (Vec3, Vec3), resolution: usize) -> Result<VoxelGrid, String> {
    let size = (bounds.1 - bounds.0).to_array();
    if size.iter().any(|s| *s <= 0.0 || !s.is_finite()) {
        return Err("Nothing is left of the shape: what `intersect` keeps does not overlap".into());
    }
    // A coarse grid is enough to see whether the box is too small.
    let mut detail = resolution.min(24);
    for _ in 0..24 {
        let size = bounds.1 - bounds.0;
        let grid = sample(tree, bounds, size.max_element() / detail as f32);
        let (below, above) = cut_sides(&grid);
        if below + above != Vec3::ZERO {
            let step = size * 0.2 + grid.voxel_size;
            bounds = (bounds.0 - below * step, bounds.1 + above * step);
        } else if detail < resolution {
            detail = resolution;
        } else {
            return Ok(grid);
        }
    }
    Err("The shape has no end, probably because of a `plane` that is not cut. Pass `bounds_min` and `bounds_max`".into())
}

/// Moves a vertex onto the surface, as far as its own cell allows.
fn settle(tree: &Node, start: Vec3, lo: Vec3, hi: Vec3) -> (Vec3, [f32; 3]) {
    let size = (hi - lo).x;
    let margin = size * 0.02;
    let (mut p, reach) = (start, size * 0.05);
    for _ in 0..3 {
        let slope = Vec3::from_array([Vec3::X, Vec3::Y, Vec3::Z].map(|axis| tree.at(p + axis * reach).0 - tree.at(p - axis * reach).0));
        let slope = slope / (2.0 * reach);
        let step = slope * (tree.at(p).0 / slope.length_squared().max(1e-4));
        p = (p - step.clamp_length_max(size)).clamp(lo + margin, hi - margin);
        if step.length() < size * 1e-3 {
            break;
        }
    }
    (p, tree.at(p).1.unwrap_or(Vec3::ONE).to_array())
}

pub struct Built {
    pub mesh: Mesh,
    /// What the grid was too coarse for.
    pub warning: Option<String>,
}

/// The mesh of `add_sdf_mesh`.
pub fn build(args: &Value) -> Result<Built, String> {
    let mut tree = Node::read(&args["sdf"], "sdf", 0)?;
    let resolution = args["resolution"].as_u64().map_or(DEFAULT_RESOLUTION, |n| n as usize).clamp(12, VoxelGrid::MAX_RESOLUTION);
    let thinnest = tree.thinnest();

    let corner = |key: &str| (!args[key].is_null()).then(|| numbers::<3>(&args[key]).map(Vec3::from).ok_or(format!("`{key}` must be 3 numbers")));
    let bounds = match (corner("bounds_min").transpose()?, corner("bounds_max").transpose()?) {
        (Some(a), Some(b)) => {
            let (lo, hi) = (a.min(b), a.max(b));
            if (hi - lo).min_element() <= 0.0 {
                return Err("`bounds_min` and `bounds_max` need some room between them on every axis".into());
            }
            let place = Place { center: (lo + hi) * 0.5, turn: Quat::IDENTITY };
            let inside = Node::Solid { solid: Solid::Box { half: (hi - lo) * 0.5, radius: 0.0 }, place, color: None };
            let found = tree.bounds().map_or((lo, hi), |(a, b)| (lo.max(a), hi.min(b)));
            tree = Node::Intersect(vec![tree, inside], 0.0);
            found
        }
        (None, None) => tree.bounds().ok_or("The shape has no end. Cut a `plane` with something, or pass `bounds_min` and `bounds_max`")?,
        _ => return Err("`bounds_min` and `bounds_max` go together".into()),
    };
    let side = resolution + 2 * PAD;
    if tree.looks().saturating_mul(side.pow(3)) > MAX_LOOKS {
        return Err(format!("The tree has too many nodes ({}) for resolution {resolution}. Use a lower one, or make several parts", tree.looks()));
    }

    let mut grid = whole(&tree, bounds, resolution)?;
    if !grid.sdf.iter().any(|d| *d < 0.0) {
        return Err(format!(
            "Nothing is left of the shape: it is cut away, or thinner than a voxel ({:.4}) at resolution {resolution}",
            grid.voxel_size
        ));
    }
    grid.join_diagonals();
    let (mut mesh, cells) = grid.surface_nets();
    let vertices: Vec<usize> = (0..cells.len()).collect();
    let chunks: Vec<&[usize]> = vertices.chunks(512).collect();
    let settled = parallel_map(&chunks, |_, chunk| {
        let one = |&v: &usize| {
            let [x, y, z] = cells[v];
            settle(&tree, mesh.positions[v], grid.cell_pos(x, y, z), grid.cell_pos(x + 1, y + 1, z + 1))
        };
        chunk.iter().map(one).collect::<Vec<_>>()
    });
    let (positions, colors): (Vec<Vec3>, Vec<[f32; 3]>) = settled.into_iter().flatten().unzip();
    mesh.positions = positions.into();
    mesh.colors = colors.into();

    let smooth = args["smooth_iterations"].as_u64().unwrap_or(0).min(10);
    if smooth > 0 {
        smooth_vertices(&mut mesh, 0.35, smooth as usize);
    }
    if let Some(most) = args["max_triangles"].as_u64() {
        let mut target = most as usize;
        while target >= 4 && crate::modeling_ops::decimate(&mut mesh, target).triangles > most as usize {
            target = target * 9 / 10;
        }
        let left = crate::agent_tools::triangle_count(&mesh);
        if left > most as usize {
            return Err(format!("This shape needs at least {left} triangles; raise `max_triangles` or make it simpler"));
        }
    }
    mesh.recalculate_normals();
    let warning = (thinnest < grid.voxel_size * 1.5).then(|| {
        format!(
            "The thinnest node is {thinnest:.4} thick and a voxel is {:.4}, so parts of the shape may be missing. Use a higher resolution (up to {}) or make thin pieces as parts of their own",
            grid.voxel_size,
            VoxelGrid::MAX_RESOLUTION
        )
    });
    Ok(Built { mesh, warning })
}

/// The tree with `color` on every solid that has none, if another one has. Cutters stay without, so they do not
/// paint what they cut.
pub fn painted(tree: &Value, color: &Value) -> Option<Value> {
    fn has_color(node: &Value) -> bool {
        let Some(map) = node.as_object() else { return false };
        let inner = ["child", "base", "cutter"].iter().filter_map(|key| map.get(*key));
        let inner = inner.chain(map.get("children").and_then(Value::as_array).into_iter().flatten());
        map.get("color").is_some_and(|color| !color.is_null()) || inner.into_iter().any(has_color)
    }
    fn fill(node: &mut Value, color: &Value) {
        let Some(map) = node.as_object_mut() else { return };
        let mut solid = true;
        for key in ["child", "base", "children"] {
            match map.get_mut(key) {
                Some(Value::Array(nodes)) => nodes.iter_mut().for_each(|node| fill(node, color)),
                Some(node) => fill(node, color),
                None => continue,
            }
            solid = false;
        }
        if solid && map.get("color").is_none_or(Value::is_null) {
            map.insert("color".into(), color.clone());
        }
    }
    has_color(tree).then(|| {
        let mut tree = tree.clone();
        fill(&mut tree, color);
        tree
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_tools::triangle_count;
    use crate::comment_loop_tests::Editor;
    use crate::modeling::signed_volume;
    use crate::modeling_ops::check_mesh;
    use crate::scene::Scene;
    use serde_json::json;
    use std::f32::consts::{PI, TAU};

    #[track_caller]
    fn closed(args: Value) -> Built {
        let built = build(&args).unwrap_or_else(|e| panic!("{args}: {e}"));
        let report = check_mesh(&built.mesh);
        assert!(report.watertight && !report.inside_out && report.inconsistent_edges == 0, "{args}: {report:?}");
        built
    }

    #[track_caller]
    fn sized(sdf: Value, volume: f32, low: [f32; 3], high: [f32; 3]) -> Mesh {
        let mesh = closed(json!({"sdf": sdf.clone(), "resolution": 64})).mesh;
        let (lo, hi) = mesh.bounds();
        let voxel = (hi - lo).max_element() / 64.0;
        assert!(lo.abs_diff_eq(low.into(), voxel * 0.6) && hi.abs_diff_eq(high.into(), voxel * 0.6), "{sdf}: {lo} {hi}");
        assert!((signed_volume(&mesh) / volume - 1.0).abs() < 0.02, "{sdf}: {} instead of {volume}", signed_volume(&mesh));
        mesh
    }

    #[test]
    fn every_solid_has_the_size_it_says() {
        let ball = 4.0 / 3.0 * PI;
        sized(json!({"op": "sphere", "radius": 1, "center": [1, 2, 3]}), ball, [0.0, 1.0, 2.0], [2.0, 3.0, 4.0]);
        sized(json!({"op": "box", "size": [1, 2, 3]}), 6.0, [-0.5, -1.0, -1.5], [0.5, 1.0, 1.5]);
        sized(json!({"op": "box", "size": [1, 1, 1], "radius": 0.5}), ball / 8.0, [-0.5; 3], [0.5; 3]);
        sized(json!({"op": "box", "size": [2, 1, 1], "rotation_deg": [0, 90, 0]}), 2.0, [-0.5, -0.5, -1.0], [0.5, 0.5, 1.0]);
        sized(json!({"op": "capsule", "a": [0, 0, 0], "b": [0, 2, 0], "radius": 0.5}), ball / 8.0 + PI * 0.5, [-0.5, -0.5, -0.5], [0.5, 2.5, 0.5]);
        sized(json!({"op": "cylinder", "radius": 1, "height": 2}), TAU, [-1.0; 3], [1.0; 3]);
        sized(json!({"op": "cone", "radius_bottom": 1, "radius_top": 0.5, "height": 1.2}), PI * 1.2 * 1.75 / 3.0, [-1.0, -0.6, -1.0], [1.0, 0.6, 1.0]);
        sized(json!({"op": "torus", "major_radius": 1, "minor_radius": 0.3}), TAU * PI * 0.09, [-1.3, -0.3, -1.3], [1.3, 0.3, 1.3]);
        sized(json!({"op": "ellipsoid", "radii": [1, 0.5, 0.7]}), ball * 0.35, [-1.0, -0.5, -0.7], [1.0, 0.5, 0.7]);
        sized(json!({"op": "spline_tube", "points": [[0, 0, 0], [1, 0, 0], [2, 0, 0]], "radius": 0.2}), ball * 0.008 + PI * 0.08, [-0.2; 3], [2.2, 0.2, 0.2]);
        // A ball that holds the other end of the tube.
        sized(json!({"op": "spline_tube", "points": [[0, 0, 0], [0.1, 0, 0]], "radii": [0.5, 0.1]}), ball / 8.0, [-0.5; 3], [0.5; 3]);
    }

    #[test]
    fn nodes_change_what_is_in_them() {
        let ball = 4.0 / 3.0 * PI;
        let sphere = |x: f32, y: f32| json!({"op": "sphere", "radius": 0.5, "center": [x, y, 0]});
        sized(json!({"op": "subtract", "base": {"op": "box", "size": [2, 2, 2]}, "cutter": {"op": "box", "size": [1, 1, 3]}}), 6.0, [-1.0; 3], [1.0; 3]);
        sized(json!({"op": "intersect", "children": [{"op": "sphere", "radius": 1}, {"op": "plane"}]}), ball / 2.0, [-1.0, -1.0, -1.0], [1.0, 0.0, 1.0]);
        sized(json!({"op": "transform", "position": [5, 0, 0], "scale": [-2, 1, 1], "child": sphere(0.5, 0.0)}), ball / 4.0, [3.0, -0.5, -0.5], [5.0, 0.5, 0.5]);
        // The image goes across x only, and from either side.
        for x in [-1.0, 1.0] {
            sized(json!({"op": "mirror", "child": sphere(x, 1.0)}), ball / 4.0, [-1.5, 0.5, -0.5], [1.5, 1.5, 0.5]);
        }
        sized(json!({"op": "mirror", "y": true, "child": sphere(1.0, 1.0)}), ball / 4.0, [0.5, -1.5, -0.5], [1.5, 1.5, 0.5]);
        sized(json!({"op": "mirror", "x": true, "y": true, "child": sphere(1.0, 1.0)}), ball / 2.0, [-1.5, -1.5, -0.5], [1.5, 1.5, 0.5]);
        sized(json!({"op": "shell", "thickness": 0.2, "child": {"op": "sphere", "radius": 1}}), ball * (1.331 - 0.729), [-1.1; 3], [1.1; 3]);
        sized(json!({"op": "round", "radius": 0.5, "child": {"op": "sphere", "radius": 0.5}}), ball, [-1.0; 3], [1.0; 3]);
        // Two halves that melt together have more between them than two that only touch.
        let pair = |k: f32| json!({"sdf": {"op": "union", "smooth_k": k, "children": [sphere(-0.6, 0.0), sphere(0.6, 0.0)]}});
        let (apart, melted) = (closed(pair(0.0)).mesh, closed(pair(0.5)).mesh);
        assert!((check_mesh(&apart).components, check_mesh(&melted).components) == (2, 1));
        assert!(signed_volume(&melted) > signed_volume(&apart));
        closed(json!({"sdf": {"op": "displace", "amplitude": 0.1, "child": {"op": "sphere"}}}));
        closed(json!({"sdf": {"op": "displace", "frequency": 1e6, "octaves": 8, "child": {"op": "sphere"}}}));
    }

    /// The same way round as `deform_object`.
    #[test]
    fn twists_turn_like_those_of_meshes() {
        for (axis, letter) in ["x", "y", "z"].into_iter().enumerate() {
            let along = Vec3::AXES[axis];
            let side = Vec3::AXES[(axis + 1) % 3];
            let size = along * 1.9 + side * 0.9 + Vec3::splat(0.1);
            let tree = json!({"op": "twist", "axis": letter, "angle_per_unit_deg": 45, "child": {"op": "box", "size": size.to_array()}});
            let twisted = closed(json!({"sdf": tree, "resolution": 96})).mesh;
            let mut bar = crate::modeling::transformed(&Mesh::cube(1.0), glam::Mat4::from_scale(size));
            crate::modeling_ops::deform(&mut bar, axis, crate::modeling_ops::Deform::Twist { angle_deg: 45.0 }).unwrap();
            for mesh in [twisted, bar] {
                let end = mesh.positions.iter().filter(|p| p.dot(along) > 0.95);
                let furthest = end.max_by(|a, b| a.dot(side).total_cmp(&b.dot(side))).unwrap();
                assert!(furthest.dot(Vec3::AXES[(axis + 2) % 3]) > 0.2, "{letter}: {furthest}");
            }
        }
    }

    /// What the boxes of the nodes say is only a first guess.
    #[test]
    fn nothing_is_cut_off_by_accident() {
        let many: Vec<Value> = (0..40).map(|_| json!({"op": "sphere", "radius": 0.5})).collect();
        let stretched = json!({"op": "transform", "scale": [4, 1, 1], "child": {"op": "sphere", "radius": 0.5}});
        for sdf in [json!({"op": "union", "smooth_k": 1, "children": many}), json!({"op": "round", "radius": 0.3, "child": stretched})] {
            let mesh = closed(json!({"sdf": sdf, "resolution": 32})).mesh;
            let (lo, hi) = mesh.bounds();
            assert!((lo + hi).length() < 0.02 * (hi - lo).length(), "{sdf}: {lo} {hi}");
        }
        // Thin skins and fine bumps leave voxels that touch along an edge.
        let shell = json!({"op": "shell", "thickness": 0.1, "child": {"op": "sphere"}});
        closed(json!({"sdf": {"op": "displace", "amplitude": 0.3, "frequency": 9, "child": shell}}));
        closed(json!({"sdf": {"op": "sphere"}, "resolution": 128}));

        let ground = json!({"op": "union", "children": [{"op": "plane"}, {"op": "sphere"}]});
        assert!(build(&json!({"sdf": ground})).err().unwrap().contains("The shape has no end"));
        let cut = closed(json!({"sdf": ground, "bounds_min": [-1, -0.25, -1], "bounds_max": [1, 2, 1], "resolution": 64})).mesh;
        let (lo, hi) = cut.bounds();
        assert!(lo.abs_diff_eq(Vec3::new(-1.0, -0.25, -1.0), 0.02) && hi.abs_diff_eq(Vec3::new(1.0, 0.5, 1.0), 0.02), "{lo} {hi}");
    }

    #[test]
    fn a_triangle_limit_is_kept() {
        for (most, sdf) in [(200, json!({"op": "sphere"})), (800, json!({"op": "torus"})), (20, json!({"op": "box"}))] {
            let mesh = closed(json!({"sdf": sdf, "max_triangles": most})).mesh;
            assert!(triangle_count(&mesh) <= most, "{}", triangle_count(&mesh));
        }
    }

    #[test]
    fn details_that_are_too_thin_are_reported() {
        let antenna = json!({"op": "union", "children": [{"op": "sphere", "radius": 2}, {"op": "capsule", "a": [0, 0, 0], "b": [0, 5, 0], "radius": 0.01}]});
        let warning = closed(json!({"sdf": antenna})).warning.unwrap();
        assert!(warning.contains("0.0200 thick"), "{warning}");
        assert!(closed(json!({"sdf": {"op": "spline_tube", "points": [[0, 0, 0], [0, 1, 0]], "radii": [0.3, 0]}})).warning.is_none());
    }

    #[test]
    fn mistakes_name_the_node() {
        let sphere = json!({"op": "sphere"});
        let mut deep = sphere.clone();
        for _ in 0..90 {
            deep = json!({"op": "round", "child": deep});
        }
        let mut wide = sphere.clone();
        for _ in 0..9 {
            wide = json!({"op": "union", "children": [wide.clone(), wide.clone(), wide.clone(), wide]});
        }
        for (sdf, wanted) in [
            (json!({"op": "sphere", "raduis": 1}), "`sdf` is a sphere and has no `raduis`; did you mean `radius`?"),
            (json!({"op": "union", "children": [sphere, {"op": "sphere", "radius": 0}]}), "`sdf.children[1].radius` of this sphere must be more than 0, not 0"),
            (json!({"op": "union", "children": []}), "a list of at least one node"),
            (json!({"op": "unoin", "children": [sphere]}), "Did you mean `union`?"),
            (json!({"radius": 1}), "`sdf` needs `op`"),
            (json!("sphere"), "`sdf` must be a node such as"),
            (json!({"op": "subtract", "base": sphere}), "`sdf` is a subtract and needs `cutter`"),
            (json!({"op": "round", "child": {"op": "capsule", "b": [0, 1, 0]}}), "`sdf.child` is a capsule and needs `a`"),
            (json!({"op": "box", "size": [1, 0.2, 1], "radius": 0.4}), "`sdf.radius` of this box must be from 0 to 0.1, half of the shortest side, not 0.4"),
            (json!({"op": "box", "size": [1, 2]}), "must be 3 numbers, not [1,2]"),
            (json!({"op": "capsule", "a": [1e39, 0, 0], "b": [0, 0, 0]}), "must be 3 numbers"),
            (json!({"op": "sphere", "color": [255, 0, 0]}), "3 numbers from 0 to 1"),
            (json!({"op": "spline_tube", "points": [[0, 0, 0]]}), "2 to 256 points"),
            (json!({"op": "spline_tube", "points": [[0, 0, 0], [1, 0, 0]], "radii": [1]}), "2 numbers from 0, one for each point"),
            (json!({"op": "mirror", "x": false, "child": sphere}), "mirrors nothing"),
            (json!({"op": "twist", "child": sphere}), "needs `angle_per_unit_deg`"),
            (json!({"op": "twist", "child": sphere, "angle_per_unit_deg": 9, "axis": "q"}), "must be \"x\", \"y\" or \"z\", not \"q\""),
            (json!({"op": "plane"}), "The shape has no end"),
            (json!({"op": "subtract", "base": sphere, "cutter": {"op": "box", "size": [2, 2, 2]}}), "Nothing is left of the shape"),
            (json!({"op": "intersect", "children": [sphere, {"op": "sphere", "center": [5, 0, 0]}]}), "Nothing is left of the shape"),
            (deep, "more than 64 nodes inside each other"),
            (wide, "too many nodes"),
        ] {
            let said = build(&json!({"sdf": sdf})).err().unwrap_or_else(|| panic!("{sdf} is fine"));
            assert!(said.contains(wanted), "{sdf}\n  said {said}\n  not {wanted}");
        }
        assert!(build(&json!({"sdf": sphere, "bounds_min": [0, 0, 0]})).err().unwrap().contains("go together"));
        // Everything that agents read about exists, and the fields too.
        for (op, fields) in OPS {
            let said = build(&json!({"sdf": {"op": op, "nothing": 1}})).err().unwrap();
            assert!(!said.contains("does not exist"), "{said}");
            for field in fields.split(';').next().unwrap().split(", ").filter(|field| !field.starts_with(['1', '0'])) {
                let name = field.split([' ', '?']).next().unwrap();
                let wrong = build(&json!({"sdf": {"op": op, name: {"no": 1}}})).err().unwrap();
                assert!(!wrong.contains(&format!("has no `{name}`")), "{op}: {wrong}");
            }
        }
    }

    #[test]
    fn colours_blend_and_cutters_paint_only_when_told() {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        let apple = |cutter: Value| {
            json!({"sdf": {"op": "subtract", "cutter": cutter, "base": {"op": "union", "children": [
                {"op": "sphere", "color": [1, 0, 0]}, {"op": "capsule", "a": [0, 0.4, 0], "b": [0, 0.8, 0], "radius": 0.06}
            ]}}, "color": [0, 1, 0], "resolution": 40})
        };
        let bite = json!({"op": "sphere", "radius": 0.3, "center": [0.5, 0, 0]});
        let mut painted = bite.clone();
        painted["color"] = json!([1, 1, 0.5]);
        for (cutter, inside) in [(bite, [1.0, 0.0, 0.0]), (painted, [1.0, 1.0, 0.5])] {
            let made = e.call("add_sdf_mesh", apple(cutter));
            assert!(made.ok, "{}", made.message);
            let part = e.scene.objects.last().unwrap();
            let color_at = |p: Vec3| {
                let nearest = (0..part.mesh.positions.len()).min_by(|a, b| part.mesh.positions[*a].distance(p).total_cmp(&part.mesh.positions[*b].distance(p)));
                part.mesh.colors[nearest.unwrap()]
            };
            assert_eq!((part.color, color_at(Vec3::new(0.0, 0.85, 0.0)), color_at(Vec3::new(-0.5, 0.0, 0.0))), ([1.0; 3], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]));
            assert_eq!(color_at(Vec3::new(0.2, 0.0, 0.0)), inside);
        }
        // Without colours in the tree it is the colour of the part.
        assert!(e.call("add_sdf_mesh", json!({"sdf": {"op": "sphere"}, "color": [0, 0, 1]})).ok);
        let part = e.scene.objects.last().unwrap();
        assert!(part.color == [0.0, 0.0, 1.0] && part.mesh.colors.iter().all(|c| *c == [1.0; 3]));
    }

    #[test]
    fn the_part_keeps_its_tree() {
        let mut e = Editor::new();
        e.scene = Scene::empty();
        let cushion = json!({"op": "union", "smooth_k": 0.18, "children": [
            {"op": "box", "size": [1, 0.35, 0.9], "radius": 0.14, "color": [0.7, 0.2, 0.2]},
            {"op": "mirror", "child": {"op": "sphere", "center": [0.42, 0.1, 0], "radius": 0.22, "color": [0.85, 0.4, 0.25]}}
        ]});
        let made = e.call("add_sdf_mesh", json!({"name": "Cushion", "resolution": 32, "sdf": cushion, "position": [0, 1, 0]}));
        assert!(made.ok, "{}", made.message);
        assert!(made.data["warning"].is_null() && made.data["triangles"].as_u64().unwrap() > 1000);
        let id = made.data["object_id"].as_u64().unwrap();
        let lighter = e.call("update_part_recipe", json!({"object_id": id, "params": {"max_triangles": 400}}));
        assert!(lighter.ok, "{}", lighter.message);
        assert!(lighter.data["recipe"]["kind"] == "sdf" && triangle_count(&e.scene.objects[0].mesh) <= 400);
        let wrong = e.call("update_part_recipe", json!({"object_id": id, "params": {"sdf": {"op": "sphere", "r": 1}}}));
        assert!(!wrong.ok && wrong.message.contains("has no `r`"), "{}", wrong.message);

        let code = "let body = sdf({op: \"union\", smooth_k: 0.1, children: [{op: \"sphere\"}, {op: \"capsule\", a: [0, 0, 0], b: [0, 1, 0]}]}, 24)
            return body.subtract(box(2).translate(0, -1, 0))";
        let mixed = e.call("run_geometry_script", json!({"code": code}));
        assert!(mixed.ok, "{}", mixed.message);
        assert!(check_mesh(&e.scene.objects[1].mesh).watertight);
        let wrong = e.call("run_geometry_script", json!({"code": "return sdf({op: \"sphere\"}, {max_triangels: 50})"}));
        assert!(!wrong.ok && wrong.message.contains("sdf has no option `max_triangels`; did you mean `max_triangles`?"), "{}", wrong.message);
    }
}
