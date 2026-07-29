//! Starter scenes: one click, a whole landscape.
//!
//! The preset rail used to offer the four *generators*, which is a menu of
//! implementation details — "ridged multifractal" is not a place. What the
//! filter chain has since grown (bedding, erosion regions, plants,
//! water as a surface) makes the interesting settings interact: a canyon is
//! bedded rock with the carving biased to the lowlands and a desert palette
//! and no vegetation, and getting there from the generator menu means finding
//! four panels and knowing what to do in each.
//!
//! So these are complete looks, and every one of them is reachable by hand
//! afterwards — a preset is a starting point, not a mode. Each returns plain
//! [`Command`]s against the current scene, which means it is undoable as one
//! step like anything else and needs no special path through the document.

use crate::command::Command;
use crate::erosion::{ErosionFilter, ErosionShape, ErosionZone};
use crate::landform::{LandShape, Landform};
use crate::scene::{
    ObjectKind, Scene, Sky, TerrainSource, Transform, Vegetation, DEFAULT_TERRAIN_HEIGHT_SCALE,
};
use crate::strata::Strata;
use crate::terrain::{NoiseKind, NoiseParams};

/// A starter scene, in the order the rail shows them.
pub struct ScenePreset {
    pub id: &'static str,
    pub label: &'static str,
    /// One line for the tooltip — what makes this one different.
    pub note: &'static str,
}

pub const SCENE_PRESETS: [ScenePreset; 8] = [
    ScenePreset {
        id: "alpine",
        label: "Alpine",
        note: "Warped ridges cut from the top, snow on the summits, trees below",
    },
    ScenePreset {
        id: "foothills",
        label: "Foothills",
        note: "Low ground rising to a range, under thick vegetation",
    },
    ScenePreset {
        id: "canyon",
        label: "Red Canyon",
        note: "A rift cut through thin beds — the structure is a line",
    },
    ScenePreset {
        id: "monument",
        label: "Monument",
        note: "A bedded tableland at sunset: tall cliffs, flat tops",
    },
    ScenePreset {
        id: "island",
        label: "Island",
        note: "Land in the middle, sea at the edge, surf on the steep shores",
    },
    ScenePreset {
        id: "fjord",
        label: "Fjord",
        note: "A drowned arctic coast, water reaching up the valleys",
    },
    ScenePreset {
        id: "ashfields",
        label: "Ashfields",
        note: "A shield volcano relaxed to its angle of repose",
    },
    ScenePreset {
        id: "moonscape",
        label: "Moonscape",
        note: "An impact basin: raised rim, sunk floor, no air",
    },
];

/// Everything one preset sets. Held as data rather than as code so the table
/// below reads as a description of eight landscapes instead of eight
/// near-identical functions.
struct Recipe {
    noise: NoiseKind,
    /// The large-scale structure. This is what actually makes one preset a
    /// different *place* from another — the generator only decides the texture
    /// of the relief, and eight textures of the same shape are eight
    /// mountains.
    landform: Landform,
    octaves: u32,
    height_scale: f32,
    material: &'static str,
    sky: &'static str,
    strata: Option<Strata>,
    erosion: Option<ErosionFilter>,
    vegetation: Option<Vegetation>,
    thermal: u32,
    hydraulic: u32,
    /// Water level in normalized height units, if this scene has any.
    water: Option<f32>,
}

