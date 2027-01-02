//! 2D and 3D curve/spline sampling and parametric 2D profile shapes for generators
//! (`add_extrude`, `add_lathe`, `add_sweep`, `add_loft`).
use glam::{Vec2, Vec3};
use serde_json::Value;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Default)]
pub enum CurveMode {
    #[default]
    Polyline,
    CatmullRom,
    Bezier,
}

impl CurveMode {
    pub fn parse(s: Option<&str>) -> Result<Self, String> {
        match s.unwrap_or("polyline").trim().to_lowercase().as_str() {
            "" | "polyline" | "linear" => Ok(CurveMode::Polyline),
            "catmull_rom" | "catmull-rom" | "spline" | "smooth" => Ok(CurveMode::CatmullRom),
            "bezier" | "cubic_bezier" | "cubic" => Ok(CurveMode::Bezier),
            other => Err(format!(
                "Unknown curve mode '{other}'. Use polyline, catmull_rom or bezier."
            )),
        }
    }
}

/// Centripetal Catmull-Rom interpolation between p1 and p2 at `t` in `[0, 1]`.
fn catmull_rom_3d(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    const ALPHA: f32 = 0.5;
    let knot = |ti: f32, a: Vec3, b: Vec3| -> f32 {
        let d = a.distance(b).max(1e-5);
        ti + d.powf(ALPHA)
    };
    let t0 = 0.0;
    let t1 = knot(t0, p0, p1);
    let t2 = knot(t1, p1, p2);
    let t3 = knot(t2, p2, p3);
    let u = t1 + (t2 - t1) * t;
    let lerp_t = |a: Vec3, b: Vec3, ta: f32, tb: f32| -> Vec3 {
        let denom = tb - ta;
        if denom.abs() < 1e-6 {
            a
        } else {
            a * ((tb - u) / denom) + b * ((u - ta) / denom)
        }
    };
    let a1 = lerp_t(p0, p1, t0, t1);
    let a2 = lerp_t(p1, p2, t1, t2);
    let a3 = lerp_t(p2, p3, t2, t3);
    let b1 = lerp_t(a1, a2, t0, t2);
    let b2 = lerp_t(a2, a3, t1, t3);
    lerp_t(b1, b2, t1, t2)
}

fn cubic_bezier_3d(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let u = 1.0 - t;
    p0 * (u * u * u) + p1 * (3.0 * u * u * t) + p2 * (3.0 * u * t * t) + p3 * (t * t * t)
}

fn quad_bezier_2d(p0: Vec2, p1: Vec2, p2: Vec2, t: f32) -> Vec2 {
    let u = 1.0 - t;
    p0 * (u * u) + p1 * (2.0 * u * t) + p2 * (t * t)
}

