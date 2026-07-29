//! Reverse rendering: an engine [`Command`] → the DSL line(s) that would
//! recreate it (docs/ASSISTANT.md §3, "the console can echo it as a DSL
//! line — a free macro recorder"), so a recorded transcript replays as a
//! `.muse` script.
//!
//! **It goes through the IR, not beside it.** A command is *lifted* to the
//! [`Action`]s it would have come from — the preimage under
//! [`compile`](crate::compile) — and those are printed by
//! [`print`](crate::print), the same function that prints a parsed line. There
//! is one grammar in this crate and one printer for it.
//!
//! That matters because the alternative was tried first and cost real defects.
//! A hand-written `Command → String` is a second, silent statement of the
//! language: it drifts, and it drifts *downward*, because nothing round-trips
//! it. Three terrain fields went unrecorded for months. A `SetKind` on a
//! primitive echoed `add cube`, so replaying a transcript grew an object per
//! edit. An empty material — the serde default, and what half the tests build
//! — echoed `material ` with nothing after it, which does not parse. Each was
//! found by reading, one at a time. Lifting to `Action` first means the
//! *language* decides what can be said, and the compiler decides what it
//! means, exactly as for a typed line.
//!
//! **Where the language cannot say it**, that is a [`Say::Note`] — a comment
//! line, and a variant rather than a `_ =>`, so a new command or a new object
//! kind is a compile error here instead of a plausible-looking wrong line.
//!
//! **Rounded, on purpose.** The transcript is printed at
//! [`Precision::Transcript`]: it is a script a person opens, reads, edits and
//! re-runs, and `move #3 to 0.10000000149011612 0 0.5` is not a line anyone
//! edits. Each number gets the precision of the thing it describes — three
//! decimals for a normalized parameter, four for a paint coordinate, one for a
//! bed count. The cost does not accumulate, which is the part that matters:
//! rounding to a fixed number of decimals is idempotent, so record → replay →
//! record returns the *same file*. `a_replayed_transcript_is_a_fixed_point`
//! holds both halves.

use burysu_core::{Command, NoiseKind, ObjectKind, Stroke, TerrainSource};

use crate::dsl::{Action, Erosion, Level, Material, Scale, Shape, Style, Zone};
use crate::print::{print_action_with, Precision};

/// One line of a transcript: something the language can say, or a note about
/// something it cannot.
#[derive(Debug, Clone, PartialEq)]
pub enum Say {
    /// An action. Printing it and parsing the result gives it back.
    Do(Action),
    /// Prose, emitted as a `#` comment. The parser skips it; a person reading
    /// the script learns why there is a gap.
    Note(String),
}

/// DSL line(s) recreating `cmd`. Usually one; terrain edits emit the whole
/// filter chain, because a transcript that records only the generator is a
/// transcript of a different scene.
pub fn echo(cmd: &Command) -> Vec<String> {
    lift(cmd)
        .iter()
        .map(|s| match s {
            Say::Do(a) => print_action_with(a, Precision::Transcript),
            Say::Note(n) => format!("# ({n})"),
        })
        .collect()
}

/// The actions `cmd` would have come from. The preimage of
/// [`compile`](crate::compile), as far as one exists.
///
/// Public because it is more useful than its printing: a driver that wants to
/// know *what happened* in the same vocabulary it sends can read these rather
/// than parse the lines back.
pub fn lift(cmd: &Command) -> Vec<Say> {
    match cmd {
        Command::AddObject { kind, .. } => lift_kind(kind, true),
        Command::SetKind { kind, .. } => lift_kind(kind, false),
        // Absolute, not incremental: the command carries the whole stroke list,
        // so replaying it means starting from a clean sheet. Echoing only the
        // new strokes would double the painting every time a transcript was
        // replayed onto a scene that already had some.
        Command::Paint { strokes, .. } => lift_paint(strokes),
        Command::SetSky { sky } => match crate::parse::sky_from(&sky.preset) {
            Some(preset) => vec![Say::Do(Action::Sky { preset })],
            // The sky can also carry hand-tuned parameters, which the language
            // has no words for at all — so an unknown preset name is not the
            // only gap here, just the visible one.
            None => vec![Say::Note(format!(
                "sky preset `{}` — no word for it in the DSL",
                sky.preset
            ))],
        },
        Command::SetTransform { id, transform } => vec![Say::Do(Action::Move {
            id: id.0,
            to: Some(transform.translation),
            by: None,
        })],
        Command::RemoveObject { id } => vec![Say::Do(Action::Remove { id: id.0 })],
        Command::DuplicateObject { id } => vec![Say::Do(Action::Duplicate { id: id.0 })],
        Command::RenameObject { id, name } => vec![Say::Do(Action::Rename {
            id: id.0,
            name: name.clone(),
        })],
        Command::SetHidden { id, hidden } => vec![Say::Do(Action::SetVisible {
            id: id.0,
            hidden: *hidden,
        })],
        Command::SetLocked { id, locked } => vec![Say::Do(Action::SetLock {
            id: id.0,
            locked: *locked,
        })],
    }
}

