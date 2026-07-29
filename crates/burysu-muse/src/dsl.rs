//! The Scene Intent DSL (docs/ASSISTANT.md §2): a compact, versioned,
//! closed-vocabulary description of *what the user wants*, deliberately
//! semantic ("valley_floor", "large") so the compiler — not a language
//! model — does the scene-relative resolution. Both the surface-syntax
//! parser (typed DSL) and the Tier-0 NL interpreter produce these `Action`s.

use burysu_core::{LandShape, PaintTarget};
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
{"op":"terrain","style":S,"scale":"small"|"medium"|"large","seed":<int|null>,
   "height":<0.05-2|null>}   "height" overrides the scale word's exaggeration
   S = mountains|hills|dunes|moonscape|volcano|snowy|plains|mesa|canyon
{"op":"preset","name":P}   P = alpine|foothills|canyon|monument|island|fjord|ashfields|moonscape
{"op":"structure","shape":"plain"|"island"|"coast"|"rift"|"dome"|"crater",
   "amount":<0-1>,"radius":<0.1-1.4>,"warp":<0-1>}
{"op":"bedding","off":<bool>,"amount":<0-1>,"steps":<2-48>,"tilt":<-1.5..1.5>}
{"op":"plants","off":<bool>,"density":<0-5>,"size":<0.2-3>,"bare_flats":<0-1>,
   "steep_limit":<0.3-1.6>}
{"op":"filter","off":<bool>,"on":<bool>,"zone":"valley"|"hillside"|"summit",
   "strength":<0-2>,"protect_flats":<0-2>,"sediment":<0-1>,
   "gully_size":<0.01-1>,
   "treeline":<0-1>,"snowline":<0-1>,"blend":<0.005-0.4>}
   The filter carves in three altitude regions, named for where on a hill
   they sit: the valley floors, the hillsides above them, and the summits. strength,
   protect_flats and sediment are per region: with no "zone" they apply to all
   three and "off" removes the filter, with one they apply to that region and
   "off"/"on" switch it. gully_size, concentration and the two lines
   ("treeline", "snowline" — where floor gives way to slope and slope to
   crest) are always shared and ignore "zone".
{"op":"water","level":"valley_floor"|"shallow"|"deep"|{"absolute":<0-1>}}
{"op":"set_water","level":<same as water>}   moves the water instead of adding
{"op":"sky","preset":"clear-day"|"dusk"|"night"|"overcast"}
{"op":"material","material":"verdant"|"desert"|"volcanic"|"arctic"}
{"op":"erode","kind":"thermal"|"hydraulic","amount":"light"|"medium"|"heavy",
   "passes":<int|null>}   "passes" is an exact count and wins over "amount"
{"op":"paint","target":"ground"|"smooth",
   "radius":<0.01-0.5>,"hardness":<0-1>,"flow":<-1..1>,"path":[[u,v],...]}
{"op":"paint","clear":true,"target":<one of the above|null>}
   Paint puts a brush stroke on the map. Two brushes, both signed: "ground"
   raises where flow is positive and carves where it is negative, "smooth"
   softens where it is positive and sharpens where it is negative. u and v run
   0-1 across the map. Prefer a slider over a stroke unless the request is
   about a *place* — "flatten the ridge by the lake" is paint, "gentler hills"
   is not.
{"op":"object","shape":"sphere"|"cube"|"cylinder"|"cone"|"torus","count":<1-32>}
{"op":"flyby","kind":"orbit"|"flyover"|"through_valley","duration_s":<float>}
{"op":"move","id":<int>,"to":[x,y,z]}   {"op":"move","id":<int>,"by":[x,y,z]}
{"op":"remove","id":<int>}   {"op":"duplicate","id":<int>}
{"op":"rename","id":<int>,"name":"..."}
{"op":"set_visible","id":<int>,"hidden":<bool>}
{"op":"set_lock","id":<int>,"locked":<bool>}
{"op":"clear"}
Every field with a range is optional except "op", "style", "shape", "name" and
"id"; omitting one leaves that setting alone. Prefer the fewest actions that
answer the request, and prefer a preset when one matches."#;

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
        /// Vertical exaggeration, overriding the one the scale word implies.
        ///
        /// A word cannot carry a number the Terrain Lab's slider can reach, so
        /// without this the recorder wrote a `scale=` that rounded the height
        /// back to one of three values — a transcript that replayed at a
        /// different height than it recorded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<f32>,
    },
    Water {
        #[serde(default)]
        level: Level,
        /// How far the shore reaches, as a multiple of the built-in beach
        /// width. `None` leaves it alone — which is what a line that does not
        /// mention the beach has to mean, since lowering an action replaces the
        /// whole water object.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shore: Option<f32>,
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
        /// Exact pass count, overriding `amount`.
        ///
        /// Same reason as `Terrain::height`: light/medium/heavy is the right
        /// vocabulary for someone describing what they want, and the wrong one
        /// for recording what the slider was actually set to.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        passes: Option<u32>,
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

    // ---- the tunable layers ------------------------------------------------
    //
    // These are deliberately *not* folded into `Terrain`. A terrain style is a
    // semantic word — "mountains", "canyon" — and the point of the DSL is that
    // the model picks from a menu rather than dialling numbers. But the Labs
    // grew real controls, and a language that cannot name them means the macro
    // recorder cannot record them, which turns a saved `.muse` script into a
    // different scene. Each of these is one layer of the filter chain, and
    // every field is optional so a line can adjust one thing without
    // flattening the rest.
    /// Large-scale structure over the generator (`burysu_core::landform`).
    Structure {
        #[serde(default)]
        shape: LandShape,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warp: Option<f32>,
    },
    /// Sedimentary bedding (`burysu_core::strata`). `off` clears it.
    Bedding {
        #[serde(default)]
        off: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steps: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tilt: Option<f32>,
    },
    /// Plant scatter (`burysu_core::scene::Vegetation`). `off` clears it.
    Plants {
        #[serde(default)]
        off: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<f32>,
        /// How much of the flat ground is left bare, 0..1.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bare_flats: Option<f32>,
        /// Multiplier on every species' own steepness limit, 0.3..1.6.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        steep_limit: Option<f32>,
    },
    /// The erosion *filter* — gullies and ridges — as distinct from `Erode`,
    /// which dials the simulated passes.
    ///
    /// Without a `zone`, the shape settings land on all three altitude bands
    /// at once and `off` clears the whole filter. With one, they land on that
    /// band alone and `off`/`on` switch that band rather than the filter —
    /// which is why the two keywords survive alongside the zone rather than
    /// being folded into it.
    Filter {
        #[serde(default)]
        off: bool,
        #[serde(default)]
        on: bool,
        /// Which altitude band the shape settings below apply to. `None` means
        /// all three.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        zone: Option<Zone>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        strength: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gully_size: Option<f32>,
        /// Per band, like `strength` and `protect_flats`: deposition is the
        /// half of erosion that does not follow the carving, so the alluvium
        /// in a valley floor is not the alluvium on a summit. (This said
        /// "shared" for a while and the compiler never agreed with it — see
        /// the `shape` closure in `compile`.)
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sediment: Option<f32>,
        /// Slope below which nothing is carved.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        protect_flats: Option<f32>,
        /// Normalized altitude where the lowland band gives way to the montane.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        treeline: Option<f32>,
        /// …and where the montane gives way to the alpine.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snowline: Option<f32>,
        /// Half-width of the crossfade at both lines.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        blend: Option<f32>,
    },
    /// Apply a starter scene by name (`burysu_core::presets`). The eight
    /// best-tuned looks in the product; without this the assistant cannot
    /// reach any of them, which is precisely backwards for a design whose
    /// stated premise is that the quality lives in the presets.
    Preset {
        name: String,
    },
    /// Move the water that is already there, rather than adding another.
    SetWater {
        #[serde(default)]
        level: Level,
        /// See [`Action::Water::shore`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shore: Option<f32>,
    },
    /// A painted stroke, or a wipe.
    ///
    /// The one statement in the language that carries *coordinates*. Everything
    /// else names a setting, because the point of the DSL is that the model
    /// picks from a menu rather than dialling numbers — but a painting is a
    /// path, and a transcript that could not print one would replay as a
    /// different scene. So this exists first for the macro recorder, and only
    /// incidentally for a model to write by hand.
    ///
    /// The target reuses `burysu_core::PaintTarget` rather than restating it
    /// here. It already serializes as one of five closed words, which is what a
    /// DSL vocabulary needs; a second copy of the same five would only be a
    /// second place for them to drift.
    Paint {
        /// Wipe instead of drawing. Alone it clears every channel; with a
        /// target, only that one's strokes.
        #[serde(default)]
        clear: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<PaintTarget>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        radius: Option<f32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        hardness: Option<f32>,
        /// Signed: the panel splits it into a strength and a ± toggle, but one
        /// number is what the mask multiplies by, so one number is what travels.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        flow: Option<f32>,
        /// The path, in map uv. A single point is a legal path — that is a dab.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        path: Vec<[f32; 2]>,
    },
    /// A camera path. Not an edit: it produces no commands and there is
    /// nothing for undo to take back — the compiler reports it as a post-op
    /// the platform layer performs by driving the camera.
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

/// One of the erosion filter's three altitude regions, named for where on a
/// hillside it sits rather than for what grows there. Trees and snow are
/// climate; rock is not, and neither is where its debris ends up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Zone {
    #[serde(alias = "lowland", alias = "floor")]
    Valley,
    #[serde(alias = "montane", alias = "slope")]
    Hillside,
    #[serde(alias = "alpine", alias = "crest")]
    Summit,
}

