//! What scripts can call: the functions and the methods of meshes. `USAGE` is what agents read and
//! also what says how many values each takes and what they are when left out.
use super::{MAX_LOG, MAX_PARTS, MAX_TRIANGLES, Part, Res, Val, Vm};
use crate::agent_tools::{edit_mesh_op, triangle_count};
use crate::curves::{CurveMode, sample_2d_shape, sample_curve_2d, sample_curve_3d};
use crate::ipc::parse_vec3;
use crate::mesh::Mesh;
use crate::modeling::{self, BooleanOp};
use crate::modeling_ops::{Rng, fbm_noise_3d};
use crate::parametric::{Modifier, PartRecipe};
use crate::scene::Transform;
use crate::tool_check::{check_args, closest};
use crate::voxel::VoxelGrid;
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::LazyLock;

/// `name` is needed, `name?` is not, and `name = 1` is 1 when left out. `...` takes any number.
const USAGE: &[(&str, &[&str])] = &[
    ("Numbers (angles of sin, cos and tan in radians)", &[
        "sin(x)", "cos(x)", "tan(x)", "asin(x)", "acos(x)", "atan(x)", "atan2(y, x)", "sqrt(x)", "pow(x, power)", "abs(x)",
        "floor(x)", "ceil(x)", "round(x)", "min(...)", "max(...)", "clamp(x, low, high)", "lerp(a, b, t)", "deg(radians)",
        "rad(degrees)", "noise3d(x, y, z, octaves = 3, seed = 1)", "rand(seed?)",
    ]),
    ("Lists and vectors", &["len(list)", "vec2(x, y)", "vec3(x, y, z)", "dot(a, b)", "cross(a, b)", "norm(v)", "dist(a, b)"]),
    ("Lists of points", &[
        "circle_points(radius = 0.5, segments = 24)",
        "rounded_rect_points(width = 1, height = 1, radius = 0.1, segments = 5)",
        "star_points(points = 5, outer = 0.5, inner?)",
        "gear_points(teeth = 12, outer = 0.5, inner?)",
        "arch_points(width = 1, height = 1.5, arch_height?, segments = 12)",
        "sample_spline(points, steps = 8, closed = false)",
        "sample_bezier(points, steps = 8, closed = false)",
    ]),
    ("Meshes, around the origin", &[
        "cube(size = 1)",
        "box(x = 1, y?, z?)",
        "sphere(radius = 0.5, rings = 12, segments = 18)",
        "cylinder(radius = 0.5, height = 1, segments = 16)",
        "cone(bottom = 0.5, top = 0, height = 1, segments = 16)",
        "plane(size = 2, segments = 1)",
        "torus(radius = 0.6, tube = 0.2, segments = 20, sides = 12)",
    ]),
    ("Meshes with the options of add_extrude, add_lathe, add_sweep, add_loft, add_mesh and add_sdf_mesh, as in {twist_deg: 90}", &[
        "extrude(profile, height = 1, options?)",
        "lathe(profile, segments = 24, angle_deg = 360, cap = true, options?)",
        "sweep(path, radius_or_profile = 0.1, options?)",
        "loft(sections, cap = true, closed = false, options?)",
        "mesh_from(vertices, faces)",
        "sdf(tree, resolution = 48, options?)",
    ]),
    ("The script", &["param(name, default?)", "emit(name, mesh, options?)", "log(...)"]),
];

/// Methods of meshes. They give a new mesh and leave the old one as it is.
const METHODS: &[(&str, &[&str])] = &[
    ("Move (degrees, about the origin; a vector works too)", &["translate(x, y, z)", "rotate(x, y, z)", "scale(x, y?, z?)"]),
    ("Put together", &["merge(mesh)", "union(mesh)", "subtract(mesh)", "intersect(mesh)"]),
    ("Change, with the options of the modifiers", &[
        "bevel(width?, segments?, angle_deg?, options?)",
        "solidify(thickness?, offset?, options?)",
        "bisect(plane_point, plane_normal, clear_inner?, clear_outer?, fill?, options?)",
        "smooth(strength?, iterations?, options?)",
        "subdivide_smooth(levels?, options?)",
        "decimate(ratio?, options?)",
        "bend(axis?, angle_deg?, toward?, options?)",
        "twist(axis?, angle_deg?, options?)",
        "taper(axis?, factor?, options?)",
        "displace(amplitude?, frequency?, octaves?, seed?, options?)",
        "lattice(resolution?, points?, offsets?, options?)",
        "mirror(axis?, options?)",
        "array(count?, offset?, rotation_deg?, scale?, options?)",
        "weld(tolerance?)",
    ]),
    ("Other", &["paint(r, g, b)", "bounds()"]),
];

