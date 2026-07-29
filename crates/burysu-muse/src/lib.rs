//! burysu-muse: the Muse assistant's language core (docs/ASSISTANT.md).
//!
//! Three layers, all GPU-free and native-tested:
//! - [`dsl`] — the Scene Intent DSL: a closed, versioned, *semantic*
//!   vocabulary ([`Action`]).
//! - [`parse`] — the human-typable surface syntax (typed DSL / REPL), with
//!   [`print`] as its inverse: the canonical line for an action, so the
//!   language can be checked against itself and shown back to the person
//!   typing it.
//! - [`interpret`] — the Tier-0 natural-language engine (keywords, no model).
//! - [`compile`] — lowers actions to engine [`Command`](burysu_core::Command)s,
//!   resolving semantics ("valley_floor", "large") against the live scene.
//!
//! [`plan`] is the one-call entry the app uses: it auto-detects typed DSL vs
//! natural language, then compiles. Optional LLM tiers (later) emit the same
//! `Action`s and reuse [`compile`] and the whole undo/validation story.

pub mod compile;
pub mod dsl;
pub mod echo;
pub mod interpret;
pub mod parse;
pub mod print;

pub use compile::{compile, compile_with, Compiled};
pub use dsl::{Action, DSL_VERSION, VOCABULARY};
pub use echo::{echo, lift, Say};
pub use interpret::{interpret, Interpretation};
pub use parse::{parse_line, parse_program, ParseError};
pub use print::{print_action, print_action_with, print_program, Precision};

use burysu_core::{Heightmap, Scene};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Parsed as typed surface-syntax DSL.
    Dsl,
    /// Interpreted from natural language (Tier 0).
    Nl,
    /// Emitted by an optional LLM tier and schema-validated on the way in.
    Llm,
}

/// A resolved plan: the actions, how they were obtained, the compiled
/// commands + post-ops, and the content words matched (for the plan card).
#[derive(Debug, Clone)]
pub struct Plan {
    pub source: Source,
    pub actions: Vec<Action>,
    pub compiled: Compiled,
    pub matched: Vec<String>,
    pub understood: bool,
}

/// Turn a line of input — typed DSL or a natural-language phrase — into a
/// compiled plan against the current scene. Typed DSL is tried first; any
/// parse failure falls through to the Tier-0 interpreter (so free text like
/// "mountains and a lake" just works).
pub fn plan(text: &str, scene: &Scene) -> Plan {
    plan_with(text, scene, None)
}

/// [`plan`], but with the terrain **as displayed** — the heights read back off
/// the GPU. Scene-relative vocabulary ("valley_floor", "deep") is a percentile
/// of the terrain, and the terrain the user is looking at has been through the
/// erosion filter and the simulated passes. See [`compile_with`].
pub fn plan_with(text: &str, scene: &Scene, displayed: Option<&Heightmap>) -> Plan {
    if let Ok(actions) = parse_program(text) {
        if !actions.is_empty() {
            let matched = actions.iter().map(Action::describe).collect();
            return Plan {
                source: Source::Dsl,
                compiled: compile_with(&actions, scene, displayed),
                matched,
                understood: true,
                actions,
            };
        }
    }
    let interp = interpret(text);
    Plan {
        source: Source::Nl,
        compiled: compile_with(&interp.actions, scene, displayed),
        actions: interp.actions,
        matched: interp.matched,
        understood: interp.understood,
    }
}

/// Validate and compile actions that came from somewhere other than our own
/// parser — an LLM tier (FR-AST-3).
///
/// The whole safety argument for the optional tiers rests here: a model's
/// output is JSON in a closed vocabulary, it is parsed by serde before
/// anything sees it, and from that point it is the *same* `Action` values the
/// offline parser produces, compiled by the same deterministic code. There is
/// no path by which a model reaches the document directly.
pub fn plan_from_json(
    json: &str,
    scene: &Scene,
    displayed: Option<&Heightmap>,
) -> Result<Plan, String> {
    let actions: Vec<Action> =
        serde_json::from_str(json).map_err(|e| format!("not valid Scene Intent DSL: {e}"))?;
    if actions.is_empty() {
        return Err("no actions".into());
    }
    let matched = actions.iter().map(Action::describe).collect();
    Ok(Plan {
        source: Source::Llm,
        compiled: compile_with(&actions, scene, displayed),
        matched,
        understood: true,
        actions,
    })
}

