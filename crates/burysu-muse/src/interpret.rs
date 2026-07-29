//! Tier-0 natural-language intent engine (docs/ASSISTANT.md §4): a keyword
//! matcher, no model. This is the interactive *floor* of the assistant — it
//! runs on anything that runs the app, offline, in microseconds. LLM tiers
//! layer on top and emit the same [`Action`]s.
//!
//! It is deliberately shallow: it scans for content words and assembles a
//! plausible plan, favouring recall over precision. Ambiguity and nuance are
//! what the optional LLM tiers add; the golden-utterance suite pins the
//! phrases we promise to handle.

use crate::dsl::*;
use crate::parse;

#[derive(Debug, Clone, PartialEq)]
pub struct Interpretation {
    pub actions: Vec<Action>,
    /// Content words we recognized, for the provenance caption.
    pub matched: Vec<String>,
    /// True if we produced any action at all.
    pub understood: bool,
}

/// Interpret a free-text phrase into DSL actions (Tier 0).
pub fn interpret(text: &str) -> Interpretation {
    let lower = text.to_ascii_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let has = |w: &str| words.contains(&w);
    let has_any = |ws: &[&str]| ws.iter().any(|w| has(w));
    let phrase = |p: &str| lower.contains(p);

    // --- flyby is navigational, not creative: "fly through the mountain"
    // means move the camera, so it's exclusive — incidental style words
    // ("the mountain") describe the target, they don't build terrain.
    if has_any(&["flyby", "orbit", "circle"])
        || phrase("fly through")
        || phrase("fly over")
        || phrase("fly around")
    {
        let kind = if phrase("through") {
            FlybyKind::ThroughValley
        } else if phrase("over") {
            FlybyKind::Flyover
        } else {
            FlybyKind::Orbit
        };
        return Interpretation {
            actions: vec![Action::Flyby {
                kind,
                duration_s: 12.0,
            }],
            matched: vec!["flyby".into()],
            understood: true,
        };
    }

    let mut actions = Vec::new();
    let mut matched = Vec::new();

    // --- a whole scene by name ---
    //
    // First, and exclusive. These are the eight best-tuned looks in the
    // product, and until now the assistant could not reach a single one of
    // them — which is backwards for a design whose whole premise is that the
    // quality lives in the presets and the model only has to pick from a menu.
    // "Make it a fjord" is the request; the answer is the fjord.
    let named = words.iter().find_map(|w| preset_from(&parse::singular(w)));
    let asked = has_any(&["preset", "scene", "look"]);
    if let Some(name) = named {
        if asked || !STYLE_WORDS.contains(&name) {
            return Interpretation {
                actions: vec![Action::Preset { name: name.into() }],
                matched: vec![name.into()],
                understood: true,
            };
        }
    }

    // --- terrain style + scale ---
    let mut style: Option<Style> = None;
    for w in &words {
        if let Some(s) = parse::style_from(w) {
            style = Some(s);
            matched.push((*w).to_string());
            break;
        }
    }
    let scale = words
        .iter()
        .find_map(|w| parse::scale_from(w))
        .unwrap_or(Scale::Medium);
    // Any terrain-ish word, or an explicit style, triggers a Terrain action.
    if let Some(style) = style.or_else(|| {
        has_any(&["terrain", "landscape", "land", "ground"]).then_some(Style::Mountains)
    }) {
        actions.push(Action::Terrain {
            style,
            scale,
            seed: None,
            height: None,
        });
    }

    // --- water ---
    if has_any(&[
        "lake", "water", "pond", "sea", "ocean", "river", "lagoon", "flooded",
    ]) {
        let level = if has_any(&["deep", "flooded", "high"]) {
            Level::Deep
        } else if has("shallow") {
            Level::Shallow
        } else {
            Level::ValleyFloor
        };
        // Natural language never mentions the beach; the shore stays where it
        // is rather than being reset by a sentence about a lake.
        actions.push(Action::Water { level, shore: None });
        matched.push("water".into());
    }

    // --- material override (only if it adds info beyond the style) ---
    for w in &words {
        if let Some(m) = parse::material_from(w) {
            // Skip if the chosen style already implies this material.
            let implied = style.map(style_material) == Some(m);
            if !implied {
                actions.push(Action::Material { material: m });
                matched.push((*w).to_string());
            }
            break;
        }
    }

    // --- sky ---
    for w in &words {
        if let Some(p) = parse::sky_from(w) {
            // "clear"/"day" alone is weak *and* overloaded — "clear" is also the
            // wipe verb. Only read ClearDay when there's real sky evidence: an
            // unambiguous atmosphere word, or "clear" qualifying a sky noun
            // ("clear skies"). This keeps "clear the scene" from setting a sky.
            if matches!(p, SkyPreset::ClearDay) {
                let skyward = has_any(&["sunny", "noon"])
                    || (has("clear") && has_any(&["sky", "skies", "day"]));
                if !skyward {
                    continue;
                }
            }
            actions.push(Action::Sky { preset: p });
            matched.push((*w).to_string());
            break;
        }
    }

    // --- structure: what shape the land is, as distinct from what it is made
    // of. Only the words that are not already terrain styles, so "a canyon"
    // still means the canyon *style* (which sets a rift plus bedding plus a
    // palette) rather than a bare rift over whatever was there.
    for w in &words {
        let sw = parse::singular(w);
        if let Some(shape) = structure_from(&sw) {
            actions.push(Action::Structure {
                shape,
                amount: None,
                radius: None,
                warp: None,
            });
            matched.push(sw);
            break;
        }
    }

    // --- plants ---
    if has_any(&["bare", "barren", "bald", "lifeless", "deforested"]) {
        actions.push(Action::Plants {
            off: true,
            density: None,
            size: None,
            bare_flats: None,
            steep_limit: None,
        });
        matched.push("bare".into());
    } else if has_any(&[
        // Not "lush" or "green": those already mean the verdant *palette*, and
        // a word that fires two actions makes the plan card read as though the
        // assistant guessed twice.
        "trees",
        "tree",
        "forest",
        "forested",
        "wooded",
        "woods",
        "plants",
        "vegetation",
        "overgrown",
        "vegetated",
        "shrubs",
        "scrub",
    ]) {
        // Density runs to 5, so "dense" can mean it. It used to say 1.0, which
        // was the top of the old range and is now merely the ordinary amount —
        // the same word has to keep meaning "more than usual".
        let density = if has_any(&["dense", "thick", "lush", "overgrown", "deep"]) {
            Some(2.5)
        } else if has_any(&["sparse", "scattered", "thin", "few"]) {
            Some(0.3)
        } else {
            None
        };
        // "on the slopes", "on the hillsides" — a request about *where*, which
        // the density control cannot answer, and the one phrasing that means
        // the flats specifically.
        let bare_flats = if has_any(&["slopes", "hillsides", "hillside", "flanks", "valleysides"]) {
            Some(0.6)
        } else {
            None
        };
        // "clinging", "on the cliffs" — plants that hold ground they should
        // not. The steepness limit is the only control that can say it.
        let steep_limit = if has_any(&["clinging", "cliffs", "crags", "windswept"]) {
            Some(1.4)
        } else {
            None
        };
        actions.push(Action::Plants {
            off: false,
            density,
            size: None,
            bare_flats,
            steep_limit,
        });
        matched.push("plants".into());
    }

    // --- bedded rock ---
    if has_any(&[
        "bedded",
        "strata",
        "stratified",
        "layered",
        "terraced",
        "banded",
    ]) {
        actions.push(Action::Bedding {
            off: false,
            amount: None,
            steps: None,
            tilt: None,
        });
        matched.push("bedding".into());
    }

    // --- erosion ---
    if has_any(&[
        "erode",
        "eroded",
        "erosion",
        "weathered",
        "worn",
        "smooth",
        "smoothed",
    ]) {
        let kind = if has_any(&["hydraulic", "rain", "water", "river"]) {
            Erosion::Hydraulic
        } else {
            Erosion::Thermal
        };
        let amount = if has_any(&[
            "heavy", "heavily", "strong", "strongly", "lots", "very", "lot",
        ]) {
            Amount::Heavy
        } else if has_any(&[
            "light", "lightly", "slight", "slightly", "little", "gentle", "gently",
        ]) {
            Amount::Light
        } else {
            Amount::Medium
        };
        actions.push(Action::Erode {
            kind,
            amount,
            passes: None,
        });
        matched.push("erosion".into());
    }

    // --- primitives ("add three spheres", "a cube") ---
    for (i, w) in words.iter().enumerate() {
        // Try the word as-is first, then singularized — otherwise the crude
        // singularizer eats the trailing 's' of words like "torus" → "toru".
        if let Some(shape) = parse::shape_from(w).or_else(|| parse::shape_from(&parse::singular(w)))
        {
            let count = i
                .checked_sub(1)
                .and_then(|j| word_count(words[j]))
                .unwrap_or(1);
            actions.push(Action::Object { shape, count });
            matched.push((*w).to_string());
        }
    }

    // --- clear ---
    // "clear" is overloaded with the sky sense; only treat it as a wipe when it
    // isn't qualifying a sky ("clear skies" is weather, not a reset).
    let clearing = phrase("start over")
        || has_any(&["reset", "empty", "wipe"])
        || (has("clear") && !has_any(&["sky", "skies", "day", "sunny", "noon"]));
    if clearing {
        actions.push(Action::Clear);
        matched.push("clear".into());
    }

    Interpretation {
        understood: !actions.is_empty(),
        actions,
        matched,
    }
}

