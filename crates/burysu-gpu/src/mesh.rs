//! Unit meshes for the FR-SCN-1 primitives. Interleaved position+normal
//! (6×f32 per vertex), u32 indices, all fitting in [-1, 1]. Generated once
//! at startup and shared by every object of that kind.

use burysu_core::ObjectKind;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MeshKind {
    Plane,
    Cube,
    Sphere,
    Cylinder,
    Cone,
    Torus,
}

impl MeshKind {
    /// Which mesh represents an object kind in the preview viewport.
    /// Lights and cameras get small stand-in markers; terrain has its own
    /// dedicated pipeline and returns `None`.
    pub fn for_object(kind: &ObjectKind) -> Option<MeshKind> {
        Some(match kind {
            ObjectKind::Terrain { .. } => return None,
            ObjectKind::WaterPlane { .. } | ObjectKind::GroundPlane => MeshKind::Plane,
            ObjectKind::Sphere | ObjectKind::PointLight { .. } => MeshKind::Sphere,
            ObjectKind::Cube => MeshKind::Cube,
            ObjectKind::Cylinder => MeshKind::Cylinder,
            ObjectKind::Cone | ObjectKind::Camera { .. } => MeshKind::Cone,
            ObjectKind::Torus => MeshKind::Torus,
        })
    }

    pub const ALL: [MeshKind; 6] = [
        MeshKind::Plane,
        MeshKind::Cube,
        MeshKind::Sphere,
        MeshKind::Cylinder,
        MeshKind::Cone,
        MeshKind::Torus,
    ];
}

pub struct MeshData {
    /// Interleaved: px py pz nx ny nz.
    pub vertices: Vec<f32>,
    pub indices: Vec<u32>,
}

impl MeshData {
    pub fn generate(kind: MeshKind) -> Self {
        match kind {
            MeshKind::Plane => plane(),
            MeshKind::Cube => cube(),
            MeshKind::Sphere => sphere(24, 16),
            MeshKind::Cylinder => cylinder(24),
            MeshKind::Cone => cone(24),
            MeshKind::Torus => torus(24, 12, 0.35),
        }
    }
}

fn push(v: &mut Vec<f32>, p: [f32; 3], n: [f32; 3]) -> u32 {
    let i = (v.len() / 6) as u32;
    v.extend_from_slice(&p);
    v.extend_from_slice(&n);
    i
}

/// Unit square in XZ at y=0, normal +Y, spanning [-1,1].
fn plane() -> MeshData {
    let mut v = Vec::new();
    let n = [0.0, 1.0, 0.0];
    let a = push(&mut v, [-1.0, 0.0, -1.0], n);
    let b = push(&mut v, [1.0, 0.0, -1.0], n);
    let c = push(&mut v, [1.0, 0.0, 1.0], n);
    let d = push(&mut v, [-1.0, 0.0, 1.0], n);
    MeshData {
        vertices: v,
        indices: vec![a, c, b, a, d, c],
    }
}

fn cube() -> MeshData {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    // (normal, u-axis, v-axis) per face.
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [0.0, 1.0, 0.0], [1.0, 0.0, 0.0]),
    ];
    for (n, u, w) in faces {
        let base = |su: f32, sw: f32| {
            [
                n[0] + su * u[0] + sw * w[0],
                n[1] + su * u[1] + sw * w[1],
                n[2] + su * u[2] + sw * w[2],
            ]
        };
        let a = push(&mut v, base(-1.0, -1.0), n);
        let b = push(&mut v, base(1.0, -1.0), n);
        let c = push(&mut v, base(1.0, 1.0), n);
        let d = push(&mut v, base(-1.0, 1.0), n);
        idx.extend_from_slice(&[a, b, c, a, c, d]);
    }
    MeshData {
        vertices: v,
        indices: idx,
    }
}

fn sphere(segments: u32, rings: u32) -> MeshData {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    for r in 0..=rings {
        let phi = std::f32::consts::PI * r as f32 / rings as f32;
        let (y, rad) = (phi.cos(), phi.sin());
        for s in 0..=segments {
            let theta = std::f32::consts::TAU * s as f32 / segments as f32;
            let p = [rad * theta.cos(), y, rad * theta.sin()];
            push(&mut v, p, p);
        }
    }
    let stride = segments + 1;
    for r in 0..rings {
        for s in 0..segments {
            let a = r * stride + s;
            let b = a + stride;
            idx.extend_from_slice(&[a, a + 1, b, b, a + 1, b + 1]);
        }
    }
    MeshData {
        vertices: v,
        indices: idx,
    }
}