fn lift_paint(strokes: &[Stroke]) -> Vec<Say> {
    let mut out = vec![Say::Do(Action::Paint {
        clear: true,
        target: None,
        radius: None,
        hardness: None,
        flow: None,
        path: Vec::new(),
    })];
    out.extend(strokes.iter().map(|s| {
        Say::Do(Action::Paint {
            clear: false,
            target: Some(s.target),
            radius: Some(s.brush.radius),
            hardness: Some(s.brush.hardness),
            flow: Some(s.brush.flow),
            path: s.points.clone(),
        })
    }));
    out
}

/// `adding` distinguishes an `AddObject` from a `SetKind`.
///
/// Without it, changing a cube's payload echoed `add cube`, and replaying the
/// transcript grew an extra cube per edit. It is also the whole difference
/// between the two water verbs: `water` puts a sheet down, `level` moves the
/// one that is there, and a transcript of three level changes that used the
/// first replayed as three seas.
fn lift_kind(kind: &ObjectKind, adding: bool) -> Vec<Say> {
    match kind {
        ObjectKind::Terrain {
            source,
            size,
            height_scale,
            material,
            strata,
            erosion,
            vegetation,
            thermal_passes,
            hydraulic_passes,
            paint,
        } => {
            let mut out = Vec::new();
            match source {
                TerrainSource::Procedural(p) => {
                    out.push(Say::Do(Action::Terrain {
                        style: noise_style(p.kind),
                        // The scale word carries a resolution *and* an
                        // exaggeration, and only three of the latter — so the
                        // exact height rides alongside it and wins.
                        scale: if *size >= 512 {
                            Scale::Large
                        } else {
                            Scale::Medium
                        },
                        seed: Some(p.seed),
                        height: Some(*height_scale),
                    }));
                    let lf = &p.landform;
                    if lf.shape != burysu_core::LandShape::Plain || lf.warp != 0.25 {
                        out.push(Say::Do(Action::Structure {
                            shape: lf.shape,
                            amount: Some(lf.amount),
                            radius: Some(lf.radius),
                            warp: Some(lf.warp),
                        }));
                    }
                }
                TerrainSource::ImportedPng { .. } => out.push(Say::Note(
                    "imported heightmap — not re-derivable from DSL".into(),
                )),
            }
            // Bedding, the filter and the plants are all stated either way,
            // including when they are off. A transcript that only mentions the
            // ones that are *on* replays differently depending on what was
            // already in the scene, which is the difference between a script
            // and a diff. Bedding was the one still doing that.
            out.push(Say::Do(match strata {
                Some(st) => Action::Bedding {
                    off: false,
                    amount: Some(st.amount),
                    steps: Some(st.steps),
                    tilt: Some(st.tilt),
                },
                None => Action::Bedding {
                    off: true,
                    amount: None,
                    steps: None,
                    tilt: None,
                },
            }));
            out.push(Say::Do(Action::Material {
                material: material_named(material),
            }));
            match erosion {
                Some(e) => {
                    // The shared controls first — this line is also what
                    // creates the filter on replay, so the band lines below it
                    // always have something to land on.
                    out.push(Say::Do(Action::Filter {
                        off: false,
                        on: false,
                        zone: None,
                        strength: None,
                        gully_size: Some(e.scale),
                        sediment: None,
                        protect_flats: None,
                        treeline: Some(e.treeline),
                        snowline: Some(e.snowline),
                        blend: Some(e.blend),
                    }));
                    // Then one line per band, always, even where the three
                    // agree: a transcript that only printed the bands that
                    // differ would replay differently depending on what the
                    // defaults happened to be when it was read back.
                    for (z, band) in [Zone::Valley, Zone::Hillside, Zone::Summit]
                        .into_iter()
                        .zip(e.zones)
                    {
                        out.push(Say::Do(Action::Filter {
                            off: !band.on,
                            on: band.on,
                            zone: Some(z),
                            strength: Some(band.shape.strength),
                            gully_size: None,
                            sediment: Some(band.shape.sediment),
                            protect_flats: Some(band.shape.flat_guard),
                            treeline: None,
                            snowline: None,
                            blend: None,
                        }));
                    }
                }
                None => out.push(Say::Do(Action::Filter {
                    off: true,
                    on: false,
                    zone: None,
                    strength: None,
                    gully_size: None,
                    sediment: None,
                    protect_flats: None,
                    treeline: None,
                    snowline: None,
                    blend: None,
                })),
            }
            out.push(Say::Do(match vegetation {
                Some(v) => Action::Plants {
                    off: false,
                    density: Some(v.density),
                    size: Some(v.scale),
                    bare_flats: Some(v.bare_flats),
                    steep_limit: Some(v.steep_limit),
                },
                None => Action::Plants {
                    off: true,
                    density: None,
                    size: None,
                    bare_flats: None,
                    steep_limit: None,
                },
            }));
            // The simulated passes, which the recorder used to drop entirely —
            // so a transcript of a scene with forty hydraulic passes replayed
            // with none, and the difference between the two is most of what the
            // valleys look like. Exact counts, not light/medium/heavy, since
            // the sliders reach every value in between.
            for (kind, n) in [
                (Erosion::Thermal, thermal_passes),
                (Erosion::Hydraulic, hydraulic_passes),
            ] {
                if *n > 0 {
                    out.push(Say::Do(Action::Erode {
                        kind,
                        amount: Default::default(),
                        passes: Some(*n),
                    }));
                }
            }
            // And the painting, which is part of the terrain like everything
            // else above it.
            if !paint.is_empty() {
                out.extend(lift_paint(paint));
            }
            out
        }
        ObjectKind::WaterPlane { level, shore } => {
            // Stated only when it has been moved. Every water line in every
            // transcript written before the beach existed carries the default,
            // and printing `shore=1` on all of them would be noise that says
            // nothing — but printing *nothing* when it is not 1 would replay as
            // a reset, which is the failure this whole field has to avoid.
            let shore = (*shore != 1.0).then_some(*shore);
            vec![Say::Do(if adding {
                Action::Water {
                    level: Level::Absolute(*level),
                    shore,
                }
            } else {
                Action::SetWater {
                    level: Level::Absolute(*level),
                    shore,
                }
            })]
        }
        ObjectKind::Sphere => primitive(Shape::Sphere, adding),
        ObjectKind::Cube => primitive(Shape::Cube, adding),
        ObjectKind::Cylinder => primitive(Shape::Cylinder, adding),
        ObjectKind::Cone => primitive(Shape::Cone, adding),
        ObjectKind::Torus => primitive(Shape::Torus, adding),
        // The three the language has no verb for. Listed one by one rather
        // than swept into a `_`, so adding a kind is a decision made here.
        ObjectKind::GroundPlane => vec![Say::Note("ground plane — no DSL verb".into())],
        ObjectKind::PointLight { .. } => vec![Say::Note("light — no DSL verb".into())],
        ObjectKind::Camera { .. } => vec![Say::Note("camera — no DSL verb".into())],
    }
}