/// A REPL line, classified. Control directives are handled by the host (they
/// touch document history or selection, or just query); everything else is a
/// [`plan`] over the current scene. This is the control language an external
/// process drives the engine with — one line in, one structured result out.
#[derive(Debug, Clone, PartialEq)]
pub enum Repl {
    Undo,
    Redo,
    /// Enumerate the scene's objects.
    List,
    /// Print the command reference.
    Help,
    /// Select an object by id, or clear the selection (`None`).
    Select(Option<u32>),
    /// A compose/edit line to run through [`plan`] (typed DSL or NL).
    Plan(String),
}

/// Classify a REPL line. Control directives (undo/redo/list/help/select) are
/// matched first; anything else is a plan.
pub fn repl_parse(line: &str) -> Repl {
    let t = line.trim();
    let mut words = t.split_whitespace();
    let head = words.next().unwrap_or("").to_ascii_lowercase();
    match head.as_str() {
        "undo" => Repl::Undo,
        "redo" => Repl::Redo,
        "list" | "ls" | "objects" => Repl::List,
        "help" | "commands" => Repl::Help,
        "select" | "sel" => {
            let arg = words.next().unwrap_or("");
            if arg.is_empty() || arg.eq_ignore_ascii_case("none") {
                Repl::Select(None)
            } else {
                Repl::Select(parse::parse_id(arg))
            }
        }
        _ => Repl::Plan(t.to_string()),
    }
}

/// The one-line command reference shown by `help`.
pub const HELP: &str = "\
scenes:   preset alpine|foothills|canyon|monument|island|fjord|ashfields|moonscape
compose:  terrain <style> [scale=..] [seed=..] · water [level=..] · sky <preset>
          material <name> · <shape> [xN] · clear
shape:    structure island|coast|rift|dome|crater|plain [amount=] [size=] [warp=]
          bedding [off] [amount=] [beds=] [dip=]
          filter [off] [gully=] [lower=] [upper=]
          filter zone=valley|hillside|summit [on|off] [strength=] [protect=]
                 [sediment=]   (gully size is one setting for the whole map)
          plants [off] [density=] [size=] [bare=] [steep=]
                 (bare: leave the flats bare · steep: where they give up a slope)
          erode [thermal|hydraulic] [light|medium|heavy] [passes=N]
paint:    paint ground|smooth [radius=] [hardness=] [flow=] [plus|minus]
                u,v u,v ...
          paint clear [target]   (two signed brushes: ground raises and
                carves, smooth softens and sharpens)
water:    level level=0.4 · level deep   (moves it; `water` adds one)
camera:   flyby [orbit|flyover|through_valley] [duration=12s] · orbit
objects:  list · select <id|none> · move <id> [to|by] x y z · remove <id>
          duplicate <id> · rename <id> <name> · hide/show <id> · lock/unlock <id>
