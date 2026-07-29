// Terrain preview: grid displaced by a heightmap texture in the vertex
// shader (no CPU remeshing — FSD §6.1), sun lambert + height/slope color
// ramp. The heightmap holds raw generator output; normalization to [0,1]
// happens here using the GPU-reduced (min, max) in `norm`, so regenerating
// terrain never round-trips through the CPU.
//
// LAYOUT RULES (V3D / Pi 5 GLES driver bugs — pi5-findings.md):
// every uniform block is a single vec4 (multi-slot uniform structs are
// misread in fragment/compute stages, and several multi-member shapes
// silently kill vertex draws); the mvp matrix therefore arrives as a 4×1
// rgba32float texture, and the fragment stage binds no uniforms at all
// (sun direction is applied per-vertex — normals are per-vertex anyway).

// x: grid n (vertices per side), y: extent, z: height scale, w: time
struct Params {
    v: vec4<f32>,
};

// x: height min, y: height max, z: heightmap texel size, w: unused.
// Written by copy_buffer_to_buffer from the reduction output (x, y) and by
// the CPU on resize (z) — deliberately not rewritten per frame.
struct Norm {
    v: vec4<f32>,
};

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var heightmap: texture_2d<f32>;
@group(0) @binding(2) var<uniform> norm: Norm;
// 4×2: row 0 = camera view-proj columns, row 1 = sun (shadow) view-proj.
@group(0) @binding(3) var mvp_tex: texture_2d<f32>;
// Environment. Read in *both* stages now: the vertex shader needs the camera
// position for the wet-strand highlight. Texel 0 = sun_dir + intensity,
// 1 = fog rgb + density, 4 = sun color, 6 = (sediment opacity, water level),
// 7 = gamma flag, 11 = camera eye. Renderer::write_environment owns the full
// layout.
@group(0) @binding(4) var env: texture_2d<f32>;
// Sun-view depth (r32float color target, sampled with textureLoad — the
// V3D-safe alternative to comparison samplers).
@group(0) @binding(5) var shadow_map: texture_2d<f32>;
// Material layers (material.rs): texel 2i = color, 2i+1 = [alt0, alt1, s0, s1];
// texel 8 = the sediment tone deposited in gully floors.
@group(0) @binding(6) var material_tex: texture_2d<f32>;
// Erosion ridge map: -1 in gully floors, +1 on ridge crests. Read per vertex
// so the rasterizer interpolates it — a per-fragment textureLoad point-samples
// one texel per quad, which turns the sediment into hard-edged blocks where the
// grid and the heightmap are the same resolution.
@group(0) @binding(7) var ridge_map: texture_2d<f32>;
// The physical sky's view table — ambient light comes from the atmosphere
// model rather than from two authored colours.
@group(0) @binding(8) var skyview: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) height: f32,
    // Shadow-map coordinate: uv in [0,1] + sun-view depth (ortho ⇒ w = 1).
    @location(2) shadow: vec3<f32>,
    // Erosion ridge map at this vertex (-1 crease … +1 crest).
    @location(3) ridge: f32,
    // Slope of the *landform* rather than of the surface — see MACRO_SPAN.
    @location(4) macro_slope: f32,
    /// Fragment → camera, unnormalized. Only the wet-strand highlight needs
    /// it, but a specular term without a view direction is not a specular
    /// term.
    @location(5) view: vec3<f32>,
};

// Spacing, in grid vertices, of the four extra points the material's slope is
// averaged over. The lighting normal stays a single one-step central
// difference — it should see every gully wall. Layer selection must not: the
// erosion filter's finest gullies are only a few texels across, so a slope
// read at one point swings in and out of the grass/rock windows within a
// single valley and scatters the material into random-looking patches.
//
// Note this averages five slope *magnitudes* rather than differencing over a
// wider stencil. Both steady the number, but a wider difference also shrinks
// it — it measures the hillside's average tilt, in which opposing gully walls
// cancel — and the layer windows are calibrated against real steepness.
// Averaging the magnitudes keeps the scale and only drops the variance.
//
// It is stated as a *fraction of the map* rather than as a count of vertices,
// because the grid is no longer one size. Three vertices of a 256 grid is
// 3/255 of the terrain, and that is the quantity that was tuned: the gully
// wavelength is itself a fraction of the map (`ErosionFilter::scale`), so the
// span that steadies the slope has to be one too. Left as a vertex count it
// would have narrowed with every step up in resolution, and the material
// would have gone back to scattering exactly where the extra detail is.
const MACRO_SPAN: f32 = 3.0 / 255.0;

