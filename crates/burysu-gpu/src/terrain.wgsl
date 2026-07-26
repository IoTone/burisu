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
// Environment (fragment): texel 0 = sun_dir + intensity, 1 = fog rgb +
// density, 4 = sun color, 6 = sediment opacity. Renderer::write_environment
// owns the full layout.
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

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) height: f32,
    // Shadow-map coordinate: uv in [0,1] + sun-view depth (ortho ⇒ w = 1).
    @location(2) shadow: vec3<f32>,
    // Erosion ridge map at this vertex (-1 crease … +1 crest).
    @location(3) ridge: f32,
    // Slope of the *landform* rather than of the surface — see MACRO_STEP.
    @location(4) macro_slope: f32,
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
const MACRO_STEP: i32 = 3;

// Height gradient at a grid vertex, in world units per world unit.
fn grad_at(x: i32, z: i32, hs: f32, step: f32) -> vec2<f32> {
    return vec2<f32>(
        (height_at(x + 1, z) - height_at(x - 1, z)) * hs / (2.0 * step),
        (height_at(x, z + 1) - height_at(x, z - 1)) * hs / (2.0 * step),
    );
}

// Slope in the same [0,1] units the material windows use: 1 − normal.y.
fn slope_of(g: vec2<f32>) -> f32 {
    return 1.0 - normalize(vec3<f32>(-g.x, 1.0, -g.y)).y;
}

fn mat_row(row: i32) -> mat4x4<f32> {
    return mat4x4<f32>(
        textureLoad(mvp_tex, vec2<i32>(0, row), 0),
        textureLoad(mvp_tex, vec2<i32>(1, row), 0),
        textureLoad(mvp_tex, vec2<i32>(2, row), 0),
        textureLoad(mvp_tex, vec2<i32>(3, row), 0),
    );
}

// x/z are in grid-vertex coordinates; the heightmap may be higher-res.
fn height_at(x: i32, z: i32) -> f32 {
    let n = i32(params.v.x);
    let hm = i32(norm.v.z);
    let cx = clamp(x, 0, n - 1) * (hm - 1) / (n - 1);
    let cz = clamp(z, 0, n - 1) * (hm - 1) / (n - 1);
    let raw = textureLoad(heightmap, vec2<i32>(cx, cz), 0).r;
    return (raw - norm.v.x) / max(norm.v.y - norm.v.x, 1e-6);
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let n = u32(params.v.x);
    let x = i32(vi % n);
    let z = i32(vi / n);
    let extent = params.v.y;
    let hs = params.v.z;

    let h = height_at(x, z);
    let fx = (f32(x) / f32(n - 1u) - 0.5) * extent;
    let fz = (f32(z) / f32(n - 1u) - 0.5) * extent;

    let step = extent / f32(n - 1u);
    let g = grad_at(x, z, hs, step);

    var out: VsOut;
    let world = vec4<f32>(fx, h * hs, fz, 1.0);
    out.pos = mat_row(0) * world;
    let sc = mat_row(1) * world;
    out.shadow = vec3<f32>(sc.xy * vec2<f32>(0.5, -0.5) + 0.5, sc.z);
    out.normal = normalize(vec3<f32>(-g.x, 1.0, -g.y));
    out.height = h;

    let m = MACRO_STEP;
    out.macro_slope = (slope_of(g)
        + slope_of(grad_at(x + m, z, hs, step))
        + slope_of(grad_at(x - m, z, hs, step))
        + slope_of(grad_at(x, z + m, hs, step))
        + slope_of(grad_at(x, z - m, hs, step))) * 0.2;

    // Same grid-vertex → heightmap-texel mapping as `height_at`.
    let hm = i32(norm.v.z);
    let gn = i32(n);
    out.ridge = textureLoad(ridge_map, vec2<i32>(
        clamp(x, 0, gn - 1) * (hm - 1) / (gn - 1),
        clamp(z, 0, gn - 1) * (hm - 1) / (gn - 1),
    ), 0).r;
    return out;
}

// Depth-only pass from the sun: same displacement, sun view-proj, depth out.
struct ShadowVsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_shadow(@builtin(vertex_index) vi: u32) -> ShadowVsOut {
    let n = u32(params.v.x);
    let x = i32(vi % n);
    let z = i32(vi / n);
    let extent = params.v.y;
    let h = height_at(x, z);
    let fx = (f32(x) / f32(n - 1u) - 0.5) * extent;
    let fz = (f32(z) / f32(n - 1u) - 0.5) * extent;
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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;
    let normal = normalize(in.normal);
    let ndl = max(dot(normal, normalize(sun.xyz)), 0.0);
    // Layer selection reads the landform slope, not the surface slope.
    let slope = in.macro_slope;

    // Four-layer procedural material: blend by altitude/slope windows.
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var l = 0; l < 4; l++) {
        let c = textureLoad(material_tex, vec2<i32>(l * 2, 0), 0).rgb;
        let r = textureLoad(material_tex, vec2<i32>(l * 2 + 1, 0), 0);
        let wa = smoothstep(r.x - 0.08, r.x + 0.08, in.height)
            * (1.0 - smoothstep(r.y - 0.08, r.y + 0.08, in.height));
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
    // it is painted in the preset's own sediment tone (material texel 8), so
    // the deposits read as material rather than as a bleach — which is what a
    // bright preset like arctic would otherwise blow out to.
    let sediment_opacity = textureLoad(env, vec2<i32>(6, 0), 0).r;
    if (sediment_opacity > 0.0) {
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
        let sediment = textureLoad(material_tex, vec2<i32>(8, 0), 0).rgb;
        albedo = mix(albedo, sediment, in_crease * settles * sediment_opacity);
    }

    let ambient = 0.25;
    let lit = albedo * sun_color * sun.w * (ambient + (1.0 - ambient) * ndl * shadow_factor(in.shadow));
    // Distance fog: fragment builtin w is 1/clip_w → view depth = 1/w.
    let dist = 1.0 / in.pos.w;
    let f = 1.0 - exp(-pow(dist * fog.a * 0.55, 2.0));
    let encode = textureLoad(env, vec2<i32>(7, 0), 0).r;
    return vec4<f32>(present(mix(lit, fog.rgb, f), encode), 1.0);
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
