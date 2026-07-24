//! Orbit camera: yaw/pitch/distance around a target point. Driven by
//! pointer-drag and wheel on the web, scriptable from anywhere else.

use glam::{Mat4, Vec3};

#[derive(Clone, Copy, Debug)]
pub struct OrbitCamera {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub target: Vec3,
}

impl Default for OrbitCamera {
    fn default() -> Self {
        Self {
            yaw: 0.0,
            pitch: 0.45,
            dist: 2.3,
            target: Vec3::new(0.0, 0.15, 0.0),
        }
    }
}

impl OrbitCamera {
    pub fn rotate(&mut self, dyaw: f32, dpitch: f32) {
        self.yaw += dyaw;
        // Stay above the horizon and below the zenith.
        self.pitch = (self.pitch + dpitch).clamp(0.02, 1.45);
    }

    pub fn zoom(&mut self, factor: f32) {
        self.dist = (self.dist * factor).clamp(0.4, 12.0);
    }

    pub fn eye(&self) -> Vec3 {
        self.target
            + self.dist
                * Vec3::new(
                    self.yaw.sin() * self.pitch.cos(),
                    self.pitch.sin(),
                    self.yaw.cos() * self.pitch.cos(),
                )
    }

    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let view = Mat4::look_at_rh(self.eye(), self.target, Vec3::Y);
        let proj = Mat4::perspective_rh(50f32.to_radians(), aspect, 0.05, 50.0);
        proj * view
    }

    /// Project a world point to NDC (x, y ∈ [-1, 1] with y up, plus clip
    /// depth). `w <= 0` means the point is behind the camera; the returned
    /// `[x, y, behind]` uses `behind = 1.0` in that case so callers can hide
    /// the handle. Used by the screen-space transform gizmo.
    pub fn project(&self, aspect: f32, point: [f32; 3]) -> [f32; 3] {
        let clip = self.view_proj(aspect) * glam::Vec4::new(point[0], point[1], point[2], 1.0);
        if clip.w <= 1e-4 {
            return [0.0, 0.0, 1.0];
        }
        [clip.x / clip.w, clip.y / clip.w, 0.0]
    }

    /// World-space picking ray through NDC coordinates (x, y ∈ [-1, 1],
    /// y up). Origin is the eye; direction spans near→far plane
    /// (unnormalized, as `pick_scene` expects).
    pub fn screen_ray(&self, aspect: f32, ndc_x: f32, ndc_y: f32) -> ([f32; 3], [f32; 3]) {
        let inv = self.view_proj(aspect).inverse();
        let near = inv.project_point3(glam::Vec3::new(ndc_x, ndc_y, 0.0));
        let far = inv.project_point3(glam::Vec3::new(ndc_x, ndc_y, 1.0));
        (near.to_array(), (far - near).to_array())
    }
}