fn macro_step(n: f32) -> f32 {
    return max(1.0, MACRO_SPAN * (n - 1.0));
}

// Shore bands, in normalized height units. Sand runs further *below* the
// waterline than above it, because the bed is the same sorted material and it
// is visible straight through shallow water.
const BEACH_ABOVE: f32 = 0.030;
const BEACH_BELOW: f32 = 0.070;
// Where the ground is still wet. Narrow — this is the strand, not the beach.
const WET_ABOVE: f32 = 0.014;
const WET_BELOW: f32 = 0.010;
// What the water takes out of the light on its way *down* to the bed. Same
// coefficients as `water.wgsl`, per channel and in world units, because it is
// the same water.
//
// The upward path is already paid: the water surface blends itself over the
// bed by depth, and that blend *is* the return trip. This is the other half,
// and without it submerged ground is lit as though the sea were not there —
// full sun, full sky ambient, and a specular highlight on the sea floor. The
// symptom is a bed that looks like a lit beach behind tinted glass instead of
// ground fading into the water, which is exactly what "it looks shallow"
// means.
const UNDERWATER: vec3<f32> = vec3<f32>(92.0, 50.0, 33.0);
/// How much sky reaches unlit ground. Higher than the old flat 0.25 because
/// this one is the sky's own colour rather than a slice of the sun's, so it
/// has somewhere to go besides "grey".
const AMBIENT: f32 = 0.40;
/// How much of the sky a gully floor loses.
const AO_DEPTH: f32 = 0.45;

// Slope in the same [0,1] units the material windows use: 1 − normal.y.
fn slope_of(g: vec2<f32>) -> f32 {
    return 1.0 - normalize(vec3<f32>(-g.x, 1.0, -g.y)).y;
}

// The erosion filter's three altitude bands, mirroring `erosion::zone_weights`
// — differences of one monotone ramp, so they sum to exactly one.
fn zone_weights(height: f32, treeline: f32, snowline: f32, blend: f32) -> vec3<f32> {
  // Ascending edges only (docs/WEBGPU-PLATFORM-NOTES.md).
  let tree = smoothstep(treeline - blend, treeline + blend, height);
  let snow = smoothstep(snowline - blend, snowline + blend, height);
  return vec3<f32>(1.0 - tree, tree - snow, snow);
}

fn mat_row(row: i32) -> mat4x4<f32> {
    return mat4x4<f32>(
        textureLoad(mvp_tex, vec2<i32>(0, row), 0),
        textureLoad(mvp_tex, vec2<i32>(1, row), 0),
        textureLoad(mvp_tex, vec2<i32>(2, row), 0),
        textureLoad(mvp_tex, vec2<i32>(3, row), 0),
    );
}

// The grid and the heightmap are independent resolutions, so a grid vertex
// lands *between* heightmap texels. This maps one to the other in floating
// point; the integer form it replaces (`x * (hm - 1) / (n - 1)`, truncating)
// was wrong in both directions. On a map coarser than the grid, consecutive
// vertices truncated to the same texel, so a one-step difference across them
// was exactly zero — at 64² against the 256 grid that was most of the terrain,
// rendered as facets with no slope at all, which the material then painted as
// the flattest layer regardless of the landform. On a finer map the stride
// alternated (2, 2, 3 texels at 512²) while the divisor stayed constant, a
// periodic error in the gradient with the map's own beat frequency.
fn hm_coord(gx: f32, gz: f32) -> vec2<f32> {
    let n = params.v.x;
    let hm = norm.v.z;
    let s = max(hm - 1.0, 1.0) / max(n - 1.0, 1.0);
    return vec2<f32>(clamp(gx, 0.0, n - 1.0), clamp(gz, 0.0, n - 1.0)) * s;
}

// A height and the gradient of the same interpolated surface, from one 2×2
// fetch. Deriving the gradient analytically instead of re-sampling neighbours
// costs nothing — the four texels are already in hand — and it is the exact
// slope of the surface being drawn rather than a difference across it.
struct Surface {
    height: f32,
    // d(normalized height) / d(heightmap texel). `world_grad` scales it.
    grad: vec2<f32>,
};

