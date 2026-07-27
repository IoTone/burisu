//! The Scene Intent DSL (docs/ASSISTANT.md §2): a compact, versioned,
//! closed-vocabulary description of *what the user wants*, deliberately
//! semantic ("valley_floor", "large") so the compiler — not a language
//! model — does the scene-relative resolution. Both the surface-syntax
//! parser (typed DSL) and the Tier-0 NL interpreter produce these `Action`s.

use serde::{Deserialize, Serialize};

pub const DSL_VERSION: u32 = 1;

/// The action vocabulary, written for a language model to read.
///
/// It is a *closed* list, and that is the point of the tier design (FR-AST-3):
/// every tier emits the same [`Action`]s, which are then schema-validated and
/// compiled by the same deterministic code as the offline parser. A model that
/// invents an op is caught by serde before anything touches the document, and
/// the request falls back to Tier 0 — so the worst a bad model can do is be
/// unhelpful, never wrong about the scene.
pub const VOCABULARY: &str = r#"Reply with ONLY a JSON array of actions. No prose, no code fence.
Each action is an object with an "op" field:
{"op":"terrain","style":S,"scale":"small"|"medium"|"large","seed":<int|null>}
   S = mountains|hills|dunes|moonscape|volcano|snowy|plains|mesa|canyon
{"op":"water","level":"valley_floor"|"shallow"|"deep"|<0.0-1.0>}
{"op":"sky","preset":"clear_day"|"dusk"|"night"|"overcast"}
{"op":"material","material":"verdant"|"desert"|"volcanic"|"arctic"}
{"op":"erode","kind":"thermal"|"hydraulic","amount":"a_little"|"some"|"a_lot"}
{"op":"object","shape":"sphere"|"cube"|"cylinder"|"cone"|"torus","count":<1-32>}
{"op":"flyby","kind":"orbit"|"flyover"|"through_valley","duration_s":<float>}
{"op":"move","id":<int>,"to":[x,y,z]} {"op":"remove","id":<int>}
{"op":"hide","id":<int>} {"op":"show","id":<int>} {"op":"clear"}
Prefer the fewest actions that answer the request. Omit what was not asked for."#;

/// One intent operation. Serializes as `{ "op": "terrain", ... }` — the wire
/// format an LLM tier would emit; extend by adding variants only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Action {
    Terrain {
        style: Style,
        #[serde(default)]
        scale: Scale,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seed: Option<u32>,
    },
    Water {
        #[serde(default)]
        level: Level,
    },
    Object {
        shape: Shape,
        #[serde(default = "one")]
        count: u32,
    },
    Sky {
        preset: SkyPreset,
    },
    Material {
        material: Material,
    },
    Erode {
        #[serde(default)]
        kind: Erosion,
        #[serde(default)]
        amount: Amount,
    },
    /// Remove one object by id (control verb, for scripted/external use).
    Remove {
        id: u32,
    },
    /// Move one object: absolute `to` or relative `by` (control verb).
    Move {
        id: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        to: Option<[f32; 3]>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        by: Option<[f32; 3]>,
    },
    SetVisible {
        id: u32,
        hidden: bool,
    },
    SetLock {
        id: u32,
        locked: bool,
    },
    Duplicate {
        id: u32,
    },
    Rename {
        id: u32,
        name: String,
    },
    /// Remove every object except the terrain.
    Clear,
    /// Recognized but not yet executable — camera paths arrive with the
    /// renderer milestone. The compiler emits a note, no commands.
    Flyby {
        #[serde(default)]
        kind: FlybyKind,
        #[serde(default = "twelve")]
        duration_s: f32,
    },
}

