//! Orbit camera: yaw/pitch/distance around a target point. Driven by
//! pointer-drag and wheel on the web, scriptable from anywhere else.

use glam::{Mat4, Vec3};

/// The depth range every pass is projected into.
///
/// **The far plane is nearly free and the near plane is not.** Depth resolution
/// is dominated by the near plane: measured at 24 bits, moving the far plane
/// from 50 to 4000 changes the world-space size of one depth step by a tenth of
/// a percent at every distance — 4.77e-6 world units at the terrain instead of
/// 4.76e-6. So the far plane is set by what has to be *in* the scene rather
/// than by what precision can afford, and what has to be in the scene is the
/// sea: `scene::SEA_REACH` puts its far corner 2828 units out.
const NEAR: f32 = 0.05;
const FAR: f32 = 4000.0;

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

    /// Point the camera *from* somewhere *at* something.
    ///
    /// An orbit camera is a target, a distance and two angles, and a flyby
    /// path is a pair of points — so this is the conversion, and it is exact:
    /// `eye()` reproduces the position it was given. Keeping one camera type
    /// means the flyby leaves the user's camera in a sensible place when it
    /// ends, instead of snapping back to wherever they were before.
    pub fn look_from(&mut self, eye: [f32; 3], target: [f32; 3]) {
        let eye = Vec3::from(eye);
        self.target = Vec3::from(target);
        let d = eye - self.target;
        self.dist = d.length().max(1e-4);
        let flat = (d.x * d.x + d.z * d.z).sqrt();
        self.pitch = (d.y / self.dist).clamp(-1.0, 1.0).asin();
        // atan2(x, z), not (z, x): `eye()` builds the offset as
        // (sin(yaw)·cos(pitch), sin(pitch), cos(yaw)·cos(pitch)).
        self.yaw = if flat > 1e-6 {
            d.x.atan2(d.z)
        } else {
            self.yaw
        };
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
        let proj = Mat4::perspective_rh(50f32.to_radians(), aspect, NEAR, FAR);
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

#[cfg(test)]
mod tests {
    use super::*;

    /// `look_from` and `eye` have to be exact inverses, or a flyby's camera
    /// arrives somewhere other than where the path said.
    #[test]
    fn look_from_round_trips_through_eye() {
        let mut c = OrbitCamera::default();
        for eye in [
            [1.0f32, 0.8, 2.0],
            [-2.2, 1.4, 0.3],
            [0.0, 3.0, 0.001],
            [-0.5, 0.05, -1.7],
        ] {
            let target = [0.1, 0.25, -0.2];
            c.look_from(eye, target);
            let got = c.eye();
            for axis in 0..3 {
                assert!(
                    (got[axis] - eye[axis]).abs() < 1e-4,
                    "{eye:?} came back as {got:?}"
                );
            }
        }
    }
}