fn surface_at(gx: f32, gz: f32) -> Surface {
    let p = hm_coord(gx, gz);
    let base = floor(p);
    let f = p - base;
    let last = i32(norm.v.z) - 1;
    let i0 = clamp(vec2<i32>(base), vec2<i32>(0), vec2<i32>(last));
    let i1 = clamp(i0 + vec2<i32>(1), vec2<i32>(0), vec2<i32>(last));
    let h00 = textureLoad(heightmap, vec2<i32>(i0.x, i0.y), 0).r;
    let h10 = textureLoad(heightmap, vec2<i32>(i1.x, i0.y), 0).r;
    let h01 = textureLoad(heightmap, vec2<i32>(i0.x, i1.y), 0).r;
    let h11 = textureLoad(heightmap, vec2<i32>(i1.x, i1.y), 0).r;
    let inv = 1.0 / max(norm.v.y - norm.v.x, 1e-6);

    var out: Surface;
    out.height = (mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y) - norm.v.x) * inv;
    out.grad = vec2<f32>(
        mix(h10 - h00, h11 - h01, f.y) * inv,
        mix(h01 - h00, h11 - h10, f.x) * inv,
    );
    return out;
}

// Texel-space gradient → world units per world unit. One heightmap texel spans
// `extent / (hm - 1)` of the world, whatever the grid does.
fn world_grad(g: vec2<f32>, hs: f32) -> vec2<f32> {
    return g * hs * max(norm.v.z - 1.0, 1.0) / params.v.y;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let n = u32(params.v.x);
    let x = f32(vi % n);
    let z = f32(vi / n);
    let extent = params.v.y;
    let hs = params.v.z;

    let s = surface_at(x, z);
    let h = s.height;
    let g = world_grad(s.grad, hs);
    let fx = (x / f32(n - 1u) - 0.5) * extent;
    let fz = (z / f32(n - 1u) - 0.5) * extent;

    var out: VsOut;
    let world = vec4<f32>(fx, h * hs, fz, 1.0);
    out.pos = mat_row(0) * world;
    let sc = mat_row(1) * world;
    out.shadow = vec3<f32>(sc.xy * vec2<f32>(0.5, -0.5) + 0.5, sc.z);
    out.normal = normalize(vec3<f32>(-g.x, 1.0, -g.y));
    out.height = h;

    let m = macro_step(f32(n));
    out.macro_slope = (slope_of(g)
        + slope_of(world_grad(surface_at(x + m, z).grad, hs))
        + slope_of(world_grad(surface_at(x - m, z).grad, hs))
        + slope_of(world_grad(surface_at(x, z + m).grad, hs))
        + slope_of(world_grad(surface_at(x, z - m).grad, hs))) * 0.2;

    // env texel 11 is the camera eye (Renderer::write_frame_uniforms).
    out.view = textureLoad(env, vec2<i32>(11, 0), 0).xyz - world.xyz;

    // Nearest texel of the same continuous mapping. The ridge map is a mask,
    // not a surface — one load, and the rasterizer does the interpolating.
    let last = i32(norm.v.z) - 1;
    let rp = clamp(vec2<i32>(round(hm_coord(x, z))), vec2<i32>(0), vec2<i32>(last));
    out.ridge = textureLoad(ridge_map, rp, 0).r;
    return out;
}

// Depth-only pass from the sun: same displacement, sun view-proj, depth out.
struct ShadowVsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_shadow(@builtin(vertex_index) vi: u32) -> ShadowVsOut {
    let n = u32(params.v.x);
    let x = f32(vi % n);
    let z = f32(vi / n);
    let extent = params.v.y;
    let h = surface_at(x, z).height;
    let fx = (x / f32(n - 1u) - 0.5) * extent;
    let fz = (z / f32(n - 1u) - 0.5) * extent;
    var out: ShadowVsOut;
    out.pos = mat_row(1) * vec4<f32>(fx, h * params.v.z, fz, 1.0);
    return out;
}

@fragment
fn fs_shadow(in: ShadowVsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.pos.z, 0.0, 0.0, 1.0);
}

