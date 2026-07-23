//! burysu-core: scene model and terrain generation. No GPU dependencies —
//! everything here must be testable natively and deterministic across
//! platforms (same seed ⇒ same terrain, FSD §7).

pub mod terrain;

pub use terrain::{FbmParams, Heightmap};