pub fn reference() -> String {
    let list = |groups: &[(&str, &[&str])]| {
        groups.iter().map(|(title, usages)| format!("{title}: {}.", usages.join(", "))).collect::<Vec<_>>().join(" ")
    };
    format!("{} Methods of a mesh, which give a new one: {}", list(USAGE), list(METHODS))
}

struct Usage {
    text: &'static str,
    /// The name of each value, and what is written after it: nothing, `?` or a default.
    values: Vec<(&'static str, &'static str)>,
}

fn usages(groups: &'static [(&str, &[&'static str])]) -> HashMap<&'static str, Usage> {
    let read = |text: &'static str| {
        let (name, values) = text.trim_end_matches(')').split_once('(').unwrap_or((text, ""));
        let values = values.split(", ").filter(|value| !value.is_empty());
        let values = values.map(|value| match value.split_once(" = ") {
            Some(pair) => pair,
            None => value.strip_suffix('?').map_or((value, ""), |name| (name, "?")),
        });
        (name, Usage { text, values: values.collect() })
    };
    groups.iter().flat_map(|(_, usages)| usages.iter().copied()).map(read).collect()
}

/// The values of one call.
struct Args {
    usage: &'static Usage,
    given: Vec<Val>,
}

impl Args {
    fn new(usage: &'static Usage, given: Vec<Val>) -> Res<Self> {
        let any = usage.values.first().is_some_and(|(name, _)| *name == "...");
        let needed = usage.values.iter().filter(|(_, rest)| rest.is_empty()).count();
        if !any && given.len() > usage.values.len() {
            return Err(format!("{} got {} values", usage.text, given.len()));
        }
        if given.len() < needed {
            return Err(format!("{} needs `{}`", usage.text, usage.values[given.len()].0));
        }
        Ok(Self { usage, given })
    }

    fn get(&self, i: usize) -> Option<&Val> {
        self.given.get(i).filter(|value| !matches!(value, Val::Null))
    }

    fn wrong<T>(&self, i: usize, wanted: &str) -> Res<T> {
        let name = self.usage.values.get(i).map_or("...", |value| value.0);
        let got = self.get(i).map_or("null".into(), Val::what);
        Err(format!("{}: `{name}` must be {wanted}, not {got}", self.usage.text))
    }

    fn number(&self, i: usize) -> Res<f64> {
        match self.get(i) {
            Some(Val::Num(n)) => Ok(*n),
            Some(_) => self.wrong(i, "a number"),
            None => self.usage.values.get(i).and_then(|value| value.1.parse().ok()).map_or_else(|| self.wrong(i, "a number"), Ok),
        }
    }

    fn size(&self, i: usize) -> Res<f32> {
        let n = self.number(i)? as f32;
        if n > 0.0 && n.is_finite() { Ok(n) } else { self.wrong(i, "more than 0") }
    }

    fn size_or(&self, i: usize, other: f32) -> Res<f32> {
        if self.get(i).is_some() { self.size(i) } else { Ok(other) }
    }

    fn count(&self, i: usize, low: usize, high: usize) -> Res<usize> {
        let n = self.number(i)?;
        if n.fract() != 0.0 || n < low as f64 || n > high as f64 {
            return self.wrong(i, &format!("a whole number from {low} to {high}"));
        }
        Ok(n as usize)
    }

    fn flag(&self, i: usize) -> bool {
        self.get(i).map_or(self.usage.values[i].1 == "true", Val::truthy)
    }

