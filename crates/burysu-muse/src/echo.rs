//! Reverse rendering: an engine [`Command`] → the DSL line(s) that would
//! recreate it (docs/ASSISTANT.md §3, "the console can echo it as a DSL
//! line — a free macro recorder"). Best-effort and re-parseable for the
//! common verbs, so a recorded transcript replays as a `.muse` script.
//!
//! **Rounded, on purpose.** This is not [`print`](crate::print), which writes
//! an `Action` at full round-trip precision because its reader is a parser. A
//! transcript's reader is a person: it is a script they open, read, edit and
//! re-run, and `move #3 to 0.10000000149011612 0 0.5` is not a line anyone
//! edits. So each number is written to the precision of the thing it describes
//! — three decimals for a normalized parameter (5·10⁻⁴, a twentieth of the
//! finest slider step in the product), four for a paint coordinate (a fifth of
//! a mask texel), one for a bed count, which is a count.
//!
//! The cost does not accumulate, which is the part that matters: rounding to a
//! fixed number of decimals is idempotent, so record → replay → record returns
//! the *same file* rather than drifting a decimal further each pass.
//! `a_replayed_transcript_is_a_fixed_point` holds both halves of that.

use burysu_core::{Command, NoiseKind, ObjectKind, Stroke, TerrainSource};

use crate::dsl::Zone;

/// DSL line(s) recreating `cmd`. Usually one; terrain edits emit a shape
/// line plus a material line so both re-apply on replay.
pub fn echo(cmd: &Command) -> Vec<String> {
    match cmd {
        Command::AddObject { kind, .. } => echo_kind(kind, true),
        Command::SetKind { kind, .. } => echo_kind(kind, false),
        // Absolute, not incremental: the command carries the whole stroke list,
        // so replaying it means starting from a clean sheet. Echoing only the
        // new strokes would double the painting every time a transcript was
        // replayed onto a scene that already had some.
        Command::Paint { strokes, .. } => {
            let mut lines = vec!["paint clear".to_string()];
            lines.extend(strokes.iter().map(print_stroke));
            lines
        }
        Command::SetSky { sky } => vec![format!("sky {}", sky.preset)],
        Command::SetTransform { id, transform } => {
            let t = transform.translation;
            vec![format!(
                "move #{} to {:.3} {:.3} {:.3}",
                id.0, t[0], t[1], t[2]
            )]
        }
        Command::RemoveObject { id } => vec![format!("remove #{}", id.0)],
        Command::DuplicateObject { id } => vec![format!("duplicate #{}", id.0)],
        Command::RenameObject { id, name } => vec![format!("rename #{} {name}", id.0)],
        Command::SetHidden { id, hidden } => {
            vec![format!(
                "{} #{}",
                if *hidden { "hide" } else { "show" },
                id.0
            )]
        }
        Command::SetLocked { id, locked } => {
            vec![format!(
                "{} #{}",
                if *locked { "lock" } else { "unlock" },
                id.0
            )]
        }
    }
}

/// One stroke as a line the parser can read back.
///
/// Four decimals on the coordinates: a mask texel is 1/512 ≈ 0.002 across, so
/// this resolves to a fifth of one. Three would have been enough and four is
/// free — the point is that the figure is chosen against the thing it has to
/// reproduce rather than being whatever `{:.3}` happened to be elsewhere.
fn print_stroke(s: &Stroke) -> String {
    let mut line = format!(
        "paint {} radius={:.4} hardness={:.3} flow={:.3}",
        s.target.word(),
        s.brush.radius,
        s.brush.hardness,
        s.brush.flow
    );
    for p in &s.points {
        line.push_str(&format!(" {:.4},{:.4}", p[0], p[1]));
    }
    line
}

