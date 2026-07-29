//! Procedural terrain materials (M3, FR-MAT): four layers blended by
//! altitude and slope windows. Presets here; custom layer editing arrives
//! with the M4 UI. Shared with the M5 tracer like the sky palettes.

/// One material layer: color shown where the fragment's altitude
/// (normalized [0,1]) and slope (1 − normal.y, [0,1]) fall in its windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MaterialLayer {
    pub color: [f32; 3],
    pub alt: [f32; 2],
    pub slope: [f32; 2],
}

pub const MATERIAL_PRESETS: [&str; 4] = ["verdant", "desert", "volcanic", "arctic"];

/// Layers for a named preset; unknown names (and the serde default "")
/// fall back to `verdant`.
/// Layer 0 is always the **ground cover** — the layer plants grow on. The
/// vegetation scatter reads its weight directly (`veg_place.wgsl`) rather than
/// keeping its own idea of where the grass is, which is the difference between
/// plants that follow the paint and plants standing on painted rock.
pub const GROUND_COVER: usize = 0;

pub fn material_layers(name: &str) -> [MaterialLayer; 4] {
    let l = |color: [f32; 3], alt: [f32; 2], slope: [f32; 2]| MaterialLayer { color, alt, slope };
    match name {
        "desert" => [
            l([0.84, 0.70, 0.45], [0.0, 0.52], [0.0, 0.26]), // sand
            l([0.68, 0.37, 0.21], [0.0, 1.0], [0.12, 0.72]), // red rock
            l([0.35, 0.24, 0.20], [0.0, 1.0], [0.52, 1.0]),  // dark cliff
            l([0.72, 0.62, 0.42], [0.45, 1.0], [0.0, 0.25]), // sun-bleached caprock
        ],
        "volcanic" => [
            l([0.15, 0.13, 0.13], [0.0, 0.6], [0.0, 0.4]), // basalt
            l([0.47, 0.44, 0.43], [0.0, 1.0], [0.0, 0.5]), // ash
            l([0.54, 0.17, 0.07], [0.0, 1.0], [0.5, 1.0]), // scorched cliff
            l([0.31, 0.26, 0.24], [0.55, 1.0], [0.0, 0.3]), // cinder tops
        ],
        "arctic" => [
            l([0.93, 0.95, 0.98], [0.0, 1.0], [0.0, 0.35]), // snow
            l([0.62, 0.77, 0.88], [0.0, 0.45], [0.1, 0.6]), // ice
            l([0.40, 0.43, 0.50], [0.0, 1.0], [0.32, 1.0]), // exposed rock
            l([0.98, 0.99, 1.0], [0.6, 1.0], [0.0, 0.3]),   // deep snow
        ],
        // "verdant" and anything unknown — the classic look.
        //
        // Warmer and greener than it was: the old palette put a desaturated
        // olive against a warm grey rock and a neutral snow, and at any
        // distance the three collapsed into one brown. Chroma is what
        // separates layers at a distance, not value.
        _ => [
            l([0.24, 0.38, 0.16], [0.0, 0.55], [0.0, 0.28]), // grass
            l([0.40, 0.31, 0.19], [0.0, 0.80], [0.0, 0.55]), // loam
            l([0.45, 0.44, 0.43], [0.0, 1.0], [0.45, 1.0]),  // rock, cool
            l([0.95, 0.96, 0.98], [0.74, 1.0], [0.0, 0.4]),  // snow
        ],
    }
}

/// The beach a preset lays down where gentle ground meets the water, and the
/// bed it shows under the shallows.
///
/// A shore is not the same rock as the hillside above it: it is whatever the
/// water has sorted and left there, which is sand on a gentle shore and the
/// bare rock of the cliff on a steep one. So this is used *with* the slope —
/// the shader lays it on flat ground near the waterline and leaves cliffs
/// alone, because a beach halfway up a sea cliff is the giveaway that a
/// shoreline was drawn as a contour rather than deposited.
pub fn material_beach(name: &str) -> [f32; 3] {
    match name {
        "desert" => [0.86, 0.76, 0.55],   // pale quartz sand
        "volcanic" => [0.22, 0.20, 0.19], // black sand
        "arctic" => [0.60, 0.62, 0.64],   // grey shingle
        _ => [0.76, 0.71, 0.56],          // ordinary sand
    }
}

