//! CPU counterpart of evaluate_procedural_pattern in shader.wgsl. Both work in
//! local coordinates and linear colour, underneath any projected images.
use crate::scene::{ProceduralPattern, SceneObject};
use glam::{Vec2, Vec3, Vec3Swizzles};

pub(super) struct Pattern {
    kind: ProceduralPattern,
    secondary: Vec3,
    scale: f32,
}

impl Pattern {
    pub fn of(obj: &SceneObject) -> Self {
        Self {
            kind: obj.pattern,
            secondary: obj.secondary_color.into(),
            scale: obj.texture_scale.max(0.1),
        }
    }

    /// Texels per metre on a triangle in sized space. Allow about three samples
    /// across a 0.05-wide seam. Only stretch along the surface matters, so
    /// flattening a wall in Z never increases the cost of its front face.
    pub fn density(&self, scale: Vec3, normal: Vec3) -> f32 {
        if self.kind == ProceduralPattern::None {
            return 0.0;
        }
        let n = normal.normalize_or_zero();
        let projected = Vec3::new(n.yz().length(), n.xz().length(), n.xy().length());
        64.0 * self.scale * (projected / scale).max_element()
    }

    pub fn sample(&self, base: [f32; 3], point: Vec3, normal: Vec3) -> [f32; 3] {
        use ProceduralPattern::*;
        let base = Vec3::from(base);
        let second = self.secondary;
        let p = point * self.scale;
        let n = normal.abs();
        let uv = if n.y > n.x && n.y > n.z {
            p.xz()
        } else if n.x > n.z {
            p.zy()
        } else {
            p.xy()
        };
        let color = match self.kind {
            None => base,
            Checker => {
                let cell = p.x.floor() + (p.y * 0.5).floor() + p.z.floor();
                let tile = if cell.rem_euclid(2.0) > 0.5 {
                    second
                } else {
                    base
                };
                (second * 0.45).lerp(tile, interior(uv.fract_gl(), 0.06, 0.06))
            }
            Bricks => {
                let row = (uv.y * 2.0).floor();
                let brick = Vec2::new(uv.x + row * 0.5, uv.y * 2.0);
                let variation = (hash31(brick.floor().extend(row)) - 0.5) * 0.18;
                let grain = (fbm3(p * 3.0) - 0.5) * 0.10;
                let color = (base + (variation + grain)).clamp(Vec3::ZERO, Vec3::ONE);
                second.lerp(color, interior(brick.fract_gl(), 0.06, 0.09))
            }
            StoneBlocks => {
                let row = (uv.y * 1.4).floor();
                let jitter = hash31(Vec3::new(row, 1.0, 2.0)) * 0.7;
                let stone = Vec2::new(uv.x * 0.9 + jitter, uv.y * 1.4);
                let f = stone.fract_gl();
                let warp = (fbm3(p * 2.2) - 0.5) * 0.07;
                let split = smoothstep(0.0, 0.07, (f.x - 0.5 + warp).abs());
                let tone =
                    (hash31(stone.floor().extend(7.0)) - 0.5) * 0.16 + (fbm3(p * 4.0) - 0.5) * 0.12;
                let color = (base + tone).clamp(Vec3::ZERO, Vec3::ONE);
                second.lerp(color, interior(f, 0.06, 0.07) * split)
            }
            WoodGrain => {
                let warp = fbm3(p * 1.5) * 0.65;
                let radial = (p.xz() + warp).length() * 4.5;
                let rings = smoothstep(-0.6, 0.6, (radial * 6.28318).sin());
                let fibers = (noise3d(p * Vec3::new(12.0, 2.5, 12.0)) - 0.5) * 0.12;
                (base.lerp(second, rings * 0.75) + fibers).clamp(Vec3::ZERO, Vec3::ONE)
            }
            MarbleVeins => {
                let turbulence = fbm3(p * 1.8) * 5.5;
                let vein = (p.dot(Vec3::new(1.5, 1.2, 0.8)) + turbulence)
                    .sin()
                    .abs()
                    .powf(0.35);
                second.lerp(base, vein)
            }
            HexGrid => {
                let s = Vec2::new(1.0, 1.7320508);
                let u = uv * 2.2;
                let a = ((u / s).fract_gl() - 0.5) * s;
                let b = (((u - s * 0.5) / s).fract_gl() - 0.5) * s;
                let g = if a.length_squared() < b.length_squared() {
                    a
                } else {
                    b
                };
                let distance = g.x.abs().max(g.abs().dot(Vec2::new(0.5, 0.8660254)));
                base.lerp(second, smoothstep(0.43, 0.48, distance))
            }
            RuneCircuit => {
                let grid = (uv * 2.0).fract_gl();
                let flip = hash31((uv * 2.0).floor().extend(3.0)) > 0.5;
                let x = if flip { 1.0 - grid.x } else { grid.x };
                let d = (x + grid.y - 0.5).abs().min((x + grid.y - 1.5).abs());
                base.lerp(second, 1.0 - smoothstep(0.03, 0.08, d))
            }
        };
        color.to_array()
    }

