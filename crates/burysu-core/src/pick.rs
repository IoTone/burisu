//! Picking: analytic ray intersection against the scene (FSD §6.2 —
//! "primitives by analytic intersection; no general BVH needed at v1.0
//! object counts"). Pure f32 math, no dependencies, testable natively.
//!
//! Convention: rays are cast in world space with an *unnormalized* direction;
//! every reported `t` is the parameter along that original ray, so hits from
//! differently-transformed objects compare directly.

use serde::{Deserialize, Serialize};

use crate::scene::{ObjectId, ObjectKind, Scene};
use crate::terrain::Heightmap;

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Ray {
    pub origin: [f32; 3],
    pub dir: [f32; 3],
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct PickHit {
    pub id: ObjectId,
    pub t: f32,
    pub point: [f32; 3],
}

/// CPU-side heightfield for terrain picking. The renderer keeps heights on
/// the GPU; clients that want terrain picks maintain this mirror (cheap —
/// it only changes when the terrain source changes).
pub struct TerrainPick<'a> {
    pub heights: &'a Heightmap,
    pub height_scale: f32,
}

// ---- minimal vec3 helpers ----
fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn at(ray: &Ray, t: f32) -> [f32; 3] {
    add(ray.origin, scale(ray.dir, t))
}

/// Column-major 3×3 rotation matrix matching the renderer's
/// `Quat::from_euler(EulerRot::XYZ, x, y, z)` (verified by a cross-crate
/// test in burysu-gpu). Public only for that test.
#[doc(hidden)]
pub fn rotation_matrix(e: [f32; 3]) -> [[f32; 3]; 3] {
    rotation(e)
}

fn rotation(e: [f32; 3]) -> [[f32; 3]; 3] {
    let (sx, cx) = e[0].sin_cos();
    let (sy, cy) = e[1].sin_cos();
    let (sz, cz) = e[2].sin_cos();
    // R = Rx * Ry * Rz, columns.
    [
        [cy * cz, cx * sz + sx * sy * cz, sx * sz - cx * sy * cz],
        [-cy * sz, cx * cz - sx * sy * sz, sx * cz + cx * sy * sz],
        [sy, -sx * cy, cx * cy],
    ]
}