/// The two altitude lines this palette actually paints at: where the ground
/// cover gives way, and where the cap layer takes over.
///
/// The erosion filter carves in three altitude regions, and the whole reason
/// they are worth having is that they are the regions you can *see*. Reading
/// the lines off the palette rather than fixing them makes that true for every
/// palette instead of only for the one they were tuned against: a desert's
/// sand ends at 0.52 and its caprock starts at 0.45, an arctic palette's ice
/// ends at 0.45 and its deep snow starts at 0.60. Fixed at verdant's 0.55 and
/// 0.74, the middle region of a desert straddled two colours and its top
/// region began a third of the way above where the rock actually changed.
///
/// Derived, not restated: layer 0's altitude ceiling and layer 3's altitude
/// floor, in that order, sorted so the pair is always ascending. A palette
/// whose two lines cross — legal, and the arctic one nearly does — yields a
/// thin middle rather than an inverted one.
pub fn material_bands(name: &str) -> [f32; 2] {
    let l = material_layers(name);
    let (a, b) = (l[GROUND_COVER].alt[1], l[3].alt[0]);
    if a <= b {
        [a, b]
    } else {
        [b, a]
    }
}

/// The tone of the debris the erosion filter deposits in gully floors — a
/// fifth, *placed* layer rather than a windowed one: the ridge map says where
/// water has run, so the material paints those lines with the preset's own
/// sediment instead of whatever the altitude/slope windows happened to pick.
///
/// What matters is that it *contrasts* with the slope it lies on, not which
/// direction the contrast runs. Usually the deposit is the paler thing —
/// sorted, dry, fine-grained rock flour against vegetated or shadowed ground.
/// On volcanic terrain it inverts: the slope is already pale ash, and the
/// drainage lines are where the ash has been scoured back to wet basalt.
///
/// **Three tones, not one**, indexed by the erosion filter's own altitude
/// bands (`erosion::VALLEY`, `HILLSIDE`, `SUMMIT`). A deposit is sorted by
/// how far it has travelled: what lies in a summit couloir is angular frost
/// debris off the face above it, what lies on a mid-slope is coarse washed
/// grit, and what reaches a valley floor has been ground fine and mixed with
/// whatever grows there. Painting all three the same tone is the tell that
/// the sediment is a texture rather than a deposit.
///
/// This costs no control: the palette owns colour, the Lab owns amounts, and
/// the *amount* per band is already an erosion setting.
pub fn material_sediment(name: &str) -> [[f32; 3]; 3] {
    match name {
        // Wadi silt, then washed grit, then the pale caprock dust above.
        "desert" => [[0.74, 0.63, 0.46], [0.80, 0.70, 0.53], [0.86, 0.79, 0.64]],
        // Ash scoured back to wet basalt; darker and wetter lower down.
        "volcanic" => [[0.23, 0.22, 0.22], [0.29, 0.27, 0.26], [0.38, 0.36, 0.35]],
        // Outwash, then till, then rock flour straight off the ice.
        "arctic" => [[0.55, 0.58, 0.60], [0.63, 0.67, 0.71], [0.74, 0.79, 0.84]],
        // Dark organic alluvium in the bottoms, scree dust on the tops.
        _ => [[0.44, 0.41, 0.34], [0.56, 0.52, 0.45], [0.68, 0.66, 0.62]],
    }
}

/// How much of each species this palette grows: grass, shrub, tree.
///
/// The scatter is part of the material, not a separate decision: a preset says
/// what this ground *is*, and what grows on it follows from that. Volcanic
/// rock grows almost nothing, desert grows scrub and no lawn, and the arctic
/// palette's green is lichen and dwarf willow rather than meadow.
pub fn material_vegetation(name: &str) -> [f32; 3] {
    match name {
        "desert" => [0.16, 0.72, 0.10],
        "volcanic" => [0.04, 0.16, 0.02],
        "arctic" => [0.26, 0.40, 0.07],
        _ => [1.0, 0.85, 0.72],
    }
}