history:  undo · redo
natural:  or just describe it — \"mountains and a lake\", \"a moonscape at dusk\"";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsl::*;
    use burysu_core::{Command, Document, Heightmap, ObjectKind, Transform};

    fn scene_with_default_terrain() -> Scene {
        // The app always boots with a terrain; mirror that for compile tests.
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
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
            transform: Default::default(),
        })
        .unwrap();
        doc.scene
    }

    // ---- Tier-0 interpreter: the headline phrases ----

    #[test]
    fn headline_mountains_and_a_lake() {
        let i = interpret("I want mountains and a lake");
        assert!(i.understood);
        assert_eq!(
            i.actions,
            vec![
                Action::Terrain {
                    style: Style::Mountains,
                    scale: Scale::Medium,
                    seed: None,
                    height: None
                },
                Action::Water {
                    level: Level::ValleyFloor,
                    shore: None
                },
            ]
        );
    }

    #[test]
    fn headline_moonscape() {
        let i = interpret("give me a moonscape");
        assert_eq!(
            i.actions,
            vec![Action::Terrain {
                style: Style::Moonscape,
                scale: Scale::Medium,
                seed: None,
                height: None
            }]
        );
    }

    #[test]
    fn headline_flyby_is_exclusive() {
        // "through the mountain" must NOT also build terrain.
        let i = interpret("make a render flyby through the mountain");
        assert_eq!(
            i.actions,
            vec![Action::Flyby {
                kind: FlybyKind::ThroughValley,
                duration_s: 12.0
            }]
        );
    }

    #[test]
    fn understands_a_spread_of_phrases() {
        type Check = dyn Fn(&[Action]) -> bool;
        let cases: &[(&str, &Check)] = &[
            ("towering snowy peaks", &|a| {
                matches!(
                    a,
                    [Action::Terrain {
                        style: Style::Snowy,
                        scale: Scale::Large,
                        ..
                    }]
                )
            }),
            ("a gentle desert with dunes", &|a| {
                matches!(
                    a[0],
                    Action::Terrain {
                        style: Style::Dunes,
                        scale: Scale::Small,
                        ..
                    }
                )
            }),
            ("rolling hills at dusk", &|a| {
                a.contains(&Action::Sky {
                    preset: SkyPreset::Dusk,
                }) && matches!(
                    a[0],
                    Action::Terrain {
                        style: Style::Hills,
                        ..
                    }
                )
            }),
            ("erode it heavily with rain", &|a| {
                a == [Action::Erode {
                    kind: Erosion::Hydraulic,
                    amount: Amount::Heavy,
                    passes: None,
                }]
            }),
            ("add three spheres", &|a| {
                a == [Action::Object {
                    shape: Shape::Sphere,
                    count: 3,
                }]
            }),
            ("volcanic wasteland", &|a| {
                matches!(
                    a[0],
                    Action::Terrain {
                        style: Style::Volcano,
                        ..
                    }
                )
            }),
        ];
        for (text, check) in cases {
            let i = interpret(text);
            assert!(i.understood, "not understood: {text:?}");
            assert!(
                check(&i.actions),
                "wrong actions for {text:?}: {:?}",
                i.actions
            );
        }
    }

    #[test]
    fn gibberish_is_not_understood() {
        assert!(!interpret("qwerty zxcvb").understood);
    }

    // ---- surface DSL parser ----

    #[test]
    fn parses_typed_dsl() {
        assert_eq!(
            parse_line("terrain mountains scale=large seed=7").unwrap(),
            Some(Action::Terrain {
                style: Style::Mountains,
                scale: Scale::Large,
                seed: Some(7),
                height: None
            })
        );
        assert_eq!(
            parse_line("add a cube x3").unwrap(),
            Some(Action::Object {
                shape: Shape::Cube,
                count: 3
            })
        );
        assert_eq!(
            parse_line("sky dusk").unwrap(),
            Some(Action::Sky {
                preset: SkyPreset::Dusk
            })
        );
        assert_eq!(parse_line("# comment").unwrap(), None);
    }

    #[test]
    fn parse_errors_are_positional() {
        let e = parse_line("terrain bogus").unwrap_err();
        assert_eq!(e.at, 8); // points at `bogus`
    }

    // ---- compiler: DSL → engine commands ----

    #[test]
    fn compiles_mountains_and_lake_to_commands() {
        let scene = scene_with_default_terrain();
        let p = plan("mountains and a lake", &scene);
        assert_eq!(p.source, Source::Nl);
        // Reshape the existing terrain (SetKind), then add water (AddObject).
        assert!(matches!(p.compiled.commands[0], Command::SetKind { .. }));
        assert!(matches!(
            p.compiled.commands[1],
            Command::AddObject {
                kind: ObjectKind::WaterPlane { .. },
                ..
            }
        ));
        // The water sits at a resolved (non-default-sentinel) level.
        if let Command::AddObject {
            kind: ObjectKind::WaterPlane { level, .. },
            ..
        } = &p.compiled.commands[1]
        {
            assert!(*level > 0.0 && *level < 1.0);
        }
    }

    #[test]
    fn moonscape_bundles_terrain_and_night_sky() {
        let scene = scene_with_default_terrain();
        let p = plan("moonscape", &scene);
        // SetKind (diamond-square + volcanic) then SetSky night.
        assert!(matches!(p.compiled.commands[0], Command::SetKind { .. }));
        assert!(
            matches!(&p.compiled.commands[1], Command::SetSky { sky } if sky.preset == "night"),
            "moonscape should set a night sky: {:?}",
            p.compiled.commands
        );
    }

    /// Naming a band narrows what the line touches — and nothing else. The
    /// two failure modes worth pinning are the obvious one (the edit leaks
    /// into the other bands) and the quiet one (retuning a band that is off
    /// switches it back on, so a person who turned the lowlands off finds them
    /// eroding again the next time they touch a slider).
    #[test]
    fn a_named_band_is_the_only_band_the_line_touches() {
        let mut scene = scene_with_default_terrain();
        let apply = |scene: &mut Scene, line: &str| {
            let p = plan(line, scene);
            assert!(p.understood, "{line:?} was not understood");
            let mut doc = Document::default();
            doc.scene = scene.clone();
            for c in p.compiled.commands {
                doc.dispatch(c).unwrap();
            }
            *scene = doc.scene;
        };
        let filter = |scene: &Scene| {
            let ObjectKind::Terrain { erosion, .. } = &scene.objects[0].kind else {
                unreachable!()
            };
            erosion.expect("filter lost")
        };

        apply(
            &mut scene,
            "filter zone=alpine strength=1.4 sediment=0.1 gully=0.05",
        );
        let e = filter(&scene);
        let d = burysu_core::ErosionShape::default();
        assert_eq!(e.zones[burysu_core::SUMMIT].shape.strength, 1.4);
        assert_eq!(e.zones[burysu_core::SUMMIT].shape.sediment, 0.1);
        // …and the gully size, which is not a band setting, landed on the
        // filter regardless of the zone the line named.
        assert_eq!(e.scale, 0.05);
        for b in [burysu_core::VALLEY, burysu_core::HILLSIDE] {
            assert_eq!(e.zones[b].shape.strength, d.strength, "band {b} moved");
            assert_eq!(e.zones[b].shape.sediment, d.sediment, "band {b} moved");
        }

        apply(&mut scene, "filter zone=lowland off");
        assert!(!filter(&scene).zones[burysu_core::VALLEY].on);
        // …and it stays off through a retune of its own numbers.
        apply(&mut scene, "filter zone=lowland strength=0.2");
        let e = filter(&scene);
        assert!(!e.zones[burysu_core::VALLEY].on, "retuning switched it on");
        assert_eq!(e.zones[burysu_core::VALLEY].shape.strength, 0.2);
        apply(&mut scene, "filter zone=lowland on");
        assert!(filter(&scene).zones[burysu_core::VALLEY].on);

        // No zone: all three at once, and `off` means the whole filter.
        apply(&mut scene, "filter strength=0.9");
        assert!(filter(&scene).zones.iter().all(|z| z.shape.strength == 0.9));
        apply(&mut scene, "filter off");
        let ObjectKind::Terrain { erosion, .. } = &scene.objects[0].kind else {
            unreachable!()
        };
        assert!(erosion.is_none(), "`filter off` left a filter behind");
    }

    #[test]
    fn erosion_becomes_a_post_op_not_a_command() {
        let scene = scene_with_default_terrain();
        let p = plan("erode it heavily", &scene);
        assert!(p.compiled.commands.is_empty());
        assert_eq!(p.compiled.erosions, vec![("thermal".to_string(), 80)]);
    }

    /// A flyby is a way of *looking* at the scene, not an edit: it produces
    /// no commands and nothing for undo to take back — only a post-op the
    /// platform layer performs by driving the camera.
    #[test]
    fn a_flyby_moves_the_camera_and_not_the_document() {
        let scene = scene_with_default_terrain();
        let p = plan("fly through the valley", &scene);
        assert!(p.compiled.commands.is_empty());
        assert!(p.compiled.notes.is_empty(), "{:?}", p.compiled.notes);
        assert_eq!(p.compiled.flyby, Some(("through_valley".to_string(), 12.0)));

        // …and the other two path kinds reach the same place.
        assert_eq!(
            plan("orbit the scene", &scene).compiled.flyby,
            Some(("orbit".to_string(), 12.0))
        );
        assert_eq!(
            plan("fly over the terrain", &scene).compiled.flyby,
            Some(("flyover".to_string(), 12.0))
        );
    }

    #[test]
    fn typed_dsl_program_round_trips_through_plan() {
        let scene = scene_with_default_terrain();
        let p = plan("terrain dunes scale=large\nsky clear-day\ncube x2", &scene);
        assert_eq!(p.source, Source::Dsl);
        assert_eq!(p.actions.len(), 3);
        // dunes SetKind, sky SetSky, two cube AddObjects.
        assert_eq!(p.compiled.commands.len(), 4);
    }

    #[test]
    fn repl_classifies_directives_vs_plans() {
        assert_eq!(repl_parse("undo"), Repl::Undo);
        assert_eq!(repl_parse("  redo "), Repl::Redo);
        assert_eq!(repl_parse("list"), Repl::List);
        assert_eq!(repl_parse("select 3"), Repl::Select(Some(3)));
        assert_eq!(repl_parse("select #7"), Repl::Select(Some(7)));
        assert_eq!(repl_parse("select none"), Repl::Select(None));
        assert_eq!(repl_parse("sel"), Repl::Select(None));
        assert_eq!(
            repl_parse("mountains and a lake"),
            Repl::Plan("mountains and a lake".into())
        );
        assert_eq!(
            repl_parse("terrain dunes"),
            Repl::Plan("terrain dunes".into())
        );
    }

    #[test]
    fn manipulation_verbs_compile_to_commands() {
        let mut scene = scene_with_default_terrain();
        // Add a cube so we have a movable, removable object with a known id.
        let id = {
            let mut doc = Document::new(scene.clone());
            let ev = doc
                .dispatch(Command::AddObject {
                    name: "cube".into(),
                    kind: ObjectKind::Cube,
                    transform: Transform::default(),
                })
                .unwrap();
            scene = doc.scene;
            match ev[0] {
                burysu_core::Event::ObjectAdded { id } => id.0,
                _ => unreachable!(),
            }
        };

        let p = plan(&format!("move #{id} to 1 2 3"), &scene);
        assert_eq!(
            p.compiled.commands,
            vec![Command::SetTransform {
                id: burysu_core::ObjectId(id),
                transform: Transform {
                    translation: [1.0, 2.0, 3.0],
                    ..Transform::default()
                },
            }]
        );

        let p = plan(&format!("move #{id} by 0.5 0 0"), &scene);
        assert!(matches!(
            p.compiled.commands[0],
            Command::SetTransform { transform, .. } if transform.translation == [0.5, 0.0, 0.0]
        ));

        let p = plan(&format!("remove {id}"), &scene);
        assert_eq!(
            p.compiled.commands,
            vec![Command::RemoveObject {
                id: burysu_core::ObjectId(id)
            }]
        );

        // Referencing a missing object is a note, not a command.
        let p = plan("remove 999", &scene);
        assert!(p.compiled.commands.is_empty());
        assert_eq!(p.compiled.notes.len(), 1);
    }

    #[test]
    fn every_action_serializes_to_stable_json() {
        let a = Action::Terrain {
            style: Style::Moonscape,
            scale: Scale::Large,
            seed: Some(3),
            height: None,
        };
        let json = serde_json::to_string(&a).unwrap();
        assert_eq!(
            json,
            r#"{"op":"terrain","style":"moonscape","scale":"large","seed":3}"#
        );
        assert_eq!(serde_json::from_str::<Action>(&json).unwrap(), a);
    }

    /// The level a compiled plan actually places its water at.
    fn water_level(c: &Compiled) -> f32 {
        c.commands
            .iter()
            .find_map(|cmd| match cmd {
                Command::AddObject {
                    kind: ObjectKind::WaterPlane { level, .. },
                    ..
                } => Some(*level),
                _ => None,
            })
            .expect("plan placed no water")
    }

    /// Stand-in for a GPU readback: the same landform after erosion has cut
    /// the valleys down into it. Squaring a [0,1] map moves mass downward
    /// without reordering anything, which is the shape of what erosion and
    /// hydraulic transport do to the low end of the histogram.
    fn as_displayed() -> Heightmap {
        let mut hm = Heightmap::generate(128, &Default::default());
        for h in &mut hm.data {
            *h *= *h;
        }
        hm
    }

    /// "valley_floor" is a percentile of *the terrain*, and the terrain is
    /// whatever is on screen — the generator's output after the erosion
    /// filter, the thermal and hydraulic passes, and any brush work. Resolving
    /// against a freshly generated heightmap instead puts the lake at the
    /// valley floor of a landscape nobody is looking at, which on eroded
    /// terrain leaves it visibly hanging above the valleys it was asked to
    /// fill.
    #[test]
    fn a_lake_fills_the_valleys_that_are_actually_there() {
        let scene = scene_with_default_terrain();
        let actions = [Action::Water {
            level: Level::ValleyFloor,
            shore: None,
        }];

        let from_generator = water_level(&compile(&actions, &scene));
        let from_screen = water_level(&compile_with(&actions, &scene, Some(&as_displayed())));

        assert!(
            from_screen < from_generator - 0.05,
            "the lake ignored the eroded terrain: {from_screen:.3} vs {from_generator:.3}"
        );
    }

    /// …but only while those heights still describe the scene. "mountains and
    /// a lake" replaces the terrain and *then* places water, so by the time
    /// the lake is resolved the readback is of a landform that no longer
    /// exists, and it has to be withdrawn.
    #[test]
    fn rebuilding_the_terrain_withdraws_the_readback() {
        let scene = scene_with_default_terrain();
        let actions = [
            Action::Terrain {
                style: Style::Mountains,
                scale: Scale::Medium,
                seed: Some(7),
                height: None,
            },
            Action::Water {
                level: Level::ValleyFloor,
                shore: None,
            },
        ];

        assert_eq!(
            water_level(&compile_with(&actions, &scene, Some(&as_displayed()))),
            water_level(&compile(&actions, &scene)),
            "the lake was placed at a percentile of the terrain it just replaced"
        );
    }
}