    fn text(&self, i: usize) -> Res<&str> {
        if let Some(Val::Text(text)) = self.get(i) { Ok(text) } else { self.wrong(i, "a text") }
    }

    fn mesh(&self, i: usize) -> Res<&Rc<Mesh>> {
        if let Some(Val::Mesh(mesh)) = self.get(i) { Ok(mesh) } else { self.wrong(i, "a mesh") }
    }

    fn list(&self, i: usize) -> Res<&Rc<Vec<Val>>> {
        if let Some(Val::List(items)) = self.get(i) { Ok(items) } else { self.wrong(i, "a list") }
    }

    fn vec3(&self, i: usize) -> Res<Vec3> {
        match self.get(i).and_then(Val::numbers).as_deref() {
            Some([x, y, z]) => Ok(Vec3::new(*x as f32, *y as f32, *z as f32)),
            _ => self.wrong(i, "a vector [x, y, z]"),
        }
    }

    fn points<const N: usize>(&self, i: usize) -> Res<Vec<[f32; N]>> {
        let point = |(at, value): (usize, &Val)| {
            let numbers = value.numbers().and_then(|n| <[f64; N]>::try_from(n).ok());
            let wanted = || format!("{}: `{}[{at}]` must be {N} numbers, not {}", self.usage.text, self.usage.values[i].0, value.what());
            numbers.map(|n| n.map(|n| n as f32)).ok_or_else(wanted)
        };
        self.list(i)?.iter().enumerate().map(point).collect()
    }

    /// Takes a map of options at the end off, for a call that can have one.
    fn options(&mut self) -> Res<Map<String, Value>> {
        if self.usage.values.last().is_none_or(|value| value.0 != "options") {
            return Ok(Map::new());
        }
        match self.given.last() {
            Some(Val::Map(_)) => {
                let Value::Object(options) = self.given.pop().unwrap_or(Val::Null).to_json()? else { return Ok(Map::new()) };
                Ok(options)
            }
            _ if self.given.len() == self.usage.values.len() => self.wrong(self.given.len() - 1, "a map such as {seed: 2}"),
            _ => Ok(Map::new()),
        }
    }
}

fn vector(v: Vec3) -> Val {
    Val::list(v.to_array().map(|n| Val::Num(n.into())))
}

