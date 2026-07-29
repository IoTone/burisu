//! The other half of [`parse`](crate::parse): an [`Action`] back to the line
//! that produced it.
//!
//! The crate has had three ways *into* an `Action` — the surface parser, the
//! Tier-0 interpreter, and serde from an LLM tier — and no way out. That gap is
//! why the vocabulary could drift: nothing could state, as a checkable
//! property, that the language the parser accepts and the language the
//! documentation advertises are the same language. With a printer they can be
//! compared, and [`tests`] does exactly that — including deriving the complete
//! variant list from serde itself, so a variant added tomorrow fails the test
//! rather than quietly widening the gap.
//!
//! **The guarantee.** For every action the parser can produce,
//! `parse_line(&print_action(a)) == Some(a)` — exactly, not to three decimals.
//! Floats go out through Rust's shortest-round-trip `Display`, so the printed
//! form reads like a person wrote it *and* survives the trip.
//!
//! **One printer, two readers.** [`echo`](crate::echo) — the macro recorder —
//! prints through here too, at [`Precision::Transcript`]. Only the number of
//! digits differs: the grammar, the key names, the ordering and the
//! canonical-form rules are shared, which is what keeps a transcript a
//! *dialect* of the language rather than a second language that happens to
//! look like it. The two had drifted apart once already, and every field
//! `echo` dropped was a field only `echo` knew about.
//!
//! **Canonical, not verbose.** Where a value is what the parser assumes
//! anyway, it is left off: `terrain mountains` rather than
//! `terrain mountains scale=medium seed=null`. The shortest line that means
//! the same thing is the one worth showing someone who is learning the
//! language, and the round-trip property holds either way.
//!
//! **The one thing it cannot represent** is an object name containing a
//! newline or a `;`, because those separate lines. Names from the parser never
//! do; a name set through the UI could, and would come back split.

use crate::dsl::*;
use burysu_core::LandShape;

/// A whole program, one action per line.
pub fn print_program(actions: &[Action]) -> String {
    actions
        .iter()
        .map(print_action)
        .collect::<Vec<_>>()
        .join("\n")
}

/// One action as a line of surface syntax, at full precision.
pub fn print_action(a: &Action) -> String {
    print_action_with(a, Precision::Exact)
}

