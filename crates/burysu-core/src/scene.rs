//! The scene model: the complete user document (FSD §2 "Scene").
//! Plain data, serde-serializable, no GPU types — the renderer mirrors this,
//! never owns it (FSD §3.3 ownership boundary).

use serde::{Deserialize, Serialize};

use crate::erosion::ErosionFilter;
use crate::strata::Strata;
use crate::terrain::NoiseParams;

/// Stable per-document object identity. Never reused within a document —
/// `Scene::next_id` only grows, which keeps command replay deterministic.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ObjectId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Transform {
    pub translation: [f32; 3],
    /// Euler XYZ, radians.
    pub rotation: [f32; 3],
    pub scale: [f32; 3],
}

impl Default for Transform {
    fn default() -> Self {
        Self {
            translation: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
        }
    }
}

/// Where a terrain's heights come from. Procedural terrains re-generate from
/// params (tiny to store); imported/edited ones embed a 16-bit grayscale PNG
/// (FR-DOC-1).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum TerrainSource {
    Procedural(NoiseParams),
    /// Base64-encoded 16-bit grayscale PNG (see `Heightmap::to_png16`).
    ImportedPng {
        base64: String,
    },
}

/// FR-SCN-1 object types. The sun is deliberately absent: exactly one exists
/// and it is owned by [`Sky`].
///
/// `Terrain` is an order of magnitude larger than the other variants and grew
/// again when the erosion filter gained its three altitude bands, so the enum
/// is as big as that variant. Boxing it would put a pointer chase in front of
/// fields the renderer reads on every scene sync, change the shape of ~25
/// construction sites, and save nothing worth having: a scene holds one
/// terrain and the rest of the vector is primitives, so the waste is a few
/// hundred bytes for a hundred objects. Serde is also transparent to `Box`,
/// which means the lint's suggested fix reads as a document-format change in
/// the diff while not being one — worse to review than to skip.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum ObjectKind {
    Terrain {
        source: TerrainSource,
        /// Heightmap resolution (power of two, ≤2048 — Pi compat limit).
        size: u32,
        height_scale: f32,
        /// Material preset name (see `material::MATERIAL_PRESETS`); the
        /// serde default keeps pre-material `.burysu` files loading.
        #[serde(default)]
        material: String,
        /// Sedimentary bedding (`strata::Strata`), applied to the generated
        /// heights *before* the erosion filter, so gullies cut down through
        /// the benches rather than being laid over them. `None` = off.
        #[serde(default)]
        strata: Option<Strata>,
        /// Non-destructive erosion filter, re-applied after every generate or
        /// import (`erosion::ErosionFilter`). `None` = off, which is also what
        /// documents written before the filter existed deserialize to.
        #[serde(default)]
        erosion: Option<ErosionFilter>,
        /// Scattered plants (`Vegetation`). Placement happens on the GPU from
        /// the finished heights, so this is two numbers rather than a list of
        /// transforms — nothing about where each plant stands belongs in the
        /// document, only how much and how big.
        #[serde(default)]
        vegetation: Option<Vegetation>,
        /// Simulated-erosion passes, likewise non-destructive: the renderer
        /// re-runs them over a freshly generated base whenever they change,
        /// so these are *amounts* you can dial down again, not a tally of how
        /// many times a button was pressed. Applied after the filter, thermal
        /// before hydraulic — talus relaxation first, then transport.
        #[serde(default)]
        thermal_passes: u32,
        #[serde(default)]
        hydraulic_passes: u32,
        /// Painted masks, as the strokes that drew them (`paint::Stroke`) —
        /// never as pixels. Two channels move the ground before the bedding
        /// operator runs; three say where each erosion band applies.
        ///
        /// Like the erosion passes above, these are *non-destructive*: the
        /// whole chain re-derives from a fresh base whenever anything changes,
        /// so a stroke can be undone, a brush size can be reconsidered, and
        /// regenerating with a new seed keeps the painting. That is the whole
        /// difference from the brush this replaced, which baked the terrain to
        /// a PNG and took the generator, the bedding, the filter, the passes
        /// and the plants down with it.
        #[serde(default)]
        paint: Vec<crate::paint::Stroke>,
    },
    WaterPlane {
        /// Water level in normalized [0,1] terrain-height units.
        level: f32,
        /// How far the shore reaches, as a multiple of the built-in beach
        /// width. 1 is the width every scene had before this existed; 0 takes
        /// the sand away entirely and leaves the hillside running into the
        /// water.
        ///
        /// **One number, four passes.** A beach is not a colour: it is a flat
        /// apron the swash has planed level (`noise.wgsl`'s `terrace`), sand
        /// painted on it (`terrain.wgsl`), ground the erosion filter refuses to
        /// cut gullies into (`erosion::off_the_beach`), and ground nothing
        /// grows on (`veg_place.wgsl`). Widening any one of those alone is
        /// visibly wrong — sand painted across a slope, or gullies running
        /// through the strand — so this scales all four together.
        ///
        /// It lives on the water rather than on the terrain because it is the
        /// water that decides there is a shore at all, and because the control
        /// belongs next to the level in the panel and in the document. What it
        /// *acts on* is the ground, which is why every consumer is a terrain
        /// pass.
        #[serde(default = "one")]
        shore: f32,
    },
    GroundPlane,
    Sphere,
    Cube,
    Cylinder,
    Cone,
    Torus,
    PointLight {
        color: [f32; 3],
        intensity: f32,
    },
    Camera {
        fov_deg: f32,
    },
}

