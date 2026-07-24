//! burysu-core: scene model and terrain generation. No GPU dependencies —
//! everything here must be testable natively and deterministic across
//! platforms (same seed ⇒ same terrain, FSD §7).

pub mod command;
pub mod io;
pub mod scene;
pub mod terrain;

pub use command::{Command, CommandError, Document, Event};
pub use scene::{Object, ObjectId, ObjectKind, Scene, Sky, TerrainSource, Transform};
pub use terrain::{generate_raw, Heightmap, NoiseKind, NoiseParams};