// The sRGB transfer function, applied only when the target will not do it in
// hardware. `getPreferredCanvasFormat` never returns an sRGB format, and an
// sRGB *view* of a non-sRGB surface needs `core-features-and-limits`, which
// compatibility mode — the Pi, our release gate — does not have. So the
// shader does it. Piecewise, matching burysu_core::color::linear_to_srgb;
// `pow(x, 1.0/2.2)` is a different curve.
//
// `max` on the base because `pow` is computed as `exp2(y * log2(x))` and
// `log2(0)` is negative infinity, which the Finite Math Assumption turns into
// an indeterminate value.
fn encode_srgb(c: vec3<f32>) -> vec3<f32> {
  let lo = c * 12.92;
  let hi = 1.055 * pow(max(c, vec3<f32>(1e-8)), vec3<f32>(1.0 / 2.4)) - 0.055;
  return select(hi, lo, c <= vec3<f32>(0.0031308));
}

// env texel 7 is 1 when the target does not gamma-encode on write.
fn present(color: vec3<f32>, encode: f32) -> vec3<f32> {
  if (encode > 0.5) {
    return encode_srgb(color);
  }
  return color;
}

// 2×2 PCF over the r32float sun-depth map; 1 = fully lit.
fn shadow_factor(sc: vec3<f32>) -> f32 {
    if (sc.x < 0.0 || sc.x > 1.0 || sc.y < 0.0 || sc.y > 1.0 || sc.z > 1.0) {
        return 1.0;
    }
    let dim = i32(textureDimensions(shadow_map).x);
    let base = vec2<i32>(sc.xy * f32(dim));
    var sum = 0.0;
    for (var dy = 0; dy < 2; dy++) {
        for (var dx = 0; dx < 2; dx++) {
            let p = clamp(base + vec2<i32>(dx, dy), vec2<i32>(0), vec2<i32>(dim - 1));
            let stored = textureLoad(shadow_map, p, 0).r;
            sum += select(1.0, 0.0, stored < sc.z - 0.0025);
        }
    }
    return sum / 4.0;
}