/// Height scale assumed for water levels when no terrain is in the scene.
pub const DEFAULT_TERRAIN_HEIGHT_SCALE: f32 = 0.55;

/// Half-width of the sea, in world units — the terrain's own footprint is 2.
///
/// **"Out to the horizon" has to be far enough to mean it.** At six the plane's
/// far rim was inside the frame: from any raised camera you saw a trapezoid of
/// water with hard diagonal corners and flat sky beyond, and the line the eye
/// read as a horizon was the edge of a quad. Nothing about the shading was
/// wrong; there simply was no more sea.
///
/// Two things have to be true of the number, and the second is the load-bearing
/// one. The rim has to sit within about a pixel of the true horizon at every
/// zoom the camera allows — at the farthest, the eye is twelve units up, so a
/// pixel of the 50° field over a 600-line frame puts the requirement near eight
/// thousand. And it has to be past the distance at which the *air* has already
/// taken the water: haze reaches 99.9% by twenty-seven units on the clearest
/// sky, so beyond that the sea is exactly the colour of the sky above it and
/// the join cannot be seen wherever it falls. Two thousand clears the second by
/// two orders of magnitude and leaves the rim four pixels low at the extreme of
/// a zoom nobody uses, under a haze that erased it long before.
///
/// Bigger is not free: the plane is two triangles, and the fragment's world
/// position is interpolated across them, so its absolute precision degrades in
/// proportion to the reach. At two thousand that is about a ten-thousandth of a
/// world unit — a fortieth of a foam cell, and a five-hundredth of a ripple.
pub const SEA_REACH: f32 = 2000.0;

/// The widest a shore may be set, as a multiple of the built-in beach width.
/// Three is where the strand stops reading as a beach and starts reading as a
/// tidal flat — still a look worth being able to reach, and past it the apron
/// swallows enough of the hillside that the island loses its shape.
pub const MAX_SHORE: f32 = 3.0;

impl ObjectKind {
    /// A water plane with the default shore. Every construction site that has
    /// no opinion about the beach uses this, so adding another shore-side
    /// setting later is one signature rather than fifteen literals.
    pub fn water(level: f32) -> Self {
        ObjectKind::WaterPlane { level, shore: 1.0 }
    }