impl Zone {
    pub fn word(self) -> &'static str {
        match self {
            Zone::Valley => "valley",
            Zone::Hillside => "hillside",
            Zone::Summit => "summit",
        }
    }

    /// Index into `ErosionFilter::zones`.
    pub fn index(self) -> usize {
        match self {
            Zone::Valley => burysu_core::VALLEY,
            Zone::Hillside => burysu_core::HILLSIDE,
            Zone::Summit => burysu_core::SUMMIT,
        }
    }

    /// The words a person actually types for each band, including the ones
    /// that name it by where it sits rather than by what it is.
    pub fn from_word(w: &str) -> Option<Self> {
        Some(match w {
            // The three regions, plus the words people reach for. Earlier
            // spellings still parse — they named the same three places.
            "valley" | "valleys" | "floor" | "floors" | "bottom" | "bottoms" | "low"
            | "lowland" | "lowlands" | "below" => Zone::Valley,
            "hillside" | "hillsides" | "slope" | "slopes" | "side" | "sides" | "flank"
            | "flanks" | "mid" | "middle" | "montane" => Zone::Hillside,
            "summit" | "summits" | "crest" | "crests" | "ridge" | "ridges" | "top" | "tops"
            | "peak" | "peaks" | "high" | "above" | "alpine" => Zone::Summit,
            _ => return None,
        })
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
                // `Scale::Medium` has no word, and joining an empty one left a
                // literal double space in the plan card of the most common
                // action in the product.
                match scale.word() {
                    "" => format!("Shape {}", style.word()),
                    w => format!("Shape {w} {}", style.word()),
                }
            }
            Action::Water { level, shore } => match shore {
                Some(s) => format!("Add water at {} with a {s:.2}× beach", level.word()),
                None => format!("Add water at {}", level.word()),
            },
            Action::Paint {
                clear,
                target,
                path,
                flow,
                ..
            } => match (clear, target) {
                (true, Some(t)) => format!("Erase the {} painting", t.word()),
                (true, None) => "Erase every painting".to_string(),
                (false, t) => {
                    let word = t.unwrap_or(PaintTarget::Ground).word();
                    // Say which way the brush was pointing: "raise" and "carve"
                    // are what the ± toggle means to someone reading a plan
                    // card, and "paint ground −0.7" is not.
                    let verb = match (word, flow.unwrap_or(0.7) < 0.0) {
                        ("ground", true) => "Carve",
                        ("ground", false) => "Raise",
                        ("smooth", _) => "Soften",
                        (_, true) => "Clear erosion from",
                        (_, false) => "Paint",
                    };
                    let where_ = if word == "ground" || word == "smooth" {
                        String::new()
                    } else {
                        format!(" the {word} band over")
                    };
                    format!("{verb}{where_} {} point(s)", path.len())
                }
            },
            Action::Object { shape, count } => {
                if *count == 1 {
                    format!("Add a {}", shape.word())
                } else {
                    format!("Add {count} {}s", shape.word())
                }
            }
            Action::Sky { preset } => format!("Set the sky to {}", preset.as_str()),
            Action::Material { material } => format!("Paint the terrain {}", material.as_str()),
            Action::Erode {
                kind,
                amount,
                passes,
            } => match passes {
                Some(n) => format!("Apply {n} {} erosion passes", kind.word()),
                None => format!("Apply {} {} erosion", amount.word(), kind.word()),
            },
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
            Action::Flyby { kind, duration_s } => format!(
                "{} for {:.0}s",
                match kind {
                    FlybyKind::Orbit => "Orbit the scene",
                    FlybyKind::Flyover => "Fly over the scene",
                    FlybyKind::ThroughValley => "Fly through the valley",
                },
                duration_s
            ),
            Action::Structure { shape, .. } => match shape {
                LandShape::Plain => "Remove the large-scale structure".into(),
                other => format!("Make the land {}-shaped", other.word()),
            },
            Action::Bedding { off, .. } => if *off {
                "Remove the rock bedding"
            } else {
                "Bed the rock into layers"
            }
            .into(),
            Action::Plants { off, .. } => if *off {
                "Clear the plants"
            } else {
                "Scatter plants"
            }
            .into(),
            Action::Filter { off, zone, .. } => match (zone, off) {
                (None, true) => "Turn the erosion filter off".into(),
                (None, false) => "Cut gullies into the terrain".into(),
                (Some(z), true) => format!("Stop eroding the {} band", z.word()),
                (Some(z), false) => format!("Cut gullies into the {} band", z.word()),
            },
            Action::Preset { name } => format!("Build the {name} scene"),
            Action::SetWater { level, shore } => match shore {
                Some(s) => format!("Set the beach to {s:.2}× and the water to {}", level.word()),
                None => format!("Move the water to {}", level.word()),
            },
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
