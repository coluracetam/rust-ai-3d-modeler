use glam::{Mat4, Vec2, Vec3};

#[derive(Clone, Debug)]
pub struct Ray {
    pub origin: Vec3,
    pub direction: Vec3,
}

impl Ray {
    pub fn new(origin: Vec3, direction: Vec3) -> Self {
        Self {
            origin,
            direction: direction.normalize_or_zero(),
        }
    }

    pub fn at(&self, t: f32) -> Vec3 {
        self.origin + self.direction * t
    }

    /// Intersect ray with a plane defined by `plane_point` and `plane_normal`.
    pub fn intersect_plane(&self, plane_point: Vec3, plane_normal: Vec3) -> Option<f32> {
        let denom = plane_normal.dot(self.direction);
        if denom.abs() > 1e-6 {
            let t = (plane_point - self.origin).dot(plane_normal) / denom;
            if t >= 0.0 {
                return Some(t);
            }
        }
        None
    }

    /// Closest point parameter `t` along an axis line `(axis_origin, axis_dir)` to this ray.
    /// Returns `None` when the ray is parallel/grazing along the axis or the intersection falls
    /// behind the ray origin (preventing drag collapses and vanishing-point jumps).
    pub fn try_closest_t_on_axis(&self, axis_origin: Vec3, axis_dir: Vec3) -> Option<f32> {
        let a = axis_dir.try_normalize()?;
        let r = self.direction.try_normalize()?;
        let w0 = axis_origin - self.origin;
        let b = a.dot(r);
        let d = a.dot(w0);
        let e = r.dot(w0);
        let denom = 1.0 - b * b;
        if !denom.is_finite() || denom < 1e-3 {
            return None;
        }
        let t = (b * e - d) / denom;
        let u = e + b * t;
        (t.is_finite() && u.is_finite() && u > 0.0).then_some(t)
    }

    /// Closest point parameter `t` along an axis line `(axis_origin, axis_dir)` to this ray.
    pub fn closest_t_on_axis(&self, axis_origin: Vec3, axis_dir: Vec3) -> f32 {
        let a = axis_dir.normalize_or_zero();
        let r = self.direction;
        let w0 = axis_origin - self.origin;
        let b = a.dot(r);
        let d = a.dot(w0);
        let e = r.dot(w0);
        let denom = 1.0 - b * b;
        if denom.abs() < 1e-5 {
            0.0
        } else {
            (b * e - d) / denom
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct OrbitCamera {
    pub target: Vec3,
    pub distance: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub fov_y_radians: f32,
    pub aspect: f32,
    pub z_near: f32,
    pub z_far: f32,
    pub orthographic: bool,
}

/// Closest orbit distance: a part a few millimetres across still fills the view.
pub const MIN_DISTANCE: f32 = 0.01;
/// Furthest orbit distance: large scenes stay framable without snapping when zoomed.
pub const MAX_DISTANCE: f32 = 400.0;
/// The near plane never lies further out than this share of the orbit distance, so zooming in
/// on a small part does not cut it open.
const NEAR_SHARE: f32 = 0.05;

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            target: Vec3::ZERO,
            distance: 6.0,
            yaw: std::f32::consts::FRAC_PI_4,
            pitch: 0.45,
            fov_y_radians: 45.0_f32.to_radians(),
            aspect: 16.0 / 9.0,
            z_near: 0.05,
            z_far: 500.0,
            orthographic: false,
        }
    }
}

impl OrbitCamera {
    /// Unit vector from the target towards the eye for the current yaw/pitch.
    fn offset_dir(&self) -> Vec3 {
        Vec3::new(
            self.pitch.cos() * self.yaw.sin(),
            self.pitch.sin(),
            self.pitch.cos() * self.yaw.cos(),
        )
    }

    pub fn eye(&self) -> Vec3 {
        self.target + self.offset_dir() * self.distance
    }

    pub fn forward(&self) -> Vec3 {
        -self.offset_dir()
    }

    pub fn right(&self) -> Vec3 {
        Vec3::new(self.yaw.cos(), 0.0, -self.yaw.sin())
    }

    pub fn up(&self) -> Vec3 {
        self.right().cross(self.forward()).normalize_or_zero()
    }

    /// Near plane distance for the current zoom: `z_near`, or closer when looking at something small.
    fn near(&self) -> f32 {
        self.z_near.min(self.distance * NEAR_SHARE)
    }

    /// Far plane distance for the current zoom: `z_far`, or further when framing a large scene.
    fn far(&self) -> f32 {
        self.z_far.max(self.distance * 4.0)
    }

