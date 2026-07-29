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

/// Half-widths of the material's own crossfades, mirroring `terrain.wgsl`.
const ALT_SOFT: f32 = 0.08;
/// How far either side of a candidate line to stand when measuring the colour
/// change across it. Twice the crossfade, because at one crossfade you are
/// still inside the fade — and on a palette whose edges are close together,
/// inside the *neighbouring* one as well, which makes two real lines look like
/// no line at all.
const PROBE_REACH: f32 = 2.0 * ALT_SOFT;
const SLOPE_SOFT: f32 = 0.06;

/// The albedo this palette paints at a given altitude and slope — the same
/// blend the fragment shader runs, so a question asked here gets the answer the
/// screen will give.
fn albedo_at(layers: &[MaterialLayer; 4], alt: f32, slope: f32) -> [f32; 3] {
    let step = |e0: f32, e1: f32, x: f32| {
        let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let (mut acc, mut wsum) = ([0.0f32; 3], 0.0f32);
    for m in layers {
        let wa = step(m.alt[0] - ALT_SOFT, m.alt[0] + ALT_SOFT, alt)
            * (1.0 - step(m.alt[1] - ALT_SOFT, m.alt[1] + ALT_SOFT, alt));
        let ws = step(m.slope[0] - SLOPE_SOFT, m.slope[0] + SLOPE_SOFT, slope)
            * (1.0 - step(m.slope[1] - SLOPE_SOFT, m.slope[1] + SLOPE_SOFT, slope));
        let w = wa * ws + 1e-4;
        for (a, c) in acc.iter_mut().zip(m.color) {
            *a += c * w;
        }
        wsum += w;
    }
    [acc[0] / wsum, acc[1] / wsum, acc[2] / wsum]
}

/// Perceptual distance between two linear-light colours, in CIE Lab ΔE.
///
/// Needed rather than an RGB difference because the question is "would anyone
/// see this boundary", and RGB says a dark-blue step and a mid-green step of
/// the same magnitude are equally visible, which is not true of eyes.
fn delta_e(a: [f32; 3], b: [f32; 3]) -> f32 {
    let lab = |c: [f32; 3]| {
        // Linear sRGB → XYZ (D65) → Lab.
        let x = 0.4124 * c[0] + 0.3576 * c[1] + 0.1805 * c[2];
        let y = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let z = 0.0193 * c[0] + 0.1192 * c[1] + 0.9505 * c[2];
        let f = |t: f32| {
            if t > 0.008_856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        let (fx, fy, fz) = (f(x / 0.9505), f(y), f(z / 1.089));
        [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
    };
    let (p, q) = (lab(a), lab(b));
    ((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)).sqrt()
}

/// Roughly the smallest colour step anyone notices. Below this a "boundary" is
/// a number in a table rather than something on the screen.
const JUST_NOTICEABLE: f32 = 5.0;

/// The two altitudes this palette actually changes colour at.
///
/// The erosion filter carves in three altitude regions, and the whole reason
/// they are worth having is that they are the regions you can *see*. So the
/// lines are read off the palette — but **measured, not assumed.**
///
/// The obvious rule is to take layer 0's altitude ceiling and layer 3's
/// altitude floor. That is a claim about how the layer list happens to be
/// ordered, and it is wrong on three of the four palettes. Arctic's layer 0 is
/// snow, spanning the whole height range, so its ceiling is 1.0 — not a colour
/// change, just the top of the map — and the summit region came out covering
/// 1.5% of the range at half weight while the palette's one real line, ice
/// giving way to rock at 0.45, went unused. Desert and volcanic fared better
/// but still produced a middle region that never reached full weight anywhere.
///
/// This measures instead. Every interior window edge is a candidate; each is
/// scored by the perceptual distance across it, taking the strongest slope
/// because a break visible on gentle ground is a real break; anything under
/// the just-noticeable threshold is dropped, and candidates closer together
/// than the crossfade could resolve are merged.
///
/// **A palette with only one visible line gets that line twice**, which the
/// filter reads as two regions rather than three — an exact collapse, since
/// the middle weight is then identically zero everywhere and the other two
/// still sum to one. That is the honest answer for desert, volcanic and
/// arctic: four colours each, but only two of them gated on altitude at all.
/// Verdant is the exception that carries three.
pub fn material_bands(name: &str) -> [f32; 2] {
    let layers = material_layers(name);

    // Every interior edge either layer draws. The map's own floor and ceiling
    // are not colour changes.
    let mut seen: Vec<f32> = Vec::new();
    for m in &layers {
        for e in [m.alt[0], m.alt[1]] {
            if e > 1e-3 && e < 1.0 - 1e-3 && !seen.iter().any(|s| (s - e).abs() < 1e-4) {
                seen.push(e);
            }
        }
    }
    seen.sort_by(f32::total_cmp);

    // Score each by how much the colour moves across it, at the slope where it
    // shows most.
    let mut scored: Vec<(f32, f32)> = seen
        .iter()
        .map(|&e| {
            let mut best = 0.0f32;
            for i in 0..=40 {
                let slope = i as f32 / 40.0;
                let below = albedo_at(&layers, (e - PROBE_REACH).max(0.0), slope);
                let above = albedo_at(&layers, (e + PROBE_REACH).min(1.0), slope);
                best = best.max(delta_e(below, above));
            }
            (e, best)
        })
        .filter(|(_, d)| *d >= JUST_NOTICEABLE)
        .collect();

    // Merge edges the crossfade cannot tell apart, keeping the lower one —
    // the altitude at which the new colour starts arriving.
    let mut merged: Vec<(f32, f32)> = Vec::new();
    for (e, d) in scored.drain(..) {
        match merged.last_mut() {
            Some(last) if (e - last.0).abs() < 2.0 * ALT_SOFT => last.1 = last.1.max(d),
            _ => merged.push((e, d)),
        }
    }

    match merged.len() {
        0 => [0.5, 0.5],
        1 => [merged[0].0, merged[0].0],
        _ => {
            // The two strongest, back in altitude order.
            merged.sort_by(|a, b| b.1.total_cmp(&a.1));
            let (mut lo, mut hi) = (merged[0].0, merged[1].0);
            if lo > hi {
                std::mem::swap(&mut lo, &mut hi);
            }
            [lo, hi]
        }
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

    /// Every line the palette hands the erosion filter has to be a line you can
    /// *see*. The rule this replaced read layer 0's ceiling and layer 3's
    /// floor, which is a claim about list order rather than a measurement, and
    /// it put arctic's upper line at 1.0 — the top of the map, not a colour
    /// change.
    #[test]
    fn every_line_is_a_colour_change_someone_would_notice() {
        for name in MATERIAL_PRESETS {
            let layers = material_layers(name);
            let [lo, hi] = material_bands(name);
            assert!(lo <= hi, "{name}: lines cross ({lo}, {hi})");
            assert!(
                (0.0..=1.0).contains(&lo) && (0.0..=1.0).contains(&hi),
                "{name}: a line outside the height range"
            );
            for line in [lo, hi] {
                let mut best = 0.0f32;
                for i in 0..=40 {
                    let slope = i as f32 / 40.0;
                    best = best.max(delta_e(
                        albedo_at(&layers, (line - PROBE_REACH).max(0.0), slope),
                        albedo_at(&layers, (line + PROBE_REACH).min(1.0), slope),
                    ));
                }
                assert!(
                    best >= JUST_NOTICEABLE,
                    "{name}: nothing visible happens at {line} (ΔE {best:.1}) — the \
                     region boundary is a number in a table, not something on screen"
                );
            }
        }
    }

    /// …and nothing *stronger* was passed over. This is the other half: a rule
    /// that returns two visible lines is still wrong if it skipped a better
    /// one, which is exactly how arctic ended up banded at 0.60 while its real
    /// line at 0.45 went unused.
    #[test]
    fn no_stronger_line_was_passed_over() {
        for name in MATERIAL_PRESETS {
            let layers = material_layers(name);
            let [lo, hi] = material_bands(name);
            let strength = |line: f32| {
                let mut best = 0.0f32;
                for i in 0..=40 {
                    let slope = i as f32 / 40.0;
                    best = best.max(delta_e(
                        albedo_at(&layers, (line - PROBE_REACH).max(0.0), slope),
                        albedo_at(&layers, (line + PROBE_REACH).min(1.0), slope),
                    ));
                }
                best
            };
            let weakest = strength(lo).min(strength(hi));
            for m in &layers {
                for e in [m.alt[0], m.alt[1]] {
                    if e <= 1e-3 || e >= 1.0 - 1e-3 {
                        continue; // the map's own floor and ceiling
                    }
                    // Only edges the chosen lines did not already cover.
                    if (e - lo).abs() < 2.0 * ALT_SOFT || (e - hi).abs() < 2.0 * ALT_SOFT {
                        continue;
                    }
                    assert!(
                        strength(e) <= weakest,
                        "{name}: {e} is a stronger colour change (ΔE {:.1}) than a line \
                         that was chosen (ΔE {weakest:.1})",
                        strength(e)
                    );
                }
            }
        }
    }

    /// A palette with one visible line gets it twice, and that has to be an
    /// *exact* collapse: the middle region identically absent, the other two
    /// still summing to one. Otherwise "two regions" would mean a thin third
    /// one nobody asked for.
    #[test]
    fn a_palette_with_one_line_gets_two_regions_exactly() {
        use crate::{ErosionFilter, HILLSIDE};
        let mut collapsed = 0;
        for name in MATERIAL_PRESETS {
            let [lo, hi] = material_bands(name);
            if (hi - lo).abs() > 1e-4 {
                continue;
            }
            collapsed += 1;
            let f = ErosionFilter {
                treeline: lo,
                snowline: hi,
                ..ErosionFilter::default()
            };
            for i in 0..=100 {
                let h = i as f32 / 100.0;
                let w = crate::erosion::zone_weights(h, &f);
                assert_eq!(
                    w[HILLSIDE], 0.0,
                    "{name}: the middle region is present at height {h}"
                );
                assert!(
                    (w[0] + w[1] + w[2] - 1.0).abs() < 1e-5,
                    "{name}: the regions do not sum to one at height {h}"
                );
            }
        }
        assert!(
            collapsed >= 1,
            "no palette collapsed — the two-region case is untested"
        );
    }

    /// The palettes disagree about where their lines are, and about how many
    /// they have. A fixed pair would have been right for one of the four.
    #[test]
    fn the_palettes_disagree_about_their_own_lines() {
        let all: Vec<[f32; 2]> = MATERIAL_PRESETS.iter().map(|n| material_bands(n)).collect();
        assert!(
            all.iter().any(|b| b != &all[0]),
            "every palette wants the same two lines: {all:?}"
        );
        assert!(
            all.iter().any(|b| (b[1] - b[0]).abs() < 1e-4)
                && all.iter().any(|b| (b[1] - b[0]).abs() > 1e-4),
            "every palette wants the same *number* of regions: {all:?}"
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