fn mat_transpose_mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    // R is orthonormal ⇒ R⁻¹ = Rᵀ. Columns dotted with v.
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Pick the nearest visible object along `ray`. Hidden objects are skipped;
/// locked objects still pick (selection is allowed, editing is refused by
/// the command layer). `terrain` supplies heights for the first visible
/// terrain; without it, terrain is unpickable.
pub fn pick_scene(scene: &Scene, ray: &Ray, terrain: Option<&TerrainPick>) -> Option<PickHit> {
    // Water levels anchor to the first visible terrain's height scale.
    let terrain_hs = scene
        .objects
        .iter()
        .find_map(|o| match (&o.kind, o.hidden) {
            (ObjectKind::Terrain { height_scale, .. }, false) => Some(*height_scale),
            _ => None,
        })
        .unwrap_or(crate::scene::DEFAULT_TERRAIN_HEIGHT_SCALE);
    let mut best: Option<PickHit> = None;
    let mut terrain_used = false;
    for obj in scene.objects.iter().filter(|o| !o.hidden) {
        // Water is scenery, not an object you handle. It is a sheet carried
        // out past the horizon with exactly one control — its level, which
        // lives in the Land section next to the ground it floods. Selecting it
        // offers a gizmo that would drag a horizon-wide plane sideways, and a
        // highlight over the whole lower half of the picture; neither is a
        // thing anyone wants, and both fire on a click aimed at the terrain
        // beneath, which is the object that *was* wanted.
        if matches!(obj.kind, ObjectKind::WaterPlane { .. }) {
            continue;
        }
        let t = match &obj.kind {
            ObjectKind::Terrain { height_scale, .. } => {
                if terrain_used {
                    continue;
                }
                terrain_used = true;
                let Some(tp) = terrain else { continue };
                intersect_terrain(ray, tp.heights, *height_scale)
            }
            kind => {
                // Local ray: undo translation+placement offset, rotation,
                // then per-axis scale. `t` is preserved (dir not renormalized).
                let (base_scale, extra_translation) = kind.placement(terrain_hs);
                let tr = &obj.transform;
                let total_translation = add(tr.translation, extra_translation);
                let rot = rotation(tr.rotation);
                let inv_scale = [
                    1.0 / (tr.scale[0] * base_scale[0]),
                    1.0 / (tr.scale[1] * base_scale[1]),
                    1.0 / (tr.scale[2] * base_scale[2]),
                ];
                let mul = |v: [f32; 3]| {
                    let r = mat_transpose_mul(&rot, v);
                    [
                        r[0] * inv_scale[0],
                        r[1] * inv_scale[1],
                        r[2] * inv_scale[2],
                    ]
                };
                let local = Ray {
                    origin: mul(sub(ray.origin, total_translation)),
                    dir: mul(ray.dir),
                };
                match kind {
                    ObjectKind::WaterPlane { .. } | ObjectKind::GroundPlane => {
                        intersect_unit_quad(&local)
                    }
                    ObjectKind::Cube => intersect_unit_box(&local),
                    ObjectKind::Sphere | ObjectKind::PointLight { .. } => {
                        intersect_unit_sphere(&local)
                    }
                    ObjectKind::Cylinder => intersect_unit_cylinder(&local),
                    ObjectKind::Cone | ObjectKind::Camera { .. } => intersect_unit_cone(&local),
                    // Torus picks against its bounding ellipsoid (ry = minor
                    // radius) — a click-target approximation, not a quartic.
                    ObjectKind::Torus => intersect_ellipsoid(&local, 0.35),
                    ObjectKind::Terrain { .. } => unreachable!(),
                }
            }
        };
        if let Some(t) = t {
            if t >= 0.0 && best.as_ref().map(|b| t < b.t).unwrap_or(true) {
                best = Some(PickHit {
                    id: obj.id,
                    t,
                    point: at(ray, t),
                });
            }
        }
    }
    best
}

fn intersect_unit_sphere(r: &Ray) -> Option<f32> {
    intersect_ellipsoid(r, 1.0)
}

/// Ellipsoid: unit radius in x/z, `ry` in y.
fn intersect_ellipsoid(r: &Ray, ry: f32) -> Option<f32> {
    let o = [r.origin[0], r.origin[1] / ry, r.origin[2]];
    let d = [r.dir[0], r.dir[1] / ry, r.dir[2]];
    let a = d[0] * d[0] + d[1] * d[1] + d[2] * d[2];
    let b = 2.0 * (o[0] * d[0] + o[1] * d[1] + o[2] * d[2]);
    let c = o[0] * o[0] + o[1] * o[1] + o[2] * o[2] - 1.0;
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 || a == 0.0 {
        return None;
    }
    let sq = disc.sqrt();
    let t0 = (-b - sq) / (2.0 * a);
    let t1 = (-b + sq) / (2.0 * a);
    first_nonnegative(t0, t1)
}

fn intersect_unit_box(r: &Ray) -> Option<f32> {
    let mut t_min = f32::NEG_INFINITY;
    let mut t_max = f32::INFINITY;
    for axis in 0..3 {
        if r.dir[axis].abs() < 1e-12 {
            if r.origin[axis].abs() > 1.0 {
                return None;
            }
            continue;
        }
        let inv = 1.0 / r.dir[axis];
        let (a, b) = ((-1.0 - r.origin[axis]) * inv, (1.0 - r.origin[axis]) * inv);
        t_min = t_min.max(a.min(b));
        t_max = t_max.min(a.max(b));
    }
    (t_min <= t_max).then_some(())?;
    first_nonnegative(t_min, t_max)
}

/// Quad at y = 0, |x| ≤ 1, |z| ≤ 1.
fn intersect_unit_quad(r: &Ray) -> Option<f32> {
    if r.dir[1].abs() < 1e-12 {
        return None;
    }
    let t = -r.origin[1] / r.dir[1];
    if t < 0.0 {
        return None;
    }
    let p = at(r, t);
    (p[0].abs() <= 1.0 && p[2].abs() <= 1.0).then_some(t)
}