    pub fn view_matrix(&self) -> Mat4 {
        Mat4::look_to_rh(self.eye(), self.forward(), self.up())
    }

    pub fn proj_matrix(&self) -> Mat4 {
        if self.orthographic {
            let half_h = self.distance * (self.fov_y_radians * 0.5).tan();
            let half_w = half_h * self.aspect.max(0.01);
            Mat4::orthographic_rh(-half_w, half_w, -half_h, half_h, self.near(), self.far())
        } else {
            Mat4::perspective_rh(
                self.fov_y_radians,
                self.aspect.max(0.01),
                self.near(),
                self.far(),
            )
        }
    }

    pub fn view_proj_matrix(&self) -> Mat4 {
        self.proj_matrix() * self.view_matrix()
    }

    pub fn orbit(&mut self, delta_x: f32, delta_y: f32) {
        let sensitivity = 0.007;
        self.yaw -= delta_x * sensitivity;
        let max_pitch = std::f32::consts::FRAC_PI_2 - 0.02;
        self.pitch = (self.pitch + delta_y * sensitivity).clamp(-max_pitch, max_pitch);
    }

    pub fn pan(&mut self, delta_x: f32, delta_y: f32) {
        let factor = self.distance * 0.0015;
        let right = self.right();
        let up = self.up();
        self.target += -right * (delta_x * factor) + up * (delta_y * factor);
    }

    pub fn zoom(&mut self, scroll_delta: f32) {
        let zoom_factor = (1.0 - scroll_delta * 0.1).clamp(0.5, 2.0);
        self.distance = (self.distance * zoom_factor).clamp(MIN_DISTANCE, MAX_DISTANCE);
    }

    /// First-person mouse look: the eye stays put and the view direction turns.
    pub fn fly_look(&mut self, delta_x: f32, delta_y: f32) {
        let eye = self.eye();
        let sensitivity = 0.0025;
        self.yaw -= delta_x * sensitivity;
        let max_pitch = std::f32::consts::FRAC_PI_2 - 0.02;
        self.pitch = (self.pitch + delta_y * sensitivity).clamp(-max_pitch, max_pitch);
        self.target = eye - self.offset_dir() * self.distance;
    }

    /// Free-flight translation. `local` is (right, world up, forward); forward follows the view pitch.
    pub fn fly_move(&mut self, local: Vec3, amount: f32) {
        let delta = self.right() * local.x + Vec3::Y * local.y + self.forward() * local.z;
        self.target += delta.normalize_or_zero() * amount;
    }

    /// Keep the eye and view direction but move the orbit pivot to `distance` ahead.
    pub fn refocus(&mut self, distance: f32) {
        let eye = self.eye();
        let forward = self.forward();
        self.distance = distance.clamp(MIN_DISTANCE, MAX_DISTANCE);
        self.target = eye + forward * self.distance;
    }

    /// Place the eye at `eye` looking towards `look_at`.
    pub fn look_from(&mut self, eye: Vec3, look_at: Vec3) {
        let offset = eye - look_at;
        let len = offset.length();
        if !len.is_finite() || len < 1e-4 {
            return;
        }
        let max_pitch = std::f32::consts::FRAC_PI_2 - 0.02;
        self.distance = len.clamp(MIN_DISTANCE, MAX_DISTANCE);
        self.pitch = (offset.y / len).clamp(-1.0, 1.0).asin().clamp(-max_pitch, max_pitch);
        self.yaw = offset.x.atan2(offset.z);
        self.target = eye - self.offset_dir() * self.distance;
    }

    /// Distance from the eye along the view axis for an NDC depth value.
    pub fn linear_depth(&self, ndc_z: f32) -> f32 {
        let (n, f) = (self.near(), self.far());
        if self.orthographic {
            n + ndc_z * (f - n)
        } else {
            n * f / (f - ndc_z * (f - n)).max(1e-6)
        }
    }

    pub fn set_view_front(&mut self) {
        self.yaw = 0.0;
        self.pitch = 0.0;
    }

    pub fn set_view_right(&mut self) {
        self.yaw = std::f32::consts::FRAC_PI_2;
        self.pitch = 0.0;
    }

    pub fn set_view_top(&mut self) {
        self.yaw = 0.0;
        self.pitch = std::f32::consts::FRAC_PI_2 - 0.021;
    }