impl Vm {
    /// Calls something that is not a function of the script.
    pub(super) fn call(&mut self, name: &str, given: Vec<Val>) -> Res<Val> {
        static FUNCTIONS: LazyLock<HashMap<&str, Usage>> = LazyLock::new(|| usages(USAGE));
        let name = if name == "print" { "log" } else { name };
        let Some(usage) = FUNCTIONS.get(name) else {
            let own = self.functions.keys().map(|name| &**name);
            return Err(match closest(name, FUNCTIONS.keys().copied().chain(own)) {
                Some(near) => format!("There is no function `{name}`; did you mean `{near}`?"),
                None => format!("There is no function `{name}`"),
            });
        };
        let mut args = Args::new(usage, given)?;
        let number = |n: f64| match n.is_finite() {
            true => Ok(Val::Num(n)),
            false => Err(format!("{name} gives no number for {}", args.given.iter().map(Val::show).collect::<Vec<_>>().join(", "))),
        };
        match name {
            "sin" => number(args.number(0)?.sin()),
            "cos" => number(args.number(0)?.cos()),
            "tan" => number(args.number(0)?.tan()),
            "asin" => number(args.number(0)?.asin()),
            "acos" => number(args.number(0)?.acos()),
            "atan" => number(args.number(0)?.atan()),
            "atan2" => number(args.number(0)?.atan2(args.number(1)?)),
            "sqrt" => number(args.number(0)?.sqrt()),
            "pow" => number(args.number(0)?.powf(args.number(1)?)),
            "abs" => number(args.number(0)?.abs()),
            "floor" => number(args.number(0)?.floor()),
            "ceil" => number(args.number(0)?.ceil()),
            "round" => number(args.number(0)?.round()),
            "deg" => number(args.number(0)?.to_degrees()),
            "rad" => number(args.number(0)?.to_radians()),
            "min" | "max" => {
                // Also of one list.
                let list = args.given.first().filter(|_| args.given.len() == 1).and_then(Val::numbers);
                let numbers = list.map_or_else(|| (0..args.given.len()).map(|i| args.number(i)).collect(), Ok)?;
                let pick = if name == "min" { f64::min } else { f64::max };
                numbers.into_iter().reduce(pick).map(Val::Num).ok_or_else(|| format!("{name} needs at least one number"))
            }
            "clamp" => {
                let (low, high) = (args.number(1)?, args.number(2)?);
                if low > high {
                    return Err(format!("clamp: `low` ({low}) is more than `high` ({high})"));
                }
                number(args.number(0)?.clamp(low, high))
            }
            "lerp" => {
                let (a, b, t) = (args.given[0].clone(), args.given[1].clone(), args.number(2)?);
                let (a, b) = (self.binary("*", a, Val::Num(1.0 - t))?, self.binary("*", b, Val::Num(t))?);
                self.binary("+", a, b)
            }
            "noise3d" => {
                let at = Vec3::new(args.number(0)? as f32, args.number(1)? as f32, args.number(2)? as f32);
                let (octaves, seed) = (args.count(3, 1, 8)?, args.count(4, 0, u32::MAX as usize)?);
                number(fbm_noise_3d(at, octaves, seed as u64).into())
            }
            // The same numbers each time the script runs, or a part would change when it is made again.
            "rand" => match args.get(0) {
                None => number(self.random.next_f32().into()),
                Some(_) => number(Rng::new(args.number(0)?.to_bits() ^ 0xA5A5_1234_5678_9ABC).next_f32().into()),
            },

            "len" => match args.get(0) {
                Some(Val::List(items)) => number(items.len() as f64),
                Some(Val::Map(map)) => number(map.len() as f64),
                Some(Val::Text(text)) => number(text.chars().count() as f64),
                _ => args.wrong(0, "a list, a map or a text"),
            },
            "vec2" => Ok(Val::list([Val::Num(args.number(0)?), Val::Num(args.number(1)?)])),
            "vec3" => Ok(Val::list([Val::Num(args.number(0)?), Val::Num(args.number(1)?), Val::Num(args.number(2)?)])),
            "cross" => Ok(vector(args.vec3(0)?.cross(args.vec3(1)?))),
            "dot" | "dist" => {
                let (Some(a), Some(b)) = (args.list(0)?.len().eq(&args.list(1)?.len()).then(|| args.given[0].numbers()).flatten(), args.given[1].numbers())
                else {
                    return Err(format!("{} needs two vectors of the same length", args.usage.text));
                };
                let pairs = a.iter().zip(&b);
                number(if name == "dot" { pairs.map(|(a, b)| a * b).sum() } else { pairs.map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt() })
            }
            "norm" => {
                let Some(v) = args.given[0].numbers() else { return args.wrong(0, "a vector") };
                let length = v.iter().map(|n| n * n).sum::<f64>().sqrt();
                if length < 1e-12 {
                    return args.wrong(0, "a vector that is not 0 long");
                }
                Ok(Val::list(v.iter().map(|n| Val::Num(n / length))))
            }

            "circle_points" => self.outline(json!({"type": "circle", "radius": args.size(0)?, "segments": args.count(1, 3, 512)?})),
            "rounded_rect_points" => self.outline(json!({
                "type": "rounded_rect", "width": args.size(0)?, "height": args.size(1)?, "radius": args.number(2)?,
                "corner_segments": args.count(3, 1, 64)?,
            })),
            "star_points" => {
                let outer = args.size(1)?;
                self.outline(json!({
                    "type": "star", "points": args.count(0, 3, 256)?, "outer_radius": outer, "inner_radius": args.size_or(2, outer * 0.45)?,
                }))
            }
            "gear_points" => {
                let outer = args.size(1)?;
                self.outline(json!({
                    "type": "gear", "teeth": args.count(0, 3, 256)?, "outer_radius": outer, "inner_radius": args.size_or(2, outer * 0.8)?,
                }))
            }
            "arch_points" => {
                let width = args.size(0)?;
                self.outline(json!({
                    "type": "arch", "width": width, "height": args.size(1)?, "arch_height": args.size_or(2, width * 0.5)?,
                    "segments": args.count(3, 2, 256)?,
                }))
            }
            "sample_spline" | "sample_bezier" => {
                let mode = if name == "sample_spline" { CurveMode::CatmullRom } else { CurveMode::Bezier };
                let (steps, closed) = (args.count(1, 1, 64)?, args.flag(2));
                self.budget.spend(args.list(0)?.len() * steps)?;
                let flat = args.list(0)?.first().and_then(Val::numbers).is_some_and(|point| point.len() == 2);
                Ok(if flat {
                    let points: Vec<Vec2> = args.points::<2>(0)?.into_iter().map(Vec2::from).collect();
                    points2(&sample_curve_2d(&points, mode, steps, closed)?)
                } else {
                    let points: Vec<Vec3> = args.points::<3>(0)?.into_iter().map(Vec3::from).collect();
                    Val::list(sample_curve_3d(&points, mode, steps, closed)?.into_iter().map(vector))
                })
            }

            "cube" => self.made(Mesh::cube(args.size(0)?)),
            "box" => {
                let x = args.size(0)?;
                let size = Vec3::new(x, args.size_or(1, x)?, args.size_or(2, x)?);
                self.made(modeling::transformed(&Mesh::cube(1.0), Mat4::from_scale(size)))
            }
            "sphere" => self.made(Mesh::sphere(args.size(0)?, args.count(1, 4, 256)?, args.count(2, 6, 512)?)),
            "cylinder" => {
                let (radius, height) = (args.size(0)?, args.size(1)?);
                self.tapered(radius, radius, height, args.count(2, 3, 256)?)
            }
            "cone" => {
                let (bottom, top, height) = (args.number(0)? as f32, args.number(1)? as f32, args.size(2)?);
                if bottom < 0.0 || top < 0.0 || bottom + top <= 0.0 {
                    return Err(format!("{}: one of the radii must be more than 0, and none less", args.usage.text));
                }
                self.tapered(bottom, top, height, args.count(3, 3, 256)?)
            }
            "plane" => self.made(Mesh::plane(args.size(0)?, args.count(1, 1, 500)?)),
            "torus" => {
                let (radius, tube) = (args.size(0)?, args.size(1)?);
                if tube >= radius {
                    return args.wrong(1, "less than `radius`");
                }
                self.made(Mesh::torus(radius, tube, args.count(2, 6, 512)?, args.count(3, 3, 128)?))
            }

            "extrude" => {
                let options = self.options(&mut args)?;
                self.shape("extrude", json!({"profile": self.json(&args, 0)?, "height": args.number(1)?}), options)
            }
            "lathe" => {
                let options = self.options(&mut args)?;
                let (segments, angle, cap) = (args.count(1, 3, 256)?, args.number(2)?, args.flag(3));
                self.shape("lathe", json!({"profile": self.json(&args, 0)?, "segments": segments, "angle_deg": angle, "cap": cap}), options)
            }
            "sweep" => {
                let options = self.options(&mut args)?;
                let mut given = json!({"path": self.json(&args, 0)?});
                match args.get(1) {
                    Some(Val::List(_)) => given["profile"] = self.json(&args, 1)?,
                    _ if ["profile", "profile_shape", "profile_commands", "radius"].iter().any(|key| options.contains_key(*key)) => {}
                    _ => given["radius"] = json!(args.size(1)?),
                }
                self.shape("sweep", given, options)
            }
            "loft" => {
                let options = self.options(&mut args)?;
                self.shape("loft", json!({"sections": self.json(&args, 0)?, "cap": args.flag(1), "closed": args.flag(2)}), options)
            }
            "sdf" => {
                // The tree is a map too, so a map on its own is not the options.
                let options = if args.given.len() > 1 { self.options(&mut args)? } else { Map::new() };
                let Some(tree @ Val::Map(_)) = args.get(0) else { return args.wrong(0, "a map such as {op: \"sphere\"}") };
                self.budget.spend(100_000)?;
                self.shape("sdf", json!({"sdf": tree.to_json()?, "resolution": args.count(1, 12, VoxelGrid::MAX_RESOLUTION)?}), options)
            }
            "mesh_from" => {
                let given = json!({"vertices": self.json(&args, 0)?, "faces": self.json(&args, 1)?});
                check_args("add_mesh", &given).map_err(|e| plain("add_mesh", e))?;
                self.made(crate::generators::polygons(&given)?.0)
            }

            "param" => {
                let found = self.params.get(args.text(0)?).filter(|value| !matches!(value, Val::Null)).cloned();
                Ok(found.or_else(|| args.given.get(1).cloned()).unwrap_or(Val::Null))
            }
            "log" => {
                for value in &args.given {
                    self.budget.walk(value, 0)?;
                }
                let text = args.given.iter().map(Val::show).collect::<Vec<_>>().join(" ");
                let short: String = text.chars().take(300).collect();
                match self.log.len() {
                    0..MAX_LOG => self.log.push(if short.len() < text.len() { short + "…" } else { short }),
                    MAX_LOG => self.log.push("… and more".into()),
                    _ => {}
                }
                Ok(Val::Null)
            }
            "emit" => {
                let options = self.options(&mut args)?;
                self.emit(&args, options)
            }
            _ => Err(format!("There is no function `{name}`")),
        }
    }

