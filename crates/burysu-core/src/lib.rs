//! burysu-core: scene model and terrain generation. No GPU dependencies —
//! everything here must be testable natively and deterministic across
//! platforms (same seed ⇒ same terrain, FSD §7).

pub mod io;
pub mod terrain;

pub use terrain::{generate_raw, Heightmap, NoiseKind, NoiseParams};