    /// Generate a world-space ray from normalized viewport coordinates `pos` in `[0..width, 0..height]`.
    pub fn screen_ray(&self, pos: Vec2, viewport_size: Vec2) -> Ray {
        let ndc_x = (2.0 * pos.x / viewport_size.x.max(1.0)) - 1.0;
        let ndc_y = 1.0 - (2.0 * pos.y / viewport_size.y.max(1.0));
        let inv_vp = self.view_proj_matrix().inverse();
        let near_pt = inv_vp.project_point3(Vec3::new(ndc_x, ndc_y, 0.0));
        let far_pt = inv_vp.project_point3(Vec3::new(ndc_x, ndc_y, 1.0));
        Ray::new(near_pt, far_pt - near_pt)
    }

    /// Project a 3D world point to 2D viewport pixel coordinates `[0..width, 0..height]`.
    pub fn world_to_screen(&self, world_pos: Vec3, viewport_size: Vec2) -> Option<Vec2> {
        let clip = self.view_proj_matrix() * world_pos.extend(1.0);
        if !clip.w.is_finite() || clip.w <= 0.0001 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        if !ndc.is_finite() || !(0.0..=1.0).contains(&ndc.z) {
            return None;
        }
        let x = (ndc.x + 1.0) * 0.5 * viewport_size.x;
        let y = (1.0 - ndc.y) * 0.5 * viewport_size.y;
        Some(Vec2::new(x, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 2 cm part framed to fill the view lies wholly between the clip planes, in both
    /// projections, and a point on it survives the trip to the screen and back.
    #[test]
    fn small_parts_are_not_cut_by_the_near_plane() {
        let half = 0.01;
        for orthographic in [false, true] {
            let mut camera = OrbitCamera { orthographic, ..OrbitCamera::default() };
            crate::agent_tools::frame_camera(&mut camera, (Vec3::splat(-half), Vec3::splat(half)), 1.2);
            assert!(camera.distance < 0.1, "{}", camera.distance);
            let view = Vec2::new(800.0, 500.0);
            for corner in 0..8 {
                let sign = |bit: usize| if corner >> bit & 1 == 0 { -half } else { half };
                let p = Vec3::new(sign(0), sign(1), sign(2));
                let screen = camera.world_to_screen(p, view).expect("corner is clipped");
                let ray = camera.screen_ray(screen, view);
                let along = (p - ray.origin).dot(ray.direction.normalize());
                let miss = (ray.origin + ray.direction.normalize() * along).distance(p);
                assert!(along > 0.0 && miss < 1e-4, "{orthographic} {p} {along} {miss}");
            }
        }
    }

    #[test]
    fn zoom_reaches_small_parts_and_keeps_the_usual_near_plane() {
        let mut camera = OrbitCamera::default();
        assert_eq!(camera.near(), camera.z_near);
        for _ in 0..200 {
            camera.zoom(3.0);
        }
        assert_eq!(camera.distance, MIN_DISTANCE);
        assert!(camera.near() < camera.distance * 0.1);
    }

    #[test]
    fn projection_round_trip_depth_and_large_scenes() {
        let max_pitch = std::f32::consts::FRAC_PI_2 - 0.02;
        for orthographic in [false, true] {
            for (aspect, view) in [
                (16.0 / 9.0, Vec2::new(1280.0, 720.0)),
                (1.0, Vec2::new(600.0, 600.0)),
                (0.5, Vec2::new(400.0, 800.0)),
            ] {
                for (yaw, pitch) in [
                    (0.0, 0.0),
                    (std::f32::consts::FRAC_PI_2, 0.0),
                    (0.0, max_pitch),
                    (1.2, -max_pitch),
                    (-2.3, 0.6),
                ] {
                    let camera = OrbitCamera {
                        target: Vec3::new(1.5, -0.5, 2.0),
                        distance: 8.0,
                        yaw,
                        pitch,
                        aspect,
                        orthographic,
                        ..OrbitCamera::default()
                    };
                    let eye = camera.eye();
                    let fwd = camera.forward();
                    let right = camera.right();
                    let up = camera.up();
                    assert!(fwd.is_finite() && right.is_finite() && up.is_finite());
                    assert!((fwd.dot(right)).abs() < 1e-4 && (fwd.dot(up)).abs() < 1e-4);

                    // Points inside the frustum survive world -> screen -> ray and linear_depth.
                    for offset in [Vec3::ZERO, right * 0.8 + up * 0.5, -right * 0.6 + fwd * 1.2] {
                        let p = camera.target + offset;
                        let screen = camera.world_to_screen(p, view).expect("point in view");
                        let ray = camera.screen_ray(screen, view);
                        let along = (p - ray.origin).dot(ray.direction);
                        let miss = ray.at(along).distance(p);
                        assert!(along > 0.0 && miss < 1e-3, "{orthographic} {p}: miss={miss}");

                        let clip = camera.view_proj_matrix() * p.extend(1.0);
                        let ndc_z = clip.z / clip.w;
                        let depth = camera.linear_depth(ndc_z);
                        let expected = (p - eye).dot(fwd);
                        assert!((depth - expected).abs() < 1e-3, "{orthographic}: {depth} vs {expected}");
                    }
                    // A point behind the eye is rejected.
                    assert!(camera.world_to_screen(eye - fwd * 2.0, view).is_none());
                }
            }

            // A 160 m scene fits wholly between near and far planes and zooms without snapping.
            let half = 80.0;
            let mut camera = OrbitCamera { orthographic, aspect: 0.75, ..OrbitCamera::default() };
            crate::agent_tools::frame_camera(&mut camera, (Vec3::splat(-half), Vec3::splat(half)), 1.15);
            assert!(camera.distance > 200.0 && camera.distance <= MAX_DISTANCE, "{}", camera.distance);
            let before_zoom = camera.distance;
            camera.zoom(0.5);
            assert!(camera.distance > 200.0 && camera.distance < before_zoom, "{} -> {}", before_zoom, camera.distance);

            let view = Vec2::new(600.0, 800.0);
            for corner in 0..8 {
                let s = |b: usize| if corner >> b & 1 == 0 { -half } else { half };
                let p = Vec3::new(s(0), s(1), s(2));
                assert!(camera.world_to_screen(p, view).is_some(), "corner {p} clipped in ortho={orthographic}");
            }
        }

        // Orbit clamps pitch, pan stays perpendicular to view, look_from handles straight down,
        // and non-positive padding cannot collapse the camera into the object.
        let mut cam = OrbitCamera::default();
        cam.orbit(100.0, 10_000.0);
        assert!(cam.pitch.is_finite() && cam.pitch < std::f32::consts::FRAC_PI_2);
        let (d0, fwd0, t0) = (cam.distance, cam.forward(), cam.target);
        cam.pan(40.0, -25.0);
        assert_eq!(cam.distance, d0);
        assert!((cam.target - t0).dot(fwd0).abs() < 1e-4);
        cam.look_from(Vec3::new(0.0, 10.0, 0.0), Vec3::ZERO);
        assert!(cam.eye().is_finite() && cam.right().is_finite() && cam.target.is_finite());
        crate::agent_tools::frame_camera(&mut cam, (Vec3::splat(-1.0), Vec3::splat(1.0)), -5.0);
        assert!(cam.distance > MIN_DISTANCE);
    }

    #[test]
    fn pole_pitch_nan_projection_and_axis_ray_guards() {
        // Exact pole pitch (±π/2) must stay orthonormal and produce a finite view matrix.
        for pitch in [std::f32::consts::FRAC_PI_2, -std::f32::consts::FRAC_PI_2] {
            let cam = OrbitCamera { pitch, ..OrbitCamera::default() };
            assert!(cam.forward().is_finite() && (cam.forward().length() - 1.0).abs() < 1e-5);
            assert!(cam.right().is_finite() && (cam.right().length() - 1.0).abs() < 1e-5);
            assert!(cam.up().is_finite() && (cam.up().length() - 1.0).abs() < 1e-5);
            assert!(cam.view_matrix().is_finite());
            assert!(cam.world_to_screen(cam.target, Vec2::new(800.0, 600.0)).is_some());
        }

        // NaN world positions must be rejected by world_to_screen rather than returning Some(NaN).
        let cam = OrbitCamera::default();
        assert!(cam.world_to_screen(Vec3::NAN, Vec2::new(800.0, 600.0)).is_none());

        // Parallel, grazing, and behind-camera axis rays return None instead of 0.0 or huge jumps.
        let parallel = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::NEG_Z);
        assert!(parallel.try_closest_t_on_axis(Vec3::ZERO, Vec3::Z).is_none());
        let grazing = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.005, 0.0, -1.0));
        assert!(grazing.try_closest_t_on_axis(Vec3::ZERO, Vec3::Z).is_none());
        let behind = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(0.0, 1.0, 1.0));
        assert!(behind.try_closest_t_on_axis(Vec3::ZERO, Vec3::Z).is_none());
        let valid = Ray::new(Vec3::new(0.0, 0.0, 5.0), Vec3::new(1.0, 0.0, -5.0));
        let t = valid.try_closest_t_on_axis(Vec3::ZERO, Vec3::X).unwrap();
        assert!((t - 1.0).abs() < 1e-3, "got {t}");
    }
}
