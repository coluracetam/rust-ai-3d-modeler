//! Declarative Signed Distance Field (SDF) modeling with smooth CSG blending,
//! analytical primitives, domain modifiers, tight-bounds Dual Surface Nets extraction,
//! Newton surface projection, and optional auto-decimation.
use crate::mesh::Mesh;
use glam::{EulerRot, Mat4, Quat, Vec2, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// A node in a declarative SDF tree. Evaluates `(signed_distance, color)` at any 3D point.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum SdfNode {
    Sphere {
        #[serde(default = "default_radius")]
        radius: f32,
        #[serde(default)]
        center: [f32; 3],
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Box {
        #[serde(default = "default_box_size")]
        size: [f32; 3],
        #[serde(default)]
        radius: f32,
        #[serde(default)]
        center: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Capsule {
        #[serde(default = "default_cap_a")]
        a: [f32; 3],
        #[serde(default = "default_cap_b")]
        b: [f32; 3],
        #[serde(default = "default_small_radius")]
        radius: f32,
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Cylinder {
        #[serde(default = "default_radius")]
        radius: f32,
        #[serde(default = "default_height")]
        height: f32,
        #[serde(default)]
        round: f32,
        #[serde(default)]
        center: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Cone {
        #[serde(default = "default_radius")]
        radius_bottom: f32,
        #[serde(default)]
        radius_top: f32,
        #[serde(default = "default_height")]
        height: f32,
        #[serde(default)]
        round: f32,
        #[serde(default)]
        center: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Torus {
        #[serde(default = "default_radius")]
        major_radius: f32,
        #[serde(default = "default_small_radius")]
        minor_radius: f32,
        #[serde(default)]
        center: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Ellipsoid {
        #[serde(default = "default_ellipsoid")]
        radii: [f32; 3],
        #[serde(default)]
        center: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    SplineTube {
        points: Vec<[f32; 3]>,
        #[serde(default)]
        radii: Vec<f32>,
        #[serde(default = "default_small_radius")]
        radius: f32,
        #[serde(default)]
        smooth_k: f32,
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Plane {
        #[serde(default)]
        point: [f32; 3],
        #[serde(default = "default_up")]
        normal: [f32; 3],
        #[serde(default)]
        color: Option<[f32; 3]>,
    },
    Union {
        children: Vec<SdfNode>,
        #[serde(default)]
        smooth_k: f32,
    },
    Subtract {
        base: Box<SdfNode>,
        cutter: Box<SdfNode>,
        #[serde(default)]
        smooth_k: f32,
    },
    Intersect {
        children: Vec<SdfNode>,
        #[serde(default)]
        smooth_k: f32,
    },
    Transform {
        child: Box<SdfNode>,
        #[serde(default)]
        position: [f32; 3],
        #[serde(default)]
        rotation_deg: [f32; 3],
        #[serde(default = "default_scale")]
        scale: [f32; 3],
    },
    Mirror {
        child: Box<SdfNode>,
        #[serde(default = "default_true")]
        x: bool,
        #[serde(default)]
        y: bool,
        #[serde(default)]
        z: bool,
    },
    Shell {
        child: Box<SdfNode>,
        #[serde(default = "default_shell")]
        thickness: f32,
    },
    Round {
        child: Box<SdfNode>,
        #[serde(default = "default_shell")]
        radius: f32,
    },
    Displace {
        child: Box<SdfNode>,
        #[serde(default = "default_shell")]
        amplitude: f32,
        #[serde(default = "default_freq")]
        frequency: f32,
        #[serde(default = "default_octaves")]
        octaves: usize,
        #[serde(default = "default_seed")]
        seed: u64,
    },
    Twist {
        child: Box<SdfNode>,
        #[serde(default)]
        angle_per_unit_deg: f32,
        #[serde(default = "default_axis")]
        axis: String,
    },
}

fn default_radius() -> f32 { 0.5 }
fn default_small_radius() -> f32 { 0.15 }
fn default_box_size() -> [f32; 3] { [1.0, 1.0, 1.0] }
fn default_cap_a() -> [f32; 3] { [0.0, -0.4, 0.0] }
fn default_cap_b() -> [f32; 3] { [0.0, 0.4, 0.0] }
fn default_height() -> f32 { 1.0 }
fn default_ellipsoid() -> [f32; 3] { [0.6, 0.4, 0.5] }
fn default_up() -> [f32; 3] { [0.0, 1.0, 0.0] }
fn default_scale() -> [f32; 3] { [1.0, 1.0, 1.0] }
fn default_true() -> bool { true }
fn default_shell() -> f32 { 0.06 }
fn default_freq() -> f32 { 3.0 }
fn default_octaves() -> usize { 3 }
fn default_seed() -> u64 { 1 }
fn default_axis() -> String { "y".into() }

fn rot_inv(deg: [f32; 3]) -> Quat {
    Quat::from_euler(
        EulerRot::XYZ,
        deg[0].to_radians(),
        deg[1].to_radians(),
        deg[2].to_radians(),
    )
    .inverse()
}

fn local_pt(p: Vec3, center: [f32; 3], rot_deg: [f32; 3]) -> Vec3 {
    let q = p - Vec3::from_array(center);
    if rot_deg == [0.0, 0.0, 0.0] {
        q
    } else {
        rot_inv(rot_deg) * q
    }
}

/// Polynomial smooth minimum (IQ quadratic smin) returning `(distance, blend_factor_for_b)`.
#[inline]
fn smin_blend(a: f32, b: f32, k: f32) -> (f32, f32) {
    if k <= 1e-6 {
        if a <= b { (a, 0.0) } else { (b, 1.0) }
    } else {
        let h = (k - (a - b).abs()).max(0.0) / k;
        let d = a.min(b) - h * h * k * 0.25;
        let mix_b = if a < b { 0.5 * h } else { 1.0 - 0.5 * h };
        (d, mix_b.clamp(0.0, 1.0))
    }
}

#[inline]
fn smax_blend(a: f32, b: f32, k: f32) -> (f32, f32) {
    let (neg_d, mix_b) = smin_blend(-a, -b, k);
    (-neg_d, mix_b)
}

fn lerp_color(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        a[0] + (b[0] - a[0]) * t,
        a[1] + (b[1] - a[1]) * t,
        a[2] + (b[2] - a[2]) * t,
    ]
}

fn sd_box(p: Vec3, half: Vec3, r: f32) -> f32 {
    let q = p.abs() - (half - Vec3::splat(r)).max(Vec3::ZERO);
    q.max(Vec3::ZERO).length() + q.max_element().min(0.0) - r
}

fn sd_capsule(p: Vec3, a: Vec3, b: Vec3, r: f32) -> f32 {
    let pa = p - a;
    let ba = b - a;
    let denom = ba.length_squared().max(1e-10);
    let h = (pa.dot(ba) / denom).clamp(0.0, 1.0);
    (pa - ba * h).length() - r
}

fn sd_round_cone(p: Vec3, a: Vec3, b: Vec3, r1: f32, r2: f32) -> f32 {
    if (r1 - r2).abs() < 1e-5 {
        return sd_capsule(p, a, b, r1);
    }
    let ba = b - a;
    let l2 = ba.length_squared();
    if l2 < 1e-10 {
        return p.distance(a) - r1.max(r2);
    }
    let rr = r1 - r2;
    let a2 = l2 - rr * rr;
    let il2 = 1.0 / l2;
    let pa = p - a;
    let y = pa.dot(ba);
    let z = y - l2;
    let x2 = (pa * l2 - ba * y).length_squared();
    let y2 = y * y * l2;
    let z2 = z * z * l2;
    let k = rr.signum() * rr * rr * x2;
    if z.signum() * a2 * z2 > k {
        (x2 + z2).sqrt() * il2 - r2
    } else if y.signum() * a2 * y2 < k {
        (x2 + y2).sqrt() * il2 - r1
    } else {
        ((x2 * a2 * il2).max(0.0).sqrt() + y * rr) * il2 - r1
    }
}

fn sd_cylinder(p: Vec3, radius: f32, height: f32, round: f32) -> f32 {
    let r = (radius - round).max(1e-4);
    let hh = (height * 0.5 - round).max(1e-4);
    let d = Vec2::new(Vec2::new(p.x, p.z).length() - r, p.y.abs() - hh);
    d.max_element().min(0.0) + d.max(Vec2::ZERO).length() - round
}

fn sd_capped_cone(p: Vec3, r1: f32, r2: f32, height: f32, round: f32) -> f32 {
    let h = (height * 0.5 - round).max(1e-4);
    let rb = (r1 - round).max(0.0);
    let rt = (r2 - round).max(0.0);
    let q = Vec2::new(Vec2::new(p.x, p.z).length(), p.y);
    let k1 = Vec2::new(rt, h);
    let k2 = Vec2::new(rt - rb, 2.0 * h);
    let ca = Vec2::new(q.x - q.x.min(if q.y < 0.0 { rb } else { rt }), q.y.abs() - h);
    let denom = k2.length_squared().max(1e-10);
    let cb = q - k1 + k2 * (((k1 - q).dot(k2) / denom).clamp(0.0, 1.0));
    let s = if cb.x < 0.0 && ca.y < 0.0 { -1.0 } else { 1.0 };
    s * ca.length_squared().min(cb.length_squared()).sqrt() - round
}

fn sd_torus(p: Vec3, major: f32, minor: f32) -> f32 {
    let q = Vec2::new(Vec2::new(p.x, p.z).length() - major, p.y);
    q.length() - minor
}

fn sd_ellipsoid(p: Vec3, r: Vec3) -> f32 {
    let r = r.max(Vec3::splat(1e-4));
    let k0 = (p / r).length();
    if k0 < 1e-6 {
        return -r.min_element();
    }
    let k1 = (p / (r * r)).length();
    k0 * (k0 - 1.0) / k1.max(1e-6)
}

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
    let x00 = lerp(corner(0, 0, 0), corner(1, 0, 0), u.x);
    let x10 = lerp(corner(0, 1, 0), corner(1, 1, 0), u.x);
    let x01 = lerp(corner(0, 0, 1), corner(1, 0, 1), u.x);
    let x11 = lerp(corner(0, 1, 1), corner(1, 1, 1), u.x);
    let y0 = lerp(x00, x10, u.y);
    let y1 = lerp(x01, x11, u.y);
    lerp(y0, y1, u.z)
}

fn fbm3(p: Vec3, octaves: usize, seed: u64) -> f32 {
    let octs = octaves.clamp(1, 6);
    let mut sum = 0.0_f32;
    let mut amp = 0.5_f32;
    let mut freq = 1.0_f32;
    let mut norm = 0.0_f32;
    let base = (seed ^ (seed >> 32)) as u32;
    for o in 0..octs {
        sum += value_noise_3d(p * freq, base.wrapping_add(o as u32 * 97)) * amp;
        norm += amp;
        amp *= 0.5;
        freq *= 2.03;
    }
    if norm > 0.0 { sum / norm } else { 0.0 }
}

impl SdfNode {
    pub fn validate(&self) -> Result<(), String> {
        match self {
            SdfNode::Sphere { radius, .. } => {
                if !(*radius > 0.0 && radius.is_finite()) {
                    return Err("sphere radius must be positive".into());
                }
            }
            SdfNode::Box { size, .. } => {
                if size.iter().any(|&v| !(v > 0.0 && v.is_finite())) {
                    return Err("box size entries must be positive".into());
                }
            }
            SdfNode::Capsule { radius, .. } => {
                if !(*radius > 0.0 && radius.is_finite()) {
                    return Err("capsule radius must be positive".into());
                }
            }
            SdfNode::Cylinder { radius, height, .. } => {
                if !(*radius > 0.0 && *height > 0.0 && radius.is_finite() && height.is_finite()) {
                    return Err("cylinder radius and height must be positive".into());
                }
            }
            SdfNode::Cone {
                radius_bottom,
                radius_top,
                height,
                ..
            } => {
                if !(*radius_bottom >= 0.0
                    && *radius_top >= 0.0
                    && (*radius_bottom + *radius_top) > 0.0
                    && *height > 0.0)
                {
                    return Err("cone requires non-negative radii (at least one positive) and positive height".into());
                }
            }
            SdfNode::Torus {
                major_radius,
                minor_radius,
                ..
            } => {
                if !(*major_radius > 0.0 && *minor_radius > 0.0) {
                    return Err("torus radii must be positive".into());
                }
            }
            SdfNode::Ellipsoid { radii, .. } => {
                if radii.iter().any(|&r| !(r > 0.0 && r.is_finite())) {
                    return Err("ellipsoid radii must be positive".into());
                }
            }
            SdfNode::SplineTube { points, radius, .. } => {
                if points.len() < 2 {
                    return Err("spline_tube needs at least 2 points".into());
                }
                if !(*radius > 0.0 && radius.is_finite()) {
                    return Err("spline_tube radius must be positive".into());
                }
            }
            SdfNode::Plane { normal, .. } => {
                if Vec3::from_array(*normal).length_squared() < 1e-6 {
                    return Err("plane normal cannot be zero".into());
                }
            }
            SdfNode::Union { children, .. } | SdfNode::Intersect { children, .. } => {
                if children.is_empty() {
                    return Err("union/intersect requires at least one child".into());
                }
                for c in children {
                    c.validate()?;
                }
            }
            SdfNode::Subtract { base, cutter, .. } => {
                base.validate()?;
                cutter.validate()?;
            }
            SdfNode::Transform { child, scale, .. } => {
                if scale.iter().any(|&s| !(s.abs() > 1e-4 && s.is_finite())) {
                    return Err("transform scale entries must be non-zero finite numbers".into());
                }
                child.validate()?;
            }
            SdfNode::Mirror { child, .. }
            | SdfNode::Shell { child, .. }
            | SdfNode::Round { child, .. }
            | SdfNode::Displace { child, .. }
            | SdfNode::Twist { child, .. } => child.validate()?,
        }
        Ok(())
    }

    /// Evaluate `(signed_distance, rgb_color)` at point `p`.
    pub fn eval(&self, p: Vec3, default_color: [f32; 3]) -> (f32, [f32; 3]) {
        match self {
            SdfNode::Sphere { radius, center, color } => (
                (p - Vec3::from_array(*center)).length() - *radius,
                color.unwrap_or(default_color),
            ),
            SdfNode::Box {
                size,
                radius,
                center,
                rotation_deg,
                color,
            } => {
                let q = local_pt(p, *center, *rotation_deg);
                (
                    sd_box(q, Vec3::from_array(*size) * 0.5, *radius),
                    color.unwrap_or(default_color),
                )
            }
            SdfNode::Capsule { a, b, radius, color } => (
                sd_capsule(p, Vec3::from_array(*a), Vec3::from_array(*b), *radius),
                color.unwrap_or(default_color),
            ),
            SdfNode::Cylinder {
                radius,
                height,
                round,
                center,
                rotation_deg,
                color,
            } => {
                let q = local_pt(p, *center, *rotation_deg);
                (
                    sd_cylinder(q, *radius, *height, *round),
                    color.unwrap_or(default_color),
                )
            }
            SdfNode::Cone {
                radius_bottom,
                radius_top,
                height,
                round,
                center,
                rotation_deg,
                color,
            } => {
                let q = local_pt(p, *center, *rotation_deg);
                (
                    sd_capped_cone(q, *radius_bottom, *radius_top, *height, *round),
                    color.unwrap_or(default_color),
                )
            }
            SdfNode::Torus {
                major_radius,
                minor_radius,
                center,
                rotation_deg,
                color,
            } => {
                let q = local_pt(p, *center, *rotation_deg);
                (
                    sd_torus(q, *major_radius, *minor_radius),
                    color.unwrap_or(default_color),
                )
            }
            SdfNode::Ellipsoid {
                radii,
                center,
                rotation_deg,
                color,
            } => {
                let q = local_pt(p, *center, *rotation_deg);
                (
                    sd_ellipsoid(q, Vec3::from_array(*radii)),
                    color.unwrap_or(default_color),
                )
            }
            SdfNode::SplineTube {
                points,
                radii,
                radius,
                smooth_k,
                color,
            } => {
                let c = color.unwrap_or(default_color);
                let mut d = f32::INFINITY;
                for i in 0..points.len().saturating_sub(1) {
                    let r1 = radii.get(i).copied().unwrap_or(*radius).max(1e-4);
                    let r2 = radii.get(i + 1).copied().unwrap_or(*radius).max(1e-4);
                    let seg = sd_round_cone(
                        p,
                        Vec3::from_array(points[i]),
                        Vec3::from_array(points[i + 1]),
                        r1,
                        r2,
                    );
                    if i == 0 {
                        d = seg;
                    } else {
                        d = smin_blend(d, seg, *smooth_k).0;
                    }
                }
                (d, c)
            }
            SdfNode::Plane { point, normal, color } => {
                let n = Vec3::from_array(*normal).normalize_or(Vec3::Y);
                ((p - Vec3::from_array(*point)).dot(n), color.unwrap_or(default_color))
            }
            SdfNode::Union { children, smooth_k } => {
                let (mut d, mut col) = children[0].eval(p, default_color);
                for ch in &children[1..] {
                    let (cd, ccol) = ch.eval(p, default_color);
                    let (nd, mix) = smin_blend(d, cd, *smooth_k);
                    d = nd;
                    col = lerp_color(col, ccol, mix);
                }
                (d, col)
            }
            SdfNode::Subtract { base, cutter, smooth_k } => {
                let (da, ca) = base.eval(p, default_color);
                let (db, cb) = cutter.eval(p, default_color);
                let (d, mix) = smax_blend(da, -db, *smooth_k);
                (d, lerp_color(ca, cb, mix * 0.5))
            }
            SdfNode::Intersect { children, smooth_k } => {
                let (mut d, mut col) = children[0].eval(p, default_color);
                for ch in &children[1..] {
                    let (cd, ccol) = ch.eval(p, default_color);
                    let (nd, mix) = smax_blend(d, cd, *smooth_k);
                    d = nd;
                    col = lerp_color(col, ccol, mix);
                }
                (d, col)
            }
            SdfNode::Transform {
                child,
                position,
                rotation_deg,
                scale,
            } => {
                let s = Vec3::from_array(*scale);
                let q = local_pt(p, *position, *rotation_deg) / s;
                let (d, col) = child.eval(q, default_color);
                let min_s = s.x.abs().min(s.y.abs()).min(s.z.abs());
                (d * min_s, col)
            }
            SdfNode::Mirror { child, x, y, z } => {
                let q = Vec3::new(
                    if *x { p.x.abs() } else { p.x },
                    if *y { p.y.abs() } else { p.y },
                    if *z { p.z.abs() } else { p.z },
                );
                child.eval(q, default_color)
            }
            SdfNode::Shell { child, thickness } => {
                let (d, col) = child.eval(p, default_color);
                (d.abs() - thickness.abs() * 0.5, col)
            }
            SdfNode::Round { child, radius } => {
                let (d, col) = child.eval(p, default_color);
                (d - *radius, col)
            }
            SdfNode::Displace {
                child,
                amplitude,
                frequency,
                octaves,
                seed,
            } => {
                let (d, col) = child.eval(p, default_color);
                let n = fbm3(p * *frequency, *octaves, *seed);
                (d + n * *amplitude, col)
            }
            SdfNode::Twist {
                child,
                angle_per_unit_deg,
                axis,
            } => {
                let k = angle_per_unit_deg.to_radians();
                let q = match axis.trim().to_lowercase().as_str() {
                    "x" => {
                        let (s, c) = (k * p.x).sin_cos();
                        Vec3::new(p.x, c * p.y - s * p.z, s * p.y + c * p.z)
                    }
                    "z" => {
                        let (s, c) = (k * p.z).sin_cos();
                        Vec3::new(c * p.x - s * p.y, s * p.x + c * p.y, p.z)
                    }
                    _ => {
                        let (s, c) = (k * p.y).sin_cos();
                        Vec3::new(c * p.x - s * p.z, p.y, s * p.x + c * p.z)
                    }
                };
                child.eval(q, default_color)
            }
        }
    }

    /// Estimate a conservative local bounding box `(min, max)` enclosing the zero-isosurface.
    pub fn estimate_bounds(&self) -> Option<(Vec3, Vec3)> {
        let rot_box = |center: [f32; 3], half: Vec3, rot_deg: [f32; 3]| -> (Vec3, Vec3) {
            let c = Vec3::from_array(center);
            if rot_deg == [0.0, 0.0, 0.0] {
                return (c - half, c + half);
            }
            let q = Quat::from_euler(
                EulerRot::XYZ,
                rot_deg[0].to_radians(),
                rot_deg[1].to_radians(),
                rot_deg[2].to_radians(),
            );
            let m = Mat4::from_quat(q);
            let ex = Vec3::new(m.x_axis.x.abs(), m.x_axis.y.abs(), m.x_axis.z.abs()) * half.x
                + Vec3::new(m.y_axis.x.abs(), m.y_axis.y.abs(), m.y_axis.z.abs()) * half.y
                + Vec3::new(m.z_axis.x.abs(), m.z_axis.y.abs(), m.z_axis.z.abs()) * half.z;
            (c - ex, c + ex)
        };
        match self {
            SdfNode::Sphere { radius, center, .. } => {
                let c = Vec3::from_array(*center);
                let r = Vec3::splat(radius.abs());
                Some((c - r, c + r))
            }
            SdfNode::Box {
                size,
                center,
                rotation_deg,
                ..
            } => Some(rot_box(*center, Vec3::from_array(*size) * 0.5, *rotation_deg)),
            SdfNode::Capsule { a, b, radius, .. } => {
                let va = Vec3::from_array(*a);
                let vb = Vec3::from_array(*b);
                let r = Vec3::splat(radius.abs());
                Some((va.min(vb) - r, va.max(vb) + r))
            }
            SdfNode::Cylinder {
                radius,
                height,
                center,
                rotation_deg,
                ..
            } => Some(rot_box(*center, Vec3::new(*radius, *height * 0.5, *radius), *rotation_deg)),
            SdfNode::Cone {
                radius_bottom,
                radius_top,
                height,
                center,
                rotation_deg,
                ..
            } => {
                let r = radius_bottom.max(*radius_top);
                Some(rot_box(*center, Vec3::new(r, *height * 0.5, r), *rotation_deg))
            }
            SdfNode::Torus {
                major_radius,
                minor_radius,
                center,
                rotation_deg,
                ..
            } => {
                let r = major_radius + minor_radius;
                Some(rot_box(*center, Vec3::new(r, *minor_radius, r), *rotation_deg))
            }
            SdfNode::Ellipsoid {
                radii,
                center,
                rotation_deg,
                ..
            } => Some(rot_box(*center, Vec3::from_array(*radii), *rotation_deg)),
            SdfNode::SplineTube {
                points,
                radii,
                radius,
                smooth_k,
                ..
            } => {
                let mut lo = Vec3::splat(f32::MAX);
                let mut hi = Vec3::splat(f32::MIN);
                let pad = smooth_k.max(0.0) * 0.5;
                for (i, p) in points.iter().enumerate() {
                    let v = Vec3::from_array(*p);
                    let r = radii.get(i).copied().unwrap_or(*radius).max(1e-4) + pad;
                    lo = lo.min(v - Vec3::splat(r));
                    hi = hi.max(v + Vec3::splat(r));
                }
                if lo.x <= hi.x { Some((lo, hi)) } else { None }
            }
            SdfNode::Plane { .. } => None,
            SdfNode::Union { children, smooth_k } => {
                let mut acc: Option<(Vec3, Vec3)> = None;
                for ch in children {
                    if let Some((a, b)) = ch.estimate_bounds() {
                        acc = Some(match acc {
                            Some((lo, hi)) => (lo.min(a), hi.max(b)),
                            None => (a, b),
                        });
                    }
                }
                let pad = Vec3::splat(smooth_k.max(0.0) * 0.5);
                acc.map(|(lo, hi)| (lo - pad, hi + pad))
            }
            SdfNode::Subtract { base, .. } => base.estimate_bounds(),
            SdfNode::Intersect { children, .. } => {
                let mut acc: Option<(Vec3, Vec3)> = None;
                for ch in children {
                    if let Some((a, b)) = ch.estimate_bounds() {
                        acc = Some(match acc {
                            Some((lo, hi)) => (lo.max(a), hi.min(b)),
                            None => (a, b),
                        });
                    }
                }
                acc.filter(|(lo, hi)| lo.x < hi.x && lo.y < hi.y && lo.z < hi.z)
                    .or_else(|| children.iter().find_map(|c| c.estimate_bounds()))
            }
            SdfNode::Transform {
                child,
                position,
                rotation_deg,
                scale,
            } => {
                let (lo, hi) = child.estimate_bounds()?;
                let s = Vec3::from_array(*scale).abs();
                let center = (lo + hi) * 0.5 * s;
                let half = (hi - lo) * 0.5 * s;
                let q = Quat::from_euler(
                    EulerRot::XYZ,
                    rotation_deg[0].to_radians(),
                    rotation_deg[1].to_radians(),
                    rotation_deg[2].to_radians(),
                );
                let pos = Vec3::from_array(*position) + q * center;
                Some(rot_box(pos.to_array(), half, *rotation_deg))
            }
            SdfNode::Mirror { child, x, y, z } => {
                let (mut lo, mut hi) = child.estimate_bounds()?;
                if *x {
                    let m = lo.x.abs().max(hi.x.abs());
                    lo.x = -m;
                    hi.x = m;
                }
                if *y {
                    let m = lo.y.abs().max(hi.y.abs());
                    lo.y = -m;
                    hi.y = m;
                }
                if *z {
                    let m = lo.z.abs().max(hi.z.abs());
                    lo.z = -m;
                    hi.z = m;
                }
                Some((lo, hi))
            }
            SdfNode::Shell { child, thickness } => {
                let (lo, hi) = child.estimate_bounds()?;
                let pad = Vec3::splat(thickness.abs() * 0.5);
                Some((lo - pad, hi + pad))
            }
            SdfNode::Round { child, radius } => {
                let (lo, hi) = child.estimate_bounds()?;
                let pad = Vec3::splat(radius.max(0.0));
                Some((lo - pad, hi + pad))
            }
            SdfNode::Displace { child, amplitude, .. } => {
                let (lo, hi) = child.estimate_bounds()?;
                let pad = Vec3::splat(amplitude.abs());
                Some((lo - pad, hi + pad))
            }
            SdfNode::Twist { child, axis, .. } => {
                let (lo, hi) = child.estimate_bounds()?;
                let (rx, ry, rz) = (
                    lo.x.abs().max(hi.x.abs()),
                    lo.y.abs().max(hi.y.abs()),
                    lo.z.abs().max(hi.z.abs()),
                );
                match axis.trim().to_lowercase().as_str() {
                    "x" => {
                        let r = (ry * ry + rz * rz).sqrt();
                        Some((Vec3::new(lo.x, -r, -r), Vec3::new(hi.x, r, r)))
                    }
                    "z" => {
                        let r = (rx * rx + ry * ry).sqrt();
                        Some((Vec3::new(-r, -r, lo.z), Vec3::new(r, r, hi.z)))
                    }
                    _ => {
                        let r = (rx * rx + rz * rz).sqrt();
                        Some((Vec3::new(-r, lo.y, -r), Vec3::new(r, hi.y, r)))
                    }
                }
            }
        }
    }
}

pub struct SdfBuildOptions {
    pub resolution: usize,
    pub bounds_min: Option<Vec3>,
    pub bounds_max: Option<Vec3>,
    pub smooth_iterations: usize,
    pub max_triangles: Option<usize>,
    pub default_color: [f32; 3],
}

impl Default for SdfBuildOptions {
    fn default() -> Self {
        Self {
            resolution: 48,
            bounds_min: None,
            bounds_max: None,
            smooth_iterations: 1,
            max_triangles: None,
            default_color: [1.0, 1.0, 1.0],
        }
    }
}

/// Sample an `SdfNode` over a tight rectangular grid, extract a watertight quad mesh via
/// Dual Surface Nets + Newton surface projection, and optionally decimate to `max_triangles`.
pub fn build_sdf_mesh(node: &SdfNode, opts: &SdfBuildOptions) -> Result<Mesh, String> {
    node.validate()?;
    let (mut lo, mut hi) = match (opts.bounds_min, opts.bounds_max) {
        (Some(a), Some(b)) => (a.min(b), a.max(b)),
        _ => node
            .estimate_bounds()
            .ok_or("Could not infer SDF bounds (specify bounds_min and bounds_max)")?,
    };
    let size = hi - lo;
    let max_extent = size.max_element();
    if !(max_extent.is_finite() && max_extent > 1e-5) {
        return Err("SDF bounds have zero extent".into());
    }

    let res = opts.resolution.clamp(12, 128);
    // Add 3 voxels of padding on each side so the zero-isosurface is guaranteed strictly inside the grid.
    let voxel_size = max_extent / (res.saturating_sub(6).max(6) as f32);
    let pad = Vec3::splat(voxel_size * 3.0);
    lo -= pad;
    hi += pad;
    let padded_size = hi - lo;

    let nx = ((padded_size.x / voxel_size).ceil() as usize + 1).clamp(8, 144);
    let ny = ((padded_size.y / voxel_size).ceil() as usize + 1).clamp(8, 144);
    let nz = ((padded_size.z / voxel_size).ceil() as usize + 1).clamp(8, 144);
    if nx * ny * nz > 1_600_000 {
        return Err(format!(
            "SDF grid ({nx}x{ny}x{nz}) exceeds voxel limit; lower resolution"
        ));
    }

    let idx = |x: usize, y: usize, z: usize| (z * ny + y) * nx + x;
    let cell_pos = |x: usize, y: usize, z: usize| {
        lo + Vec3::new(x as f32 + 0.5, y as f32 + 0.5, z as f32 + 0.5) * voxel_size
    };

    let total = nx * ny * nz;
    let mut sdf = vec![1.0_f32; total];
    let mut col = vec![opts.default_color; total];
    for z in 0..nz {
        for y in 0..ny {
            for x in 0..nx {
                // Keep outer 1-voxel shell positive so extracted surface is guaranteed closed.
                if x == 0 || y == 0 || z == 0 || x == nx - 1 || y == ny - 1 || z == nz - 1 {
                    sdf[idx(x, y, z)] = voxel_size * 2.0;
                    continue;
                }
                let p = cell_pos(x, y, z);
                let (d, c) = node.eval(p, opts.default_color);
                let id = idx(x, y, z);
                sdf[id] = d;
                col[id] = c;
            }
        }
    }

    // Resolve any 2x2 checkerboard sign patterns on grid faces so Dual Surface Nets is guaranteed
    // 2-manifold (no 4-quad non-manifold pinch edges on sub-voxel thin features).
    for _ in 0..4 {
        let mut fixed = 0usize;
        let mut resolve_quad = |sdf: &mut [f32], ids: [usize; 4]| {
            let neg = [sdf[ids[0]] < 0.0, sdf[ids[1]] < 0.0, sdf[ids[2]] < 0.0, sdf[ids[3]] < 0.0];
            // Diagonal pairs: (0, 3) and (1, 2).
            if neg[0] == neg[3] && neg[1] == neg[2] && neg[0] != neg[1] {
                let (best_k, _) = ids
                    .iter()
                    .enumerate()
                    .min_by(|a, b| sdf[*a.1].abs().total_cmp(&sdf[*b.1].abs()))
                    .unwrap();
                let id = ids[best_k];
                sdf[id] = if sdf[id] < 0.0 { 1e-4 } else { -1e-4 };
                fixed += 1;
            }
        };
        for z in 1..(nz - 1) {
            for y in 1..(ny - 1) {
                for x in 1..(nx - 1) {
                    if x + 1 < nx - 1 && y + 1 < ny - 1 {
                        resolve_quad(&mut sdf, [idx(x, y, z), idx(x + 1, y, z), idx(x, y + 1, z), idx(x + 1, y + 1, z)]);
                    }
                    if x + 1 < nx - 1 && z + 1 < nz - 1 {
                        resolve_quad(&mut sdf, [idx(x, y, z), idx(x + 1, y, z), idx(x, y, z + 1), idx(x + 1, y, z + 1)]);
                    }
                    if y + 1 < ny - 1 && z + 1 < nz - 1 {
                        resolve_quad(&mut sdf, [idx(x, y, z), idx(x, y + 1, z), idx(x, y, z + 1), idx(x, y + 1, z + 1)]);
                    }
                }
            }
        }
        if fixed == 0 {
            break;
        }
    }

    // Dual Surface Nets extraction on rectangular grid [nx, ny, nz].
    let corner_offsets = [
        (0, 0, 0),
        (1, 0, 0),
        (0, 1, 0),
        (1, 1, 0),
        (0, 0, 1),
        (1, 0, 1),
        (0, 1, 1),
        (1, 1, 1),
    ];
    let cell_edges = [
        (0, 1),
        (2, 3),
        (4, 5),
        (6, 7),
        (0, 2),
        (1, 3),
        (4, 6),
        (5, 7),
        (0, 4),
        (1, 5),
        (2, 6),
        (3, 7),
    ];

    let mut positions: Vec<Vec3> = Vec::new();
    let mut colors: Vec<[f32; 3]> = Vec::new();
    let mut cell_to_vert: HashMap<(usize, usize, usize), usize> = HashMap::new();
    let grad_eps = voxel_size * 0.25;

    for z in 0..(nz - 1) {
        for y in 0..(ny - 1) {
            for x in 0..(nx - 1) {
                let mut vals = [0.0_f32; 8];
                let mut pos8 = [Vec3::ZERO; 8];
                let mut mask = 0u8;
                for (i, &(dx, dy, dz)) in corner_offsets.iter().enumerate() {
                    let v = sdf[idx(x + dx, y + dy, z + dz)];
                    vals[i] = v;
                    pos8[i] = cell_pos(x + dx, y + dy, z + dz);
                    if v < 0.0 {
                        mask |= 1 << i;
                    }
                }
                if mask == 0 || mask == 0xFF {
                    continue;
                }
                let mut avg = Vec3::ZERO;
                let mut crossings = 0usize;
                for &(a, b) in &cell_edges {
                    let (va, vb) = (vals[a], vals[b]);
                    if (va < 0.0) != (vb < 0.0) {
                        let t = (va.abs() / (va - vb).abs().max(1e-6)).clamp(0.0, 1.0);
                        avg += pos8[a].lerp(pos8[b], t);
                        crossings += 1;
                    }
                }
                let mut p = if crossings > 0 {
                    avg / crossings as f32
                } else {
                    (pos8[0] + pos8[7]) * 0.5
                };
                // 2 Newton projection steps snap the dual vertex onto the exact analytical zero-level set,
                // keeping a small interior margin so neighbouring cells never collapse onto the same point.
                let margin = Vec3::splat(voxel_size * 0.1);
                let cell_min = pos8[0] + margin;
                let cell_max = pos8[7] - margin;
                let mut final_col = col[idx(x, y, z)];
                for _ in 0..2 {
                    let (d, c) = node.eval(p, opts.default_color);
                    final_col = c;
                    if d.abs() < 1e-5 {
                        break;
                    }
                    let gx = node.eval(p + Vec3::X * grad_eps, opts.default_color).0
                        - node.eval(p - Vec3::X * grad_eps, opts.default_color).0;
                    let gy = node.eval(p + Vec3::Y * grad_eps, opts.default_color).0
                        - node.eval(p - Vec3::Y * grad_eps, opts.default_color).0;
                    let gz = node.eval(p + Vec3::Z * grad_eps, opts.default_color).0
                        - node.eval(p - Vec3::Z * grad_eps, opts.default_color).0;
                    let g = Vec3::new(gx, gy, gz);
                    let glen = g.length();
                    if glen > 1e-5 {
                        p = (p - (g / glen) * d.clamp(-voxel_size * 0.5, voxel_size * 0.5))
                            .clamp(cell_min, cell_max);
                    }
                }
                let vi = positions.len();
                positions.push(p);
                colors.push(final_col);
                cell_to_vert.insert((x, y, z), vi);
            }
        }
    }

    if positions.is_empty() {
        return Err("SDF produced no surface (check primitive sizes or subtractions)".into());
    }

    let mut faces: Vec<Vec<usize>> = Vec::new();
    for z in 1..(nz - 1) {
        for y in 1..(ny - 1) {
            for x in 1..(nx - 1) {
                let s0 = sdf[idx(x, y, z)] < 0.0;
                // X-edge: (x, y, z) -> (x+1, y, z)
                if x + 1 < nx {
                    let s1 = sdf[idx(x + 1, y, z)] < 0.0;
                    if s0 != s1 {
                        if let (Some(&v0), Some(&v1), Some(&v2), Some(&v3)) = (
                            cell_to_vert.get(&(x, y - 1, z - 1)),
                            cell_to_vert.get(&(x, y, z - 1)),
                            cell_to_vert.get(&(x, y, z)),
                            cell_to_vert.get(&(x, y - 1, z)),
                        ) {
                            faces.push(if s0 {
                                vec![v0, v1, v2, v3]
                            } else {
                                vec![v0, v3, v2, v1]
                            });
                        }
                    }
                }
                // Y-edge: (x, y, z) -> (x, y+1, z)
                if y + 1 < ny {
                    let s1 = sdf[idx(x, y + 1, z)] < 0.0;
                    if s0 != s1 {
                        if let (Some(&v0), Some(&v1), Some(&v2), Some(&v3)) = (
                            cell_to_vert.get(&(x - 1, y, z - 1)),
                            cell_to_vert.get(&(x - 1, y, z)),
                            cell_to_vert.get(&(x, y, z)),
                            cell_to_vert.get(&(x, y, z - 1)),
                        ) {
                            faces.push(if s0 {
                                vec![v0, v1, v2, v3]
                            } else {
                                vec![v0, v3, v2, v1]
                            });
                        }
                    }
                }
                // Z-edge: (x, y, z) -> (x, y, z+1)
                if z + 1 < nz {
                    let s1 = sdf[idx(x, y, z + 1)] < 0.0;
                    if s0 != s1 {
                        if let (Some(&v0), Some(&v1), Some(&v2), Some(&v3)) = (
                            cell_to_vert.get(&(x - 1, y - 1, z)),
                            cell_to_vert.get(&(x, y - 1, z)),
                            cell_to_vert.get(&(x, y, z)),
                            cell_to_vert.get(&(x - 1, y, z)),
                        ) {
                            faces.push(if s0 {
                                vec![v0, v1, v2, v3]
                            } else {
                                vec![v0, v3, v2, v1]
                            });
                        }
                    }
                }
            }
        }
    }

    let mut mesh = Mesh::new(positions, faces);
    mesh.colors = colors.into();
    if crate::modeling::signed_volume(&mesh) < 0.0 {
        for f in &mut mesh.faces {
            f.reverse();
        }
    }
    if opts.smooth_iterations > 0 {
        crate::modeling_ops::smooth_vertices(&mut mesh, 0.35, opts.smooth_iterations.min(8));
    }
    if let Some(budget) = opts.max_triangles {
        let tris = crate::agent_tools::triangle_count(&mesh);
        if budget >= 20 && tris > budget {
            let ratio = (budget as f32 / tris as f32).clamp(0.04, 0.95);
            crate::modeling_ops::decimate(&mut mesh, ratio);
        }
    }
    mesh.recalculate_normals();
    mesh.bump_version();
    Ok(mesh)
}

/// Parse an `SdfNode` from a JSON value.
pub fn parse_sdf_node(v: &Value) -> Result<SdfNode, String> {
    serde_json::from_value(v.clone()).map_err(|e| format!("Invalid SDF tree: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modeling_ops::check_mesh;
    use serde_json::json;

    #[test]
    fn smooth_union_and_subtract_produce_watertight_organic_meshes() {
        let spec = json!({
            "op": "subtract",
            "smooth_k": 0.08,
            "base": {
                "op": "union",
                "smooth_k": 0.25,
                "children": [
                    {"op": "sphere", "center": [-0.45, 0.0, 0.0], "radius": 0.6, "color": [0.9, 0.3, 0.2]},
                    {"op": "sphere", "center": [0.45, 0.0, 0.0], "radius": 0.6, "color": [0.2, 0.4, 0.9]}
                ]
            },
            "cutter": {
                "op": "cylinder",
                "radius": 0.22,
                "height": 2.0
            }
        });
        let node = parse_sdf_node(&spec).unwrap();
        let mesh = build_sdf_mesh(
            &node,
            &SdfBuildOptions {
                resolution: 36,
                smooth_iterations: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let r = check_mesh(&mesh);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "{r:?}");
        assert!(r.signed_volume > 0.8 && r.signed_volume < 2.2, "vol={}", r.signed_volume);
    }

    #[test]
    fn mirror_spline_tube_and_decimation_work_together() {
        let spec = json!({
            "op": "mirror",
            "x": true,
            "child": {
                "op": "spline_tube",
                "points": [[0.2, 0.0, 0.0], [0.5, 0.6, 0.1], [0.3, 1.2, 0.2]],
                "radii": [0.22, 0.16, 0.08],
                "smooth_k": 0.05
            }
        });
        let node = parse_sdf_node(&spec).unwrap();
        let mesh = build_sdf_mesh(
            &node,
            &SdfBuildOptions {
                resolution: 32,
                max_triangles: Some(800),
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!mesh.faces.is_empty());
        assert!(crate::agent_tools::triangle_count(&mesh) <= 1200);
    }

    #[test]
    fn all_primitives_and_modifiers_build_valid_solids() {
        let spec = json!({
            "op": "displace",
            "amplitude": 0.03,
            "frequency": 3.0,
            "child": {
                "op": "union",
                "smooth_k": 0.1,
                "children": [
                    {"op": "box", "size": [1.0, 0.5, 0.8], "radius": 0.08},
                    {"op": "torus", "major_radius": 0.45, "minor_radius": 0.12, "center": [0.0, 0.4, 0.0]},
                    {"op": "cone", "radius_bottom": 0.3, "radius_top": 0.05, "height": 0.6, "center": [0.0, 0.7, 0.0]},
                    {"op": "ellipsoid", "radii": [0.3, 0.2, 0.4], "center": [0.5, 0.0, 0.0]},
                    {"op": "capsule", "a": [-0.5, -0.3, 0.0], "b": [-0.5, 0.4, 0.0], "radius": 0.12}
                ]
            }
        });
        let node = parse_sdf_node(&spec).unwrap();
        let mesh = build_sdf_mesh(
            &node,
            &SdfBuildOptions {
                resolution: 40,
                ..Default::default()
            },
        )
        .unwrap();
        let r = check_mesh(&mesh);
        assert!(r.watertight && !r.inside_out && r.inconsistent_edges == 0, "{r:?}");
    }
}