    /// The options at the end of a call, which count like any list.
    fn options(&mut self, args: &mut Args) -> Res<Map<String, Value>> {
        if let Some(last) = args.given.last() {
            self.budget.walk(last, 0)?;
        }
        args.options()
    }

    /// A list for the arguments of a tool.
    fn json(&self, args: &Args, i: usize) -> Res<Value> {
        args.list(i)?;
        args.given[i].to_json()
    }

    fn outline(&mut self, shape: Value) -> Res<Val> {
        let points = sample_2d_shape(&shape)?;
        self.budget.spend(points.len())?;
        Ok(points2(&points))
    }

    fn tapered(&mut self, bottom: f32, top: f32, height: f32, segments: usize) -> Res<Val> {
        let profile = [Vec2::new(bottom, -height * 0.5), Vec2::new(top, height * 0.5)];
        self.made(modeling::lathe(&profile, segments, 360.0, true, [1.0; 3])?)
    }

    /// A mesh from a generator, with the checks of its tool.
    fn shape(&mut self, kind: &str, given: Value, options: Map<String, Value>) -> Res<Val> {
        self.budget.walk(&Val::from_json(&given), 0)?;
        let Value::Object(mut params) = given else { return Err("no options".into()) };
        params.extend(options);
        let tool = format!("add_{kind}");
        let recipe = PartRecipe::Generator { kind: kind.into(), params: params.into() };
        let mesh = recipe.check().and_then(|()| recipe.mesh());
        self.made(mesh.map_err(|e| plain(if kind == "sdf" { "add_sdf_mesh" } else { &tool }, e))?)
    }

