//! The one place colour changes space.
//!
//! **The document is sRGB. The GPU is linear.** Every colour the user or a
//! preset author writes down — a material layer, a sky palette, an object
//! tint — is an sRGB value, because that is what a hex code means, what
//! `<input type="color">` hands back, and what a colour picked off a
//! photograph is. Every colour the shaders work with is linear, because every
//! render target is sRGB: the hardware encodes on write, so a fragment
//! shader's output is already in linear light. "Every" is load-bearing, and
//! was briefly untrue — the offscreen path picks an sRGB format outright, but
//! a browser surface is only ever *offered* non-sRGB formats and has to be
//! rendered through an sRGB view of itself (`burysu_gpu::present_format`).
//!
//! Conversion happens exactly once, where the renderer uploads a colour to the
//! GPU. Not in the palette literals — those stay readable as hex — and not in
//! the UI, which would make the document's meaning depend on which control
//! last touched it.
//!
//! Getting this wrong is not subtle. Treating an sRGB value as linear lightens
//! it by roughly a gamma: verdant's grass, written as `0.23, 0.32, 0.16` — a
//! dark green — displayed as a pale sage `#83986E`, and the whole palette read
//! washed out and pastel for it.

/// sRGB → linear light, per the IEC 61966-2-1 transfer function. Alpha, and
/// anything that is not a colour (intensity, density, roughness), must not go
/// through here — they are already linear quantities.
pub fn srgb_to_linear(c: [f32; 3]) -> [f32; 3] {
    fn channel(c: f32) -> f32 {
        // Clamped because a hand-edited document can hold anything, and the
        // curve is only defined on [0,1].
        let c = c.clamp(0.0, 1.0);
        if c <= 0.040_45 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }
    [channel(c[0]), channel(c[1]), channel(c[2])]
}

/// The inverse, for the rare case something needs to hand a linear colour back
/// to the document (a sampled colour, a computed tint).
pub fn linear_to_srgb(c: [f32; 3]) -> [f32; 3] {
    fn channel(c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c <= 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }
    [channel(c[0]), channel(c[1]), channel(c[2])]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        for v in [0.0f32, 0.002, 0.04, 0.05, 0.23, 0.5, 0.9, 1.0] {
            let there = srgb_to_linear([v; 3]);
            let back = linear_to_srgb(there);
            assert!(
                (back[0] - v).abs() < 1e-5,
                "{v} -> {} -> {}",
                there[0],
                back[0]
            );
        }
    }

    #[test]
    fn darkens_midtones_and_pins_the_ends() {
        // The whole point: a mid sRGB value is a much darker linear one.
        let mid = srgb_to_linear([0.5; 3])[0];
        assert!(
            (mid - 0.2140).abs() < 1e-3,
            "0.5 sRGB should be ~0.214 linear, got {mid}"
        );
        assert_eq!(srgb_to_linear([0.0; 3])[0], 0.0);
        assert!((srgb_to_linear([1.0; 3])[0] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn is_monotonic() {
        // Relational assertions elsewhere (a sky's blue beating its red) must
        // survive the conversion.
        let mut last = -1.0;
        for i in 0..=100 {
            let v = srgb_to_linear([i as f32 / 100.0; 3])[0];
            assert!(v > last, "not monotonic at {i}");
            last = v;
        }
    }
}
