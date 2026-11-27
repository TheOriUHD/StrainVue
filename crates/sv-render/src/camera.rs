//! Orbit camera around a target point, stored as a quaternion so it can turn
//! through any angle (no pole clamp).

use glam::{DMat3, DMat4, DQuat, DVec3, DVec4};

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub target: DVec3,
    /// Camera-to-world rotation: local −Z looks at the target, local +Y is screen up.
    pub rotation: DQuat,
    pub distance: f64,
    pub fov_y: f64,
    /// Orthographic (parallel) projection instead of perspective. The visible height is
    /// what the perspective view shows at the target, so switching keeps the framing.
    pub ortho: bool,
}

/// Rotation for a camera at `yaw` (about world Z) and `pitch` (elevation), in radians.
fn yaw_pitch(yaw: f64, pitch: f64) -> DQuat {
    let back = DVec3::new(pitch.cos() * yaw.cos(), pitch.cos() * yaw.sin(), pitch.sin());
    let right = DVec3::new(-yaw.sin(), yaw.cos(), 0.0);
    let up = back.cross(right);
    DQuat::from_mat3(&DMat3::from_cols(right, up, back)).normalize()
}

impl Camera {
    /// Isometric-style view that fits a sphere of `radius` around `center`.
    pub fn fit(center: [f64; 3], radius: f64) -> Camera {
        let fov_y = 30f64.to_radians();
        Camera {
            target: DVec3::from(center),
            rotation: yaw_pitch((-135f64).to_radians(), 35.264f64.to_radians()),
            distance: 1.15 * radius / (0.5 * fov_y).sin(),
            fov_y,
            ortho: false,
        }
    }

    /// Point the camera from direction (`yaw_deg` about world Z, `pitch_deg` elevation).
    pub fn set_view(&mut self, yaw_deg: f64, pitch_deg: f64) {
        self.rotation = yaw_pitch(yaw_deg.to_radians(), pitch_deg.to_radians());
    }

    pub fn right(&self) -> DVec3 {
        self.rotation * DVec3::X
    }

    pub fn up(&self) -> DVec3 {
        self.rotation * DVec3::Y
    }

    /// Unit vector from the target towards the eye.
    pub fn back(&self) -> DVec3 {
        self.rotation * DVec3::Z
    }

    pub fn eye(&self) -> DVec3 {
        self.target + self.distance * self.back()
    }

    pub fn view(&self) -> DMat4 {
        look_at_rh(self.eye(), self.target, self.up())
    }

    /// Projection with a depth range that encloses a sphere of `radius` around the target.
    pub fn proj(&self, aspect: f64, radius: f64) -> DMat4 {
        let far = self.distance + 2.0 * radius;
        if self.ortho {
            let half_h = self.distance * (0.5 * self.fov_y).tan();
            return orthographic_rh(half_h * aspect.max(1e-6), half_h, self.distance - 2.0 * radius, far);
        }
        let near = (self.distance - 2.0 * radius).max(self.distance * 1e-3);
        perspective_rh(self.fov_y, aspect.max(1e-6), near, far)
    }

    /// Orbit by screen-space angles (radians). Horizontal motion turns about world Z
    /// (no roll drift); vertical motion tilts about the screen's horizontal axis with
    /// no limit, so the view can go over the top and underneath.
    pub fn orbit(&mut self, dx: f64, dy: f64) {
        // When upside down, turn the other way so the model follows the cursor.
        let sign = if self.up().z < 0.0 { -1.0 } else { 1.0 };
        let turn = DQuat::from_axis_angle(DVec3::Z, -sign * dx);
        let tilt = DQuat::from_axis_angle(self.right(), -dy);
        self.rotation = (turn * tilt * self.rotation).normalize();
    }

    /// Pan in screen space; `dx`, `dy` are fractions of the viewport height.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        let scale = 2.0 * self.distance * (0.5 * self.fov_y).tan();
        self.target += scale * (-dx * self.right() + dy * self.up());
    }

    pub fn zoom(&mut self, factor: f64) {
        self.distance = (self.distance * factor).max(1e-9);
    }

    /// World-space ray through normalised device coordinates (x, y in [-1, 1]).
    pub fn ray(&self, ndc: [f64; 2], aspect: f64, radius: f64) -> ([f64; 3], [f64; 3]) {
        let inv = (self.proj(aspect, radius) * self.view()).inverse();
        let p0 = inv * DVec4::new(ndc[0], ndc[1], 0.0, 1.0);
        let p1 = inv * DVec4::new(ndc[0], ndc[1], 1.0, 1.0);
        let (a, b) = (p0.truncate() / p0.w, p1.truncate() / p1.w);
        let d = (b - a).normalize();
        (a.to_array(), d.to_array())
    }
}