    pub(super) fn method(&mut self, of: Val, name: &str, mut given: Vec<Val>) -> Res<Val> {
        static METHOD: LazyLock<HashMap<&str, Usage>> = LazyLock::new(|| usages(METHODS));
        let mesh = match (&of, name) {
            (Val::Mesh(mesh), _) => mesh,
            (Val::List(_) | Val::Map(_) | Val::Text(_), "len") => return self.call("len", vec![of]),
            (Val::Map(map), "has") => {
                let [Val::Text(key)] = &given[..] else { return Err("has(name) needs a text".into()) };
                return Ok(Val::Bool(map.contains_key(&**key)));
            }
            (Val::List(_), "push") => return Err("push changes a list in a variable; this one is not in any".into()),
            _ => return Err(format!("{} has no method `{name}`", of.what())),
        };
        let Some(usage) = METHOD.get(name) else {
            return Err(match closest(name, METHOD.keys().copied()) {
                Some(near) => format!("A mesh has no method `{name}`; did you mean `{near}`?"),
                None => format!("A mesh has no method `{name}`"),
            });
        };
        // translate([1, 0, 0]) is translate(1, 0, 0).
        if let ("translate" | "rotate" | "scale" | "paint", [Val::List(items)]) = (name, &given[..]) {
            let items = items.clone();
            given = items.to_vec();
            if given.len() != 3 {
                return Err(format!("{} needs a vector of 3 numbers, not {}", usage.text, given.len()));
            }
        }
        let mut args = Args::new(usage, given)?;
        let xyz = |args: &Args| -> Res<Vec3> { Ok(Vec3::new(args.number(0)? as f32, args.number(1)? as f32, args.number(2)? as f32)) };
        self.budget.spend(mesh.faces.len())?;
        match name {
            "translate" => self.made(modeling::transformed(mesh, Mat4::from_translation(xyz(&args)?))),
            "rotate" => {
                let turn = xyz(&args)?;
                let turn = Quat::from_euler(EulerRot::XYZ, turn.x.to_radians(), turn.y.to_radians(), turn.z.to_radians());
                self.made(modeling::transformed(mesh, Mat4::from_quat(turn)))
            }
            "scale" => {
                let x = args.number(0)? as f32;
                let other = |i: usize| if args.given.len() == 1 { Ok(x) } else { args.number(i).map(|n| n as f32) };
                let size = Vec3::new(x, other(1)?, other(2)?);
                if size.abs().min_element() < 1e-6 {
                    return Err("scale: 0 would leave nothing of the mesh".into());
                }
                self.made(modeling::transformed(mesh, Mat4::from_scale(size)))
            }
            "merge" => self.merged(mesh, args.mesh(0)?),
            "union" | "subtract" | "intersect" => {
                let (other, op) = (args.mesh(0)?, BooleanOp::parse(name)?);
                // These take much longer than other changes of the same mesh.
                self.budget.spend((mesh.faces.len() + other.faces.len()) * 10)?;
                let done = modeling::boolean(mesh, Mat4::IDENTITY, other, Mat4::IDENTITY, op, [1.0; 3]);
                self.made(done.map_err(|e| match e == modeling::NOTHING_TO_CUT {
                    true => "subtract: the other mesh does not reach into this one, so there is nothing to cut".into(),
                    false => format!("{name}: {e}"),
                })?)
            }
            "paint" => {
                let color = xyz(&args)?;
                if color.min_element() < 0.0 || color.max_element() > 1.0 {
                    return Err("paint(r, g, b) takes numbers from 0 to 1".into());
                }
                let mut mesh = (**mesh).clone();
                mesh.reset_vertex_colors(color.to_array());
                self.made(mesh)
            }
            "bounds" => {
                let (low, high) = mesh.bounds();
                let facts = [("min", low), ("max", high), ("size", high - low), ("center", (low + high) * 0.5)];
                Ok(Val::Map(Rc::new(BTreeMap::from(facts.map(|(name, v)| (name.to_string(), vector(v)))))))
            }
            "weld" => {
                let mut mesh = (**mesh).clone();
                let options = if args.get(0).is_some() { json!({"tolerance": args.size(0)?}) } else { json!({}) };
                edit_mesh_op("weld", &mut mesh, &options).unwrap_or_else(|| Err("weld does not work".into()))?;
                self.made(mesh)
            }
            _ => {
                let mut options = self.options(&mut args)?;
                for (value, (key, _)) in args.given.iter().zip(&usage.values) {
                    options.insert(key.to_string(), value.to_json()?);
                }
                if name == "bisect" && !["clear_inner", "clear_outer"].iter().any(|key| options.contains_key(*key)) {
                    options.insert("clear_outer".into(), json!(true));
                }
                options.insert("type".into(), json!(if name == "bevel" { "bevel_edges" } else { name }));
                self.budget.spend(mesh.faces.len() * 4)?;
                let mut mesh = (**mesh).clone();
                Modifier::read(&options.into())?.apply_once(&mut mesh).map_err(|e| format!("{name}: {e}"))?;
                self.made(mesh)
            }
        }
    }