/// Sample a 3D curve according to `mode` with `steps` subdivisions per span.
pub fn sample_curve_3d(
    points: &[Vec3],
    mode: CurveMode,
    steps: usize,
    closed: bool,
) -> Result<Vec<Vec3>, String> {
    if points.iter().any(|p| !p.is_finite()) {
        return Err("Curve points must be finite".into());
    }
    let steps = steps.clamp(1, 64);
    let repeated = closed && points.len() > 3 && points[0].distance(points[points.len() - 1]) < 1e-6;
    let points = &points[..points.len() - usize::from(repeated)];
    match mode {
        CurveMode::Polyline => Ok(points.to_vec()),
        CurveMode::CatmullRom => {
            let n = points.len();
            if n < 2 {
                return Ok(points.to_vec());
            }
            if n == 2 {
                let mut out = Vec::with_capacity(steps + 1);
                let end = if closed { steps } else { steps + 1 };
                for s in 0..end {
                    out.push(points[0].lerp(points[1], s as f32 / steps as f32));
                }
                return Ok(out);
            }
            let spans = if closed { n } else { n - 1 };
            let mut out = Vec::with_capacity(spans * steps + 1);
            for i in 0..spans {
                let (p0, p1, p2, p3) = if closed {
                    (
                        points[(i + n - 1) % n],
                        points[i],
                        points[(i + 1) % n],
                        points[(i + 2) % n],
                    )
                } else {
                    let p1 = points[i];
                    let p2 = points[i + 1];
                    let p0 = if i == 0 { p1 * 2.0 - p2 } else { points[i - 1] };
                    let p3 = if i + 2 >= n {
                        p2 * 2.0 - p1
                    } else {
                        points[i + 2]
                    };
                    (p0, p1, p2, p3)
                };
                for s in 0..steps {
                    out.push(catmull_rom_3d(p0, p1, p2, p3, s as f32 / steps as f32));
                }
            }
            if !closed {
                out.push(*points.last().unwrap());
            }
            Ok(out)
        }
        CurveMode::Bezier => {
            let n = points.len();
            if n < 3 {
                return Ok(points.to_vec());
            }
            // Quadratic shorthand if exactly 3 points (open).
            if n == 3 && !closed {
                let mut out = Vec::with_capacity(steps + 1);
                for s in 0..=steps {
                    let t = s as f32 / steps as f32;
                    let u = 1.0 - t;
                    out.push(points[0] * (u * u) + points[1] * (2.0 * u * t) + points[2] * (t * t));
                }
                return Ok(out);
            }
            if closed {
                if n < 3 || n % 3 != 0 {
                    return Err(format!(
                        "Closed cubic bezier needs a multiple of 3 points [anchor, c1, c2, ...] (got {n})"
                    ));
                }
                let spans = n / 3;
                let mut out = Vec::with_capacity(spans * steps);
                for i in 0..spans {
                    let b = i * 3;
                    let p0 = points[b];
                    let p1 = points[b + 1];
                    let p2 = points[b + 2];
                    let p3 = points[(b + 3) % n];
                    for s in 0..steps {
                        out.push(cubic_bezier_3d(p0, p1, p2, p3, s as f32 / steps as f32));
                    }
                }
                Ok(out)
            } else {
                if n < 4 || (n - 1) % 3 != 0 {
                    return Err(format!(
                        "Open cubic bezier needs 3k + 1 points [p0, c1, c2, p3, ...] (got {n})"
                    ));
                }
                let spans = (n - 1) / 3;
                let mut out = Vec::with_capacity(spans * steps + 1);
                for i in 0..spans {
                    let b = i * 3;
                    for s in 0..steps {
                        out.push(cubic_bezier_3d(
                            points[b],
                            points[b + 1],
                            points[b + 2],
                            points[b + 3],
                            s as f32 / steps as f32,
                        ));
                    }
                }
                out.push(*points.last().unwrap());
                Ok(out)
            }
        }
    }
}

/// Sample a 2D curve according to `mode` with `steps` subdivisions per span.
pub fn sample_curve_2d(
    points: &[Vec2],
    mode: CurveMode,
    steps: usize,
    closed: bool,
) -> Result<Vec<Vec2>, String> {
    let pts3: Vec<Vec3> = points.iter().map(|p| Vec3::new(p.x, p.y, 0.0)).collect();
    let sampled = sample_curve_3d(&pts3, mode, steps, closed)?;
    Ok(sampled.into_iter().map(|p| Vec2::new(p.x, p.y)).collect())
}

/// A closed ring with `target_count` points. More points than it has are added along its sides, so
/// that its corners stay; fewer are spread evenly along it.
pub fn resample_closed_ring_3d(ring: &[Vec3], target_count: usize) -> Result<Vec<Vec3>, String> {
    if ring.len() < 3 {
        return Err("Ring needs at least 3 points to resample".into());
    }
    let count = target_count.clamp(3, 512);
    let n = ring.len();
    let side = |i: usize| ring[i].distance(ring[(i + 1) % n]);
    let total: f32 = (0..n).map(side).sum();
    if total < 1e-6 {
        return Err("Ring has zero perimeter".into());
    }
    if count >= n {
        // Each new point goes to the side whose pieces are longest at the time.
        let mut pieces = vec![1usize; n];
        for _ in n..count {
            let length = |i: usize| side(i) / pieces[i] as f32;
            let longest = (0..n).fold(0, |best, i| if length(i) > length(best) * 1.0001 { i } else { best });
            pieces[longest] += 1;
        }
        let along = |i: usize| (0..pieces[i]).map(move |k| (i, k));
        let point = |(i, k): (usize, usize)| ring[i].lerp(ring[(i + 1) % n], k as f32 / pieces[i] as f32);
        return Ok((0..n).flat_map(along).map(point).collect());
    }
    let mut out = Vec::with_capacity(count);
    let (mut i, mut passed) = (0, 0.0);
    for k in 0..count {
        let target = total * k as f32 / count as f32;
        while i + 1 < n && passed + side(i) <= target {
            passed += side(i);
            i += 1;
        }
        out.push(ring[i].lerp(ring[(i + 1) % n], ((target - passed) / side(i).max(1e-9)).clamp(0.0, 1.0)));
    }
    Ok(out)
}

