//! The human-typable surface syntax (FR-AST-8): `terrain mountains scale=large`.
//! Each line parses to one [`Action`]; errors are positional (byte offset into
//! the line) per the REPL contract. Leading filler words (`add`, `a`, `the`)
//! are skipped so the console stays forgiving.

use crate::dsl::*;
use burysu_core::{LandShape, PaintTarget};

#[derive(Debug, Clone, PartialEq)]
pub struct ParseError {
    /// Byte offset into the input line where the problem starts.
    pub at: usize,
    pub message: String,
}

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "at {}: {}", self.at, self.message)
    }
}

const FILLER: &[&str] = &[
    "add", "make", "a", "an", "the", "some", "please", "i", "want",
];

/// Parse a whole program: newline- or `;`-separated lines. Blank and `#`
/// comment lines are skipped.
pub fn parse_program(text: &str) -> Result<Vec<Action>, ParseError> {
    let mut out = Vec::new();
    for line in text.split(['\n', ';']) {
        if let Some(a) = parse_line(line)? {
            out.push(a);
        }
    }
    Ok(out)
}

/// Parse a single DSL line. Empty / comment (`#`) lines yield `Ok(None)`.
pub fn parse_line(line: &str) -> Result<Option<Action>, ParseError> {
    let mut toks: Vec<(&str, usize)> = tokenize(line).collect();
    // Drop leading filler.
    while toks
        .first()
        .is_some_and(|(t, _)| FILLER.contains(&t.to_ascii_lowercase().as_str()))
    {
        toks.remove(0);
    }
    let Some((head, head_at)) = toks.first().copied() else {
        return Ok(None);
    };
    if head.starts_with('#') {
        return Ok(None);
    }
    let rest = &toks[1..];
    let head_l = head.to_ascii_lowercase();

    let action = match head_l.as_str() {
        "terrain" => parse_terrain(rest)?,
        "water" | "lake" | "sea" | "ocean" => parse_water(rest)?,
        "sky" => Action::Sky {
            preset: word_enum(first_word(rest, "sky preset")?, sky_from)?,
        },
        "material" => Action::Material {
            material: word_enum(first_word(rest, "material name")?, material_from)?,
        },
        "erode" | "erosion" => parse_erode(rest)?,
        "remove" | "delete" | "rm" => Action::Remove {
            id: parse_id(first_word(rest, "object id")?)
                .ok_or_else(|| err(usize::MAX, "expected an object id".into()))?,
        },
        "move" | "translate" => parse_move(rest)?,
        "hide" => Action::SetVisible {
            id: id_arg(rest)?,
            hidden: true,
        },
        "show" => Action::SetVisible {
            id: id_arg(rest)?,
            hidden: false,
        },
        "lock" => Action::SetLock {
            id: id_arg(rest)?,
            locked: true,
        },
        "unlock" => Action::SetLock {
            id: id_arg(rest)?,
            locked: false,
        },
        "duplicate" | "copy" | "dup" => Action::Duplicate { id: id_arg(rest)? },
        "rename" => {
            let id = id_arg(rest)?;
            // The rest of the line, verbatim — not its first token. A name is
            // the last thing on the line and nothing follows it, so there is
            // no ambiguity to resolve and no reason to stop at a space:
            // `rename 5 north ridge` used to name the object `north`.
            // Newlines and `;` still cannot appear, because they end the line.
            let (_, at) = *rest
                .get(1)
                .ok_or_else(|| err(usize::MAX, "expected a new name".into()))?;
            Action::Rename {
                id,
                name: line[at..].trim_end().to_string(),
            }
        }
        // Not `reset`: the console binds that (and `cls`) to clearing the
        // scrollback, which is what a terminal word should mean and what
        // docs/CONSOLE.md promises. Aliasing it to a scene wipe made the
        // safe-sounding word the destructive one.
        "clear" => Action::Clear,
        "flyby" | "orbit" => parse_flyby(&head_l, rest)?,
        "structure" | "shape" | "landform" => parse_structure(rest)?,
        "bedding" | "strata" | "beds" => parse_bedding(rest)?,
        "plants" | "vegetation" | "trees" | "grass" => parse_plants(rest)?,
        "filter" | "gullies" => parse_filter(rest)?,
        "paint" | "brush" => parse_paint(rest)?,
        "preset" | "scene" => Action::Preset {
            name: first_word(rest, "a scene name")?.to_ascii_lowercase(),
        },
        // Move the water that is there rather than adding another sheet.
        "level" | "flood" | "drain" => parse_water(rest).map(|a| match a {
            Action::Water { level, shore } => Action::SetWater { level, shore },
            other => other,
        })?,
        other => {
            // A bare shape word, optionally preceded by a count we already
            // consumed as filler? Handle `sphere`, `cube`, ...
            if let Some(shape) = shape_from(other) {
                return Ok(Some(finish_object(shape, rest)?));
            }
            // Leading count: `3 spheres`.
            if let Ok(n) = other.parse::<u32>() {
                if let Some((w, _)) = rest.first() {
                    if let Some(shape) = shape_from(&singular(w)) {
                        return Ok(Some(Action::Object {
                            shape,
                            count: n.max(1),
                        }));
                    }
                }
            }
            return Err(err(head_at, format!("unknown command `{head}`")));
        }
    };
    Ok(Some(action))
}