    fn emit(&mut self, args: &Args, mut options: Map<String, Value>) -> Res<Val> {
        let (name, mesh) = (args.text(0)?.trim().trim_matches('/'), args.mesh(1)?);
        if name.is_empty() {
            return Err("emit: `name` is empty".into());
        }
        if mesh.faces.is_empty() {
            return Err(format!("emit: '{name}' has no faces"));
        }
        if self.parts.len() >= MAX_PARTS {
            return Err(format!("A script can emit {MAX_PARTS} parts. Merge meshes that belong together"));
        }
        self.triangles += triangle_count(mesh);
        if self.triangles > MAX_TRIANGLES {
            return Err(format!("The script makes more than {MAX_TRIANGLES} triangles in all; use fewer segments or parts"));
        }
        // Where the part goes, and how it looks as for set_material.
        let place: Map<_, _> = ["position", "rotation_deg", "scale"].iter().filter_map(|key| options.remove_entry(*key)).collect();
        let (place, look) = (Value::Object(place), Value::Object(options));
        if let Some(key) = ["object_id", "object_ids", "group", "name"].into_iter().find(|key| !look[*key].is_null()) {
            return Err(format!("emit has no option `{key}`"));
        }
        check_args("transform_object", &place).and_then(|()| check_args("set_material", &look)).map_err(|e| e.replace("set_material has no argument", "emit has no option"))?;
        let transform = Transform {
            translation: parse_vec3(&place["position"], Vec3::ZERO),
            rotation_deg: parse_vec3(&place["rotation_deg"], Vec3::ZERO),
            scale: parse_vec3(&place["scale"], Vec3::ONE),
            ..Default::default()
        };
        self.parts.push(Part { name: name.into(), mesh: (**mesh).clone(), transform, look });
        Ok(Val::Null)
    }
}

