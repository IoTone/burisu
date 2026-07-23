//! burysu-muse: the Scene Intent DSL (docs/ASSISTANT.md).
//!
//! First cut: the human-typable surface syntax and its parser (FR-AST-8).
//! Still to come: the Tier-0 natural-language intent engine (NL → these same
//! actions) and the DSL→engine-command compiler.
//!
//! Grammar (v1 sketch):
//!   line    := verb arg* (key '=' value)*
//!   verb    := 'add' | 'sky' | 'flyby' | 'render'
//! Errors are positional (byte offset into the line) per the REPL contract.

pub const DSL_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    AddTerrain {
        style: TerrainStyle,
        scale: Scale,
        seed: Option<u32>,
    },
    AddWater {
        level: WaterLevel,
    },
    SkyPreset(String),
    Flyby {
        kind: FlybyKind,
        target: String,
        duration_s: f32,
    },
    Render {
        preset: RenderPreset,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerrainStyle {
    RidgedMountains,
    RollingHills,
    Moonscape,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    Small,
    Medium,
    Large,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WaterLevel {
    ValleyFloor,
    /// Absolute height in normalized [0,1] terrain space.
    Absolute(f32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlybyKind {
    Orbit,
    ThroughValley,
    Flyover,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderPreset {
    Viewport,
    P720,
    P1080,
    P1440,
}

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

/// Parse a single DSL line. Empty / comment (`#`) lines yield `Ok(None)`.
pub fn parse_line(line: &str) -> Result<Option<Action>, ParseError> {
    let mut toks = tokenize(line);
    let Some((verb, verb_at)) = toks.next() else {
        return Ok(None);
    };
    if verb.starts_with('#') {
        return Ok(None);
    }

    let action = match verb {
        "add" => parse_add(&mut toks)?,
        "sky" => {
            let (preset, _) = expect_word(&mut toks, "sky preset name")?;
            Action::SkyPreset(preset.to_string())
        }
        "flyby" => parse_flyby(&mut toks)?,
        "render" => parse_render(&mut toks)?,
        _ => {
            return Err(err(verb_at, format!("unknown command `{verb}`")));
        }
    };

    if let Some((extra, at)) = toks.next() {
        return Err(err(at, format!("unexpected `{extra}`")));
    }
    Ok(Some(action))
}

fn parse_add<'a>(toks: &mut impl Iterator<Item = (&'a str, usize)>) -> Result<Action, ParseError> {
    let (what, what_at) = expect_word(toks, "object kind (terrain, water, ...)")?;
    match what {
        "terrain" => {
            let mut style = TerrainStyle::RidgedMountains;
            let mut scale = Scale::Medium;
            let mut seed = None;
            for (tok, at) in toks {
                match key_value(tok, at)? {
                    ("style", v) => {
                        style = match v {
                            "ridged_mountains" => TerrainStyle::RidgedMountains,
                            "rolling_hills" => TerrainStyle::RollingHills,
                            "moonscape" => TerrainStyle::Moonscape,
                            _ => return Err(err(at, format!("unknown style `{v}`"))),
                        }
                    }
                    ("scale", v) => {
                        scale = match v {
                            "small" => Scale::Small,
                            "medium" => Scale::Medium,
                            "large" => Scale::Large,
                            _ => return Err(err(at, format!("unknown scale `{v}`"))),
                        }
                    }
                    ("seed", v) => {
                        seed = Some(v.parse().map_err(|_| err(at, format!("bad seed `{v}`")))?)
                    }
                    (k, _) => return Err(err(at, format!("unknown option `{k}`"))),
                }
            }
            Ok(Action::AddTerrain { style, scale, seed })
        }
        "water" => {
            let mut level = WaterLevel::ValleyFloor;
            for (tok, at) in toks {
                match key_value(tok, at)? {
                    ("level", "valley_floor") => level = WaterLevel::ValleyFloor,
                    ("level", v) => {
                        level = WaterLevel::Absolute(
                            v.parse().map_err(|_| err(at, format!("bad level `{v}`")))?,
                        )
                    }
                    (k, _) => return Err(err(at, format!("unknown option `{k}`"))),
                }
            }
            Ok(Action::AddWater { level })
        }
        _ => Err(err(what_at, format!("cannot add `{what}` (yet)"))),
    }
}

fn parse_flyby<'a>(
    toks: &mut impl Iterator<Item = (&'a str, usize)>,
) -> Result<Action, ParseError> {
    let (kind_s, kind_at) = expect_word(toks, "flyby kind (orbit, through_valley, flyover)")?;
    let kind = match kind_s {
        "orbit" => FlybyKind::Orbit,
        "through_valley" => FlybyKind::ThroughValley,
        "flyover" => FlybyKind::Flyover,
        _ => return Err(err(kind_at, format!("unknown flyby kind `{kind_s}`"))),
    };
    let (target, _) = expect_word(toks, "target object id")?;
    let mut duration_s = 12.0;
    for (tok, at) in toks {
        match key_value(tok, at)? {
            ("duration", v) => {
                let v = v.strip_suffix('s').unwrap_or(v);
                duration_s = v
                    .parse()
                    .map_err(|_| err(at, format!("bad duration `{v}`")))?;
            }
            (k, _) => return Err(err(at, format!("unknown option `{k}`"))),
        }
    }
    Ok(Action::Flyby {
        kind,
        target: target.to_string(),
        duration_s,
    })
}

fn parse_render<'a>(
    toks: &mut impl Iterator<Item = (&'a str, usize)>,
) -> Result<Action, ParseError> {
    let preset = match toks.next() {
        None => RenderPreset::Viewport,
        Some(("720p", _)) => RenderPreset::P720,
        Some(("1080p", _)) => RenderPreset::P1080,
        Some(("1440p", _)) => RenderPreset::P1440,
        Some((other, at)) => return Err(err(at, format!("unknown resolution `{other}`"))),
    };
    Ok(Action::Render { preset })
}

fn tokenize(line: &str) -> impl Iterator<Item = (&str, usize)> {
    line.split_whitespace()
        .map(move |tok| (tok, tok.as_ptr() as usize - line.as_ptr() as usize))
}

fn expect_word<'a>(
    toks: &mut impl Iterator<Item = (&'a str, usize)>,
    what: &str,
) -> Result<(&'a str, usize), ParseError> {
    toks.next()
        .ok_or_else(|| err(usize::MAX, format!("expected {what}")))
}

fn key_value(tok: &str, at: usize) -> Result<(&str, &str), ParseError> {
    tok.split_once('=')
        .ok_or_else(|| err(at, format!("expected key=value, got `{tok}`")))
}

fn err(at: usize, message: String) -> ParseError {
    ParseError { at, message }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_headline_lines() {
        assert_eq!(
            parse_line("add terrain style=ridged_mountains scale=large").unwrap(),
            Some(Action::AddTerrain {
                style: TerrainStyle::RidgedMountains,
                scale: Scale::Large,
                seed: None,
            })
        );
        assert_eq!(
            parse_line("add water level=valley_floor").unwrap(),
            Some(Action::AddWater {
                level: WaterLevel::ValleyFloor
            })
        );
        assert_eq!(
            parse_line("sky dusk").unwrap(),
            Some(Action::SkyPreset("dusk".into()))
        );
        assert_eq!(
            parse_line("flyby through_valley terrain-1 duration=12s").unwrap(),
            Some(Action::Flyby {
                kind: FlybyKind::ThroughValley,
                target: "terrain-1".into(),
                duration_s: 12.0,
            })
        );
        assert_eq!(
            parse_line("render 1080p").unwrap(),
            Some(Action::Render {
                preset: RenderPreset::P1080
            })
        );
    }

    #[test]
    fn blank_and_comment_lines_are_noops() {
        assert_eq!(parse_line("").unwrap(), None);
        assert_eq!(parse_line("   ").unwrap(), None);
        assert_eq!(parse_line("# a comment").unwrap(), None);
    }

    #[test]
    fn errors_are_positional() {
        let e = parse_line("add terrain style=bogus").unwrap_err();
        assert_eq!(e.at, 12); // points at `style=bogus`
        let e = parse_line("teleport home").unwrap_err();
        assert_eq!(e.at, 0);
    }
}