/// Right-handed view matrix looking from `eye` at `target`.
pub fn look_at_rh(eye: DVec3, target: DVec3, up: DVec3) -> DMat4 {
    let f = (target - eye).normalize();
    let s = f.cross(up).normalize();
    let u = s.cross(f);
    DMat4::from_cols(
        DVec4::new(s.x, u.x, -f.x, 0.0),
        DVec4::new(s.y, u.y, -f.y, 0.0),
        DVec4::new(s.z, u.z, -f.z, 0.0),
        DVec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
    )
}

/// Right-handed orthographic projection with depth in [0, 1] (wgpu convention), for a
/// view volume `±half_w × ±half_h` from `near` to `far` in front of the eye.
pub fn orthographic_rh(half_w: f64, half_h: f64, near: f64, far: f64) -> DMat4 {
    let r = 1.0 / (near - far);
    DMat4::from_cols(
        DVec4::new(1.0 / half_w, 0.0, 0.0, 0.0),
        DVec4::new(0.0, 1.0 / half_h, 0.0, 0.0),
        DVec4::new(0.0, 0.0, r, 0.0),
        DVec4::new(0.0, 0.0, near * r, 1.0),
    )
}

/// Right-handed perspective projection with depth in [0, 1] (wgpu convention).
pub fn perspective_rh(fov_y: f64, aspect: f64, near: f64, far: f64) -> DMat4 {
    let f = 1.0 / (0.5 * fov_y).tan();
    let r = far / (near - far);
    DMat4::from_cols(
        DVec4::new(f / aspect, 0.0, 0.0, 0.0),
        DVec4::new(0.0, f, 0.0, 0.0),
        DVec4::new(0.0, 0.0, r, -1.0),
        DVec4::new(0.0, 0.0, r * near, 0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orbit_has_no_pole_limit() {
        let mut cam = Camera::fit([0.0; 3], 1.0);
        // Tilt 200° upward in small steps: the eye must pass over the top and come down the far side.
        for _ in 0..200 {
            cam.orbit(0.0, -1f64.to_radians());
        }
        assert!(cam.up().z < 0.0, "camera should be upside down after going over the top");
        let v = cam.view();
        assert!(v.is_finite());
        // A full 360° turn returns to the start.
        let start = Camera::fit([0.0; 3], 1.0);
        let mut c = start;
        for _ in 0..360 {
            c.orbit(1f64.to_radians(), 0.0);
        }
        assert!((c.eye() - start.eye()).length() < 1e-9);
    }

    #[test]
    fn orthographic_rays_are_parallel_and_hit_the_target() {
        let mut cam = Camera::fit([1.0, 2.0, 3.0], 5.0);
        cam.ortho = true;
        let (o, d) = cam.ray([0.0, 0.0], 1.5, 5.0);
        let (o2, d2) = cam.ray([0.5, -0.5], 1.5, 5.0);
        assert!((DVec3::from(d) - DVec3::from(d2)).length() < 1e-9, "parallel rays");
        assert!((DVec3::from(d) + cam.back()).length() < 1e-9);
        let to_target = DVec3::new(1.0, 2.0, 3.0) - DVec3::from(o);
        assert!(to_target.cross(DVec3::from(d)).length() < 1e-6);
        assert!((DVec3::from(o2) - DVec3::from(o)).length() > 1.0);
        let clip = cam.proj(1.5, 5.0) * cam.view() * DVec4::new(1.0, 2.0, 3.0, 1.0);
        assert!((0.0..1.0).contains(&(clip.z / clip.w)));
    }

    #[test]
    fn target_projects_to_centre_and_ray_hits_it() {
        let cam = Camera::fit([1.0, 2.0, 3.0], 5.0);
        let clip = cam.proj(1.5, 5.0) * cam.view() * DVec4::new(1.0, 2.0, 3.0, 1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(ndc.x.abs() < 1e-12 && ndc.y.abs() < 1e-12 && (0.0..1.0).contains(&ndc.z));
        let (o, d) = cam.ray([0.0, 0.0], 1.5, 5.0);
        let to_target = (DVec3::new(1.0, 2.0, 3.0) - DVec3::from(o)).normalize();
        assert!((to_target.dot(DVec3::from(d)) - 1.0).abs() < 1e-9);
    }
}
