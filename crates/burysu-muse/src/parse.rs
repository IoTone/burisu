//! The human-typable surface syntax (FR-AST-8): `terrain mountains scale=large`.
//! Each line parses to one [`Action`]; errors are positional (byte offset into
//! the line) per the REPL contract. Leading filler words (`add`, `a`, `the`)
//! are skipped so the console stays forgiving.

use crate::dsl::*;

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
        "material" | "paint" => Action::Material {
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
            let name = rest
                .get(1)
                .map(|(w, _)| (*w).to_string())
                .ok_or_else(|| err(usize::MAX, "expected a new name".into()))?;
            Action::Rename { id, name }
        }
        // Not `reset`: the console binds that (and `cls`) to clearing the
        // scrollback, which is what a terminal word should mean and what
        // docs/CONSOLE.md promises. Aliasing it to a scene wipe made the
        // safe-sounding word the destructive one.
        "clear" => Action::Clear,
        "flyby" | "orbit" => parse_flyby(&head_l, rest)?,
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
    for (tok, at) in rest {
        if let Some((k, v)) = tok.split_once('=') {
            match k {
                "style" => style = word_enum(v, style_from)?,
                "scale" => scale = word_enum(v, scale_from)?,
                "seed" => seed = Some(v.parse().map_err(|_| err(*at, format!("bad seed `{v}`")))?),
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
    Ok(Action::Terrain { style, scale, seed })
}

fn parse_water(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut level = Level::ValleyFloor;
    for (tok, at) in rest {
        if let Some((k, v)) = tok.split_once('=') {
            if k != "level" {
                return Err(err(*at, format!("unknown option `{k}`")));
            }
            level = match v {
                "valley_floor" | "valley" => Level::ValleyFloor,
                "shallow" => Level::Shallow,
                "deep" => Level::Deep,
                other => Level::Absolute(
                    other
                        .parse()
                        .map_err(|_| err(*at, format!("bad level `{other}`")))?,
                ),
            };
        } else if let Some(l) = level_word(&tok.to_ascii_lowercase()) {
            level = l;
        } else {
            return Err(err(*at, format!("unexpected `{tok}`")));
        }
    }
    Ok(Action::Water { level })
}

fn parse_erode(rest: &[(&str, usize)]) -> Result<Action, ParseError> {
    let mut kind = Erosion::Thermal;
    let mut amount = Amount::Medium;
    for (tok, at) in rest {
        let t = tok.to_ascii_lowercase();
        match t.as_str() {
            "thermal" => kind = Erosion::Thermal,
            "hydraulic" | "water" => kind = Erosion::Hydraulic,
            "light" => amount = Amount::Light,
            "medium" | "moderate" => amount = Amount::Medium,
            "heavy" | "strong" => amount = Amount::Heavy,
            _ => return Err(err(*at, format!("unexpected `{tok}`"))),
        }
    }
    Ok(Action::Erode { kind, amount })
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
                duration_s = v
                    .parse()
                    .map_err(|_| err(*at, format!("bad duration `{v}`")))?;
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
        .map(|(t, at)| t.parse().map_err(|_| err(*at, format!("bad number `{t}`"))))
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
        "moonscape" | "moon" | "lunar" | "craters" => Style::Moonscape,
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