fn one() -> u32 {
    1
}
fn twelve() -> f32 {
    12.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Style {
    #[default]
    Mountains,
    Hills,
    Dunes,
    Moonscape,
    Volcano,
    Snowy,
    Plains,
    /// Flat-topped remnants: bedded rock, cut from the base level upward.
    Mesa,
    /// The same rock, incised — thinner beds and a deeper cut.
    Canyon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scale {
    Small,
    #[default]
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    #[default]
    ValleyFloor,
    Shallow,
    Deep,
    /// Absolute height in normalized [0,1] terrain space.
    Absolute(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Sphere,
    Cube,
    Cylinder,
    Cone,
    Torus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SkyPreset {
    ClearDay,
    Dusk,
    Night,
    Overcast,
}

impl SkyPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            SkyPreset::ClearDay => "clear-day",
            SkyPreset::Dusk => "dusk",
            SkyPreset::Night => "night",
            SkyPreset::Overcast => "overcast",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Material {
    Verdant,
    Desert,
    Volcanic,
    Arctic,
}

impl Material {
    pub fn as_str(self) -> &'static str {
        match self {
            Material::Verdant => "verdant",
            Material::Desert => "desert",
            Material::Volcanic => "volcanic",
            Material::Arctic => "arctic",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Erosion {
    #[default]
    Thermal,
    Hydraulic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Amount {
    Light,
    #[default]
    Medium,
    Heavy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FlybyKind {
    #[default]
    Orbit,
    ThroughValley,
    Flyover,
}

impl Action {
    /// A short human sentence for the plan card / REPL echo.
    pub fn describe(&self) -> String {
        match self {
            Action::Terrain { style, scale, .. } => {
                format!("Shape {} {}", scale.word(), style.word())
            }
            Action::Water { level } => format!("Add water at {}", level.word()),
            Action::Object { shape, count } => {
                if *count == 1 {
                    format!("Add a {}", shape.word())
                } else {
                    format!("Add {count} {}s", shape.word())
                }
            }
            Action::Sky { preset } => format!("Set the sky to {}", preset.as_str()),
            Action::Material { material } => format!("Paint the terrain {}", material.as_str()),
            Action::Erode { kind, amount } => {
                format!("Apply {} {} erosion", amount.word(), kind.word())
            }
            Action::Remove { id } => format!("Remove #{id}"),
            Action::Move { id, to, by } => match (to, by) {
                (Some(t), _) => format!("Move #{id} to ({:.2}, {:.2}, {:.2})", t[0], t[1], t[2]),
                (_, Some(b)) => format!("Move #{id} by ({:.2}, {:.2}, {:.2})", b[0], b[1], b[2]),
                _ => format!("Move #{id}"),
            },
            Action::SetVisible { id, hidden } => {
                format!("{} #{id}", if *hidden { "Hide" } else { "Show" })
            }
            Action::SetLock { id, locked } => {
                format!("{} #{id}", if *locked { "Lock" } else { "Unlock" })
            }
            Action::Duplicate { id } => format!("Duplicate #{id}"),
            Action::Rename { id, name } => format!("Rename #{id} to {name}"),
            Action::Clear => "Clear the scene".into(),
            Action::Flyby { .. } => "Fly through the scene".into(),
        }
    }
}

impl Style {
    fn word(self) -> &'static str {
        match self {
            Style::Mountains => "mountains",
            Style::Hills => "rolling hills",
            Style::Dunes => "dunes",
            Style::Moonscape => "a moonscape",
            Style::Volcano => "a volcano",
            Style::Snowy => "snowy peaks",
            Style::Plains => "plains",
            Style::Mesa => "mesas",
            Style::Canyon => "canyons",
        }
    }
}
impl Scale {
    fn word(self) -> &'static str {
        match self {
            Scale::Small => "gentle",
            Scale::Medium => "",
            Scale::Large => "towering",
        }
    }
}
impl Level {
    fn word(self) -> &'static str {
        match self {
            Level::ValleyFloor => "the valley floor",
            Level::Shallow => "a shallow level",
            Level::Deep => "a deep level",
            Level::Absolute(_) => "a set level",
        }
    }
}
impl Shape {
    pub fn word(self) -> &'static str {
        match self {
            Shape::Sphere => "sphere",
            Shape::Cube => "cube",
            Shape::Cylinder => "cylinder",
            Shape::Cone => "cone",
            Shape::Torus => "torus",
        }
    }
}
impl Erosion {
    fn word(self) -> &'static str {
        match self {
            Erosion::Thermal => "thermal",
            Erosion::Hydraulic => "hydraulic",
        }
    }
}
impl Amount {
    fn word(self) -> &'static str {
        match self {
            Amount::Light => "light",
            Amount::Medium => "moderate",
            Amount::Heavy => "heavy",
        }
    }
    pub fn passes(self) -> u32 {
        match self {
            Amount::Light => 20,
            Amount::Medium => 40,
            Amount::Heavy => 80,
        }
    }
}