// Value noise at a 2D point, from the shared integer lattice. The vertex stage
// has no use for it; the fragment stage uses it for surface detail that would
// otherwise need a texture we do not ship.
fn value_noise(p: vec2<f32>, seed: u32) -> f32 {
    let i = floor(p);
    let f = p - i;
    let u = f * f * (3.0 - 2.0 * f);
    let ix = i32(i.x);
    let iy = i32(i.y);
    let a = lattice(ix, iy, seed);
    let b = lattice(ix + 1, iy, seed);
    let c = lattice(ix, iy + 1, seed);
    let d = lattice(ix + 1, iy + 1, seed);
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let eye = textureLoad(env, vec2<i32>(11, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;
    let normal = normalize(in.normal);
    let ndl = max(dot(normal, normalize(sun.xyz)), 0.0);
    // Layer selection reads the landform slope, not the surface slope.
    let slope = in.macro_slope;

    // Altitude for the material means *above the waterline*, not a fraction of
    // the whole map's range.
    //
    // Normalisation stretches min-to-max, so the moment a scene has a seabed
    // the land is squeezed into the top of the range and every window moves
    // with it — an island's beaches come out at the altitude the palette
    // reserved for alpine meadow and its shoulders come out as snow. Measuring
    // from the water instead makes "0.6" mean "three fifths of the way up the
    // land", which is what the palettes were written against and what anyone
    // reading them would assume.
    let water_level = textureLoad(env, vec2<i32>(6, 0), 0).g;
    var land_alt = in.height;
    if (water_level >= 0.0) {
        land_alt = clamp((in.height - water_level) / max(1.0 - water_level, 1e-3), 0.0, 1.0);
    }

    // Four-layer procedural material: blend by altitude/slope windows.
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var l = 0; l < 4; l++) {
        let c = textureLoad(material_tex, vec2<i32>(l * 2, 0), 0).rgb;
        let r = textureLoad(material_tex, vec2<i32>(l * 2 + 1, 0), 0);
        let wa = smoothstep(r.x - 0.08, r.x + 0.08, land_alt)
            * (1.0 - smoothstep(r.y - 0.08, r.y + 0.08, land_alt));
        let ws = smoothstep(r.z - 0.06, r.z + 0.06, slope)
            * (1.0 - smoothstep(r.w - 0.06, r.w + 0.06, slope));
        let w = wa * ws + 1e-4;
        acc += c * w;
        wsum += w;
    }
    var albedo = acc / wsum;

    // Sediment: the erosion filter's ridge map says how deep into a gully
    // floor this fragment sits, and gravity says debris comes to rest where
    // the ground has flattened out. Their product is where alluvium lies, and
    // it is painted in the preset's own sediment tone, so the deposits read as
    // material rather than as a bleach — which is what a bright preset like
    // arctic would otherwise blow out to.
    //
    // The ridge map arrives already scaled by each band's own sediment
    // opacity, so there is no opacity to read here: how much alluvium a band
    // deposits is baked in upstream, and all that is left is which of the
    // three *tones* to paint it with.
    if (abs(in.ridge) > 0.0) {
        // Ascending edges only; descending ramps are written as 1 - smoothstep.
        // WGSL itself defines reversed edges, but implementations lower
        // `smoothstep` onto the HLSL/GLSL intrinsic, where they are undefined —
        // and several drivers return a flat 0, which silently disabled this
        // whole feature for two commits.
        let in_crease = 1.0 - smoothstep(-0.62, -0.06, in.ridge);
        // Steepness thins the deposit rather than forbidding it: a gully wall
        // still shows scree, it just doesn't hold a bed of it. A hard gate
        // reads as "no erosion at all" on rugged terrain, where almost
        // nothing is flat.
        let settles = 1.0 - 0.65 * smoothstep(0.35, 0.80, slope);
        // A deposit is sorted by how far it has travelled: frost debris in a
        // summit couloir, washed grit mid-slope, fine mixed silt on a valley
        // floor. Same lines the erosion filter bands on, so the tone changes
        // exactly where the carving does.
        let treeline = textureLoad(env, vec2<i32>(6, 0), 0).r;
        let snow_blend = textureLoad(env, vec2<i32>(7, 0), 0).gb;
        // `land_alt`, the same quantity the filter bands on — height above the
        // waterline, rescaled. This read `in.height` for as long as the filter
        // did, and kept reading it after the filter moved: on a scene with
        // water the two then disagree by the whole waterline. Measured on the
        // island preset — water at 0.40, lines at 0.55/0.74 — the carving
        // changes at a raw height of 0.73 and the tone changed at 0.55, which
        // is 0.30 of land altitude away, nearly two full crossfades. The
        // result is a second contour line halfway down the hill where the
        // alluvium changes shade and nothing else changes at all.
        let bw = zone_weights(land_alt, treeline, snow_blend.x, snow_blend.y);
        let sediment = textureLoad(material_tex, vec2<i32>(9, 0), 0).rgb * bw.x
            + textureLoad(material_tex, vec2<i32>(10, 0), 0).rgb * bw.y
            + textureLoad(material_tex, vec2<i32>(11, 0), 0).rgb * bw.z;
        albedo = mix(albedo, sediment, in_crease * settles);
    }

    // ---- rock, up close --------------------------------------------------
    //
    // Four flat colours blended by altitude and slope is a *map*, not a
    // material: at any distance the bands read as contour lines, and the
    // giveaway that sedimentary rock has been painted rather than deposited is
    // that its bedding is perfectly horizontal and perfectly smooth. So three
    // cheap disruptions, weighted by how much the palette wants them (material
    // texel 8's alpha — snow wants none, red rock wants all of it).
    let detail = textureLoad(material_tex, vec2<i32>(8, 0), 0).a;
    if (detail > 0.0) {
        // `in.view` is eye − world and the eye is in the environment table, so
        // the world position comes back without another interstage slot.
        let world = eye.xyz - in.view;

        // Bedding, warped out of the horizontal. Level bands trace the
        // terrain's own contours; a warp of about a third of a band is enough
        // to stop that and not enough to look like noise.
        // Two octaves of warp, and a lot of it: one warp of a third of a band
        // is not enough, and the failure is unmistakable — the bands trace the
        // terrain's contours and the whole thing reads as a topographic map.
        // The bands have to cut *across* the slope.
        let warp = value_noise(world.xz * 2.1 + vec2<f32>(11.0, 4.0), 0x51ed270bu) * 0.72
            + value_noise(world.xz * 7.3, 0x9e3779b9u) * 0.28;
        let band = fract(in.height * 15.0 + (warp - 0.5) * 4.4);
        // A soft sawtooth: one harder edge per band, the way a resistant bed
        // sits on a soft one. Gently — this is a tint on the rock, not a
        // second palette.
        let bedding = smoothstep(0.0, 0.35, band) * (1.0 - smoothstep(0.62, 0.98, band));
        albedo = albedo * mix(0.90, 1.07, mix(0.5, bedding, detail));

        // Grain. High frequency, low amplitude — it exists to break the
        // flatness the eye reads as plastic, not to be seen.
        let grain = value_noise(world.xz * 140.0, 0x27d4eb2du);
        albedo = albedo * (1.0 + (grain - 0.5) * 0.16 * detail);

        // Desert varnish: manganese and iron oxides, which collect on faces
        // old enough to have stopped moving — so, steep and stable ones — and
        // run downhill in streaks. Dark, and darker than any of the palette's
        // own colours, which is what gives a canyon wall its depth.
        let streak = value_noise(vec2<f32>(world.x * 46.0, world.y * 7.0), 0x165667b1u);
        let varnish = smoothstep(0.58, 0.92, streak) * smoothstep(0.40, 0.74, slope);
        albedo = mix(albedo, albedo * 0.62, varnish * detail);
    }

    // ---- the shore -------------------------------------------------------
    //
    // A shore is a fact about the *ground*, not about the water: the material
    // has to know where the waterline is, because what the sea leaves behind
    // it is not the rock of the hillside above. Sorted sand on gentle ground,
    // bare rock where the land meets the water as a cliff — a beach halfway up
    // a sea cliff is the giveaway that a shoreline was drawn as a contour
    // rather than deposited.
    //
    var wet = 0.0;
    // Wet ground that is still above the water — the strand. The sheen belongs
    // to a film of water on sand catching the sun; below the surface the same
    // term is a specular highlight on the sea floor, which is not a thing that
    // happens and reads as the seabed being lit from underneath.
    var strand = 0.0;
    // How much water stands over this fragment, in world units.
    var under = 0.0;
    // Shore width, as a multiple of the bands below. A multiplier rather than a
    // width, so the steepness gate still decides how much of it any given piece
    // of coast gets: a cliff at shore 3 is still bare rock, it is a *gentle*
    // shore that grows.
    //
    // Two derived numbers rather than one gate on the whole block. `under` —
    // how much water stands over a submerged fragment — has nothing to do with
    // how wide the beach is, and putting it behind the shore's own branch is a
    // trap for whoever next touches the depth model. Not covered by a test:
    // the ground where `under` is visible is the shallow ground the sand also
    // covers, and where the sand is gone the water is already opaque, so every
    // frame measurement came out the same either way.
    let shore = textureLoad(env, vec2<i32>(7, 0), 0).a;
    // Width, floored away from zero — `smoothstep` with equal edges divides by
    // zero — and an amount that reaches it, so shore 0 is sand nowhere rather
    // than a one-texel stripe on the waterline itself.
    let shore_w = max(shore, 0.01);
    let shore_a = smoothstep(0.0, 0.01, shore);
    if (water_level >= 0.0) {
        let above = in.height - water_level;
        // Normalized height → world distance. The height scale rides in the
        // env texture because the fragment stage cannot read the vertex
        // uniform block.
        under = max(-above, 0.0) * textureLoad(env, vec2<i32>(6, 0), 0).a;
        // Gentle ground only. This is the whole of what separates a beach from
        // a cliff foot, and it is a slope test, not a height test.
        let gentle = 1.0 - smoothstep(0.14, 0.34, slope);
        // …and *how* gentle decides how wide the beach is, which is the part a
        // constant band gets wrong. A shallow shelf makes waves break far out
        // and spend their energy across a broad surf zone, which builds a wide
        // dissipative beach; a steep shelf delivers the same energy to the
        // shore in one place and leaves a narrow reflective one, or bare rock.
        // The slope here is already measured over five points a few vertices
        // apart, so it is a shelf-scale number rather than a surface one.
        let shelf = shore_w * (0.35 + 1.35 * gentle);
        // Sand reaches a little way up the shore and a long way down it: the
        // bed under shallow water is the same sorted material, and painting
        // grass down there is visible straight through the surface.
        let band = select(
            1.0 - smoothstep(0.0, BEACH_ABOVE * shelf, above),
            1.0 - smoothstep(0.0, BEACH_BELOW * shelf, -above),
            above < 0.0,
        );
        let beach = clamp(band * gentle, 0.0, 1.0) * shore_a;
        let sand = textureLoad(material_tex, vec2<i32>(8, 0), 0).rgb;
        albedo = mix(albedo, sand, beach);

        // Wet ground is darker, because water fills the pores and light that
        // would have scattered straight back out is absorbed instead. It is
        // also smoother, hence the sheen added below.
        // The strand widens with the beach it sits on: a wide dissipative
        // shore has a wide swash zone, and a hairline of wet sand across a
        // hundred metres of dry beach reads as a seam rather than as a tide.
        wet = clamp((1.0 - smoothstep(-WET_BELOW * shore_w, WET_ABOVE * shore_w, above)) * gentle, 0.0, 1.0)
            * shore_a;
        albedo = albedo * mix(1.0, 0.55, wet);
        strand = wet * smoothstep(-WET_BELOW * shore_w, 0.0, above);
    }

    // Ambient comes from the *sky*, not from a fraction of the sun.
    //
    // A flat `0.25 * sun_color` was the single worst thing in the picture and
    // it is invisible until you look for it: at dusk the sun is orange, so
    // every shadow was orange too, and the whole scene collapsed into one hue
    // with no colour left to separate lit ground from shaded. Real ambient is
    // the sky, and the sky is two colours — zenith overhead, horizon around —
    // so an up-facing surface picks up the blue above it and a wall picks up
    // the band it faces. That one change is what puts blue back in the shadows
    // and lets a warm sun read as warm.
    let sky_ambient = sky_light(skyview, normal, normalize(sun.xyz)) * AMBIENT;

    // Cheap occlusion from the erosion filter's own curvature map: a gully
    // floor sees less of the sky than a ridge does. The ridge map is already
    // interpolated across the surface, so this costs one multiply.
    let ao = 1.0 - AO_DEPTH * clamp(-in.ridge, 0.0, 1.0);

    var lit = albedo
        * (sky_ambient * ao + sun_color * sun.w * ndl * shadow_factor(in.shadow));
    // The other half of wetness: a smooth surface, so a specular highlight
    // where the sun bounces off the strand.
    if (strand > 0.0) {
        let half_v = normalize(normalize(sun.xyz) + normalize(in.view));
        let sheen = pow(max(dot(normal, half_v), 1e-8), 90.0);
        lit += sun_color * sun.w * sheen * strand * 0.5;
    }
    // Everything reaching submerged ground came down through the water first.
    // One exponential, per channel, so the bed reddens out first and then
    // fades to the water's own colour with depth rather than staying a lit
    // surface until the surface blend happens to cover it.
    if (under > 0.0) {
        lit = lit * exp(-under * UNDERWATER);
    }
    // Distance fog: fragment builtin w is 1/clip_w → view depth = 1/w.
    let dist = 1.0 / in.pos.w;
    let f = 1.0 - exp(-pow(max(dist * fog.a * 0.55, 1e-8), 2.0));
    // Aerial perspective is the sky *in the direction you are looking* — the
    // light scattered into the path between the eye and the ground — so it
    // comes from the same table the dome does. An authored fog colour was one
    // more thing to keep in step with the sky by hand, and at dusk it visibly
    // failed to.
    let haze = sample_skyview(skyview, -normalize(in.view), normalize(sun.xyz)) * SKY_EXPOSURE;
    let encode = textureLoad(env, vec2<i32>(7, 0), 0).r;
    return vec4<f32>(present(mix(lit, haze, f), encode), 1.0);
}

// Wireframe preview (classic Bryce nav view) — same displacement, flat color.
@fragment
fn fs_wire(in: VsOut) -> @location(0) vec4<f32> {
    // Linear, not the sRGB value this was authored as. Everything this stage
    // emits is linear light; encoding happens once, on the way out.
    let wire = vec3<f32>(0.2462, 0.5225, 0.6376);
    let encode = textureLoad(env, vec2<i32>(7, 0), 0).r;
    return vec4<f32>(present(wire, encode), 1.0);
}
