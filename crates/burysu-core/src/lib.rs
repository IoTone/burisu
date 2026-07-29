//! burysu-core: scene model and terrain generation. No GPU dependencies —
//! everything here must be testable natively and deterministic across
//! platforms (same seed ⇒ same terrain, FSD §7).

pub mod color;
pub mod command;
pub mod erosion;
pub mod flyby;
pub mod io;
pub mod landform;
pub mod material;
pub mod paint;
pub mod pick;
pub mod presets;
pub mod query;
pub mod scene;
pub mod strata;
pub mod terrain;

pub use color::{linear_to_srgb, srgb_to_linear};
pub use command::{Command, CommandError, Document, Event};
pub use erosion::{ErosionFilter, ErosionShape, ErosionZone, Sea, HILLSIDE, SUMMIT, VALLEY};
pub use flyby::{Keyframe, Path, PathKind};
pub use landform::{LandShape, Landform};
pub use material::{
    material_bands, material_beach, material_layers, material_rock_detail, material_sediment,
    material_vegetation, MaterialLayer, GROUND_COVER, MATERIAL_PRESETS,
};
pub use paint::{Brush, Masks, PaintTarget, Stroke};
pub use pick::{pick_scene, PickHit, Ray, TerrainPick};
pub use presets::{scene_preset, ScenePreset, SCENE_PRESETS};
pub use query::{Query, QueryResult};
pub use scene::{
    Object, ObjectId, ObjectKind, Scene, Sky, SkyParams, TerrainSource, Transform, Vegetation,
};
pub use strata::Strata;
pub use terrain::{
    erode_reference, generate_raw, ErosionKind, Heightmap, NoiseControls, NoiseKind, NoiseParams,
};