fn cylinder(segments: u32) -> MeshData {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    // Side.
    for s in 0..=segments {
        let theta = std::f32::consts::TAU * s as f32 / segments as f32;
        let (x, z) = (theta.cos(), theta.sin());
        let top = push(&mut v, [x, 1.0, z], [x, 0.0, z]);
        push(&mut v, [x, -1.0, z], [x, 0.0, z]);
        if s < segments {
            idx.extend_from_slice(&[top, top + 2, top + 1, top + 1, top + 2, top + 3]);
        }
    }
    // Caps.
    for (y, n) in [(1.0f32, [0.0, 1.0, 0.0]), (-1.0, [0.0, -1.0, 0.0])] {
        let center = push(&mut v, [0.0, y, 0.0], n);
        let first = center + 1;
        for s in 0..=segments {
            let theta = std::f32::consts::TAU * s as f32 / segments as f32;
            push(&mut v, [theta.cos(), y, theta.sin()], n);
        }
        for s in 0..segments {
            if y > 0.0 {
                idx.extend_from_slice(&[center, first + s + 1, first + s]);
            } else {
                idx.extend_from_slice(&[center, first + s, first + s + 1]);
            }
        }
    }
    MeshData {
        vertices: v,
        indices: idx,
    }
}

fn cone(segments: u32) -> MeshData {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    // Slanted side: apex at +Y, unit base at -Y. Normal tilt = 1/sqrt(2)
    // for a 45° slope at radius 1, height 2 → use normalized (x, 0.5, z).
    for s in 0..=segments {
        let theta = std::f32::consts::TAU * s as f32 / segments as f32;
        let (x, z) = (theta.cos(), theta.sin());
        let len = (x * x + 0.25 + z * z).sqrt();
        let n = [x / len, 0.5 / len, z / len];
        let apex = push(&mut v, [0.0, 1.0, 0.0], n);
        push(&mut v, [x, -1.0, z], n);
        if s < segments {
            idx.extend_from_slice(&[apex, apex + 3, apex + 1]);
        }
    }
    // Base cap.
    let center = push(&mut v, [0.0, -1.0, 0.0], [0.0, -1.0, 0.0]);
    let first = center + 1;
    for s in 0..=segments {
        let theta = std::f32::consts::TAU * s as f32 / segments as f32;
        push(&mut v, [theta.cos(), -1.0, theta.sin()], [0.0, -1.0, 0.0]);
    }
    for s in 0..segments {
        idx.extend_from_slice(&[center, first + s, first + s + 1]);
    }
    MeshData {
        vertices: v,
        indices: idx,
    }
}

fn torus(major_segments: u32, minor_segments: u32, minor_radius: f32) -> MeshData {
    let mut v = Vec::new();
    let mut idx = Vec::new();
    let major_radius = 1.0 - minor_radius;
    for m in 0..=major_segments {
        let a = std::f32::consts::TAU * m as f32 / major_segments as f32;
        let (ca, sa) = (a.cos(), a.sin());
        for n in 0..=minor_segments {
            let b = std::f32::consts::TAU * n as f32 / minor_segments as f32;
            let (cb, sb) = (b.cos(), b.sin());
            let p = [
                (major_radius + minor_radius * cb) * ca,
                minor_radius * sb,
                (major_radius + minor_radius * cb) * sa,
            ];
            push(&mut v, p, [cb * ca, sb, cb * sa]);
        }
    }
    let stride = minor_segments + 1;
    for m in 0..major_segments {
        for n in 0..minor_segments {
            let a = m * stride + n;
            let b = a + stride;
            idx.extend_from_slice(&[a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    MeshData {
        vertices: v,
        indices: idx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meshes_are_well_formed() {
        for kind in MeshKind::ALL {
            let m = MeshData::generate(kind);
            assert_eq!(m.vertices.len() % 6, 0, "{kind:?} interleave");
            assert_eq!(m.indices.len() % 3, 0, "{kind:?} triangles");
            let count = (m.vertices.len() / 6) as u32;
            assert!(count >= 3, "{kind:?}");
            assert!(
                m.indices.iter().all(|i| *i < count),
                "{kind:?} index out of range"
            );
            // Positions bounded, normals ~unit length.
            for vtx in m.vertices.chunks_exact(6) {
                assert!(vtx[..3].iter().all(|c| c.abs() <= 1.0001), "{kind:?} pos");
                let n2 = vtx[3] * vtx[3] + vtx[4] * vtx[4] + vtx[5] * vtx[5];
                assert!((n2 - 1.0).abs() < 0.01, "{kind:?} normal {n2}");
            }
        }
    }
}