fn recipe(id: &str) -> Recipe {
    let base = ErosionShape::default();
    // The same carving from the shore to the summit — right for the presets
    // whose relief is all one kind of ground.
    let flat = |scale: f32, shape: ErosionShape| ErosionFilter {
        scale,
        ..ErosionFilter::uniform(shape)
    };
    // Band the hillside: below the treeline, between the lines, above the
    // snowline. One gully size for the whole map — that one cannot be per
    // band, see `ErosionFilter::scale` — and the character interpolated
    // across the two lines. Spelled out only where the three genuinely
    // differ, because a preset that repeats one shape three times is saying
    // nothing.
    let banded =
        |scale: f32, lowland: ErosionShape, montane: ErosionShape, alpine: ErosionShape| {
            ErosionFilter {
                scale,
                zones: [lowland, montane, alpine].map(|shape| ErosionZone { on: true, shape }),
                ..ErosionFilter::default()
            }
        };
    let land = |shape, amount, radius, warp| Landform {
        shape,
        amount,
        radius,
        warp,
    };
    match id {
        // A slope out of low ground rather than mountains to the horizon:
        // foothills need somewhere to be the foot *of*.
        "foothills" => Recipe {
            noise: NoiseKind::Fbm,
            landform: land(LandShape::Coast, 0.40, 0.85, 0.55),
            octaves: 4,
            height_scale: 0.34,
            material: "verdant",
            sky: "clear-day",
            strata: None,
            // Farmed hill country: soil and pasture over the bottoms, bare
            // ground only where the slope beats the plough. So the lowland
            // band is rounded off and given a guard that keeps the gullies out
            // of the fields entirely, and the tops keep them — and the silt
            // the tops shed ends up in the bottoms, which is where the
            // alluvium is painted heaviest.
            erosion: Some(ErosionFilter {
                // Soil and roots round a hillside off; this is the palette's
                // own reason to be softer than the default everywhere.
                rounding: 0.42,
                ..banded(
                    0.17,
                    ErosionShape {
                        strength: 0.28,
                        flat_guard: 1.0,
                        sediment: 0.7,
                        ..base
                    },
                    ErosionShape {
                        strength: 0.45,
                        sediment: 0.5,
                        ..base
                    },
                    ErosionShape {
                        strength: 0.55,
                        sediment: 0.25,
                        ..base
                    },
                )
            }),
            vegetation: Some(Vegetation {
                density: 1.0,
                scale: 1.15,
                // Pasture in the bottoms, woods up the sides — the shape of
                // farmed hill country.
                bare_flats: 0.30,
                ..Vegetation::default()
            }),
            thermal: 0,
            hydraulic: 0,
            water: None,
        },
        // A canyon is a *line*, which is the one thing fractal noise cannot
        // draw. The rift cuts it; the bedding gives the walls their benches.
        "canyon" => Recipe {
            noise: NoiseKind::Fbm,
            // Wide and deep, and warped enough to meander. A canyon is a
            // river's work, and rivers do not run straight — but they also do
            // not run in a slot: at 0.18 the trough was narrower than the
            // benches on either side of it, so the shape read as a crack in a
            // plateau rather than as a valley with walls you could stand at
            // the bottom of.
            landform: land(LandShape::Rift, 0.8, 0.34, 0.62),
            // Three octaves, not four: the beds are the subject, and fine
            // fractal detail on a cliff face is what stops them reading as
            // rock strata at all.
            octaves: 3,
            height_scale: 0.58,
            material: "desert",
            sky: "clear-day",
            // Five, because fewer beds means *thicker* ones and taller cliffs
            // between them — which is the whole point of the operator. The
            // thirteen this started at put a riser every couple of texels on
            // the wall, and at that spacing it reads as corduroy rather than
            // as rock.
            strata: Some(Strata {
                amount: 0.94,
                steps: 5.0,
                tilt: 0.30,
            }),
            // Gentler, and kept off the tablelands entirely. The old settings
            // chewed the benches back into a fractal hillside — the erosion
            // was undoing the bedding that makes it a canyon.
            //
            // The bands are what finally hold the caprock still: the top of a
            // canyon is not a summit, it is the surface the canyon was cut
            // *into*, and it should be as flat as the day the river started.
            // One flat_guard for the whole map could not both spare it and
            // still carve the walls.
            erosion: Some(ErosionFilter {
                ..banded(
                    0.09,
                    ErosionShape {
                        strength: 0.935,
                        flat_guard: 1.1,
                        sediment: 0.75,
                        ..base
                    },
                    ErosionShape {
                        strength: 0.55,
                        flat_guard: 1.1,
                        ..base
                    },
                    ErosionShape {
                        strength: 0.054,
                        flat_guard: 2.4,
                        sediment: 0.2,
                        ..base
                    },
                )
            }),
            vegetation: None,
            thermal: 0,
            hydraulic: 0,
            water: None,
        },
        // A broad tableland with the bedding cutting it into buttes: the
        // relief is low and the *cliffs* are the whole subject.
        "monument" => Recipe {
            noise: NoiseKind::Fbm,
            landform: land(LandShape::Dome, 0.45, 1.15, 0.35),
            octaves: 3,
            height_scale: 0.44,
            material: "desert",
            sky: "dusk",
            strata: Some(Strata {
                amount: 0.94,
                steps: 6.0,
                tilt: 0.22,
            }),
            // Same reasoning as the canyon: the buttes are remnants of one
            // surface, and their tops have to read as pieces of it.
            erosion: Some(ErosionFilter {
                ..banded(
                    0.16,
                    ErosionShape {
                        strength: 0.76,
                        flat_guard: 1.0,
                        sediment: 0.7,
                        ..base
                    },
                    ErosionShape {
                        strength: 0.4,
                        flat_guard: 1.0,
                        ..base
                    },
                    ErosionShape {
                        strength: 0.014,
                        flat_guard: 2.2,
                        sediment: 0.2,
                        ..base
                    },
                )
            }),
            vegetation: Some(Vegetation {
                density: 0.35,
                scale: 0.9,
                // The pan between the mesas is bare; what grows, grows on the
                // talus.
                bare_flats: 0.55,
                ..Vegetation::default()
            }),
            thermal: 0,
            hydraulic: 0,
            water: None,
        },
        // Land in the middle, sea at the edge. Anything else is a slab of
        // mountains with water poured round it.
        "island" => Recipe {
            noise: NoiseKind::Fbm,
            landform: land(LandShape::Island, 1.0, 0.74, 0.5),
            octaves: 5,
            // Low enough that the island is green with a bare summit rather
            // than a snowcap with a beach.
            height_scale: 0.34,
            material: "verdant",
            sky: "clear-day",
            strata: None,
            // A seabed is flat ground, and without the guard the filter cuts
            // gullies into it and paints alluvium streaks across the sea floor.
            // The lowland band here is the coastal plain behind the beach, and
            // gullies running down it to the water are the one thing that
            // makes a shoreline look drawn rather than deposited.
            erosion: Some(banded(
                0.11,
                ErosionShape {
                    strength: 0.30,
                    flat_guard: 1.6,
                    sediment: 0.7,
                    ..base
                },
                ErosionShape {
                    flat_guard: 0.8,
                    ..base
                },
                ErosionShape {
                    flat_guard: 0.8,
                    sediment: 0.3,
                    ..base
                },
            )),
            vegetation: Some(Vegetation::default()),
            thermal: 0,
            hydraulic: 0,
            water: Some(0.40),
        },
        // A drowned coast: one wandering land/sea boundary, hard relief behind
        // it, and enough water to reach up the valleys.
        "fjord" => Recipe {
            noise: NoiseKind::Ridged,
            landform: land(LandShape::Coast, 0.90, 0.98, 0.6),
            octaves: 4,
            height_scale: 0.68,
            material: "arctic",
            sky: "overcast",
            strata: None,
            // A glaciated coast, so the three bands are three different
            // processes. The drowned floor is under water and sediment and
            // takes almost nothing; the walls are the fluvial band the filter
            // was built for; the tops are frost-shattered and avalanche-swept,
            // which reads as cuts confined to the steep faces with the rock
            // scoured bare rather than painted.
            erosion: Some(ErosionFilter {
                ..banded(
                    0.09,
                    ErosionShape {
                        strength: 0.35,
                        flat_guard: 1.4,
                        sediment: 0.8,
                        ..base
                    },
                    ErosionShape {
                        strength: 1.0,
                        flat_guard: 0.8,
                        ..base
                    },
                    ErosionShape {
                        strength: 1.25,
                        slope_onset: 0.5,
                        flat_guard: 0.8,
                        sediment: 0.15,
                        ..base
                    },
                )
            }),
            vegetation: Some(Vegetation {
                density: 0.4,
                scale: 0.8,
                // Forest clinging to the walls, nothing on the water-cut
                // floors.
                bare_flats: 0.50,
                ..Vegetation::default()
            }),
            thermal: 0,
            hydraulic: 0,
            water: Some(0.42),
        },
        // A shield volcano is a dome, and loose ash does not hold a slope —
        // which is what the thermal passes say.
        "ashfields" => Recipe {
            noise: NoiseKind::Ridged,
            landform: land(LandShape::Dome, 0.85, 0.80, 0.4),
            octaves: 5,
            height_scale: 0.55,
            material: "volcanic",
            sky: "overcast",
            strata: None,
            // Ash falls on everything equally and nothing has grown back, so
            // this is the preset with no reason to band anything — and now it
            // genuinely does not, where a global tilt used to be quietly
            // banding it anyway against its own description.
            erosion: Some(flat(
                0.11,
                ErosionShape {
                    strength: 0.55,
                    sediment: 0.75,
                    ..base
                },
            )),
            vegetation: None,
            thermal: 45,
            hydraulic: 0,
            water: None,
        },
        // An impact basin: raised rim, sunk floor, and no water or air to
        // have softened either.
        "moonscape" => Recipe {
            noise: NoiseKind::DiamondSquare,
            landform: land(LandShape::Crater, 0.9, 0.58, 0.3),
            octaves: 8,
            height_scale: 0.45,
            material: "volcanic",
            sky: "night",
            strata: None,
            erosion: None,
            vegetation: None,
            thermal: 0,
            hydraulic: 0,
            water: None,
        },
        // "alpine" and anything unknown. The one preset that genuinely wants
        // mountains everywhere — so no structure, and a heavy warp instead, to
        // bend the ranges into something that runs somewhere.
        _ => Recipe {
            noise: NoiseKind::Ridged,
            landform: land(LandShape::Plain, 0.0, 0.7, 0.65),
            octaves: 4,
            height_scale: DEFAULT_TERRAIN_HEIGHT_SCALE,
            material: "verdant",
            sky: "clear-day",
            strata: None,
            // The preset the bands were designed on. Meadow and forest below
            // the treeline, where creep rounds everything and the water
            // spreads instead of concentrating; bare rock and branching
            // gullies between the lines; and above the snowline, chutes —
            // steeper, sharper, and only on ground steep enough to shed, with
            // the rock scoured rather than silted. The regions say all of
            // that; there is no second global tilt on top of them any more,
            // and the numbers below have absorbed the one there used to be.
            erosion: Some(ErosionFilter {
                ..banded(
                    0.11,
                    ErosionShape {
                        strength: 0.16,
                        flat_guard: 0.9,
                        sediment: 0.8,
                        ..base
                    },
                    base,
                    ErosionShape {
                        strength: 1.725,
                        slope_onset: 0.45,
                        gully_weight: 0.75,
                        sediment: 0.15,
                        ..base
                    },
                )
            }),
            vegetation: Some(Vegetation {
                density: 0.75,
                scale: 1.0,
                // Alpine meadow is a real thing, so only a little.
                bare_flats: 0.20,
                ..Vegetation::default()
            }),
            thermal: 0,
            hydraulic: 0,
            water: None,
        },
    }
}