/// One action as a line of surface syntax, with the digits chosen for who is
/// going to read it.
pub fn print_action_with(a: &Action, p: Precision) -> String {
    let mut w = Line {
        p,
        ..Line::default()
    };
    match a {
        Action::Terrain {
            style,
            scale,
            seed,
            height,
        } => {
            w.word("terrain");
            w.word(style_token(*style));
            // Medium is what a bare `terrain` means, so saying it adds a token
            // and no information.
            if *scale != Scale::Medium {
                w.pair("scale", scale_token(*scale));
            }
            if let Some(s) = seed {
                w.pair("seed", &s.to_string());
            }
            w.opt_num("height", *height);
        }
        Action::Water { level, shore } => {
            w.word("water");
            w.level(*level);
            w.opt_num("shore", *shore);
        }
        Action::SetWater { level, shore } => {
            // `level` is the verb that moves the water already there; `water`
            // adds a sheet. Same argument, two different acts.
            w.word("level");
            w.level(*level);
            w.opt_num("shore", *shore);
        }
        Action::Object { shape, count } => {
            w.word(shape.word());
            if *count != 1 {
                w.pair("count", &count.to_string());
            }
        }
        Action::Sky { preset } => {
            w.word("sky");
            w.word(preset.as_str());
        }
        Action::Material { material } => {
            w.word("material");
            w.word(material.as_str());
        }
        Action::Erode {
            kind,
            amount,
            passes,
        } => {
            w.word("erode");
            w.word(erosion_token(*kind));
            // An exact count wins over the word, so printing both would print a
            // number that does nothing next to a word that does nothing.
            match passes {
                Some(n) => w.pair("passes", &n.to_string()),
                None => {
                    if *amount != Amount::Medium {
                        w.word(amount_token(*amount));
                    }
                }
            }
        }
        Action::Structure {
            shape,
            amount,
            radius,
            warp,
        } => {
            w.word("structure");
            w.word(land_shape_token(*shape));
            w.opt_num("amount", *amount);
            w.opt_num("size", *radius);
            w.opt_num("warp", *warp);
        }
        Action::Bedding {
            off,
            amount,
            steps,
            tilt,
        } => {
            w.word("bedding");
            w.flag(*off, "off");
            w.opt_num("amount", *amount);
            w.opt_num("beds", *steps);
            w.opt_num("dip", *tilt);
        }
        Action::Plants {
            off,
            density,
            size,
            bare_flats,
            steep_limit,
        } => {
            w.word("plants");
            w.flag(*off, "off");
            w.opt_num("density", *density);
            w.opt_num("size", *size);
            w.opt_num("bare", *bare_flats);
            w.opt_num("steep", *steep_limit);
        }
        Action::Filter {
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
        } => {
            w.word("filter");
            // The region first: it is what `off`/`on` attach to, and reading
            // `filter zone=summit off` left to right says what happened.
            if let Some(z) = zone {
                w.pair("zone", z.word());
            }
            w.flag(*off, "off");
            w.flag(*on, "on");
            w.opt_num("strength", *strength);
            w.opt_num("gully", *gully_size);
            w.opt_num("sediment", *sediment);
            w.opt_num("protect", *protect_flats);
            w.opt_num("lower", *treeline);
            w.opt_num("upper", *snowline);
            w.opt_num("blend", *blend);
        }
        Action::Paint {
            clear,
            target,
            radius,
            hardness,
            flow,
            path,
        } => {
            w.word("paint");
            w.flag(*clear, "clear");
            if let Some(t) = target {
                w.word(t.word());
            }
            w.opt_num("radius", *radius);
            w.opt_num("hardness", *hardness);
            w.opt_num("flow", *flow);
            for p in path {
                w.point(*p);
            }
        }
        Action::Preset { name } => {
            w.word("preset");
            w.word(name);
        }
        Action::Flyby { kind, duration_s } => {
            w.word("flyby");
            w.word(flyby_token(*kind));
            if *duration_s != 12.0 {
                let s = w.num(*duration_s, "duration");
                w.pair("duration", &s);
            }
        }
        Action::Move { id, to, by } => {
            w.word("move");
            w.word(&format!("#{id}"));
            let (kw, v) = match (to, by) {
                (Some(v), _) => ("to", v),
                (None, Some(v)) => ("by", v),
                // Neither is a no-op the parser cannot produce; print the
                // identity move rather than a line that will not parse.
                (None, None) => ("by", &[0.0; 3]),
            };
            w.word(kw);
            for c in v {
                let s = w.num(*c, "move");
                w.word(&s);
            }
        }
        Action::Remove { id } => {
            w.word("remove");
            w.word(&format!("#{id}"));
        }
        Action::Duplicate { id } => {
            w.word("duplicate");
            w.word(&format!("#{id}"));
        }
        Action::Rename { id, name } => {
            w.word("rename");
            w.word(&format!("#{id}"));
            // Last on the line and taken whole, so a name with spaces in it
            // survives — see `parse_line`.
            w.word(name);
        }
        Action::SetVisible { id, hidden } => {
            w.word(if *hidden { "hide" } else { "show" });
            w.word(&format!("#{id}"));
        }
        Action::SetLock { id, locked } => {
            w.word(if *locked { "lock" } else { "unlock" });
            w.word(&format!("#{id}"));
        }
        Action::Clear => w.word("clear"),
    }
    w.text
}

/// A line under construction. Exists so every arm above reads as a list of
/// what it emits rather than as string joining, and so the precision decision
/// is made once, here, instead of at every `format!`.
#[derive(Default)]
struct Line {
    text: String,
    p: Precision,
}