fn f32_field(v: &Value, key: &str, default: f32) -> f32 {
    v.get(key).and_then(|x| x.as_f64()).map(|x| x as f32).unwrap_or(default)
}

fn usize_field(v: &Value, key: &str, default: usize) -> usize {
    v.get(key).and_then(|x| x.as_f64()).map(|x| x.round() as usize).unwrap_or(default)
}

fn parse_vec2(v: &Value) -> Option<Vec2> {
    let a = v.as_array()?;
    let x = a.first()?.as_f64()? as f32;
    let y = a.get(1)?.as_f64()? as f32;
    (x.is_finite() && y.is_finite()).then_some(Vec2::new(x, y))
}

/// Refuses a field that `what` does not have, or one that is not a number or a point.
fn check_fields(what: &str, spec: &Value, tag: &str, numbers: &[&str], places: &[&str]) -> Result<(), String> {
    for (key, value) in spec.as_object().into_iter().flatten().filter(|(key, v)| *key != tag && !v.is_null()) {
        let fits = if numbers.contains(&key.as_str()) {
            value.as_f64().is_some_and(|v| (v as f32).is_finite())
        } else if places.contains(&key.as_str()) {
            parse_vec2(value).is_some()
        } else {
            return Err(format!("{what} has no `{key}`. It takes: {}", [numbers, places].concat().join(", ")));
        };
        if !fits {
            return Err(format!("`{key}` of {what} must be {}", if places.contains(&key.as_str()) { "[x, y]" } else { "a number" }));
        }
    }
    Ok(())
}