    /// Scalar relief height in `0.0..=1.0` for normal-map baking of procedural patterns.
    fn height(&self, point: Vec3, normal: Vec3) -> f32 {
        use ProceduralPattern::*;
        let p = point * self.scale;
        let n = normal.abs();
        let uv = if n.y > n.x && n.y > n.z {
            p.xz()
        } else if n.x > n.z {
            p.zy()
        } else {
            p.xy()
        };
        match self.kind {
            None | MarbleVeins => 0.5,
            Checker => interior(uv.fract_gl(), 0.06, 0.06),
            Bricks => {
                let row = (uv.y * 2.0).floor();
                let brick = Vec2::new(uv.x + row * 0.5, uv.y * 2.0);
                interior(brick.fract_gl(), 0.06, 0.09)
            }
            StoneBlocks => {
                let row = (uv.y * 1.4).floor();
                let jitter = hash31(Vec3::new(row, 1.0, 2.0)) * 0.7;
                let stone = Vec2::new(uv.x * 0.9 + jitter, uv.y * 1.4);
                let f = stone.fract_gl();
                let warp = (fbm3(p * 2.2) - 0.5) * 0.07;
                let split = smoothstep(0.0, 0.07, (f.x - 0.5 + warp).abs());
                interior(f, 0.06, 0.07) * split
            }
            WoodGrain => {
                let warp = fbm3(p * 1.5) * 0.65;
                let radial = (p.xz() + warp).length() * 4.5;
                smoothstep(-0.6, 0.6, (radial * 6.28318).sin())
            }
            HexGrid => {
                let s = Vec2::new(1.0, 1.7320508);
                let u = uv * 2.2;
                let a = ((u / s).fract_gl() - 0.5) * s;
                let b = (((u - s * 0.5) / s).fract_gl() - 0.5) * s;
                let g = if a.length_squared() < b.length_squared() { a } else { b };
                let distance = g.x.abs().max(g.abs().dot(Vec2::new(0.5, 0.8660254)));
                1.0 - smoothstep(0.43, 0.48, distance)
            }
            RuneCircuit => {
                let grid = (uv * 2.0).fract_gl();
                let flip = hash31((uv * 2.0).floor().extend(3.0)) > 0.5;
                let x = if flip { 1.0 - grid.x } else { grid.x };
                let d = (x + grid.y - 0.5).abs().min((x + grid.y - 1.5).abs());
                1.0 - smoothstep(0.03, 0.08, d)
            }
        }
    }

    /// Perturbs `normal` using the pattern's height gradient in local space.
    pub fn bump_normal(&self, point: Vec3, normal: Vec3) -> Vec3 {
        let n = normal.normalize_or_zero();
        if n == Vec3::ZERO || matches!(self.kind, ProceduralPattern::None | ProceduralPattern::MarbleVeins) {
            return n;
        }
        let t1 = n.any_orthonormal_vector();
        let t2 = n.cross(t1).normalize_or_zero();
        let eps = 0.015 / self.scale.max(0.1);
        let h0 = self.height(point, n);
        let dh_du = self.height(point + t1 * eps, n) - h0;
        let dh_dv = self.height(point + t2 * eps, n) - h0;
        let strength = 0.55;
        (n - (t1 * dh_du + t2 * dh_dv) * strength).normalize_or_zero()
    }
}

fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn interior(f: Vec2, x: f32, y: f32) -> f32 {
    let edge = f.min(Vec2::ONE - f);
    smoothstep(0.0, x, edge.x) * smoothstep(0.0, y, edge.y)
}

fn hash31(p: Vec3) -> f32 {
    // WGSL fract is x - floor(x), including for negative coordinates.
    let p = (p * 0.1031).fract_gl();
    let p = p + p.dot(p.yzx() + 33.33);
    let h = (p.x + p.y) * p.z;
    h - h.floor()
}

fn noise3d(p: Vec3) -> f32 {
    let i = p.floor();
    let f = p.fract_gl();
    let u = f * f * (Vec3::splat(3.0) - 2.0 * f);
    let mix = |a, b, t| a * (1.0 - t) + b * t;
    let row = |v| mix(hash31(v), hash31(v + Vec3::X), u.x);
    let plane = |v| mix(row(v), row(v + Vec3::Y), u.y);
    mix(plane(i), plane(i + Vec3::Z), u.z)
}

fn fbm3(mut p: Vec3) -> f32 {
    let mut sum = 0.0;
    let mut weight = 0.5;
    for _ in 0..4 {
        sum += weight * noise3d(p);
        p = p * 2.03 + Vec3::new(13.7, 7.3, 19.1);
        weight *= 0.5;
    }
    sum
}

#[test]
fn baked_patterns_match_the_viewport_shader() {
    let Ok((device, queue)) = crate::renderer::headless_device() else {
        return;
    };
    // Evaluate the real shader before lighting on two perpendicular faces spanning
    // positive and negative cells. Compare in linear colour, before PNG encoding.
    let source = format!(
        "{}\n{}",
        include_str!("../shader.wgsl"),
        r#"
@group(0) @binding(2) var<storage,read_write> checks: array<vec4<f32>>;
@compute @workgroup_size(8,8)
fn run(@builtin(global_invocation_id) id: vec3<u32>) {
    let point = vec3<f32>(f32(id.x)-31.25, f32(id.y)-30.75, 11.25) / 32.;
    let face = select(vec3<f32>(0., 0., 1.),vec3<f32>(1.,0.,0.),id.y >= 32u);
    let color = evaluate_procedural_pattern(i32(id.z), vec3<f32>(0.92, 0.5, 0.125), vec3<f32>(0.04,0.02,0.5), point, face, 2.5);
    checks[id.x + 64u * (id.y + 64u * id.z)] = vec4<f32>(color, 1.);
}
"#
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: None,
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("run"),
        compilation_options: Default::default(),
        cache: None,
    });
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 64 * 64 * 8 * 16,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 2,
            resource: buffer.as_entire_binding(),
        }],
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    {
        let mut pass = encoder.begin_compute_pass(&Default::default());
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(8, 8, 8);
    }
    queue.submit([encoder.finish()]);
    let (tx, rx) = std::sync::mpsc::channel();
    wgpu::util::DownloadBuffer::read_buffer(&device, &queue, &buffer.slice(..), move |result| {
        tx.send(result.unwrap().to_vec()).unwrap()
    });
    device.poll(wgpu::Maintain::Wait);
    let data = rx.recv().unwrap();
    for &kind in ProceduralPattern::all() {
        let pattern = Pattern {
            kind,
            secondary: Vec3::new(0.04, 0.02, 0.5),
            scale: 2.5,
        };
        let mut sum = 0.0f32;
        for y in 0..64 {
            for x in 0..64 {
                let at = 16 * (x + 64 * (y + 64 * kind.shader_id() as usize));
                let gpu = Vec3::from_slice(bytemuck::cast_slice(&data[at..at + 12]));
                let point = Vec3::new(x as f32 - 31.25, y as f32 - 30.75, 11.25) / 32.;
                let n = if y >= 32 { Vec3::X } else { Vec3::Z };
                let rust = Vec3::from(pattern.sample([0.92, 0.5, 0.125], point, n));
                assert!(gpu.is_finite() && rust.is_finite());
                let d = (gpu - rust).abs().max_element();
                sum += d;
            }
        }
        // Fused arithmetic and trig can change individual noise samples across GPUs.
        let mean = sum / 4096.0;
        assert!(mean < 0.015, "{kind:?} mean colour error {mean}");
    }
}
