//! Pins the euler convention: burysu-core's picking rotation must match the
//! renderer's `Quat::from_euler(EulerRot::XYZ, ...)` exactly, or clicks
//! drift off rotated objects.

use glam::{EulerRot, Mat3, Quat, Vec3};

#[test]
fn core_rotation_matches_glam_euler_xyz() {
    for e in [
        [0.3f32, 0.0, 0.0],
        [0.0, 0.7, 0.0],
        [0.0, 0.0, 1.1],
        [0.4, -0.8, 1.9],
        [-2.0, 0.5, 0.25],
    ] {
        let core = burysu_core::pick::rotation_matrix(e);
        let glam_m = Mat3::from_quat(Quat::from_euler(EulerRot::XYZ, e[0], e[1], e[2]));
        for (col, core_col) in core.iter().enumerate() {
            let g = glam_m.col(col);
            let c = Vec3::from(*core_col);
            assert!(
                (g - c).length() < 1e-5,
                "euler {e:?} col {col}: glam {g:?} vs core {c:?}"
            );
        }
    }
}