/// Generate a 2D closed profile from a parametric shape spec.
///
/// Supported `type` values:
/// - `rounded_rect`: `width`, `height`, `radius`, `corner_segments`
/// - `circle`: `radius`, `segments`
/// - `ellipse`: `rx`, `ry`, `segments`
/// - `polygon`: `sides`, `radius`
/// - `star`: `points`, `outer_radius`, `inner_radius`
/// - `gear`: `teeth`, `outer_radius`, `inner_radius`, `tooth_width`
/// - `arch`: `width`, `height`, `arch_height`, `segments`
pub fn sample_2d_shape(spec: &Value) -> Result<Vec<Vec2>, String> {
    let kind = spec["type"].as_str().unwrap_or("").trim().to_lowercase();
    let fields: &[&str] = match kind.as_str() {
        "circle" => &["radius", "segments"],
        "ellipse" => &["rx", "ry", "segments"],
        "polygon" | "ngon" => &["radius", "sides"],
        "rounded_rect" | "rect" => &["width", "height", "radius", "corner_segments"],
        "star" => &["points", "outer_radius", "inner_radius"],
        "gear" => &["teeth", "outer_radius", "inner_radius", "tooth_width"],
        "arch" => &["width", "height", "arch_height", "segments"],
        other => {
            return Err(format!(
                "Unknown shape type '{other}'. Use rounded_rect, circle, ellipse, polygon, star, gear or arch."
            ));
        }
    };
    check_fields(&kind, spec, "type", fields, &["center"])?;
    let offset = parse_vec2(&spec["center"]).unwrap_or(Vec2::ZERO);
    let mut pts = match kind.as_str() {
        "circle" => {
            let r = f32_field(spec, "radius", 0.5);
            if !(r.is_finite() && r > 1e-5) {
                return Err("circle radius must be positive".into());
            }
            let segs = usize_field(spec, "segments", 24).clamp(3, 256);
            (0..segs)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / segs as f32;
                    Vec2::new(a.cos() * r, a.sin() * r)
                })
                .collect()
        }
        "ellipse" => {
            let rx = f32_field(spec, "rx", 0.6);
            let ry = f32_field(spec, "ry", 0.4);
            if !(rx.is_finite() && ry.is_finite() && rx > 1e-5 && ry > 1e-5) {
                return Err("ellipse rx and ry must be positive".into());
            }
            let segs = usize_field(spec, "segments", 24).clamp(3, 256);
            (0..segs)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / segs as f32;
                    Vec2::new(a.cos() * rx, a.sin() * ry)
                })
                .collect()
        }
        "polygon" | "ngon" => {
            let sides = usize_field(spec, "sides", 6).clamp(3, 128);
            let r = f32_field(spec, "radius", 0.5);
            if !(r.is_finite() && r > 1e-5) {
                return Err("polygon radius must be positive".into());
            }
            (0..sides)
                .map(|i| {
                    let a = std::f32::consts::TAU * i as f32 / sides as f32;
                    Vec2::new(a.cos() * r, a.sin() * r)
                })
                .collect()
        }
        "rounded_rect" | "rect" => {
            let w = f32_field(spec, "width", 1.0);
            let h = f32_field(spec, "height", 1.0);
            if !(w.is_finite() && h.is_finite() && w > 1e-5 && h > 1e-5) {
                return Err("rounded_rect width and height must be positive".into());
            }
            let hw = w * 0.5;
            let hh = h * 0.5;
            let r = f32_field(spec, "radius", 0.1).clamp(0.0, hw.min(hh) * 0.99);
            if r < 1e-5 {
                vec![
                    Vec2::new(-hw, -hh),
                    Vec2::new(hw, -hh),
                    Vec2::new(hw, hh),
                    Vec2::new(-hw, hh),
                ]
            } else {
                let segs = usize_field(spec, "corner_segments", 5).clamp(1, 32);
                let corners = [
                    (Vec2::new(hw - r, hh - r), 0.0_f32),
                    (Vec2::new(-hw + r, hh - r), std::f32::consts::FRAC_PI_2),
                    (Vec2::new(-hw + r, -hh + r), std::f32::consts::PI),
                    (Vec2::new(hw - r, -hh + r), 3.0 * std::f32::consts::FRAC_PI_2),
                ];
                let mut out = Vec::with_capacity(4 * (segs + 1));
                for (c, start) in corners {
                    for s in 0..=segs {
                        let a = start + std::f32::consts::FRAC_PI_2 * s as f32 / segs as f32;
                        out.push(c + Vec2::new(a.cos() * r, a.sin() * r));
                    }
                }
                out
            }
        }
        "star" => {
            let n = usize_field(spec, "points", 5).clamp(3, 64);
            let outer = f32_field(spec, "outer_radius", 0.5);
            let inner = f32_field(spec, "inner_radius", outer * 0.45);
            if !(outer > 1e-5 && inner > 1e-5 && outer.is_finite() && inner.is_finite()) {
                return Err("star radii must be positive".into());
            }
            let mut out = Vec::with_capacity(n * 2);
            for i in 0..n * 2 {
                let a = std::f32::consts::TAU * i as f32 / (n * 2) as f32;
                let r = if i % 2 == 0 { outer } else { inner };
                out.push(Vec2::new(a.cos() * r, a.sin() * r));
            }
            out
        }
        "gear" => {
            let teeth = usize_field(spec, "teeth", 12).clamp(4, 64);
            let outer = f32_field(spec, "outer_radius", 0.5);
            let inner = f32_field(spec, "inner_radius", outer * 0.8);
            let tooth_frac = f32_field(spec, "tooth_width", 0.45).clamp(0.1, 0.85);
            if !(outer > inner && inner > 1e-5 && outer.is_finite() && inner.is_finite()) {
                return Err("gear requires outer_radius > inner_radius > 0".into());
            }
            let step = std::f32::consts::TAU / teeth as f32;
            let mut out = Vec::with_capacity(teeth * 4);
            for i in 0..teeth {
                let base = i as f32 * step;
                // The flanks rise and fall over the same angle on both sides of the tooth.
                let flank = 0.25 - tooth_frac * 0.25;
                let angles = [
                    (base + step * flank, inner),
                    (base + step * flank * 2.0, outer),
                    (base + step * (1.0 - flank * 2.0), outer),
                    (base + step * (1.0 - flank), inner),
                ];
                for (a, r) in angles {
                    out.push(Vec2::new(a.cos() * r, a.sin() * r));
                }
            }
            out
        }
        "arch" => {
            let w = f32_field(spec, "width", 1.0);
            let h = f32_field(spec, "height", 1.5);
            if !(w > 1e-5 && h > 1e-5 && w.is_finite() && h.is_finite()) {
                return Err("arch width and height must be positive".into());
            }
            let arch_h = f32_field(spec, "arch_height", w * 0.5).clamp(h * 0.01, h * 0.95);
            let segs = usize_field(spec, "segments", 12).clamp(2, 64);
            let hw = w * 0.5;
            let spring_y = h - arch_h;
            let mut out = Vec::with_capacity(segs + 3);
            out.push(Vec2::new(-hw, 0.0));
            out.push(Vec2::new(hw, 0.0));
            for s in 0..=segs {
                let a = std::f32::consts::PI * s as f32 / segs as f32;
                out.push(Vec2::new(a.cos() * hw, spring_y + a.sin() * arch_h));
            }
            out
        }
        _ => unreachable!("checked above"),
    };
    if offset != Vec2::ZERO {
        for p in &mut pts {
            *p += offset;
        }
    }
    Ok(pts)
}

