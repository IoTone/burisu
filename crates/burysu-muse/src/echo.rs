//! Reverse rendering: an engine [`Command`] → the DSL line(s) that would
//! recreate it (docs/ASSISTANT.md §3, "the console can echo it as a DSL
//! line — a free macro recorder"). Best-effort and re-parseable for the
//! common verbs, so a recorded transcript replays as a `.muse` script.

use burysu_core::{Command, NoiseKind, ObjectKind, TerrainSource};

use crate::dsl::Zone;

/// DSL line(s) recreating `cmd`. Usually one; terrain edits emit a shape
/// line plus a material line so both re-apply on replay.
pub fn echo(cmd: &Command) -> Vec<String> {
    match cmd {
        Command::AddObject { kind, .. } => echo_kind(kind),
        Command::SetKind { kind, .. } => echo_kind(kind),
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

fn echo_kind(kind: &ObjectKind) -> Vec<String> {
    match kind {
        ObjectKind::Terrain {
            source,
            size,
            material,
            strata,
            erosion,
            vegetation,
            ..
        } => {
            let mut lines = Vec::new();
            match source {
                TerrainSource::Procedural(p) => {
                    let scale = if *size >= 512 { "large" } else { "medium" };
                    lines.push(format!(
                        "terrain {} scale={scale} seed={}",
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
            lines
        }
        // `level`, not `water`: the latter *adds* a plane, so a transcript of
        // three level changes replayed as three sheets of water.
        ObjectKind::WaterPlane { level } => vec![format!("level level={level:.3}")],
        other => vec![format!("add {}", kind_word(other))],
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