impl Line {
    fn word(&mut self, w: &str) {
        if !self.text.is_empty() {
            self.text.push(' ');
        }
        self.text.push_str(w);
    }
    fn pair(&mut self, k: &str, v: &str) {
        self.word(&format!("{k}={v}"));
    }
    fn flag(&mut self, on: bool, w: &str) {
        if on {
            self.word(w);
        }
    }
    fn num(&self, v: f32, key: &str) -> String {
        match self.p {
            Precision::Exact => v.to_string(),
            Precision::Transcript => format!("{:.*}", decimals(key), v),
        }
    }
    fn opt_num(&mut self, k: &str, v: Option<f32>) {
        if let Some(v) = v {
            let s = self.num(v, k);
            self.pair(k, &s);
        }
    }
    /// A path point. Its own method because a coordinate has no key to be
    /// measured against, and it is measured against the mask instead.
    fn point(&mut self, p: [f32; 2]) {
        let (x, y) = (self.num(p[0], UV), self.num(p[1], UV));
        self.word(&format!("{x},{y}"));
    }
    fn level(&mut self, l: Level) {
        match l {
            // The parser's own default; a bare `water` already means it.
            Level::ValleyFloor => {}
            Level::Shallow => self.word("shallow"),
            Level::Deep => self.word("deep"),
            Level::Absolute(v) => {
                let s = self.num(v, "level");
                self.pair("level", &s);
            }
        }
    }
}

/// How much of a float to write.
///
/// Two readers, one printer. The grammar, the key names, the ordering and the
/// canonical-form rules are shared — only the number of digits differs — which
/// is what keeps the transcript a *dialect* of the language rather than a
/// second language that happens to look like it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Precision {
    /// Every float in the shortest form that parses back to the same bits.
    /// Rust's `Display` for `f32` already is that form, which is why the
    /// canonical line reads like a person wrote it and still round-trips.
    #[default]
    Exact,
    /// Rounded to the precision of the thing being described, for a script a
    /// person opens, reads, edits and re-runs — see [`echo`](crate::echo).
    Transcript,
}

/// The path-point pseudo-key.
const UV: &str = "\0uv";

/// Decimals per key at [`Precision::Transcript`], chosen against the thing the
/// number describes rather than inherited from the line above it.
fn decimals(key: &str) -> usize {
    match key {
        // A mask texel is 1/512 ≈ 0.002 across, so four resolves a fifth of
        // one. That goes for the brush radius as much as for the coordinates:
        // a radius that rounded to a texel would move the edge of the stroke.
        UV | "radius" => 4,
        // A count of beds. It is stored as a float because it is interpolated
        // while being dragged, but it is a count, and `beds=17.000` says
        // otherwise.
        "beds" => 1,
        // A twentieth of the finest slider step in the product.
        _ => 3,
    }
}

// ---- surface tokens -------------------------------------------------------
//
// The canonical spelling of each closed-vocabulary value: the one word the
// printer emits, out of the several each `*_from` in `parse` accepts. Written
// out rather than derived from serde because the surface syntax and the JSON
// wire format are allowed to differ (`clear-day` is hyphenated in both, but
// nothing guarantees the next one will be), and because an exhaustive `match`
// makes a new variant a compile error here — which is the whole point.
//
// `parse::*_from` accepting every token below is a test, not a hope.

fn style_token(s: Style) -> &'static str {
    match s {
        Style::Mountains => "mountains",
        Style::Hills => "hills",
        Style::Dunes => "dunes",
        Style::Moonscape => "moonscape",
        Style::Volcano => "volcano",
        Style::Snowy => "snowy",
        Style::Plains => "plains",
        Style::Mesa => "mesa",
        Style::Canyon => "canyon",
    }
}

fn scale_token(s: Scale) -> &'static str {
    match s {
        Scale::Small => "small",
        Scale::Medium => "medium",
        Scale::Large => "large",
    }
}

fn erosion_token(e: Erosion) -> &'static str {
    match e {
        Erosion::Thermal => "thermal",
        Erosion::Hydraulic => "hydraulic",
    }
}

fn amount_token(a: Amount) -> &'static str {
    match a {
        Amount::Light => "light",
        Amount::Medium => "medium",
        Amount::Heavy => "heavy",
    }
}

fn land_shape_token(s: LandShape) -> &'static str {
    match s {
        LandShape::Plain => "plain",
        LandShape::Island => "island",
        LandShape::Coast => "coast",
        LandShape::Rift => "rift",
        LandShape::Dome => "dome",
        LandShape::Crater => "crater",
    }
}