/// Evaluate an explicit 2D path made of mixed `move`, `line`, `quad`, `cubic`, and `arc` commands.
pub fn sample_path_commands_2d(commands: &Value, default_steps: usize) -> Result<Vec<Vec2>, String> {
    let commands = commands.as_array().map_or(&[][..], Vec::as_slice);
    if commands.is_empty() {
        return Err("profile_commands cannot be empty".into());
    }
    let default_steps = default_steps.clamp(2, 64);
    let mut pts: Vec<Vec2> = Vec::new();
    let push_unique = |pts: &mut Vec<Vec2>, p: Vec2| {
        if pts.last().is_none_or(|last| last.distance(p) > 1e-6) {
            pts.push(p);
        }
    };
    for (i, cmd_val) in commands.iter().enumerate() {
        let cmd = cmd_val
            .get("cmd")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let (numbers, places): (&[&str], &[&str]) = match cmd.as_str() {
            "move" | "line" => (&[], &["to"]),
            "quad" => (&["steps"], &["c", "to"]),
            "cubic" => (&["steps"], &["c1", "c2", "to"]),
            "arc" => (&["radius", "start_deg", "end_deg", "steps"], &["center"]),
            _ => (&[], &[]),
        };
        if !(numbers.is_empty() && places.is_empty()) {
            check_fields(&format!("command[{i}] '{cmd}'"), cmd_val, "cmd", numbers, places)?;
        }
        let steps = usize_field(cmd_val, "steps", default_steps).clamp(1, 64);
        match cmd.as_str() {
            "move" if !pts.is_empty() => {
                return Err(format!("command[{i}] 'move' starts a second outline; a profile has one, so use 'line'"));
            }
            "move" | "line" => {
                let to = parse_vec2(&cmd_val["to"])
                    .ok_or_else(|| format!("command[{i}] '{cmd}' needs 'to': [x, y]"))?;
                push_unique(&mut pts, to);
            }
            "quad" => {
                let start = *pts
                    .last()
                    .ok_or_else(|| format!("command[{i}] 'quad' needs a previous point (start with 'move')"))?;
                let c = parse_vec2(&cmd_val["c"])
                    .ok_or_else(|| format!("command[{i}] 'quad' needs control point 'c': [x, y]"))?;
                let to = parse_vec2(&cmd_val["to"])
                    .ok_or_else(|| format!("command[{i}] 'quad' needs 'to': [x, y]"))?;
                for s in 1..=steps {
                    push_unique(&mut pts, quad_bezier_2d(start, c, to, s as f32 / steps as f32));
                }
            }
            "cubic" => {
                let start = *pts
                    .last()
                    .ok_or_else(|| format!("command[{i}] 'cubic' needs a previous point (start with 'move')"))?;
                let c1 = parse_vec2(&cmd_val["c1"])
                    .ok_or_else(|| format!("command[{i}] 'cubic' needs 'c1': [x, y]"))?;
                let c2 = parse_vec2(&cmd_val["c2"])
                    .ok_or_else(|| format!("command[{i}] 'cubic' needs 'c2': [x, y]"))?;
                let to = parse_vec2(&cmd_val["to"])
                    .ok_or_else(|| format!("command[{i}] 'cubic' needs 'to': [x, y]"))?;
                for s in 1..=steps {
                    let p = cubic_bezier_3d(
                        Vec3::new(start.x, start.y, 0.0),
                        Vec3::new(c1.x, c1.y, 0.0),
                        Vec3::new(c2.x, c2.y, 0.0),
                        Vec3::new(to.x, to.y, 0.0),
                        s as f32 / steps as f32,
                    );
                    push_unique(&mut pts, Vec2::new(p.x, p.y));
                }
            }
            "arc" => {
                let center = parse_vec2(&cmd_val["center"])
                    .ok_or_else(|| format!("command[{i}] 'arc' needs 'center': [x, y]"))?;
                let radius = f32_field(cmd_val, "radius", 0.5);
                if !(radius.is_finite() && radius > 1e-5) {
                    return Err(format!("command[{i}] 'arc' needs positive 'radius'"));
                }
                let start_deg = f32_field(cmd_val, "start_deg", 0.0);
                let end_deg = f32_field(cmd_val, "end_deg", 180.0);
                for s in 0..=steps {
                    let a = (start_deg + (end_deg - start_deg) * s as f32 / steps as f32).to_radians();
                    push_unique(&mut pts, center + Vec2::new(a.cos() * radius, a.sin() * radius));
                }
            }
            other => {
                return Err(format!(
                    "Unknown path command '{other}' at index {i}. Use move, line, quad, cubic or arc."
                ));
            }
        }
    }
    if pts.len() >= 2 && pts.first().unwrap().distance(*pts.last().unwrap()) < 1e-5 {
        pts.pop();
    }
    Ok(pts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn catmull_rom_and_bezier_sample_smoothly() {
        let pts = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(1.0, 1.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
            Vec3::new(3.0, 1.0, 0.0),
        ];
        let cr = sample_curve_3d(&pts, CurveMode::CatmullRom, 8, false).unwrap();
        assert_eq!(cr.len(), 3 * 8 + 1);
        assert!(cr[0].distance(pts[0]) < 1e-5);
        assert!(cr.last().unwrap().distance(pts[3]) < 1e-5);

        let bz = sample_curve_3d(&pts, CurveMode::Bezier, 8, false).unwrap();
        assert_eq!(bz.len(), 9);
        assert!(bz[0].distance(pts[0]) < 1e-5);
        assert!(bz.last().unwrap().distance(pts[3]) < 1e-5);

        let cr_closed = sample_curve_3d(&pts, CurveMode::CatmullRom, 6, true).unwrap();
        assert_eq!(cr_closed.len(), 4 * 6);
    }

    #[test]
    fn parametric_shapes_and_path_commands_produce_valid_profiles() {
        for spec in [
            json!({"type": "rounded_rect", "width": 2.0, "height": 1.0, "radius": 0.2}),
            json!({"type": "circle", "radius": 1.0, "segments": 16}),
            json!({"type": "ellipse", "rx": 1.5, "ry": 0.5, "segments": 16}),
            json!({"type": "polygon", "sides": 6, "radius": 1.0}),
            json!({"type": "star", "points": 5, "outer_radius": 1.0, "inner_radius": 0.4}),
            json!({"type": "gear", "teeth": 8, "outer_radius": 1.0, "inner_radius": 0.8}),
            json!({"type": "arch", "width": 1.0, "height": 2.0, "arch_height": 0.5}),
        ] {
            let pts = sample_2d_shape(&spec).unwrap();
            assert!(pts.len() >= 4, "{spec}");
            assert!(pts.iter().all(|p| p.is_finite()));
        }

        let cmds = json!([
            {"cmd": "move", "to": [0.0, 0.0]},
            {"cmd": "line", "to": [2.0, 0.0]},
            {"cmd": "quad", "c": [2.5, 1.0], "to": [2.0, 2.0], "steps": 6},
            {"cmd": "arc", "center": [1.0, 2.0], "radius": 1.0, "start_deg": 0.0, "end_deg": 180.0, "steps": 8}
        ]);
        let path = sample_path_commands_2d(&cmds, 6).unwrap();
        assert!(path.len() >= 14);
    }
}