/// `adding` distinguishes an `AddObject` from a `SetKind`.
///
/// Without it, changing a cube's payload echoed `add cube`, and replaying the
/// transcript grew an extra cube per edit. Terrain and water were already
/// special-cased into idempotent verbs; every other kind fell through the
/// catch-all, where the fix is not another verb but a comment: a primitive's
/// payload is its identity, so there is nothing to *set*.
fn echo_kind(kind: &ObjectKind, adding: bool) -> Vec<String> {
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
            let mut lines = Vec::new();
            match source {
                TerrainSource::Procedural(p) => {
                    let scale = if *size >= 512 { "large" } else { "medium" };
                    // `height=` as well as `scale=`: the scale word carries a
                    // resolution *and* an exaggeration, and only three of the
                    // latter, so a recorded transcript used to replay at
                    // whichever of the three was nearest the slider.
                    lines.push(format!(
                        "terrain {} scale={scale} seed={} height={height_scale:.3}",
                        noise_style(p.kind),
                        p.seed
                    ));
                    // The whole filter chain, because a transcript that only
                    // records the generator is a transcript of a different
                    // scene. This was the single worst defect the assistant
                    // audit found: every Lab slider and every preset click
                    // wrote a line describing something the user was not
                    // looking at, so a saved `.muse` script — documented as
                    // deterministic — replayed as plain mountains.
                    let lf = &p.landform;
                    if lf.shape != burysu_core::LandShape::Plain || lf.warp != 0.25 {
                        lines.push(format!(
                            "structure {} amount={:.3} size={:.3} warp={:.3}",
                            lf.shape.word(),
                            lf.amount,
                            lf.radius,
                            lf.warp
                        ));
                    }
                    if let Some(st) = strata {
                        lines.push(format!(
                            "bedding amount={:.3} beds={:.1} dip={:.3}",
                            st.amount, st.steps, st.tilt
                        ));
                    }
                }
                TerrainSource::ImportedPng { .. } => {
                    lines.push("# (imported heightmap — not re-derivable from DSL)".into());
                }
            }
            lines.push(format!("material {material}"));
            match erosion {
                Some(e) => {
                    // The shared controls first — this line is also what
                    // creates the filter on replay, so the band lines below it
                    // always have something to land on.
                    lines.push(format!(
                        "filter gully={:.3} concentration={:.3} treeline={:.3} \
                         snowline={:.3} blend={:.3}",
                        e.scale, e.altitude_bias, e.treeline, e.snowline, e.blend
                    ));
                    // Then one line per band, always, even where the three
                    // agree: a transcript that only printed the bands that
                    // differ would replay differently depending on what the
                    // defaults happened to be when it was read back.
                    for (z, band) in [Zone::Lowland, Zone::Montane, Zone::Alpine]
                        .into_iter()
                        .zip(e.zones)
                    {
                        lines.push(format!(
                            "filter zone={} {} strength={:.3} protect={:.3} sediment={:.3}",
                            z.word(),
                            if band.on { "on" } else { "off" },
                            band.shape.strength,
                            band.shape.flat_guard,
                            band.shape.sediment
                        ));
                    }
                }
                None => lines.push("filter off".into()),
            }
            match vegetation {
                Some(v) => lines.push(format!(
                    "plants density={:.3} size={:.3} bare={:.3} steep={:.3}",
                    v.density, v.scale, v.bare_flats, v.steep_limit
                )),
                None => lines.push("plants off".into()),
            }
            // The simulated passes, which the recorder used to drop entirely —
            // so a transcript of a scene with forty hydraulic passes replayed
            // with none, and the difference between the two is most of what the
            // valleys look like. Emitted as exact counts, not as light/medium/
            // heavy, since the sliders reach every value in between.
            for (word, n) in [("thermal", thermal_passes), ("hydraulic", hydraulic_passes)] {
                if *n > 0 {
                    lines.push(format!("erode {word} passes={n}"));
                }
            }
            // And the painting, which is part of the terrain like everything
            // else above it. `clear` first, because the strokes are an absolute
            // list — see the `Command::Paint` arm.
            if !paint.is_empty() {
                lines.push("paint clear".into());
                lines.extend(paint.iter().map(print_stroke));
            }
            lines
        }
        // `level`, not `water`: the latter *adds* a plane, so a transcript of
        // three level changes replayed as three sheets of water.
        ObjectKind::WaterPlane { level } => vec![format!("level level={level:.3}")],
        other if adding => vec![format!("add {}", kind_word(other))],
        other => vec![format!(
            "# ({} payload changed — nothing to re-apply)",
            kind_word(other)
        )],
    }
}

fn noise_style(k: NoiseKind) -> &'static str {
    match k {
        NoiseKind::Ridged => "mountains",
        NoiseKind::Fbm => "hills",
        NoiseKind::Billow => "dunes",
        // The parser has to be able to read this back. `midpoint` was not a
        // word it knew, so a moonscape's transcript failed to parse, fell
        // through to the natural-language engine, matched the bare word
        // `terrain`, and replayed as ridged mountains — silently.
        NoiseKind::DiamondSquare => "diamond_square",
    }
}

fn kind_word(kind: &ObjectKind) -> &'static str {
    match kind {
        ObjectKind::Terrain { .. } => "terrain",
        ObjectKind::WaterPlane { .. } => "water",
        ObjectKind::GroundPlane => "ground",
        ObjectKind::Sphere => "sphere",
        ObjectKind::Cube => "cube",
        ObjectKind::Cylinder => "cylinder",
        ObjectKind::Cone => "cone",
        ObjectKind::Torus => "torus",
        ObjectKind::PointLight { .. } => "light",
        ObjectKind::Camera { .. } => "camera",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan;
    use burysu_core::{Document, ObjectKind, Scene};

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
            let line = print_stroke(&stroke);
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
        let lines = echo_kind(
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
                altitude_bias: -0.5,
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
        assert!((e.altitude_bias + 0.5).abs() < 1e-2, "concentration");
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
                altitude_bias: 0.3456789,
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
        near(e.altitude_bias, 0.3456789, "concentration");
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
            kind: ObjectKind::WaterPlane { level: 0.3 },
            transform: Transform::default(),
        })
        .unwrap();
        let id = doc.scene.objects[0].id;
        let line = echo(&Command::SetKind {
            id,
            kind: ObjectKind::WaterPlane { level: 0.6 },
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