    /// Viewport placement defaults: (base scale, extra translation). Shared
    /// by the renderer and the picker so clicks always match pixels.
    /// `terrain_height_scale` anchors water levels to the terrain.
    pub fn placement(&self, terrain_height_scale: f32) -> ([f32; 3], [f32; 3]) {
        match self {
            ObjectKind::Terrain { .. } => ([1.0; 3], [0.0; 3]),
            // Wider than the terrain on purpose. A water plane the size of
            // the map ends in mid-air at the edge of the slab; carried out to
            // the horizon, the same object is a lake when the level is below
            // the ridges and a sea when it is above them, which is the one
            // control Bryce gave it too.
            ObjectKind::WaterPlane { level, .. } => (
                [SEA_REACH, 1.0, SEA_REACH],
                [0.0, level * terrain_height_scale, 0.0],
            ),
            ObjectKind::GroundPlane => ([4.0, 1.0, 4.0], [0.0; 3]),
            ObjectKind::Sphere => ([0.25; 3], [0.0; 3]),
            ObjectKind::Cube => ([0.22; 3], [0.0; 3]),
            ObjectKind::Cylinder => ([0.22; 3], [0.0; 3]),
            ObjectKind::Cone => ([0.24; 3], [0.0; 3]),
            ObjectKind::Torus => ([0.28; 3], [0.0; 3]),
            ObjectKind::PointLight { .. } => ([0.06; 3], [0.0; 3]),
            ObjectKind::Camera { .. } => ([0.08; 3], [0.0; 3]),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Object {
    pub id: ObjectId,
    pub name: String,
    pub kind: ObjectKind,
    pub transform: Transform,
    pub hidden: bool,
    pub locked: bool,
}

/// Sky + the one directional sun light it owns (FR-SCN-1, FR-SKY).
/// A `preset` names the starting look; `params` holds explicit overrides when
/// the user has tuned the sky in the Sky Lab. `None` means "follow the preset
/// exactly" (also what old `.burysu` files deserialize to — the `#[serde
/// (default)]` keeps them loading).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sky {
    pub preset: String,
    /// Sun direction, degrees.
    pub sun_azimuth: f32,
    pub sun_elevation: f32,
    #[serde(default)]
    pub params: Option<SkyParams>,
}

impl Default for Sky {
    fn default() -> Self {
        Self {
            preset: "clear-day".into(),
            sun_azimuth: 60.0,
            sun_elevation: 40.0,
            params: None,
        }
    }
}

/// Plant scatter over the terrain. Which species grow, and where, comes from
/// the material preset and the ground itself (`material_vegetation`, and the
/// altitude/slope windows in the placement kernel) — so this is the two things
/// the ground cannot decide.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Vegetation {
    /// 0 = bare. 1 is a plausible cover; the range runs to 5 because "as thick
    /// as the ground will carry" is a look in its own right and a slider that
    /// stops at plausible cannot reach it.
    pub density: f32,
    /// Size multiplier over each species' own nominal size.
    pub scale: f32,
    /// How much of the *flat* ground is left bare, 0..1.
    ///
    /// The scatter already refuses to climb past a slope — that end is set by
    /// the material and by what a root can hold. This is the other end, and it
    /// has no natural value: flat ground is meadow, marsh, field or floodplain
    /// depending on a story the terrain does not carry, so the choice is the
    /// user's. 0 leaves the flats exactly as they were; 1 pushes the bare band
    /// all the way up to where steepness has already taken the plants, so what
    /// survives is a thin line of growth on the one grade that suits it.
    #[serde(default)]
    pub bare_flats: f32,
    /// Where plants give up on a slope, as a multiplier on each species' own
    /// limit. 1 is as designed; below it the treeline comes down the hillside,
    /// above it plants climb ground they would not hold.
    ///
    /// A multiplier rather than one shared angle, because the species do not
    /// agree and should not: scrub holds a bank that a conifer slides off.
    /// This moves all three together and keeps the order between them.
    ///
    /// It also moves [`Self::bare_flats`], which is measured against it — so
    /// "all the way over" still means "meets the steepness limit" after the
    /// steepness limit has been dragged somewhere else.
    #[serde(default = "one")]
    pub steep_limit: f32,
}

fn one() -> f32 {
    1.0
}

impl Default for Vegetation {
    fn default() -> Self {
        Self {
            density: 0.85,
            scale: 1.0,
            bare_flats: 0.0,
            steep_limit: 1.0,
        }
    }
}

impl Vegetation {
    pub fn sanitized(&self) -> Self {
        let f = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        Self {
            density: f(self.density, 0.0, 5.0),
            scale: f(self.scale, 0.2, 3.0),
            bare_flats: f(self.bare_flats, 0.0, 1.0),
            steep_limit: f(self.steep_limit, 0.3, 1.6),
        }
    }
}

/// Colors + parameters that shape the sky, fog, and clouds. Serializable so
/// custom skies persist in the document; shared by the preview pipeline and
/// (later) the final tracer so they agree on light.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct SkyParams {
    pub horizon: [f32; 3],
    pub zenith: [f32; 3],
    pub sun_color: [f32; 3],
    pub sun_intensity: f32,
    pub fog_color: [f32; 3],
    pub fog_density: f32,
    /// 0 = clear, 1 = full overcast.
    pub cloud_coverage: f32,
    /// fBm feature size (higher = smaller, more frequent puffs).
    #[serde(default = "default_cloud_scale")]
    pub cloud_scale: f32,
    /// Edge softness of the cloud coverage threshold.
    #[serde(default = "default_cloud_softness")]
    pub cloud_softness: f32,
}

fn default_cloud_scale() -> f32 {
    1.0
}
fn default_cloud_softness() -> f32 {
    0.25
}

/// Backwards-compatible alias — the palette *is* the params.
pub type SkyPalette = SkyParams;