/// Cylinder: radius 1, y ∈ [-1, 1], with caps.
fn intersect_unit_cylinder(r: &Ray) -> Option<f32> {
    let mut best: Option<f32> = None;
    let mut consider = |t: f32| {
        if t >= 0.0 && best.map(|b| t < b).unwrap_or(true) {
            best = Some(t);
        }
    };
    // Side.
    let a = r.dir[0] * r.dir[0] + r.dir[2] * r.dir[2];
    if a > 1e-12 {
        let b = 2.0 * (r.origin[0] * r.dir[0] + r.origin[2] * r.dir[2]);
        let c = r.origin[0] * r.origin[0] + r.origin[2] * r.origin[2] - 1.0;
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            for t in [
                (-b - disc.sqrt()) / (2.0 * a),
                (-b + disc.sqrt()) / (2.0 * a),
            ] {
                if at(r, t)[1].abs() <= 1.0 {
                    consider(t);
                }
            }
        }
    }
    // Caps.
    if r.dir[1].abs() > 1e-12 {
        for y in [1.0f32, -1.0] {
            let t = (y - r.origin[1]) / r.dir[1];
            let p = at(r, t);
            if p[0] * p[0] + p[2] * p[2] <= 1.0 {
                consider(t);
            }
        }
    }
    best
}

/// Cone: apex (0, 1, 0), unit-radius base at y = -1, with base cap.
/// Radius grows linearly: radius(y) = (1 - y) / 2.
fn intersect_unit_cone(r: &Ray) -> Option<f32> {
    let mut best: Option<f32> = None;
    let mut consider = |t: f32| {
        if t >= 0.0 && best.map(|b| t < b).unwrap_or(true) {
            best = Some(t);
        }
    };
    // Side: x² + z² = ((1 - y)/2)².
    let (ox, oy, oz) = (r.origin[0], r.origin[1], r.origin[2]);
    let (dx, dy, dz) = (r.dir[0], r.dir[1], r.dir[2]);
    let k = 0.5f32;
    let f = k * (1.0 - oy);
    let g = -k * dy;
    let a = dx * dx + dz * dz - g * g;
    let b = 2.0 * (ox * dx + oz * dz - f * g);
    let c = ox * ox + oz * oz - f * f;
    if a.abs() > 1e-12 {
        let disc = b * b - 4.0 * a * c;
        if disc >= 0.0 {
            for t in [
                (-b - disc.sqrt()) / (2.0 * a),
                (-b + disc.sqrt()) / (2.0 * a),
            ] {
                let y = oy + t * dy;
                if (-1.0..=1.0).contains(&y) {
                    consider(t);
                }
            }
        }
    }
    // Base cap.
    if dy.abs() > 1e-12 {
        let t = (-1.0 - oy) / dy;
        let p = at(r, t);
        if p[0] * p[0] + p[2] * p[2] <= 1.0 {
            consider(t);
        }
    }
    best
}