/// Lower a preset to commands against `scene`.
///
/// The terrain is rebuilt rather than edited in place — a preset is a
/// deliberate "start here", unlike a `terrain <style>` line, which preserves
/// the weathering someone tuned. Its seed is kept, though: clicking the same
/// preset twice should give the same landscape, and clicking a *different* one
/// should be recognisably the same land under different conditions.
pub fn scene_preset(id: &str, scene: &Scene) -> Vec<Command> {
    let r = recipe(id);
    let existing = scene.objects.iter().find_map(|o| match &o.kind {
        ObjectKind::Terrain { source, size, .. } => Some((
            o.id,
            *size,
            match source {
                TerrainSource::Procedural(p) => p.seed,
                TerrainSource::ImportedPng { .. } => 0,
            },
            match source {
                TerrainSource::Procedural(p) => Some(*p),
                TerrainSource::ImportedPng { .. } => None,
            },
        )),
        _ => None,
    });
    // The seed and the resolution survive a preset. **The painting does not.**
    //
    // A preset is a whole landscape, not a set of sliders: a different
    // generator, different relief, a different waterline. Strokes are placed
    // against the ground that was under them, and that ground is exactly what a
    // preset replaces — so kept, they land on features that no longer exist,
    // which reads as the preset being broken rather than as the paint being
    // stale. Clearing is also the reversible choice: it is one undo, and it is
    // visible, where a stroke silently sitting on the wrong ridge is neither.
    let (id_of, size, seed, prior) = match existing {
        Some((i, s, seed, prior)) => (Some(i), s, seed, prior),
        None => (None, 256, 0, None),
    };
    let paint = Vec::new();

    // The erosion regions sit where the palette changes colour, so a preset
    // that picks a palette picks the lines with it. Left at the defaults, a
    // desert scene banded its erosion at verdant's treeline and snowline —
    // 0.55 and 0.74 against sand that stops at 0.52 and caprock that starts at
    // 0.45 — so the region you were tuning was not the region you could see.
    let erosion = r.erosion.map(|mut e| {
        let [lo, hi] = crate::material_bands(r.material);
        e.treeline = lo;
        e.snowline = hi;
        e
    });

    // A preset owns what it *names*. It names the generator, the octave count
    // and the landform, so those are its to set; it says nothing about
    // frequency, lacunarity or gain, so those stay as the user left them —
    // along with the seed, which was already preserved for the same reason.
    //
    // Spreading `..NoiseParams::default()` reset all three to 2.0/2.0/0.5 on
    // every preset click while keeping the seed, so the land stayed
    // recognisable and only the sliders snapped back. That reads as the
    // sliders having stopped working rather than as a preset having loaded.
    // The Muse path was given exactly this treatment after the same complaint
    // — see `compile.rs`, "one casual `terrain mountains` undid an hour in
    // three Labs" — and the preset rail was not.
    let kind = ObjectKind::Terrain {
        source: TerrainSource::Procedural(NoiseParams {
            kind: r.noise,
            seed,
            octaves: r.octaves,
            landform: r.landform,
            frequency: prior.map_or(NoiseParams::default().frequency, |p| p.frequency),
            lacunarity: prior.map_or(NoiseParams::default().lacunarity, |p| p.lacunarity),
            gain: prior.map_or(NoiseParams::default().gain, |p| p.gain),
        }),
        size,
        height_scale: r.height_scale,
        material: r.material.into(),
        strata: r.strata,
        erosion,
        vegetation: r.vegetation,
        thermal_passes: r.thermal,
        hydraulic_passes: r.hydraulic,
        paint,
    };

    let mut out = Vec::new();
    match id_of {
        Some(id) => out.push(Command::SetKind { id, kind }),
        None => out.push(Command::AddObject {
            name: "terrain".into(),
            kind,
            transform: Transform::default(),
        }),
    }

    // Water is an object, so a preset that wants none has to take away the one
    // the previous preset left — otherwise every scene after "Island" is
    // underwater and nothing in the UI explains why.
    let water = scene.objects.iter().find_map(|o| match o.kind {
        ObjectKind::WaterPlane { .. } => Some(o.id),
        _ => None,
    });
    match (r.water, water) {
        (Some(level), Some(id)) => out.push(Command::SetKind {
            id,
            kind: ObjectKind::WaterPlane { level },
        }),
        (Some(level), None) => out.push(Command::AddObject {
            name: "water".into(),
            kind: ObjectKind::WaterPlane { level },
            transform: Transform::default(),
        }),
        (None, Some(id)) => out.push(Command::RemoveObject { id }),
        (None, None) => {}
    }

    out.push(Command::SetSky {
        sky: Sky {
            preset: r.sky.into(),
            // Explicitly detached from any custom params: a preset is a
            // complete look, and half of someone else's sky in it is not one.
            params: None,
            ..scene.sky.clone()
        },
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::Document;

    fn doc_with_terrain() -> Document {
        let mut doc = Document::default();
        doc.dispatch(Command::AddObject {
            name: "terrain".into(),
            kind: ObjectKind::Terrain {
                source: TerrainSource::Procedural(NoiseParams {
                    seed: 42,
                    ..NoiseParams::default()
                }),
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
        doc.scene
            .objects
            .iter()
            .find(|o| matches!(o.kind, ObjectKind::Terrain { .. }))
            .unwrap();
        doc
    }

    fn apply(doc: &mut Document, id: &str) {
        for c in scene_preset(id, &doc.scene) {
            doc.dispatch(c).unwrap();
        }
    }

    /// A preset replaces the ground the strokes were placed against, so it
    /// takes the strokes with it. Kept, they would sit on features that no
    /// longer exist — which reads as the preset being broken rather than as
    /// the paint being stale — and it is one undo away either way.
    #[test]
    fn a_preset_clears_the_painting() {
        use crate::paint::{Brush, PaintTarget, Stroke};
        let mut doc = doc_with_terrain();
        let id = doc.scene.objects[0].id;
        doc.dispatch(Command::Paint {
            id,
            strokes: vec![Stroke {
                target: PaintTarget::Ground,
                brush: Brush::default(),
                points: vec![[0.5, 0.5]],
            }],
        })
        .unwrap();
        let painted = matches!(
            &doc.scene.objects[0].kind,
            ObjectKind::Terrain { paint, .. } if !paint.is_empty()
        );
        assert!(painted, "the stroke did not land");

        let steps = scene_preset("canyon", &doc.scene).len();
        apply(&mut doc, "canyon");
        let ObjectKind::Terrain { paint, .. } = &doc.scene.objects[0].kind else {
            unreachable!()
        };
        assert!(paint.is_empty(), "a preset kept {} strokes", paint.len());

        // …and it is ordinary history, not a one-way door: undoing the preset
        // brings the strokes back. The app wraps a preset in one group, so
        // this is one Ctrl-Z there; here it is one per command.
        for _ in 0..steps {
            doc.undo().expect("a preset is undoable");
        }
        let ObjectKind::Terrain { paint, .. } = &doc.scene.objects[0].kind else {
            unreachable!()
        };
        assert_eq!(paint.len(), 1, "undo did not bring the painting back");
    }

    /// A preset's erosion regions have to sit where its own palette changes
    /// colour. Left at the shared defaults they sat at verdant's two lines
    /// whatever palette the preset chose, so on a desert or arctic scene the
    /// region you were tuning was not the region you could see.
    #[test]
    fn every_preset_bands_where_its_palette_changes() {
        for preset in SCENE_PRESETS {
            let name = preset.id;
            let mut doc = doc_with_terrain();
            apply(&mut doc, name);
            let ObjectKind::Terrain {
                material, erosion, ..
            } = &doc.scene.objects[0].kind
            else {
                unreachable!()
            };
            let Some(e) = erosion else { continue };
            let [lo, hi] = crate::material_bands(material);
            assert!(
                (e.treeline - lo).abs() < 1e-6 && (e.snowline - hi).abs() < 1e-6,
                "{name} paints {material} but bands at ({}, {}) instead of ({lo}, {hi})",
                e.treeline,
                e.snowline
            );
        }
    }

    /// A preset owns what it names. It names the generator, the octaves and
    /// the landform; it says nothing about frequency, lacunarity or gain, so
    /// those are the user's and survive the click — as the seed already did.
    #[test]
    fn a_preset_keeps_what_it_does_not_name() {
        let mut doc = doc_with_terrain();
        let id = doc.scene.objects[0].id;
        // Dial the three the recipes never mention.
        let tuned = NoiseParams {
            seed: 42,
            frequency: 5.5,
            lacunarity: 2.75,
            gain: 0.72,
            octaves: 9,
            ..NoiseParams::default()
        };
        let ObjectKind::Terrain { size, .. } = doc.scene.objects[0].kind.clone() else {
            unreachable!()
        };
        doc.dispatch(Command::SetKind {
            id,
            kind: ObjectKind::Terrain {
                source: TerrainSource::Procedural(tuned),
                size,
                height_scale: 0.55,
                material: "verdant".into(),
                strata: None,
                erosion: None,
                vegetation: None,
                thermal_passes: 0,
                hydraulic_passes: 0,
                paint: Vec::new(),
            },
        })
        .unwrap();

        apply(&mut doc, "canyon");
        let ObjectKind::Terrain { source, .. } = &doc.scene.objects[0].kind else {
            unreachable!()
        };
        let TerrainSource::Procedural(p) = source else {
            panic!("a preset should leave the terrain procedural")
        };
        assert_eq!(
            p.frequency, 5.5,
            "the preset reset a frequency it never named"
        );
        assert_eq!(
            p.lacunarity, 2.75,
            "the preset reset a lacunarity it never named"
        );
        assert_eq!(p.gain, 0.72, "the preset reset a gain it never named");
        assert_eq!(p.seed, 42, "the seed is meant to survive a preset");
        // …and it does set the ones it does name.
        assert_eq!(
            p.kind,
            recipe("canyon").noise,
            "the preset did not set its generator"
        );
        assert_eq!(
            p.octaves,
            recipe("canyon").octaves,
            "the preset did not set its octaves"
        );
    }

    /// Every preset has to compile against a real scene and leave it valid.
    #[test]
    fn every_preset_applies() {
        for p in SCENE_PRESETS {
            let mut doc = doc_with_terrain();
            apply(&mut doc, p.id);
            let terrain = doc
                .scene
                .objects
                .iter()
                .find(|o| matches!(o.kind, ObjectKind::Terrain { .. }))
                .unwrap_or_else(|| panic!("{} left no terrain", p.id));
            match &terrain.kind {
                ObjectKind::Terrain {
                    height_scale,
                    strata,
                    erosion,
                    vegetation,
                    ..
                } => {
                    assert!(*height_scale > 0.0, "{}", p.id);
                    if let Some(s) = strata {
                        assert_eq!(*s, s.sanitized(), "{} has out-of-range bedding", p.id);
                    }
                    if let Some(e) = erosion {
                        assert_eq!(*e, e.sanitized(), "{} has out-of-range erosion", p.id);
                    }
                    if let Some(v) = vegetation {
                        assert_eq!(*v, v.sanitized(), "{} has out-of-range plants", p.id);
                    }
                }
                _ => unreachable!(),
            }
        }
    }

    /// A preset that wants no water must remove the water the last one left,
    /// or every scene after Island is quietly drowned.
    #[test]
    fn a_dry_preset_drains_the_previous_one() {
        let mut doc = doc_with_terrain();
        apply(&mut doc, "island");
        assert!(doc
            .scene
            .objects
            .iter()
            .any(|o| matches!(o.kind, ObjectKind::WaterPlane { .. })));
        apply(&mut doc, "canyon");
        assert!(
            !doc.scene
                .objects
                .iter()
                .any(|o| matches!(o.kind, ObjectKind::WaterPlane { .. })),
            "the canyon is underwater"
        );
    }

    /// Presets keep the seed, so switching between them shows the same land
    /// under different conditions rather than rerolling the world each click.
    #[test]
    fn presets_keep_the_seed() {
        let mut doc = doc_with_terrain();
        for p in SCENE_PRESETS {
            apply(&mut doc, p.id);
            let seed = doc.scene.objects.iter().find_map(|o| match &o.kind {
                ObjectKind::Terrain {
                    source: TerrainSource::Procedural(np),
                    ..
                } => Some(np.seed),
                _ => None,
            });
            assert_eq!(seed, Some(42), "{} rerolled the seed", p.id);
        }
    }

    /// They differ. A table of eight entries that lower to the same thing is
    /// easy to write and impossible to notice.
    #[test]
    fn no_two_presets_are_the_same_scene() {
        let base = doc_with_terrain();
        let mut seen: Vec<(&str, String)> = Vec::new();
        for p in SCENE_PRESETS {
            let mut doc = Document::new(base.scene.clone());
            apply(&mut doc, p.id);
            let json = serde_json::to_string(&doc.scene).unwrap();
            if let Some((other, _)) = seen.iter().find(|(_, j)| *j == json) {
                panic!("{} and {} are the same scene", p.id, other);
            }
            seen.push((p.id, json));
        }
    }
}
