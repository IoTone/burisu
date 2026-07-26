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
pub fn material_layers(name: &str) -> [MaterialLayer; 4] {
    let l = |color: [f32; 3], alt: [f32; 2], slope: [f32; 2]| MaterialLayer { color, alt, slope };
    match name {
        "desert" => [
            l([0.76, 0.64, 0.42], [0.0, 0.55], [0.0, 0.30]), // sand
            l([0.62, 0.38, 0.24], [0.25, 1.0], [0.15, 0.75]), // red rock
            l([0.38, 0.28, 0.22], [0.0, 1.0], [0.55, 1.0]),  // dark cliff
            l([0.55, 0.52, 0.35], [0.45, 1.0], [0.0, 0.25]), // dry brush tops
        ],
        "volcanic" => [
            l([0.16, 0.14, 0.14], [0.0, 0.6], [0.0, 0.4]), // basalt
            l([0.42, 0.40, 0.40], [0.3, 1.0], [0.0, 0.5]), // ash
            l([0.55, 0.18, 0.08], [0.0, 1.0], [0.5, 1.0]), // scorched cliff
            l([0.28, 0.24, 0.22], [0.55, 1.0], [0.0, 0.3]), // cinder tops
        ],
        "arctic" => [
            l([0.90, 0.92, 0.95], [0.0, 1.0], [0.0, 0.35]), // snow
            l([0.70, 0.80, 0.88], [0.0, 0.45], [0.1, 0.6]), // ice
            l([0.45, 0.47, 0.52], [0.0, 1.0], [0.5, 1.0]),  // exposed rock
            l([0.97, 0.97, 1.0], [0.6, 1.0], [0.0, 0.3]),   // deep snow
        ],
        // "verdant" and anything unknown — the classic look.
        _ => [
            l([0.23, 0.32, 0.16], [0.0, 0.55], [0.0, 0.28]), // grass
            l([0.36, 0.30, 0.22], [0.0, 0.75], [0.2, 0.55]), // dirt
            l([0.42, 0.38, 0.35], [0.0, 1.0], [0.45, 1.0]),  // rock
            l([0.92, 0.93, 0.95], [0.62, 1.0], [0.0, 0.4]),  // snow
        ],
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
pub fn material_sediment(name: &str) -> [f32; 3] {
    match name {
        "desert" => [0.80, 0.70, 0.53],   // pale wash silt
        "volcanic" => [0.29, 0.27, 0.26], // ash scoured back to dark basalt
        "arctic" => [0.63, 0.67, 0.71],   // moraine / rock flour
        _ => [0.56, 0.52, 0.45],          // alluvium over the verdant palette
    }
}