/// A primitive's payload *is* its identity, so there is nothing to set — only
/// to add.
fn primitive(shape: Shape, adding: bool) -> Vec<Say> {
    if adding {
        vec![Say::Do(Action::Object { shape, count: 1 })]
    } else {
        vec![Say::Note(format!(
            "{} payload changed — nothing to re-apply",
            shape.word()
        ))]
    }
}

fn noise_style(k: NoiseKind) -> Style {
    match k {
        NoiseKind::Ridged => Style::Mountains,
        NoiseKind::Fbm => Style::Hills,
        NoiseKind::Billow => Style::Dunes,
        NoiseKind::DiamondSquare => Style::Moonscape,
    }
}

/// The document holds a material as a string, and the renderer resolves an
/// unknown one — including the serde default `""` — to `verdant`
/// (`material::material_layers`). The transcript records what is *drawn*, so
/// it resolves it the same way. It used to record the string, which for the
/// default meant emitting `material ` with nothing after it: a line that does
/// not parse, in the transcript of every terrain built before a palette was
/// chosen.
fn material_named(name: &str) -> Material {
    crate::parse::material_from(name).unwrap_or(Material::Verdant)
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan;
    use burysu_core::{Document, ObjectKind, Scene};

    /// The one transcript line a stroke becomes. `lift_paint` emits the
    /// `paint clear` that precedes the list; these tests are about the strokes.
    fn one_stroke_line(s: &Stroke) -> String {
        let said = lift_paint(std::slice::from_ref(s));
        let Say::Do(a) = &said[1] else {
            panic!("a stroke is not a note")
        };
        print_action_with(a, Precision::Transcript)
    }

    fn echo_kind_lines(kind: &ObjectKind, adding: bool) -> Vec<String> {
        lift_kind(kind, adding)
            .iter()
            .map(|s| match s {
                Say::Do(a) => print_action_with(a, Precision::Transcript),
                Say::Note(n) => format!("# ({n})"),
            })
            .collect()
    }

    /// The canonical printer's defining property: a stroke printed and read
    /// back is the same stroke.
    ///
    /// This is the check that makes the transcript a replay rather than a
    /// description. Nothing else in the language carries coordinates, so nothing
    /// else could lose a scene this quietly — a dropped digit is a stroke in the
    /// wrong place, which looks like a bug in the brush.
    #[test]
    fn a_printed_stroke_reads_back_as_itself() {
        use burysu_core::paint::{sanitize_strokes, Brush, PaintTarget};
        let strokes: Vec<Stroke> = PaintTarget::ALL
            .iter()
            .enumerate()
            .map(|(i, target)| Stroke {
                target: *target,
                brush: Brush {
                    radius: 0.0234 + i as f32 * 0.05,
                    hardness: 0.125 * i as f32,
                    flow: if i % 2 == 0 { 0.625 } else { -0.375 },
                },
                points: vec![[0.1234, 0.8765], [0.5, 0.5], [0.0625, 0.9375]],
            })
            .collect();
        // A scene with ground in it: paint has nothing to land on otherwise,
        // and "no terrain to paint on" is the right error rather than a
        // round-trip failure.
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: ObjectKind::Terrain {
                source: burysu_core::TerrainSource::Procedural(Default::default()),
                size: 256,
                height_scale: 0.55,
                material: String::new(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
            transform: Default::default(),
        })
        .unwrap();
        let scene = doc.scene.clone();
        for stroke in sanitize_strokes(&strokes) {
            let line = one_stroke_line(&stroke);
            let actions = crate::parse_line(&line)
                .unwrap_or_else(|e| panic!("`{line}` did not parse: {e:?}"))
                .unwrap_or_else(|| panic!("`{line}` parsed to nothing"));
            let crate::Action::Paint {
                target,
                radius,
                hardness,
                flow,
                path,
                clear,
            } = actions
            else {
                panic!("`{line}` is not a paint action");
            };
            assert!(!clear);
            assert_eq!(target, Some(stroke.target), "{line}");
            assert_eq!(radius, Some(stroke.brush.radius), "{line}");
            assert_eq!(hardness, Some(stroke.brush.hardness), "{line}");
            assert_eq!(flow, Some(stroke.brush.flow), "{line}");
            assert_eq!(path, stroke.points, "{line}");
            // And it has to survive the compiler too, not just the parser: a
            // line that parses and then lowers to nothing replays as nothing.
            let p = plan(&line, &scene);
            let Some(Command::Paint { strokes: out, .. }) = p.compiled.commands.first() else {
                panic!(
                    "`{line}` compiled to {:?} / {:?}",
                    p.compiled.commands, p.compiled.notes
                );
            };
            assert_eq!(out.last(), Some(&stroke), "{line}");
        }
    }

    /// A whole terrain's echo has to name the two operators the recorder used to
    /// drop silently. Both were dialled amounts that a transcript replayed as
    /// zero, which is most of what a valley floor looks like.
    #[test]
    fn a_terrains_echo_names_its_passes_and_its_height() {
        let lines = echo_kind_lines(
            &ObjectKind::Terrain {
                source: burysu_core::TerrainSource::Procedural(Default::default()),
                size: 256,
                height_scale: 0.42,
                material: "desert".into(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 12,
                hydraulic_passes: 37,
                paint: Vec::new(),
            },
            false,
        )
        .join("\n");
        assert!(lines.contains("height=0.420"), "{lines}");
        assert!(lines.contains("erode thermal passes=12"), "{lines}");
        assert!(lines.contains("erode hydraulic passes=37"), "{lines}");
    }

    /// Changing a primitive's payload is not a reason to add another one.
    #[test]
    fn setting_a_primitives_payload_does_not_echo_an_add() {
        let lines = echo(&Command::SetKind {
            id: burysu_core::ObjectId(3),
            kind: ObjectKind::Cube,
        });
        assert!(lines.iter().all(|l| !l.contains("add")), "{lines:?}");
    }

    #[test]
    fn echoes_round_trip_through_the_parser() {
        // Echo lines for the common verbs must re-parse and rebuild.
        let scene = Scene::default();
        for line in [
            "add cube",
            "sky dusk",
            "water level=0.300",
            "terrain mountains scale=large",
        ] {
            let p = plan(line, &scene);
            for cmd in &p.compiled.commands {
                for echoed in echo(cmd) {
                    if echoed.starts_with('#') {
                        continue;
                    }
                    // Re-planning an echo line must itself compile to commands.
                    let re = plan(&echoed, &scene);
                    assert!(
                        !re.compiled.commands.is_empty() || re.understood,
                        "echo did not re-parse: {echoed:?}"
                    );
                }
            }
        }
    }

    /// Every command in the product, for the properties below. Written as a
    /// list rather than generated, because what matters is that every *shape*
    /// is here — including the ones the language cannot say.
    fn every_command() -> Vec<Command> {
        use burysu_core::paint::{Brush, PaintTarget};
        use burysu_core::{
            ErosionFilter, Landform, NoiseParams, ObjectId, Sky, Strata, Transform, Vegetation,
        };
        let terrain = |material: &str, strata, erosion, vegetation, paint| ObjectKind::Terrain {
            source: burysu_core::TerrainSource::Procedural(NoiseParams {
                seed: 7,
                landform: Landform {
                    shape: burysu_core::LandShape::Coast,
                    amount: 0.7,
                    radius: 0.55,
                    warp: 0.31,
                },
                ..Default::default()
            }),
            size: 512,
            height_scale: 0.4567891,
            material: material.into(),
            strata,
            erosion,
            vegetation,
            thermal_passes: 12,
            hydraulic_passes: 40,
            paint,
        };
        let stroke = Stroke {
            target: PaintTarget::Zone(2),
            brush: Brush {
                radius: 0.0789,
                hardness: 0.4321,
                flow: -0.6543,
            },
            points: vec![[0.12345, 0.87654], [0.5, 0.5]],
        };
        let full = terrain(
            "volcanic",
            Some(Strata {
                amount: 0.42,
                steps: 17.0,
                tilt: -0.3,
            }),
            Some(ErosionFilter::default()),
            Some(Vegetation::default()),
            vec![stroke.clone()],
        );
        // …and the same terrain with every optional operator absent, which is
        // the case that used to go unrecorded.
        let bare = terrain("", None, None, None, Vec::new());
        let mut out = vec![
            Command::AddObject {
                name: "terrain".into(),
                kind: full.clone(),
                transform: Transform::default(),
            },
            Command::SetKind {
                id: ObjectId(1),
                kind: full,
            },
            Command::SetKind {
                id: ObjectId(1),
                kind: bare,
            },
            Command::Paint {
                id: ObjectId(1),
                strokes: vec![stroke],
            },
            Command::SetSky {
                sky: Sky::default(),
            },
            Command::SetTransform {
                id: ObjectId(2),
                transform: Transform {
                    translation: [1.25, -0.5, 0.125],
                    ..Transform::default()
                },
            },
            Command::RemoveObject { id: ObjectId(3) },
            Command::DuplicateObject { id: ObjectId(3) },
            Command::RenameObject {
                id: ObjectId(3),
                name: "north ridge".into(),
            },
            Command::SetHidden {
                id: ObjectId(3),
                hidden: true,
            },
            Command::SetLocked {
                id: ObjectId(3),
                locked: false,
            },
        ];
        // Every object kind, added and set — the two sides of `lift_kind`.
        for kind in [
            ObjectKind::water(0.3),
            ObjectKind::GroundPlane,
            ObjectKind::Sphere,
            ObjectKind::Cube,
            ObjectKind::Cylinder,
            ObjectKind::Cone,
            ObjectKind::Torus,
            ObjectKind::PointLight {
                color: [1.0; 3],
                intensity: 1.0,
            },
            ObjectKind::Camera { fov_deg: 50.0 },
        ] {
            out.push(Command::AddObject {
                name: "x".into(),
                kind: kind.clone(),
                transform: Transform::default(),
            });
            out.push(Command::SetKind {
                id: ObjectId(9),
                kind,
            });
        }
        out
    }

    /// The property that replaces "best-effort": **every line a transcript
    /// contains is either a comment or a line of the language**, and it means
    /// the same thing after a trip through the parser.
    ///
    /// Stated as a fixed point of the transcript form rather than as equality
    /// of actions, because the transcript rounds on purpose — so what has to
    /// hold is that rounding once is rounding for good. It is the line-level
    /// version of `a_replayed_transcript_is_a_fixed_point`, and it holds for
    /// every command shape rather than for one terrain.
    ///
    /// This could not be stated before. `echo` wrote strings directly, so the
    /// only available check was "does it parse into *something*" — which an
    /// unparseable line passed anyway, by falling through to the keyword
    /// engine and matching a stray word.
    #[test]
    fn every_transcript_line_is_a_line_of_the_language() {
        for cmd in every_command() {
            for said in lift(&cmd) {
                let Say::Do(action) = said else { continue };
                let line = print_action_with(&action, Precision::Transcript);
                let back = crate::parse_line(&line)
                    .unwrap_or_else(|e| {
                        panic!("`{line}` is in a transcript and does not parse: {e}")
                    })
                    .unwrap_or_else(|| panic!("`{line}` is in a transcript and parses to nothing"));
                assert_eq!(
                    print_action_with(&back, Precision::Transcript),
                    line,
                    "`{line}` came back meaning something else"
                );
            }
        }
    }

    /// A terrain with no palette chosen — the serde default, and what the boot
    /// scene has — used to echo `material ` with nothing after it. That line
    /// does not parse; it fell through to the keyword engine, which found the
    /// word `material` and did nothing with it. The transcript now records what
    /// is actually *drawn*, which for an unset name is verdant.
    #[test]
    fn a_terrain_with_no_palette_still_echoes_a_palette() {
        let lines = echo_kind_lines(
            &ObjectKind::Terrain {
                source: burysu_core::TerrainSource::Procedural(Default::default()),
                size: 256,
                height_scale: 0.55,
                material: String::new(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
            false,
        );
        assert!(
            lines.iter().any(|l| l == "material verdant"),
            "no palette line in {lines:?}"
        );
    }

    /// Bedding was the last operator still recorded only when it was *on*, so
    /// a script that took the beds away replayed with whatever beds were
    /// already in the scene. The filter and the plants had both been fixed;
    /// this one was invisible because the lines it should have written were
    /// simply absent.
    #[test]
    fn taking_the_bedding_away_is_recorded() {
        use burysu_core::{Document, Strata, Transform};
        let bedded = |strata| ObjectKind::Terrain {
            source: burysu_core::TerrainSource::Procedural(Default::default()),
            size: 256,
            height_scale: 0.55,
            material: "verdant".into(),
            strata,
            erosion: None,
            vegetation: None,
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
        };
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: bedded(Some(Strata {
                amount: 0.5,
                steps: 12.0,
                tilt: 0.2,
            })),
            transform: Transform::default(),
        })
        .unwrap();
        // The script says "no bedding". Replayed onto the bedded scene, it has
        // to take them away.
        let script = echo(&Command::SetKind {
            id: doc.scene.objects[0].id,
            kind: bedded(None),
        })
        .join("\n");
        for line in script.lines() {
            for c in plan(line, &doc.scene).compiled.commands {
                doc.dispatch(c).unwrap();
            }
        }
        let ObjectKind::Terrain { strata, .. } = &doc.scene.objects[0].kind else {
            unreachable!()
        };
        assert!(
            strata.is_none(),
            "the beds survived a script that had none:\n{script}"
        );
    }

    /// Adding water and moving water are different acts, and the transcript
    /// used to write both as a move. Replayed onto a dry scene that is a
    /// no-op — so a script that built a lake rebuilt a desert.
    #[test]
    fn adding_water_is_recorded_as_adding_water() {
        use burysu_core::{Document, Transform};
        let mut dry = Document::default();
        dry.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: ObjectKind::Terrain {
                source: burysu_core::TerrainSource::Procedural(Default::default()),
                size: 256,
                height_scale: 0.55,
                material: "verdant".into(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
            transform: Transform::default(),
        })
        .unwrap();
        let script = echo(&Command::AddObject {
            name: "water".into(),
            kind: ObjectKind::water(0.375),
            transform: Transform::default(),
        })
        .join("\n");
        for line in script.lines() {
            for c in plan(line, &dry.scene).compiled.commands {
                dry.dispatch(c).unwrap();
            }
        }
        let levels: Vec<f32> = dry
            .scene
            .objects
            .iter()
            .filter_map(|o| match o.kind {
                ObjectKind::WaterPlane { level, .. } => Some(level),
                _ => None,
            })
            .collect();
        assert_eq!(levels.len(), 1, "replaying {script:?} gave {levels:?}");
        assert!((levels[0] - 0.375).abs() <= 5e-4, "at {}", levels[0]);
    }

    #[test]
    fn move_and_remove_echo_by_id() {
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "cube".into(),
            kind: ObjectKind::Cube,
            transform: Default::default(),
        })
        .unwrap();
        assert_eq!(
            echo(&Command::RemoveObject {
                id: burysu_core::ObjectId(0)
            }),
            vec!["remove #0"]
        );
    }

    /// The one that matters: a scene the user actually built, saved as a
    /// `.muse` script and replayed, must come back the same scene.
    ///
    /// This was not true and the old round-trip test could not see it — it
    /// checked four hand-written lines and asserted only that *something*
    /// parsed. Every Lab slider and every preset click writes through
    /// `SetKind`, and `echo` was reducing that to two lines: the generator and
    /// the palette. Landform, bedding, the whole erosion filter, the plants,
    /// the seed and the octaves were all dropped, so a saved island replayed
    /// as plain hills.
    #[test]
    fn a_built_terrain_survives_being_saved_and_replayed() {
        use burysu_core::{
            Command, Document, ErosionFilter, ErosionShape, ErosionZone, LandShape, Landform,
            NoiseKind, NoiseParams, ObjectKind, Strata, TerrainSource, Transform, Vegetation,
        };

        let built = ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams {
                kind: NoiseKind::DiamondSquare,
                seed: 4242,
                landform: Landform {
                    shape: LandShape::Crater,
                    amount: 0.9,
                    radius: 0.58,
                    warp: 0.3,
                },
                ..NoiseParams::default()
            }),
            size: 512,
            height_scale: 0.45,
            material: "volcanic".into(),
            strata: Some(Strata {
                amount: 0.62,
                steps: 13.0,
                tilt: -0.4,
            }),
            // Three bands that disagree, one of them switched off — the
            // transcript has to carry all of it, not just the first band.
            erosion: Some(ErosionFilter {
                scale: 0.14,
                treeline: 0.41,
                snowline: 0.83,
                zones: [
                    ErosionZone {
                        on: false,
                        shape: ErosionShape {
                            strength: 0.2,
                            flat_guard: 1.4,
                            sediment: 0.85,
                            ..ErosionShape::default()
                        },
                    },
                    ErosionZone {
                        on: true,
                        shape: ErosionShape {
                            strength: 0.9,
                            flat_guard: 0.7,
                            sediment: 0.45,
                            ..ErosionShape::default()
                        },
                    },
                    ErosionZone {
                        on: true,
                        shape: ErosionShape {
                            strength: 1.3,
                            flat_guard: 0.2,
                            sediment: 0.1,
                            ..ErosionShape::default()
                        },
                    },
                ],
                ..ErosionFilter::default()
            }),
            vegetation: Some(Vegetation {
                density: 0.4,
                scale: 1.6,
                bare_flats: 0.65,
                steep_limit: 1.25,
            }),
            thermal_passes: 0,
            hydraulic_passes: 0,
            paint: Vec::new(),
        };

        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: built.clone(),
            transform: Transform::default(),
        })
        .unwrap();
        let script = echo(&Command::SetKind {
            id: doc.scene.objects[0].id,
            kind: built.clone(),
        })
        .join("\n");

        // Replay onto a fresh scene that already has a terrain, as the app
        // does — a `.muse` script edits the boot scene.
        let mut fresh = Document::default();
        fresh
            .dispatch(Command::AddObject {
                name: "terrain".into(),
                kind: ObjectKind::Terrain {
                    source: TerrainSource::Procedural(NoiseParams::default()),
                    size: 256,
                    height_scale: 0.55,
                    material: String::new(),
                    strata: None,
                    erosion: None,
                    vegetation: None,
                    thermal_passes: 0,
                    hydraulic_passes: 0,
                    paint: Vec::new(),
                },
                transform: Transform::default(),
            })
            .unwrap();
        for line in script.lines() {
            let plan = crate::plan(line, &fresh.scene);
            assert!(
                plan.understood,
                "replaying {line:?} was not understood (script:\n{script})"
            );
            for c in plan.compiled.commands {
                fresh.dispatch(c).unwrap();
            }
        }

        let ObjectKind::Terrain {
            source,
            material,
            strata,
            erosion,
            vegetation,
            ..
        } = &fresh.scene.objects[0].kind
        else {
            unreachable!()
        };
        let TerrainSource::Procedural(p) = source else {
            panic!("replay lost the generator")
        };
        assert_eq!(p.kind, NoiseKind::DiamondSquare, "generator ({script})");
        assert_eq!(p.seed, 4242, "seed");
        assert_eq!(p.landform.shape, LandShape::Crater, "landform shape");
        assert!((p.landform.radius - 0.58).abs() < 1e-2, "landform radius");
        assert_eq!(material, "volcanic");
        let st = strata.expect("bedding lost");
        assert!((st.amount - 0.62).abs() < 1e-2 && (st.steps - 13.0).abs() < 0.1);
        let e = erosion.expect("erosion filter lost");
        assert!((e.treeline - 0.41).abs() < 1e-2, "treeline");
        assert!((e.snowline - 0.83).abs() < 1e-2, "snowline");
        assert!((e.scale - 0.14).abs() < 1e-2, "gully size");
        let want = [
            (false, 0.2, 1.4, 0.85),
            (true, 0.9, 0.7, 0.45),
            (true, 1.3, 0.2, 0.1),
        ];
        for (b, (on, strength, guard, sediment)) in want.into_iter().enumerate() {
            let z = e.zones[b];
            assert_eq!(z.on, on, "band {b} switch ({script})");
            assert!(
                (z.shape.strength - strength).abs() < 1e-2,
                "band {b} strength"
            );
            assert!((z.shape.flat_guard - guard).abs() < 1e-2, "band {b} guard");
            assert!(
                (z.shape.sediment - sediment).abs() < 1e-2,
                "band {b} sediment"
            );
        }
        let v = vegetation.expect("plants lost");
        assert!((v.density - 0.4).abs() < 1e-2 && (v.scale - 1.6).abs() < 1e-2);
    }

    /// The rounding is a decision, so it gets a test rather than a promise.
    ///
    /// Two claims. **It is small**: every normalized parameter comes back
    /// within 5·10⁻⁴ of what was recorded, from values chosen to be as
    /// awkward as the format allows — seven decimals, none of them near a
    /// round number. **It does not accumulate**: recording, replaying and
    /// recording again produces a byte-identical script. That second half is
    /// the one worth having. A lossy format that is *not* a fixed point loses
    /// a little more every time someone loads a script and saves it, and the
    /// loss is invisible until it isn't.
    #[test]
    fn a_replayed_transcript_is_a_fixed_point() {
        use burysu_core::{
            Command, Document, ErosionFilter, ErosionShape, ErosionZone, NoiseParams, ObjectKind,
            Strata, TerrainSource, Transform, Vegetation,
        };

        let awkward = ObjectKind::Terrain {
            source: TerrainSource::Procedural(NoiseParams {
                seed: 90210,
                ..NoiseParams::default()
            }),
            size: 256,
            height_scale: 0.4567891,
            material: "arctic".into(),
            strata: Some(Strata {
                amount: 0.1234567,
                steps: 17.0,
                tilt: -0.7654321,
            }),
            erosion: Some(ErosionFilter {
                scale: 0.1234567,
                treeline: 0.3456789,
                snowline: 0.7654321,
                blend: 0.0654321,
                zones: [ErosionZone {
                    on: true,
                    shape: ErosionShape {
                        strength: 1.2345678,
                        flat_guard: 0.8765432,
                        sediment: 0.2345678,
                        ..ErosionShape::default()
                    },
                }; 3],
                ..ErosionFilter::default()
            }),
            vegetation: Some(Vegetation {
                density: 1.2345678,
                scale: 1.4567891,
                bare_flats: 0.3456789,
                steep_limit: 1.1234567,
            }),
            thermal_passes: 23,
            hydraulic_passes: 41,
            paint: Vec::new(),
        };

        // A fresh document with a boot terrain, then the script replayed onto
        // it — exactly what `load` does.
        let replay = |script: &str| {
            let mut doc = Document::default();
            doc.dispatch(Command::AddObject {
                name: "terrain".into(),
                kind: ObjectKind::Terrain {
                    source: TerrainSource::Procedural(NoiseParams::default()),
                    size: 256,
                    height_scale: 0.55,
                    material: String::new(),
                    strata: None,
                    erosion: None,
                    vegetation: None,
                    thermal_passes: 0,
                    hydraulic_passes: 0,
                    paint: Vec::new(),
                },
                transform: Transform::default(),
            })
            .unwrap();
            for line in script.lines() {
                let plan = crate::plan(line, &doc.scene);
                assert!(plan.understood, "replaying {line:?} was not understood");
                for c in plan.compiled.commands {
                    doc.dispatch(c).unwrap();
                }
            }
            doc
        };

        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: awkward.clone(),
            transform: Transform::default(),
        })
        .unwrap();
        let first = echo(&Command::SetKind {
            id: doc.scene.objects[0].id,
            kind: awkward.clone(),
        })
        .join("\n");

        let replayed = replay(&first);
        let second = echo(&Command::SetKind {
            id: replayed.scene.objects[0].id,
            kind: replayed.scene.objects[0].kind.clone(),
        })
        .join("\n");

        // `erode` is a post-op, not a command: it compiles to GPU passes that
        // the platform layer runs, and it is the *running* of them that writes
        // the pass count back onto the terrain. A document-only replay has no
        // GPU, so those two lines cannot survive this harness — they survive
        // the app, where `erode_by` performs them. Everything that is a
        // document edit is compared; the two lines are checked for presence
        // instead, which is what this test can honestly say about them.
        let chain = |s: &str| {
            s.lines()
                .filter(|l| !l.starts_with("erode "))
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert_eq!(
            chain(&first),
            chain(&second),
            "the transcript is not a fixed point — every save/load loses a little more"
        );
        assert!(
            first.contains("erode thermal passes=23")
                && first.contains("erode hydraulic passes=41"),
            "the simulated passes went unrecorded:\n{first}"
        );

        // …and the loss on the first pass is the rounding and nothing else.
        let ObjectKind::Terrain {
            height_scale,
            strata,
            erosion,
            vegetation,
            ..
        } = &replayed.scene.objects[0].kind
        else {
            unreachable!()
        };
        let near = |got: f32, want: f32, what: &str| {
            assert!(
                (got - want).abs() <= 5e-4,
                "{what}: {got} is further than 5e-4 from {want}\n{first}"
            );
        };
        near(*height_scale, 0.4567891, "height scale");
        let st = strata.expect("bedding lost");
        near(st.amount, 0.1234567, "bedding amount");
        near(st.tilt, -0.7654321, "bedding dip");
        let e = erosion.expect("filter lost");
        near(e.scale, 0.1234567, "gully size");
        near(e.treeline, 0.3456789, "treeline");
        near(e.snowline, 0.7654321, "snowline");
        near(e.blend, 0.0654321, "blend");
        for (b, z) in e.zones.iter().enumerate() {
            near(z.shape.strength, 1.2345678, &format!("band {b} strength"));
            near(z.shape.flat_guard, 0.8765432, &format!("band {b} protect"));
            near(z.shape.sediment, 0.2345678, &format!("band {b} sediment"));
        }
        let v = vegetation.expect("plants lost");
        near(v.density, 1.2345678, "plant density");
        near(v.scale, 1.4567891, "plant size");
        near(v.bare_flats, 0.3456789, "bare flats");
        near(v.steep_limit, 1.1234567, "steep limit");
    }

    /// A transcript of water level changes must not stack planes. It did: both
    /// the add and the move echoed as `water`, which always adds.
    #[test]
    fn moving_the_water_does_not_stack_planes() {
        use burysu_core::{Command, Document, ObjectKind, Transform};

        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "water".into(),
            kind: ObjectKind::water(0.3),
            transform: Transform::default(),
        })
        .unwrap();
        let id = doc.scene.objects[0].id;
        let line = echo(&Command::SetKind {
            id,
            kind: ObjectKind::water(0.6),
        })
        .join("\n");

        let plan = crate::plan(&line, &doc.scene);
        for c in plan.compiled.commands {
            doc.dispatch(c).unwrap();
        }
        let planes = doc
            .scene
            .objects
            .iter()
            .filter(|o| matches!(o.kind, ObjectKind::WaterPlane { .. }))
            .count();
        assert_eq!(planes, 1, "replaying {line:?} added a second plane");
    }
}