fn flyby_token(k: FlybyKind) -> &'static str {
    match k {
        FlybyKind::Orbit => "orbit",
        FlybyKind::ThroughValley => "through_valley",
        FlybyKind::Flyover => "flyover",
    }
}

/// Every paint target, for the coverage test. `PaintTarget::Zone` is one
/// variant carrying three bands, so the enum's own `ALL` is the list.
#[cfg(test)]
fn paint_targets() -> Vec<burysu_core::PaintTarget> {
    burysu_core::PaintTarget::ALL.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{parse_line, parse_program};

    /// Round-trip one line: parse it, print the action, parse that, and demand
    /// the two actions are identical. Returns the action so callers can also
    /// assert *what* it was.
    fn round_trip(line: &str) -> Action {
        let a = parse_line(line)
            .unwrap_or_else(|e| panic!("corpus line `{line}` does not parse: {e}"))
            .unwrap_or_else(|| panic!("corpus line `{line}` parsed to nothing"));
        let printed = print_action(&a);
        let b = parse_line(&printed)
            .unwrap_or_else(|e| {
                panic!("`{line}` printed as `{printed}`, which does not parse: {e}")
            })
            .unwrap_or_else(|| panic!("`{line}` printed as `{printed}`, which parsed to nothing"));
        assert_eq!(
            a, b,
            "`{line}` printed as `{printed}` and came back changed"
        );
        a
    }

    /// One line per head word the language has, plus the awkward corners of
    /// each. Every action variant has to appear here — `every_op_is_reachable`
    /// checks that against serde's own variant list rather than against a
    /// second hand-written one.
    const CORPUS: &[&str] = &[
        "terrain mountains",
        "terrain canyon scale=large seed=7 height=0.42",
        "terrain plains scale=small",
        "terrain snowy seed=0",
        "water",
        "water shallow",
        "water deep",
        "water level=0.375",
        "water shore=1.750",
        "water deep shore=0.000",
        "level deep",
        "level level=0.125",
        "level shallow shore=2.400",
        "sphere",
        "cube count=12",
        "torus x3",
        "sky clear-day",
        "sky night",
        "material volcanic",
        "erode",
        "erode hydraulic heavy",
        "erode thermal passes=37",
        "structure island amount=0.8 size=0.65 warp=0.25",
        "structure plain",
        "bedding",
        "bedding off",
        "bedding amount=0.4 beds=18 dip=-0.75",
        "plants off",
        "plants density=2.5 size=1.25 bare=0.3 steep=1.1",
        "filter",
        "filter off",
        "filter zone=summit on strength=1.5 protect=0.25 sediment=0.8",
        "filter gully=0.075 lower=0.35 upper=0.68 blend=0.06",
        // The biome spellings this replaced still parse.
        "filter treeline=0.35 snowline=0.68",
        "filter zone=valley off",
        "paint clear",
        "paint clear smooth",
        "paint ground radius=0.08 hardness=0.4 flow=0.7 0.25,0.5",
        "paint montane flow=-1 0.1,0.2 0.3,0.4 0.5,0.6",
        "paint 0.5,0.5",
        "preset alpine",
        "flyby",
        "flyby orbit duration=8s",
        "flyby flyover duration=20",
        "move #3 to 1 2 3",
        "move 4 by -0.5 0 0.25",
        "remove #9",
        "duplicate #2",
        "rename #5 ridge",
        "hide #1",
        "show #1",
        "lock #6",
        "unlock #6",
        "clear",
    ];

    #[test]
    fn every_corpus_line_survives_a_round_trip() {
        for line in CORPUS {
            round_trip(line);
        }
    }

    /// The printed form is the *canonical* one: printing it again changes
    /// nothing. Without this the round-trip could still be satisfied by a
    /// printer that alternated between two spellings.
    #[test]
    fn printing_is_idempotent() {
        for line in CORPUS {
            let a = round_trip(line);
            let once = print_action(&a);
            let twice = print_action(&parse_line(&once).unwrap().unwrap());
            assert_eq!(once, twice, "`{line}` prints unstably");
        }
    }

    /// Every variant serde knows about, taken from serde itself: feeding it an
    /// op that cannot exist makes it list the ones that do. That list is
    /// generated from the enum at compile time, so it cannot fall behind the
    /// way a hand-kept list would — which is exactly the failure this test
    /// exists to make impossible.
    fn all_ops() -> Vec<String> {
        let e = serde_json::from_str::<Action>(r#"{"op":"not_an_op"}"#)
            .expect_err("an impossible op must not deserialize");
        let msg = e.to_string();
        let (_, list) = msg
            .split_once("expected one of ")
            .unwrap_or_else(|| panic!("serde's unknown-variant message changed shape: {msg}"));
        // serde appends its own position (`… at line 1 column 17`) after the
        // last name; the list ends at the last backtick.
        let list = list.rsplit_once('`').map_or(list, |(head, _)| head);
        list.split(", ")
            .map(|w| w.trim_matches(|c: char| c == '`' || c == '.' || c.is_whitespace()))
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    }

    fn op_of(a: &Action) -> String {
        serde_json::to_value(a).unwrap()["op"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn the_corpus_covers_every_action_the_language_has() {
        let covered: std::collections::BTreeSet<String> = CORPUS
            .iter()
            .map(|l| op_of(&parse_line(l).unwrap().unwrap()))
            .collect();
        let missing: Vec<_> = all_ops()
            .into_iter()
            .filter(|op| !covered.contains(op))
            .collect();
        assert!(
            missing.is_empty(),
            "no round-trip corpus line produces: {missing:?} — add one to CORPUS"
        );
    }

    /// The published vocabulary and the implemented one are the same
    /// vocabulary. `VOCABULARY` is prose shown to a language model, and until
    /// now nothing checked it against `Action`; the banded filter added four
    /// keywords to it by hand, and the next change would have had to remember
    /// to do the same.
    #[test]
    fn the_published_vocabulary_names_every_op_and_no_others() {
        let ops = all_ops();
        for op in &ops {
            assert!(
                VOCABULARY.contains(&format!("\"op\":\"{op}\"")),
                "`{op}` is an action the engine accepts and the vocabulary never mentions"
            );
        }
        // …and nothing in the vocabulary that the engine would reject.
        let mut rest = VOCABULARY;
        while let Some(i) = rest.find("\"op\":\"") {
            rest = &rest[i + 6..];
            let end = rest.find('"').expect("unterminated op in VOCABULARY");
            let named = &rest[..end];
            assert!(
                ops.iter().any(|o| o == named),
                "the vocabulary advertises `{named}`, which is not an action"
            );
        }
    }

    /// Every canonical token the printer emits is one the parser accepts. The
    /// `match`es above make adding a variant a compile error; this makes
    /// *spelling* it wrong a test failure.
    #[test]
    fn every_canonical_token_parses_back() {
        for s in [
            Style::Mountains,
            Style::Hills,
            Style::Dunes,
            Style::Moonscape,
            Style::Volcano,
            Style::Snowy,
            Style::Plains,
            Style::Mesa,
            Style::Canyon,
        ] {
            let line = format!("terrain {}", style_token(s));
            let Action::Terrain { style, .. } = parse_line(&line).unwrap().unwrap() else {
                panic!("`{line}` is not a terrain")
            };
            assert_eq!(style, s, "`{line}` came back as a different style");
        }
        for sc in [Scale::Small, Scale::Medium, Scale::Large] {
            let line = format!("terrain mountains scale={}", scale_token(sc));
            let Action::Terrain { scale, .. } = parse_line(&line).unwrap().unwrap() else {
                panic!("not a terrain")
            };
            assert_eq!(scale, sc);
        }
        for sh in [
            LandShape::Plain,
            LandShape::Island,
            LandShape::Coast,
            LandShape::Rift,
            LandShape::Dome,
            LandShape::Crater,
        ] {
            let line = format!("structure {}", land_shape_token(sh));
            let Action::Structure { shape, .. } = parse_line(&line).unwrap().unwrap() else {
                panic!("not a structure")
            };
            assert_eq!(shape, sh);
        }
        for k in [
            FlybyKind::Orbit,
            FlybyKind::ThroughValley,
            FlybyKind::Flyover,
        ] {
            let line = format!("flyby {}", flyby_token(k));
            let Action::Flyby { kind, .. } = parse_line(&line).unwrap().unwrap() else {
                panic!("not a flyby")
            };
            assert_eq!(kind, k);
        }
        for (e, a) in [
            (Erosion::Thermal, Amount::Light),
            (Erosion::Hydraulic, Amount::Medium),
            (Erosion::Thermal, Amount::Heavy),
        ] {
            let line = format!("erode {} {}", erosion_token(e), amount_token(a));
            let Action::Erode { kind, amount, .. } = parse_line(&line).unwrap().unwrap() else {
                panic!("not an erode")
            };
            assert_eq!((kind, amount), (e, a));
        }
        for t in paint_targets() {
            let line = format!("paint {} 0.5,0.5", t.word());
            let Action::Paint { target, .. } = parse_line(&line).unwrap().unwrap() else {
                panic!("`{line}` is not a paint")
            };
            assert_eq!(target, Some(t), "`{line}` came back as a different target");
        }
        for m in [
            Material::Verdant,
            Material::Desert,
            Material::Volcanic,
            Material::Arctic,
        ] {
            let line = format!("material {}", m.as_str());
            let Action::Material { material } = parse_line(&line).unwrap().unwrap() else {
                panic!("not a material")
            };
            assert_eq!(material, m);
        }
        for p in [
            SkyPreset::ClearDay,
            SkyPreset::Dusk,
            SkyPreset::Night,
            SkyPreset::Overcast,
        ] {
            let line = format!("sky {}", p.as_str());
            let Action::Sky { preset } = parse_line(&line).unwrap().unwrap() else {
                panic!("not a sky")
            };
            assert_eq!(preset, p);
        }
        for s in [
            Shape::Sphere,
            Shape::Cube,
            Shape::Cylinder,
            Shape::Cone,
            Shape::Torus,
        ] {
            let Action::Object { shape, .. } = parse_line(s.word()).unwrap().unwrap() else {
                panic!("not an object")
            };
            assert_eq!(shape, s);
        }
        for z in [Zone::Valley, Zone::Hillside, Zone::Summit] {
            let line = format!("filter zone={}", z.word());
            let Action::Filter { zone, .. } = parse_line(&line).unwrap().unwrap() else {
                panic!("not a filter")
            };
            assert_eq!(zone, Some(z));
        }
    }

    /// The printer's reason for existing, stated as a property over a whole
    /// program rather than a line: printing a parsed script yields a script
    /// that parses to the same thing.
    #[test]
    fn a_whole_program_round_trips() {
        let script = CORPUS.join("\n");
        let a = parse_program(&script).unwrap();
        let b = parse_program(&print_program(&a)).unwrap();
        assert_eq!(a, b);
    }

    /// Floats go out at full precision. The transcript rounds to three
    /// decimals on purpose (see `echo`); this must not, or a round-trip
    /// through the printer would quietly move every slider.
    #[test]
    fn a_printed_number_is_the_number() {
        let line = "filter strength=1.2345678 gully=0.0123456";
        let a = round_trip(line);
        let Action::Filter {
            strength,
            gully_size,
            ..
        } = a
        else {
            panic!("not a filter")
        };
        assert_eq!(strength, Some(1.2345678f32));
        assert_eq!(gully_size, Some(0.0123456f32));
    }

    /// A name is the rest of the line, so the spaces in it are part of it.
    /// `rename 5 north ridge` used to keep `north` and drop `ridge`.
    #[test]
    fn a_multi_word_name_survives_both_directions() {
        let a = round_trip("rename #5 north ridge");
        assert_eq!(
            a,
            Action::Rename {
                id: 5,
                name: "north ridge".into()
            }
        );
    }

    /// A number the kernels cannot use never becomes an `Action`. Without
    /// this, `strength=NaN` parsed, printed as `NaN`, and parsed back to a
    /// value that is not equal to itself.
    #[test]
    fn a_line_cannot_carry_a_number_that_is_not_one() {
        for bad in [
            "filter strength=NaN",
            "filter gully=inf",
            "water level=-inf",
        ] {
            assert!(
                parse_line(bad).is_err(),
                "`{bad}` should not parse — it puts a non-finite number in the document"
            );
        }
    }
}
