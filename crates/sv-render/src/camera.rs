//! Orbit camera around a target point.

use glam::{DMat4, DVec3, DVec4};

#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub target: DVec3,
    /// Rotation about the world up axis (radians).
    pub yaw: f64,
    /// Elevation (radians), clamped to avoid the poles.
    pub pitch: f64,
    pub distance: f64,
    pub fov_y: f64,
    /// World up axis (z for CAD parts).
    pub up: DVec3,
}

impl Camera {
    /// Isometric-style view that fits a sphere of `radius` around `center`.
    pub fn fit(center: [f64; 3], radius: f64) -> Camera {
        let fov_y = 30f64.to_radians();
        Camera {
            target: DVec3::from(center),
            yaw: (-135f64).to_radians(),
            pitch: 30f64.to_radians(),
            distance: 1.15 * radius / (0.5 * fov_y).sin(),
            fov_y,
            up: DVec3::Z,
        }
    }

    pub fn eye(&self) -> DVec3 {
        let dir = DVec3::new(self.pitch.cos() * self.yaw.cos(), self.pitch.cos() * self.yaw.sin(), self.pitch.sin());
        self.target + self.distance * dir
    }

    pub fn view(&self) -> DMat4 {
        look_at_rh(self.eye(), self.target, self.up)
    }

    /// Projection with a depth range that encloses a sphere of `radius` around the target.
    pub fn proj(&self, aspect: f64, radius: f64) -> DMat4 {
        let near = (self.distance - 2.0 * radius).max(self.distance * 1e-3);
        let far = self.distance + 2.0 * radius;
        perspective_rh(self.fov_y, aspect.max(1e-6), near, far)
    }

    pub fn orbit(&mut self, dx: f64, dy: f64) {
        self.yaw -= dx;
        self.pitch = (self.pitch + dy).clamp(-1.55, 1.55);
    }

    /// Pan in screen space; `dx`, `dy` are fractions of the viewport height.
    pub fn pan(&mut self, dx: f64, dy: f64) {
        let view = self.view();
        let right = DVec3::new(view.x_axis.x, view.y_axis.x, view.z_axis.x);
        let up = DVec3::new(view.x_axis.y, view.y_axis.y, view.z_axis.y);
        let scale = 2.0 * self.distance * (0.5 * self.fov_y).tan();
        self.target += scale * (-dx * right + dy * up);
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