fn parse_terrain(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut style = Style::Mountains;
    let mut scale = Scale::Medium;
    let mut seed = None;
    let mut height = None;
    for (tok, at) in rest {
        if let Some((k, v)) = tok.split_once('=') {
            match k {
                "style" => style = word_enum(v, style_from)?,
                "scale" => scale = word_enum(v, scale_from)?,
                "seed" => seed = Some(v.parse().map_err(|_| err(*at, format!("bad seed `{v}`")))?),
                "height" | "relief" => height = Some(num(k, v, *at)?),
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
        } else if let Some(s) = style_from(&tok.to_ascii_lowercase()) {
            style = s;
        } else if let Some(s) = scale_from(&tok.to_ascii_lowercase()) {
            scale = s;
        } else {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    Ok(Action::Terrain {
        style,
        scale,
        seed,
        height,
    })
}

fn parse_water(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut level = Level::ValleyFloor;
    // Absent, not defaulted: a `water` line that says nothing about the beach
    // must leave the beach alone, and 1.0 is a value the user may have moved
    // away from deliberately.
    let mut shore = None;
    for (tok, at) in rest {
        if let Some((k, v)) = tok.split_once('=') {
            match k {
                "level" => {
                    level = match v {
                        "valley_floor" | "valley" => Level::ValleyFloor,
                        "shallow" => Level::Shallow,
                        "deep" => Level::Deep,
                        other => Level::Absolute(num("level", other, *at)?),
                    }
                }
                // `beach` is what the panel calls it and what anyone would
                // reach for; `shore` is what the document calls it. Both.
                "shore" | "beach" => shore = Some(num("shore", v, *at)?),
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
        } else if let Some(l) = level_word(&tok.to_ascii_lowercase()) {
            level = l;
        } else {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    Ok(Action::Water { level, shore })
}

fn parse_erode(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut kind = Erosion::Thermal;
    let mut amount = Amount::Medium;
    let mut passes = None;
    for (tok, at) in rest {
        let t = tok.to_ascii_lowercase();
        if let Some((k, v)) = t.split_once('=') {
            match k {
                "passes" => {
                    passes = Some(v.parse().map_err(|_| {
                        err(*at, format!("`passes` wants a whole number, got `{v}`"))
                    })?)
                }
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
            continue;
        }
        match t.as_str() {
            "thermal" => kind = Erosion::Thermal,
            "hydraulic" | "water" => kind = Erosion::Hydraulic,
            "light" => amount = Amount::Light,
            "medium" | "moderate" => amount = Amount::Medium,
            "heavy" | "strong" => amount = Amount::Heavy,
            _ => return Err(err(*at, format!("unexpected `{tok}`"))),
        }
    }
    Ok(Action::Erode {
        kind,
        amount,
        passes,
    })
}

/// `key=value` where the value is a number, or `Err` with a useful column.
///
/// `NaN` and `inf` are rejected rather than clamped. Rust parses both, so
/// without this `filter strength=NaN` was a legal line: it survived the
/// document, the sanitizers (`NaN.clamp(..)` is `NaN`) and the upload, and
/// arrived at a kernel that then produced a map of nothing. It also broke the
/// one property the language is supposed to have — a value that is not equal
/// to itself cannot round-trip.
fn num(k: &str, v: &str, at: usize) -> Result<f32, ParseError> {
    let n: f32 = v
        .parse()
        .map_err(|_| err(at, format!("`{k}` wants a number, got `{v}`")))?;
    finite(n, k, v, at)
}

fn finite(n: f32, k: &str, v: &str, at: usize) -> Result<f32, ParseError> {
    if n.is_finite() {
        Ok(n)
    } else {
        Err(err(at, format!("`{k}` wants a real number, got `{v}`")))
    }
}

/// Every one of these follows the same shape: an optional `off`, then a
/// handful of named numbers, and *unset means unchanged*. That last part is
/// what lets a line adjust one thing without flattening the rest of the layer,
/// which matters most for the macro recorder — a transcript is a sequence of
/// small edits, not a sequence of complete restatements.
fn parse_structure(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut shape = None;
    let (mut amount, mut radius, mut warp) = (None, None, None);
    for (tok, at) in rest {
        let t = tok.to_ascii_lowercase();
        if let Some((k, v)) = t.split_once('=') {
            match k {
                "amount" | "strength" => amount = Some(num(k, v, *at)?),
                "size" | "radius" => radius = Some(num(k, v, *at)?),
                "warp" => warp = Some(num(k, v, *at)?),
                "shape" => shape = Some(word_enum(v, land_shape_from)?),
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
        } else if t == "off" || t == "none" {
            shape = Some(LandShape::Plain);
        } else {
            shape = Some(word_enum(&t, land_shape_from)?);
        }
    }
    Ok(Action::Structure {
        shape: shape.ok_or_else(|| {
            err(
                usize::MAX,
                "expected a shape: plain, island, coast, rift, dome or crater".into(),
            )
        })?,
        amount,
        radius,
        warp,
    })
}

fn parse_bedding(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut off = false;
    let (mut amount, mut steps, mut tilt) = (None, None, None);
    for (tok, at) in rest {
        let t = tok.to_ascii_lowercase();
        if let Some((k, v)) = t.split_once('=') {
            match k {
                "amount" => amount = Some(num(k, v, *at)?),
                "beds" | "steps" => steps = Some(num(k, v, *at)?),
                "dip" | "tilt" => tilt = Some(num(k, v, *at)?),
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
        } else if t == "off" || t == "none" {
            off = true;
        } else if t != "on" {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    Ok(Action::Bedding {
        off,
        amount,
        steps,
        tilt,
    })
}

fn parse_plants(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut off = false;
    let (mut density, mut size, mut bare_flats) = (None, None, None);
    let mut steep_limit = None;
    for (tok, at) in rest {
        let t = tok.to_ascii_lowercase();
        if let Some((k, v)) = t.split_once('=') {
            match k {
                "density" => density = Some(num(k, v, *at)?),
                "size" | "scale" => size = Some(num(k, v, *at)?),
                "bare" | "bare_flats" | "flats" => bare_flats = Some(num(k, v, *at)?),
                "steep" | "steep_limit" | "treeline" => steep_limit = Some(num(k, v, *at)?),
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
        } else if t == "off" || t == "none" {
            off = true;
        } else if t != "on" {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    Ok(Action::Plants {
        off,
        density,
        size,
        bare_flats,
        steep_limit,
    })
}

/// `paint alpine radius=0.08 flow=-1 0.21,0.44 0.25,0.47` — or `paint clear`,
/// optionally naming one channel.
///
/// A token with a comma in it is a path point; there is no `at` keyword,
/// because a coordinate pair is already unambiguous and a keyword the parser
/// does not need is a keyword the model can get wrong.
fn parse_paint(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    // `paint` used to be an alias for `material`, so `paint desert` is in every
    // hand-written script and possibly in someone's saved transcript. The brush
    // has the better claim on the word now, but breaking a line that used to
    // work is not a trade worth making for a synonym — so a material name in
    // the first position still means what it always meant. Recorded transcripts
    // were never affected: `echo` has always written `material`.
    if let Some((first, _)) = rest.first() {
        if let Some(material) = material_from(&first.to_ascii_lowercase()) {
            return Ok(Action::Material { material });
        }
    }
    let mut clear = false;
    let mut target = None;
    let (mut radius, mut hardness, mut flow) = (None, None, None);
    let mut path = Vec::new();
    for (tok, at) in rest {
        let t = tok.to_ascii_lowercase();
        if let Some((k, v)) = t.split_once('=') {
            match k {
                "radius" | "size" => radius = Some(num(k, v, *at)?),
                "hardness" | "edge" => hardness = Some(num(k, v, *at)?),
                // `strength` is what the panel calls the magnitude; accepting
                // both keeps the word the user sees usable in a script.
                "flow" | "strength" | "amount" => flow = Some(num(k, v, *at)?),
                "target" | "layer" | "on" => {
                    target = Some(
                        PaintTarget::from_word(v)
                            .ok_or_else(|| err(*at, format!("`{v}` is not a paint target")))?,
                    )
                }
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
        } else if t == "clear" || t == "erase" || t == "wipe" {
            clear = true;
        } else if let Some((x, y)) = t.split_once(',') {
            path.push([num("x", x, *at)?, num("y", y, *at)?]);
        } else if let Some(v) = PaintTarget::from_word(&t) {
            target = Some(v);
        } else if t == "minus" || t == "down" || t == "out" {
            // The panel's ± toggle, in words. Applied after the loop so it can
            // precede or follow the magnitude.
            flow = Some(-flow.unwrap_or(0.7f32).abs());
        } else if t == "plus" || t == "up" || t == "in" {
            flow = Some(flow.unwrap_or(0.7f32).abs());
        } else {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    if !clear && path.is_empty() {
        return Err(err(
            0,
            "a paint line needs either `clear` or a path of x,y points".into(),
        ));
    }
    Ok(Action::Paint {
        clear,
        target,
        radius,
        hardness,
        flow,
        path,
    })
}

fn parse_filter(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let (mut off, mut on) = (false, false);
    let (mut strength, mut gully_size, mut sediment) = (None, None, None);
    let mut protect_flats = None;
    let (mut treeline, mut snowline, mut blend) = (None, None, None);
    let mut zone = None;
    for (tok, at) in rest {
        let t = tok.to_ascii_lowercase();
        if let Some((k, v)) = t.split_once('=') {
            match k {
                "strength" => strength = Some(num(k, v, *at)?),
                "gully" | "gully_size" | "size" => gully_size = Some(num(k, v, *at)?),
                "sediment" => sediment = Some(num(k, v, *at)?),
                "protect" | "protect_flats" | "flats" => protect_flats = Some(num(k, v, *at)?),
                "zone" | "band" => {
                    zone = Some(Zone::from_word(v).ok_or_else(|| {
                        err(*at, format!("`{v}` is not lowland, montane or alpine"))
                    })?)
                }
                // The two lines between the three regions. `treeline` and
                // `snowline` still parse: they named the same two numbers.
                "lower" | "treeline" | "trees" => treeline = Some(num(k, v, *at)?),
                "upper" | "snowline" | "snow" => snowline = Some(num(k, v, *at)?),
                "blend" | "fade" => blend = Some(num(k, v, *at)?),
                _ => return Err(err(*at, format!("unknown option `{k}`"))),
            }
        } else if t == "off" || t == "none" {
            off = true;
        } else if t == "on" {
            on = true;
        } else if t == "peaks" || t == "lowlands" || t == "base" {
            // Bare `peaks` and `lowlands` used to tilt a global bias toward one
            // end of the hill. The regions say that directly, so the words now
            // name the region they were always reaching for — which keeps every
            // saved transcript parsing, and meaning very nearly what it did.
            zone = Some(if t == "peaks" {
                Zone::Summit
            } else {
                Zone::Valley
            });
        } else {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    if off && on {
        return Err(err(0, "`on` and `off` in the same line".to_string()));
    }
    Ok(Action::Filter {
        off,
        on,
        zone,
        strength,
        gully_size,
        sediment,
        protect_flats,
        treeline,
        snowline,
        blend,
    })
}

pub(crate) fn land_shape_from(w: &str) -> Option<LandShape> {
    Some(match w {
        "plain" | "flat" | "none" | "off" => LandShape::Plain,
        "island" | "isle" => LandShape::Island,
        "coast" | "shore" | "coastline" => LandShape::Coast,
        "rift" | "canyon" | "graben" | "trench" => LandShape::Rift,
        "dome" | "uplift" | "massif" | "shield" => LandShape::Dome,
        "crater" | "caldera" | "basin" | "impact" => LandShape::Crater,
        _ => return None,
    })
}

fn parse_flyby(head: &str, rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    // `orbit ...` and `flyby ...` both start here; `orbit` fixes the kind.
    let mut kind = if head == "orbit" {
        FlybyKind::Orbit
    } else {
        FlybyKind::ThroughValley
    };
    let mut duration_s = 12.0;
    for (tok, at) in rest {
        if let Some((k, v)) = tok.split_once('=') {
            if k == "duration" {
                let v = v.strip_suffix('s').unwrap_or(v);
                duration_s = num("duration", v, *at)?;
            } else {
                return Err(err(*at, format!("unknown option `{k}`")));
            }
        } else {
            match tok.to_ascii_lowercase().as_str() {
                "orbit" => kind = FlybyKind::Orbit,
                "through_valley" | "valley" => kind = FlybyKind::ThroughValley,
                "flyover" | "over" => kind = FlybyKind::Flyover,
                _ => return Err(err(*at, format!("unexpected `{tok}`"))),
            }
        }
    }
    Ok(Action::Flyby { kind, duration_s })
}

fn parse_move(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let (id_tok, id_at) = *rest
        .first()
        .ok_or_else(|| err(usize::MAX, "expected id".into()))?;
    let id = parse_id(id_tok).ok_or_else(|| err(id_at, format!("bad object id `{id_tok}`")))?;
    let mut rest = &rest[1..];
    let mut relative = false;
    if let Some((kw, _)) = rest.first() {
        match kw.to_ascii_lowercase().as_str() {
            "to" => rest = &rest[1..],
            "by" => {
                relative = true;
                rest = &rest[1..];
            }
            _ => {}
        }
    }
    let nums: Vec<f32> = rest
        .iter()
        .map(|(t, at)| num("move", t, *at))
        .collect::<Result<_, _>>()?;
    if nums.len() != 3 {
        return Err(err(id_at, "move needs three numbers: x y z".into()));
    }
    let v = [nums[0], nums[1], nums[2]];
    Ok(if relative {
        Action::Move {
            id,
            to: None,
            by: Some(v),
        }
    } else {
        Action::Move {
            id,
            to: Some(v),
            by: None,
        }
    })
}

/// Parse an object id, tolerating a leading `#`.
pub(crate) fn parse_id(tok: &str) -> Option<u32> {
    tok.trim_start_matches('#').parse().ok()
}

/// The first token of `rest` as an object id.
fn id_arg(rest: &[(&str, usize)]) -> Result<u32, ParseError> {
    let (tok, at) = *rest
        .first()
        .ok_or_else(|| err(usize::MAX, "expected an object id".into()))?;
    parse_id(tok).ok_or_else(|| err(at, format!("bad object id `{tok}`")))
}

fn finish_object(shape: Shape, rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut count = 1;
    for (tok, at) in rest {
        if let Some(v) = tok.strip_prefix("count=").or_else(|| tok.strip_prefix('x')) {
            count = v
                .parse()
                .map_err(|_| err(*at, format!("bad count `{v}`")))?;
        } else {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    Ok(Action::Object {
        shape,
        count: count.max(1),
    })
}

// ---- vocabulary lookups (shared with the NL interpreter) ----

pub(crate) fn style_from(w: &str) -> Option<Style> {
    Some(match w {
        "mountains" | "mountain" | "ridged" | "ridged_mountains" | "peaks" | "alpine" => {
            Style::Mountains
        }
        "hills" | "hill" | "rolling" | "rolling_hills" | "fbm" => Style::Hills,
        "dunes" | "dune" | "desert" | "sand" => Style::Dunes,
        // `diamond_square` and `midpoint` so the echo of a diamond-square
        // terrain parses back — it did not, and the transcript silently
        // replayed as mountains.
        "moonscape" | "moon" | "lunar" | "craters" | "diamond_square" | "midpoint" => {
            Style::Moonscape
        }
        "volcano" | "volcanic" | "lava" => Style::Volcano,
        "snowy" | "snow" | "arctic" | "glacier" | "ice" => Style::Snowy,
        "plains" | "plain" | "flat" | "prairie" => Style::Plains,
        "mesa" | "mesas" | "butte" | "buttes" | "plateau" | "tableland" => Style::Mesa,
        "canyon" | "canyons" | "gorge" | "badlands" | "ravine" => Style::Canyon,
        _ => return None,
    })
}
pub(crate) fn scale_from(w: &str) -> Option<Scale> {
    Some(match w {
        "small" | "tiny" | "little" | "gentle" | "low" => Scale::Small,
        "medium" | "normal" => Scale::Medium,
        "large" | "big" | "huge" | "massive" | "tall" | "towering" | "high" => Scale::Large,
        _ => return None,
    })
}
pub(crate) fn level_word(w: &str) -> Option<Level> {
    Some(match w {
        "valley_floor" | "valley" | "low" => Level::ValleyFloor,
        "shallow" => Level::Shallow,
        "deep" | "high" | "flooded" => Level::Deep,
        _ => return None,
    })
}
pub(crate) fn shape_from(w: &str) -> Option<Shape> {
    Some(match w {
        "sphere" | "ball" | "orb" => Shape::Sphere,
        "cube" | "box" | "block" => Shape::Cube,
        "cylinder" | "pillar" | "column" => Shape::Cylinder,
        "cone" => Shape::Cone,
        "torus" | "donut" | "ring" => Shape::Torus,
        _ => return None,
    })
}
pub(crate) fn sky_from(w: &str) -> Option<SkyPreset> {
    Some(match w {
        "clear-day" | "clear_day" | "day" | "clear" | "sunny" | "noon" => SkyPreset::ClearDay,
        "dusk" | "sunset" | "evening" | "golden" => SkyPreset::Dusk,
        "night" | "midnight" | "dark" | "starry" => SkyPreset::Night,
        "overcast" | "cloudy" | "cloud" | "clouds" | "storm" | "stormy" | "grey" | "gray" => {
            SkyPreset::Overcast
        }
        _ => return None,
    })
}
pub(crate) fn material_from(w: &str) -> Option<Material> {
    Some(match w {
        "verdant" | "grass" | "grassy" | "green" | "lush" => Material::Verdant,
        "desert" | "sand" | "sandy" | "dunes" => Material::Desert,
        "volcanic" | "basalt" | "ash" | "lava" | "rocky" => Material::Volcanic,
        "arctic" | "snow" | "snowy" | "ice" | "icy" | "white" => Material::Arctic,
        _ => return None,
    })
}

/// Crude singularizer for `spheres` -> `sphere` in the surface parser.
pub(crate) fn singular(w: &str) -> String {
    let w = w.to_ascii_lowercase();
    w.strip_suffix('s').map(str::to_string).unwrap_or(w)
}

fn word_enum<T>(w: &str, f: impl Fn(&str) -> Option<T>) -> Result<T, ParseError> {
    f(&w.to_ascii_lowercase()).ok_or_else(|| err(usize::MAX, format!("unknown value `{w}`")))
}

fn first_word<'a>(rest: &[(&'a str, usize)], what: &str) -> Result<&'a str, ParseError> {
    rest.first()
        .map(|(w, _)| *w)
        .ok_or_else(|| err(usize::MAX, format!("expected {what}")))
}

fn tokenize(line: &str) -> impl Iterator<Item = (&str, usize)> {
    line.split_whitespace()
        .map(move |tok| (tok, tok.as_ptr() as usize - line.as_ptr() as usize))
}

fn err(at: usize, message: String) -> ParseError {
    ParseError { at, message }
}