/// How much procedural rock detail this palette wants: strata banding, grain,
/// and the dark varnish that collects on stable faces.
///
/// Sedimentary rock is the case that needs it. Flat colour bands read as a
/// contour map, and what makes red rock look like rock rather than like paint
/// is that the bedding is *disrupted* — warped out of the horizontal, cut by
/// grain, and streaked with the manganese-and-iron coating that darkens any
/// face old enough to have stopped moving. Grass and snow want none of it;
/// snow especially, where banding would read as a rendering error.
pub fn material_rock_detail(name: &str) -> f32 {
    match name {
        "desert" => 1.0,
        "volcanic" => 0.55,
        "arctic" => 0.0,
        _ => 0.22,
    }
}

#[cfg(test)]
mod band_tests {
    use super::*;

    /// The lines have to land on the palette's own colour changes, or the
    /// promise the regions rest on — that the band you are tuning is the band
    /// you can see — is only true for the palette they were tuned against.
    #[test]
    fn every_palette_lines_up_with_its_own_colours() {
        for name in MATERIAL_PRESETS {
            let [lo, hi] = material_bands(name);
            let l = material_layers(name);
            assert!(lo <= hi, "{name}: lines cross ({lo}, {hi})");
            assert!(
                (0.0..=1.0).contains(&lo) && (0.0..=1.0).contains(&hi),
                "{name}: lines outside the height range"
            );
            // Both are a boundary the palette actually draws.
            let drawn: Vec<f32> = l.iter().flat_map(|m| [m.alt[0], m.alt[1]]).collect();
            for line in [lo, hi] {
                assert!(
                    drawn.iter().any(|d| (d - line).abs() < 1e-6),
                    "{name}: {line} is not a boundary this palette paints at"
                );
            }
        }
    }

    /// And they are not all the same, which is the point — a fixed pair would
    /// have been right for one palette and wrong for three.
    #[test]
    fn the_palettes_disagree_about_where_their_lines_are() {
        let all: Vec<[f32; 2]> = MATERIAL_PRESETS.iter().map(|n| material_bands(n)).collect();
        assert!(
            all.iter().any(|b| b != &all[0]),
            "every palette wants the same two lines: {all:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The blend the terrain fragment shader performs, mirrored so the test
    /// asks the same question the renderer does (`terrain.wgsl` `fs_main`).
    fn weight(l: &MaterialLayer, alt: f32, slope: f32) -> f32 {
        fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
            let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        }
        let wa = smoothstep(l.alt[0] - 0.08, l.alt[0] + 0.08, alt)
            * (1.0 - smoothstep(l.alt[1] - 0.08, l.alt[1] + 0.08, alt));
        let ws = smoothstep(l.slope[0] - 0.06, l.slope[0] + 0.06, slope)
            * (1.0 - smoothstep(l.slope[1] - 0.06, l.slope[1] + 0.06, slope));
        wa * ws
    }

    /// Every (altitude, slope) a fragment can land on must be claimed by some
    /// layer. Where none of the four windows covers it, the shader's `+ 1e-4`
    /// floor makes all four weights equal and the albedo becomes the
    /// *unweighted mean of the whole palette* — a grey that belongs to no
    /// layer. It shows up as blotches on exactly the ground that falls in the
    /// gap, and it is invisible in the preset table: you have to sweep the
    /// square to see it.
    #[test]
    fn every_preset_covers_the_whole_altitude_slope_square() {
        for preset in MATERIAL_PRESETS {
            let layers = material_layers(preset);
            let mut worst = (f32::MAX, 0.0f32, 0.0f32);
            for ai in 0..=50 {
                for si in 0..=50 {
                    let (alt, slope) = (ai as f32 / 50.0, si as f32 / 50.0);
                    let best = layers
                        .iter()
                        .map(|l| weight(l, alt, slope))
                        .fold(0.0f32, f32::max);
                    if best < worst.0 {
                        worst = (best, alt, slope);
                    }
                }
            }
            assert!(
                worst.0 >= 0.05,
                "{preset}: nothing covers altitude {:.2} / slope {:.2} \
                 (best layer weight {:.4}) — that ground renders as palette grey",
                worst.1,
                worst.2,
                worst.0
            );
        }
    }
}