/// Heightfield march over the terrain footprint (x, z ∈ [-1, 1], heights in
/// [0, height_scale]): clip to the AABB, fixed steps, then bisection refine.
fn intersect_terrain(ray: &Ray, heights: &Heightmap, height_scale: f32) -> Option<f32> {
    // Clip to AABB.
    let mut t0 = 0.0f32;
    let mut t1 = f32::INFINITY;
    let bounds = [(-1.0, 1.0), (0.0 - 1e-3, height_scale + 1e-3), (-1.0, 1.0)];
    for (axis, &(lo, hi)) in bounds.iter().enumerate() {
        if ray.dir[axis].abs() < 1e-12 {
            if ray.origin[axis] < lo || ray.origin[axis] > hi {
                return None;
            }
            continue;
        }
        let inv = 1.0 / ray.dir[axis];
        let (a, b) = ((lo - ray.origin[axis]) * inv, (hi - ray.origin[axis]) * inv);
        t0 = t0.max(a.min(b));
        t1 = t1.min(a.max(b));
    }
    if t0 > t1 {
        return None;
    }

    let sample = |x: f32, z: f32| -> f32 {
        // Bilinear sample; x,z ∈ [-1,1] → grid.
        let n = heights.size as f32 - 1.0;
        let u = ((x + 1.0) * 0.5 * n).clamp(0.0, n);
        let v = ((z + 1.0) * 0.5 * n).clamp(0.0, n);
        let (u0, v0) = (u.floor() as u32, v.floor() as u32);
        let (u1, v1) = (
            (u0 + 1).min(heights.size - 1),
            (v0 + 1).min(heights.size - 1),
        );
        let (fu, fv) = (u - u0 as f32, v - v0 as f32);
        let h00 = heights.get(u0, v0);
        let h10 = heights.get(u1, v0);
        let h01 = heights.get(u0, v1);
        let h11 = heights.get(u1, v1);
        let a = h00 + (h10 - h00) * fu;
        let b = h01 + (h11 - h01) * fu;
        (a + (b - a) * fv) * height_scale
    };
    let above = |t: f32| -> bool {
        let p = at(ray, t);
        p[1] > sample(p[0], p[2])
    };

    const STEPS: u32 = 192;
    if !above(t0) {
        return Some(t0); // started inside the ground
    }
    let dt = (t1 - t0) / STEPS as f32;
    let mut prev = t0;
    for i in 1..=STEPS {
        let t = t0 + dt * i as f32;
        if !above(t) {
            // Bisection refine between prev (above) and t (below).
            let (mut lo, mut hi) = (prev, t);
            for _ in 0..8 {
                let mid = 0.5 * (lo + hi);
                if above(mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            return Some(0.5 * (lo + hi));
        }
        prev = t;
    }
    None
}

fn first_nonnegative(t0: f32, t1: f32) -> Option<f32> {
    let (lo, hi) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
    if lo >= 0.0 {
        Some(lo)
    } else if hi >= 0.0 {
        Some(hi)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, Document};
    use crate::scene::Transform;
    use crate::terrain::NoiseParams;

    fn ray(origin: [f32; 3], dir: [f32; 3]) -> Ray {
        Ray { origin, dir }
    }

    fn add_obj(doc: &mut Document, kind: ObjectKind, translation: [f32; 3]) -> ObjectId {
        let ev = doc
            .dispatch(Command::AddObject {
                name: "o".into(),
                kind,
                transform: Transform {
                    translation,
                    ..Transform::default()
                },
            })
            .unwrap();
        match ev[0] {
            crate::command::Event::ObjectAdded { id } => id,
            _ => unreachable!(),
        }
    }

    #[test]
    fn picks_nearest_of_two_spheres() {
        let mut doc = Document::default();
        let near = add_obj(&mut doc, ObjectKind::Sphere, [0.0, 0.0, 1.0]);
        let _far = add_obj(&mut doc, ObjectKind::Sphere, [0.0, 0.0, 3.0]);
        let hit = pick_scene(&doc.scene, &ray([0.0, 0.0, -2.0], [0.0, 0.0, 1.0]), None).unwrap();
        assert_eq!(hit.id, near);
        // Sphere placement scale is 0.25 → surface at z = 0.75.
        assert!((hit.t - 2.75).abs() < 1e-3, "t = {}", hit.t);
    }

    #[test]
    fn hidden_objects_are_unpickable() {
        let mut doc = Document::default();
        let id = add_obj(&mut doc, ObjectKind::Sphere, [0.0, 0.0, 0.0]);
        doc.dispatch(Command::SetHidden { id, hidden: true })
            .unwrap();
        assert!(pick_scene(&doc.scene, &ray([0.0, 0.0, -2.0], [0.0, 0.0, 1.0]), None).is_none());
    }

    #[test]
    fn scaled_and_rotated_cube_picks_at_surface() {
        let mut doc = Document::default();
        let id = add_obj(&mut doc, ObjectKind::Cube, [0.0, 0.0, 0.0]);
        // Double size + 45° yaw: corner toward the ray.
        doc.dispatch(Command::SetTransform {
            id,
            transform: Transform {
                scale: [2.0, 2.0, 2.0],
                rotation: [0.0, std::f32::consts::FRAC_PI_4, 0.0],
                ..Transform::default()
            },
        })
        .unwrap();
        // Cube base scale 0.22 × 2 = 0.44; rotated 45°, the corner reaches
        // 0.44·√2 ≈ 0.622 along z.
        let hit = pick_scene(&doc.scene, &ray([0.0, 0.0, -2.0], [0.0, 0.0, 1.0]), None).unwrap();
        assert_eq!(hit.id, id);
        assert!((hit.t - (2.0 - 0.622)).abs() < 2e-2, "t = {}", hit.t);
        // A ray outside the rotated silhouette (corner reach ≈ 0.622).
        assert!(pick_scene(&doc.scene, &ray([0.7, 0.0, -2.0], [0.0, 0.0, 1.0]), None).is_none());
    }

    /// Water is scenery, not an object you handle. A click aimed at the sea
    /// is a click aimed at whatever is under it — or at nothing.
    ///
    /// It has one control, its level, and that control lives in the Land
    /// section beside the ground it floods. Selecting the sheet would offer a
    /// gizmo that drags a horizon-wide plane sideways and a highlight across
    /// the lower half of the picture, and it would do both on a click meant
    /// for the terrain beneath.
    #[test]
    fn water_is_never_selectable() {
        let mut doc = Document::default();
        add_obj(&mut doc, ObjectKind::WaterPlane { level: 0.5 }, [0.0; 3]);
        assert!(
            pick_scene(&doc.scene, &ray([0.0, 2.0, 0.0], [0.0, -1.0, 0.0]), None).is_none(),
            "a ray straight down onto the sea selected it"
        );

        // …and it does not shadow what is under it: a cube at the same spot is
        // still the thing the click finds.
        let cube = add_obj(&mut doc, ObjectKind::Cube, [0.0, 0.0, 0.0]);
        let hit = pick_scene(&doc.scene, &ray([0.0, 2.0, 0.0], [0.0, -1.0, 0.0]), None)
            .expect("the cube under the water should still pick");
        assert_eq!(hit.id, cube);
    }

    #[test]
    fn cylinder_cone_torus_pickable() {
        for kind in [ObjectKind::Cylinder, ObjectKind::Cone, ObjectKind::Torus] {
            let mut doc = Document::default();
            let id = add_obj(&mut doc, kind.clone(), [0.0, 0.0, 0.0]);
            let hit = pick_scene(&doc.scene, &ray([0.0, 0.0, -2.0], [0.0, 0.0, 1.0]), None)
                .unwrap_or_else(|| panic!("{kind:?} not hit"));
            assert_eq!(hit.id, id, "{kind:?}");
        }
    }

    #[test]
    fn terrain_march_hits_flat_heightfield() {
        let mut doc = Document::default();
        let id = add_obj(
            &mut doc,
            ObjectKind::Terrain {
                source: crate::scene::TerrainSource::Procedural(NoiseParams::default()),
                size: 64,
                height_scale: 0.6,
                material: String::new(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
            [0.0; 3],
        );
        // Constant height 0.5 → surface plane at y = 0.3.
        let flat = Heightmap {
            size: 64,
            data: vec![0.5; 64 * 64],
        };
        let tp = TerrainPick {
            heights: &flat,
            height_scale: 0.6,
        };
        let hit = pick_scene(
            &doc.scene,
            &ray([0.1, 2.0, 0.1], [0.0, -1.0, 0.0]),
            Some(&tp),
        )
        .unwrap();
        assert_eq!(hit.id, id);
        assert!((hit.point[1] - 0.3).abs() < 5e-3, "{:?}", hit.point);
        // A ray outside the footprint misses.
        assert!(pick_scene(
            &doc.scene,
            &ray([5.0, 2.0, 0.0], [0.0, -1.0, 0.0]),
            Some(&tp)
        )
        .is_none());
    }
}