impl Sky {
    pub const PRESETS: [&'static str; 4] = ["clear-day", "dusk", "night", "overcast"];

    /// World-space unit direction *toward* the sun. Azimuth 0° = +Z,
    /// increasing clockwise when viewed from above; elevation 0° = horizon.
    pub fn sun_direction(&self) -> [f32; 3] {
        let az = self.sun_azimuth.to_radians();
        let el = self.sun_elevation.to_radians();
        [el.cos() * az.sin(), el.sin(), el.cos() * az.cos()]
    }

    /// The effective sky parameters: explicit overrides if set, else the
    /// named preset's defaults.
    pub fn effective(&self) -> SkyParams {
        self.params
            .unwrap_or_else(|| Self::preset_params(&self.preset))
    }

    /// Deprecated name kept for existing callers — same as `effective`.
    pub fn palette(&self) -> SkyParams {
        self.effective()
    }

    /// Whether the sky is following its preset (vs. custom-tuned).
    pub fn is_linked(&self) -> bool {
        self.params.is_none()
    }

    /// The preset's built-in parameters.
    /// Adopt a named preset: its parameters *and* its sun. Detaches any custom
    /// params, because half of someone else's sky is not a preset.
    pub fn with_preset(&self, name: &str) -> Sky {
        Sky {
            preset: name.into(),
            sun_elevation: Sky::preset_sun_elevation(name),
            sun_azimuth: self.sun_azimuth,
            params: None,
        }
    }

    /// Where the sun stands, for a named sky. With a physical atmosphere this
    /// is what a preset actually *is*: the colours are not chosen, they fall
    /// out of the sun's angle through the air. A preset that only set colours
    /// and left the sun where it was produced four identical skies.
    pub fn preset_sun_elevation(name: &str) -> f32 {
        match name {
            "dusk" => 2.5,
            // Below the horizon: no direct sun, and the sky is whatever ozone
            // and multiple scattering leave behind — which is deep blue, not
            // black, and is the whole reason twilight looks the way it does.
            "night" => -7.0,
            "overcast" => 34.0,
            _ => 52.0,
        }
    }

    pub fn preset_params(name: &str) -> SkyParams {
        match name {
            "dusk" => SkyParams {
                cloud_coverage: 0.35,
                cloud_scale: 1.0,
                cloud_softness: 0.25,
                horizon: [0.92, 0.48, 0.25],
                zenith: [0.18, 0.16, 0.34],
                sun_color: [1.0, 0.55, 0.30],
                sun_intensity: 0.85,
                fog_color: [0.72, 0.48, 0.38],
                // Was 0.30, which put a warm haze over the whole scene and
                // left nothing but hue. Distance haze should say "far away",
                // not "orange".
                fog_density: 0.19,
            },
            "night" => SkyParams {
                cloud_coverage: 0.15,
                cloud_scale: 1.3,
                cloud_softness: 0.3,
                horizon: [0.08, 0.10, 0.16],
                zenith: [0.01, 0.02, 0.05],
                sun_color: [0.75, 0.80, 0.95], // moonlight
                sun_intensity: 0.25,
                fog_color: [0.05, 0.07, 0.11],
                fog_density: 0.25,
            },
            "overcast" => SkyParams {
                cloud_coverage: 0.85,
                cloud_scale: 0.8,
                cloud_softness: 0.4,
                horizon: [0.72, 0.74, 0.77],
                zenith: [0.52, 0.55, 0.60],
                sun_color: [0.9, 0.9, 0.92],
                sun_intensity: 0.45,
                fog_color: [0.70, 0.72, 0.75],
                // Overcast is flat light, not thick air.
                fog_density: 0.28,
            },
            // "clear-day" and anything unknown.
            _ => SkyParams {
                cloud_coverage: 0.28,
                cloud_scale: 1.0,
                cloud_softness: 0.25,
                horizon: [0.74, 0.82, 0.90],
                zenith: [0.25, 0.45, 0.72],
                sun_color: [1.0, 0.98, 0.92],
                sun_intensity: 1.0,
                fog_color: [0.66, 0.73, 0.82],
                fog_density: 0.18,
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Scene {
    pub sky: Sky,
    /// Draw/list order is meaningful (outliner order); ids are stable.
    pub objects: Vec<Object>,
    next_id: u32,
}

impl Scene {
    /// Allocate the next object id. Part of scene state so that replaying a
    /// command log yields identical ids (REPL/.muse determinism, FR-AST-8).
    pub fn allocate_id(&mut self) -> ObjectId {
        let id = ObjectId(self.next_id);
        self.next_id += 1;
        id
    }

    pub fn get(&self, id: ObjectId) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    pub fn index_of(&self, id: ObjectId) -> Option<usize> {
        self.objects.iter().position(|o| o.id == id)
    }
}