fn points2(points: &[Vec2]) -> Val {
    Val::list(points.iter().map(|p| Val::list([Val::Num(p.x.into()), Val::Num(p.y.into())])))
}

/// An error of a tool in the words of a script.
fn plain(tool: &str, error: String) -> String {
    let function = match tool {
        "add_mesh" => "mesh_from",
        "add_sdf_mesh" => "sdf",
        _ => tool.trim_start_matches("add_"),
    };
    error.replace(&format!("{tool} has no argument"), &format!("{function} has no option")).replace(tool, function)
}

/// A call of everything in the reference, for a test.
#[cfg(test)]
pub(super) fn samples() -> Vec<(&'static str, String)> {
    let value = |name: &str| match name {
        "points" | "profile" => "circle_points()",
        "path" => "[[0, 0, 0], [0, 1, 0]]",
        "sections" => "[[[0, 0, 0], [0, 0, 1], [1, 0, 0]], [[0, 1, 0], [0, 1, 1], [1, 1, 0]]]",
        "vertices" => "[[0, 0, 0], [1, 0, 0], [0, 1, 0]]",
        "faces" => "[[0, 1, 2]]",
        "mesh" => "cube(0.9)",
        "tree" => "{op: \"sphere\"}",
        "plane_point" => "[0, 0, 0]",
        "plane_normal" | "v" => "[0, 1, 0]",
        "name" => "\"a\"",
        "list" => "[1]",
        _ => "1",
    };
    let call = |usage: &Usage, name: &str| {
        let needed = usage.values.iter().filter(|(_, rest)| rest.is_empty()).map(|(value_of, _)| match name {
            "dot" | "cross" | "dist" => "[0, 1, 0]",
            _ => value(value_of),
        });
        format!("{name}({})", needed.collect::<Vec<_>>().join(", "))
    };
    let functions = usages(USAGE).into_iter().map(|(name, usage)| (name, call(&usage, name)));
    let methods = usages(METHODS).into_iter().map(|(name, usage)| (name, format!("cube(1).{}", call(&usage, name))));
    functions.chain(methods).collect()
}