/// Word-number ("three") or digit to a small count.
fn word_count(w: &str) -> Option<u32> {
    match w {
        "a" | "an" | "one" | "1" => Some(1),
        "two" | "2" | "couple" | "pair" => Some(2),
        "three" | "3" | "few" => Some(3),
        "four" | "4" => Some(4),
        "five" | "5" => Some(5),
        "six" | "6" => Some(6),
        _ => w.parse::<u32>().ok().filter(|n| *n >= 1 && *n <= 64),
    }
}

/// Scene presets reachable by name. Two of them collide with terrain styles
/// (`canyon`, `moonscape`, `alpine`), and for those the bare word keeps its
/// older meaning unless the phrase says "preset" or "scene" — otherwise
/// "a canyon at dusk" would stop honouring the sky.
const STYLE_WORDS: [&str; 3] = ["canyon", "moonscape", "alpine"];

fn preset_from(w: &str) -> Option<&'static str> {
    Some(match w {
        "alpine" => "alpine",
        "foothill" | "foothills" => "foothills",
        "canyon" => "canyon",
        "monument" => "monument",
        "island" | "isle" | "archipelago" => "island",
        "fjord" | "fiord" => "fjord",
        "ashfield" | "ashfields" => "ashfields",
        "moonscape" => "moonscape",
        _ => return None,
    })
}

/// Structural shapes that are *not* already terrain-style words.
fn structure_from(w: &str) -> Option<burysu_core::LandShape> {
    use burysu_core::LandShape as L;
    Some(match w {
        "coast" | "coastline" | "shore" | "seaside" => L::Coast,
        "rift" | "graben" | "trench" => L::Rift,
        "dome" | "uplift" | "massif" | "shield" => L::Dome,
        "crater" | "caldera" => L::Crater,
        _ => return None,
    })
}

/// The material a style implies, so we don't emit a redundant Material action.
fn style_material(s: Style) -> Material {
    match s {
        Style::Mountains | Style::Hills | Style::Plains => Material::Verdant,
        Style::Dunes | Style::Mesa | Style::Canyon => Material::Desert,
        Style::Moonscape | Style::Volcano => Material::Volcanic,
        Style::Snowy => Material::Arctic,
    }
}
