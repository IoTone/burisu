//! Golden-utterance suite for the Tier-0 natural-language engine
//! (docs/ASSISTANT.md §8, FR-AST). These are the phrases the assistant
//! *promises* to handle offline, with no model — the interactive floor of the
//! feature. Tier 0 favours recall over precision, so most cases assert that the
//! expected actions are *present*; precision-critical phrases (flyby is
//! navigational, "erode it" must not build terrain, the "clear" vs "clear sky"
//! overload) assert the exact action set.
//!
//! Every positive phrase is also run end-to-end through `plan()` against a
//! scene to prove the interpreted actions actually compile.

use burysu_core::{Command, Document, LandShape, ObjectKind, Scene};
use burysu_muse::dsl::{Amount, Erosion, Level, Material, Scale, Shape, SkyPreset, Style};
use burysu_muse::{interpret, parse_line, plan, Action};

/// One expected fact about an interpretation. A case lists the facts that must
/// hold; matching is "contains" unless the case is marked exact.
#[derive(Clone, Copy)]
enum Want {
    /// Terrain of this style; `None` scale means "don't care".
    Terrain(Style, Option<Scale>),
    Water(Level),
    Sky(SkyPreset),
    Material(Material),
    Erode(Erosion, Amount),
    Object(Shape, u32),
    Flyby(burysu_muse::dsl::FlybyKind),
    Clear,
    /// A whole scene by name.
    Preset(&'static str),
    /// Large-scale structure of this shape.
    Structure(LandShape),
    /// Plants — `true` means "take them away".
    Plants(bool),
    /// Plants that keep off the flat ground.
    PlantsOnSlopes,
    Bedding,
}

struct Case {
    text: &'static str,
    wants: &'static [Want],
    /// When true, the interpretation must contain *exactly* these actions.
    exact: bool,
}

const fn c(text: &'static str, wants: &'static [Want]) -> Case {
    Case {
        text,
        wants,
        exact: false,
    }
}
const fn only(text: &'static str, wants: &'static [Want]) -> Case {
    Case {
        text,
        wants,
        exact: true,
    }
}

fn satisfied_by(want: &Want, a: &Action) -> bool {
    match (want, a) {
        (Want::Terrain(s, sc), Action::Terrain { style, scale, .. }) => {
            style == s && sc.map(|x| x == *scale).unwrap_or(true)
        }
        (Want::Water(l), Action::Water { level, .. }) => level == l,
        (Want::Sky(p), Action::Sky { preset }) => preset == p,
        (Want::Material(m), Action::Material { material }) => material == m,
        (Want::Erode(k, am), Action::Erode { kind, amount, .. }) => kind == k && amount == am,
        (Want::Object(sh, n), Action::Object { shape, count }) => shape == sh && count == n,
        (Want::Flyby(k), Action::Flyby { kind, .. }) => kind == k,
        (Want::Clear, Action::Clear) => true,
        (Want::Preset(n), Action::Preset { name }) => name == n,
        (Want::Structure(sh), Action::Structure { shape, .. }) => shape == sh,
        (Want::Plants(off), Action::Plants { off: o, .. }) => o == off,
        (Want::PlantsOnSlopes, Action::Plants { bare_flats, .. }) => {
            bare_flats.is_some_and(|b| b > 0.3)
        }
        (Want::Bedding, Action::Bedding { .. }) => true,
        _ => false,
    }
}

fn assert_case(case: &Case) {
    let i = interpret(case.text);
    assert!(i.understood, "not understood: {:?}", case.text);
    for want in case.wants {
        assert!(
            i.actions.iter().any(|a| satisfied_by(want, a)),
            "phrase {:?} — missing an expected action; got {:?}",
            case.text,
            i.actions
        );
    }
    if case.exact {
        assert_eq!(
            i.actions.len(),
            case.wants.len(),
            "phrase {:?} — expected exactly {} action(s), got {:?}",
            case.text,
            case.wants.len(),
            i.actions
        );
    }
}

// A scene that mirrors the app's boot state (there is always a terrain), so
// scene-relative resolution (water levels, repaint) has something to bind to.
fn boot_scene() -> Scene {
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

use burysu_muse::dsl::FlybyKind;

/// The corpus. Grouped by intent; ~100 phrases.
fn corpus() -> Vec<Case> {
    use Amount::*;
    use Erosion::*;
    use Level::*;
    use Material::*;
    use Shape::*;
    use SkyPreset::*;
    use Style::*;
    // Everything but Want::Material, which would collide with the dsl Material
    // enum; those few cases spell it `Want::Material(..)`.
    use Want::{
        Bedding, Clear, Erode, Flyby, Object, Plants, PlantsOnSlopes, Preset, Sky, Structure,
        Terrain, Water,
    };

    vec![
        // ---- terrain styles (alias coverage) ----
        only("mountains", &[Terrain(Mountains, None)]),
        only("a mountain range", &[Terrain(Mountains, None)]),
        only("alpine peaks", &[Terrain(Mountains, None)]),
        only("ridged terrain", &[Terrain(Mountains, None)]),
        only("rolling hills", &[Terrain(Hills, None)]),
        only("green hills", &[Terrain(Hills, None)]),
        only("a prairie", &[Terrain(Plains, None)]),
        only("flat plains", &[Terrain(Plains, None)]),
        // A plateau is a tableland, which is the bedded-rock landform and
        // not the flat one — the two differ by having cliffs.
        only("a plateau", &[Terrain(Mesa, None)]),
        only("mesas", &[Terrain(Mesa, None)]),
        only("red buttes", &[Terrain(Mesa, None)]),
        only("a canyon", &[Terrain(Canyon, None)]),
        only("badlands", &[Terrain(Canyon, None)]),
        only("a deep gorge", &[Terrain(Canyon, None)]),
        only("sand dunes", &[Terrain(Dunes, None)]),
        only("a desert", &[Terrain(Dunes, None)]),
        only("a moonscape", &[Terrain(Moonscape, None)]),
        only("the lunar surface", &[Terrain(Moonscape, None)]),
        only("cratered moon", &[Terrain(Moonscape, None)]),
        only("a volcano", &[Terrain(Volcano, None)]),
        only("volcanic wasteland", &[Terrain(Volcano, None)]),
        only("lava fields", &[Terrain(Volcano, None)]),
        only("snowy mountains", &[Terrain(Snowy, None)]),
        only("a glacier", &[Terrain(Snowy, None)]),
        // ---- scales ----
        only(
            "towering snowy peaks",
            &[Terrain(Snowy, Some(Scale::Large))],
        ),
        only("huge mountains", &[Terrain(Mountains, Some(Scale::Large))]),
        only("massive dunes", &[Terrain(Dunes, Some(Scale::Large))]),
        only("tall mountains", &[Terrain(Mountains, Some(Scale::Large))]),
        only("tiny hills", &[Terrain(Hills, Some(Scale::Small))]),
        only(
            "gentle rolling hills",
            &[Terrain(Hills, Some(Scale::Small))],
        ),
        only("a low plateau", &[Terrain(Mesa, Some(Scale::Small))]),
        // ---- whole scenes by name ----
        only("make it a fjord", &[Preset("fjord")]),
        only("an island", &[Preset("island")]),
        only("monument valley", &[Preset("monument")]),
        only("the ashfields preset", &[Preset("ashfields")]),
        only("foothills", &[Preset("foothills")]),
        // …but the words that are also terrain styles keep their older
        // meaning unless the phrase asks for a scene.
        only("a canyon", &[Terrain(Canyon, None)]),
        only("the canyon preset", &[Preset("canyon")]),
        // ---- the tunable layers ----
        c("a rift valley", &[Structure(LandShape::Rift)]),
        c("a caldera", &[Structure(LandShape::Crater)]),
        c("a coastline", &[Structure(LandShape::Coast)]),
        c("forested hills", &[Terrain(Hills, None), Plants(false)]),
        c("bare mountains", &[Terrain(Mountains, None), Plants(true)]),
        c("dense forest", &[Plants(false)]),
        // "on the slopes" is a request about *where*, and density cannot
        // answer it — the whole reason `bare_flats` exists.
        c("trees on the slopes", &[Plants(false), PlantsOnSlopes]),
        c("layered rock", &[Bedding]),
        // ---- flyby: navigational, never creative ----
        only("fly through the valley", &[Flyby(FlybyKind::ThroughValley)]),
        only("fly over the mountains", &[Flyby(FlybyKind::Flyover)]),
        only("orbit the scene", &[Flyby(FlybyKind::Orbit)]),
        only("circle around", &[Flyby(FlybyKind::Orbit)]),
        only("make a flyby", &[Flyby(FlybyKind::Orbit)]),
        // ---- water ----
        only("a lake", &[Water(ValleyFloor)]),
        only("the sea", &[Water(ValleyFloor)]),
        only("an ocean", &[Water(ValleyFloor)]),
        only("a deep lake", &[Water(Deep)]),
        only("a shallow pond", &[Water(Shallow)]),
        only("a flooded valley", &[Water(Deep)]),
        c(
            "mountains and a lake",
            &[Terrain(Mountains, None), Water(ValleyFloor)],
        ),
        c(
            "mountains with a deep lake",
            &[Terrain(Mountains, None), Water(Deep)],
        ),
        c(
            "a river through the hills",
            &[Terrain(Hills, None), Water(ValleyFloor)],
        ),
        // ---- sky ----
        only("at dusk", &[Sky(Dusk)]),
        only("a sunset", &[Sky(Dusk)]),
        only("golden hour", &[Sky(Dusk)]),
        only("at night", &[Sky(Night)]),
        only("a starry night", &[Sky(Night)]),
        only("midnight", &[Sky(Night)]),
        only("an overcast sky", &[Sky(Overcast)]),
        only("cloudy", &[Sky(Overcast)]),
        only("a stormy sky", &[Sky(Overcast)]),
        only("clear skies", &[Sky(ClearDay)]),
        only("a clear sky", &[Sky(ClearDay)]),
        only("at noon", &[Sky(ClearDay)]),
        only("a sunny day", &[Sky(ClearDay)]),
        // ---- materials (repaint intents) ----
        only("make it verdant", &[Want::Material(Verdant)]),
        only("make it lush", &[Want::Material(Verdant)]),
        only("a rocky surface", &[Want::Material(Volcanic)]),
        only("make it sandy", &[Want::Material(Desert)]),
        only("paint it white", &[Want::Material(Arctic)]),
        // ---- erosion (kind x amount) ----
        only("erode it", &[Erode(Thermal, Medium)]),
        only("erode it heavily", &[Erode(Thermal, Heavy)]),
        only("erode it lightly", &[Erode(Thermal, Light)]),
        only("erode with rain", &[Erode(Hydraulic, Medium)]),
        only("erode it heavily with rain", &[Erode(Hydraulic, Heavy)]),
        only("hydraulic erosion", &[Erode(Hydraulic, Medium)]),
        only("lightly eroded", &[Erode(Thermal, Light)]),
        only("heavily weathered", &[Erode(Thermal, Heavy)]),
        c(
            "worn peaks",
            &[Terrain(Mountains, None), Erode(Thermal, Medium)],
        ),
        // ---- primitives (shapes x counts, alias coverage) ----
        only("a sphere", &[Object(Sphere, 1)]),
        only("three spheres", &[Object(Sphere, 3)]),
        only("a ball", &[Object(Sphere, 1)]),
        only("orbs", &[Object(Sphere, 1)]),
        only("add a cube", &[Object(Cube, 1)]),
        only("a box", &[Object(Cube, 1)]),
        only("two cubes", &[Object(Cube, 2)]),
        only("five cones", &[Object(Cone, 5)]),
        only("a torus", &[Object(Torus, 1)]),
        only("a donut", &[Object(Torus, 1)]),
        only("two pillars", &[Object(Cylinder, 2)]),
        // ---- compound scenes ----
        c(
            "mountains and a lake at dusk",
            &[Terrain(Mountains, None), Water(ValleyFloor), Sky(Dusk)],
        ),
        c(
            "towering volcanic peaks at night",
            &[Terrain(Volcano, Some(Scale::Large)), Sky(Night)],
        ),
        c(
            "a desert with dunes at sunset",
            &[Terrain(Dunes, None), Sky(Dusk)],
        ),
        c(
            "rolling green hills under a clear sky",
            &[Terrain(Hills, None), Sky(ClearDay)],
        ),
        c(
            "a flooded moonscape",
            &[Terrain(Moonscape, None), Water(Deep)],
        ),
        c(
            "snowy peaks with a deep lake at dusk",
            &[Terrain(Snowy, None), Water(Deep), Sky(Dusk)],
        ),
        c(
            "a huge volcano with lava",
            &[Terrain(Volcano, Some(Scale::Large))],
        ),
        c(
            "erode the mountains heavily",
            &[Terrain(Mountains, None), Erode(Thermal, Heavy)],
        ),
        c(
            "a snowy mountain range with a frozen lake",
            &[Terrain(Snowy, None), Water(ValleyFloor)],
        ),
        // ---- flyby (navigational — exclusive, never builds terrain) ----
        only("fly through the valley", &[Flyby(FlybyKind::ThroughValley)]),
        only("fly over the mountains", &[Flyby(FlybyKind::Flyover)]),
        only("fly around the scene", &[Flyby(FlybyKind::Orbit)]),
        only("flyby", &[Flyby(FlybyKind::Orbit)]),
        only(
            "make a render flyby through the mountain",
            &[Flyby(FlybyKind::ThroughValley)],
        ),
        // ---- clear ----
        only("reset everything", &[Clear]),
        only("empty the scene", &[Clear]),
        only("start over", &[Clear]),
        only("clear the scene", &[Clear]),
    ]
}

#[test]
fn golden_utterances_interpret_as_promised() {
    for case in corpus() {
        assert_case(&case);
    }
}

#[test]
fn golden_utterances_all_compile() {
    // Every promised phrase, interpreted then lowered, must compile without
    // panicking and (except pure post-ops/flyby) produce commands or notes.
    let scene = boot_scene();
    for case in corpus() {
        let p = plan(case.text, &scene);
        assert!(
            p.understood,
            "plan() did not understand a golden phrase: {:?}",
            case.text
        );
    }
}

/// Everything the *natural-language* side produces has to be writable in the
/// typed language and readable back — the property `print`'s own corpus states
/// over hand-written lines, widened to every phrase in this file.
///
/// It is the round trip that makes the two surfaces one language rather than
/// two. It also means the console can answer "mountains and a lake" by showing
/// what it understood as DSL, without that answer being a paraphrase: the line
/// it prints is a line that would rebuild the same actions.
#[test]
fn every_golden_utterance_can_be_written_down_and_read_back() {
    for case in corpus() {
        for action in interpret(case.text).actions {
            let line = burysu_muse::print_action(&action);
            let back = parse_line(&line)
                .unwrap_or_else(|e| {
                    panic!(
                        "{:?} printed `{line}`, which does not parse: {e}",
                        case.text
                    )
                })
                .unwrap_or_else(|| {
                    panic!("{:?} printed `{line}`, which parsed to nothing", case.text)
                });
            assert_eq!(
                action, back,
                "{:?} printed `{line}` and came back changed",
                case.text
            );
        }
    }
}

#[test]
fn nonsense_is_not_understood() {
    for text in [
        "",
        "   ",
        "!!!",
        "qwerty zxcvb",
        "hello there",
        "how are you today",
        "the quick brown fox",
        "please and thank you",
        "a nice day",
    ] {
        assert!(
            !interpret(text).understood,
            "should not have understood: {text:?}"
        );
    }
}

/// A style owns the generator, the size and the palette. It does not own the
/// erosion settings — reshaping a terrain that has been tuned in the Erosion
/// panel must not throw that tuning away, the same rule `material` follows.
#[test]
fn reshaping_a_terrain_keeps_its_erosion() {
    use burysu_core::{ErosionFilter, ErosionShape, TerrainSource};

    let mut scene = boot_scene();
    let id = scene.objects[0].id;
    let tuned = ErosionFilter::uniform(ErosionShape {
        strength: 1.2,
        ..ErosionShape::default()
    });
    if let ObjectKind::Terrain {
        erosion,
        thermal_passes,
        ..
    } = &mut scene.objects[0].kind
    {
        *erosion = Some(tuned);
        *thermal_passes = 60;
    }

    let plan = burysu_muse::plan("mountains", &scene);
    let commands = &plan.compiled.commands;
    assert!(!commands.is_empty(), "no commands for `mountains`");
    let mut saw_terrain = false;
    for c in commands {
        let Command::SetKind {
            id: cid,
            kind:
                ObjectKind::Terrain {
                    source,
                    erosion,
                    thermal_passes,
                    ..
                },
        } = c
        else {
            continue;
        };
        assert_eq!(*cid, id);
        saw_terrain = true;
        assert!(
            matches!(source, TerrainSource::Procedural(_)),
            "the style should still have reshaped the generator"
        );
        assert_eq!(*erosion, Some(tuned), "the erosion filter was discarded");
        assert_eq!(*thermal_passes, 60, "the erosion passes were discarded");
    }
    assert!(saw_terrain, "`mountains` reshaped no terrain");
}

/// `reset` must not delete the scene. The console binds it — with `clear` and
/// `cls` — to wiping the scrollback, and `docs/CONSOLE.md` promises that, so
/// aliasing it to `Action::Clear` in the typed grammar made the safe-sounding
/// word the destructive one for anyone reaching the engine another way.
#[test]
fn reset_is_not_a_scene_wipe() {
    let scene = boot_scene();
    let plan = burysu_muse::plan("reset", &scene);
    assert!(
        !plan
            .compiled
            .commands
            .iter()
            .any(|c| matches!(c, Command::RemoveObject { .. })),
        "`reset` removed objects"
    );
    // `clear` still means what the vocabulary says it means.
    let plan = burysu_muse::plan("clear", &scene);
    assert!(
        plan.understood,
        "`clear` should still be the scene-clearing verb"
    );
}

/// A style may suggest an atmosphere, but a *terrain* line must not detach a
/// sky the user has customised — same rule as it not discarding their erosion.
#[test]
fn a_terrain_style_leaves_a_customised_sky_alone() {
    let mut scene = boot_scene();
    // Customise the sky: `params: Some(..)` is what "no longer following the
    // preset" means (`Sky::is_linked`).
    scene.sky.params = Some(burysu_core::Sky::preset_params("dusk"));
    let plan = burysu_muse::plan("moonscape", &scene);
    assert!(
        !plan
            .compiled
            .commands
            .iter()
            .any(|c| matches!(c, Command::SetSky { .. })),
        "a terrain style overwrote a customised sky"
    );

    // With a linked sky it still carries its atmosphere.
    let mut linked = boot_scene();
    linked.sky.params = None;
    let plan = burysu_muse::plan("moonscape", &linked);
    assert!(
        plan.compiled
            .commands
            .iter()
            .any(|c| matches!(c, Command::SetSky { .. })),
        "moonscape lost its night sky"
    );
}
