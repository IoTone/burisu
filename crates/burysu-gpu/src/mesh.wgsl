// Generic object mesh shader (primitives, water, ground, markers).
// V3D-paranoid layout (pi5-findings.md): the only uniform block is a single
// vec4 (object color), matrices arrive in a 4×2 rgba32float texture
// (row 0 = combined MVP columns, row 1 = model-matrix columns for normals),
// and the fragment stage binds nothing — lighting inputs ride interstage.

struct Color {
    v: vec4<f32>,
};

@group(0) @binding(0) var<uniform> color: Color;
@group(0) @binding(1) var mats: texture_2d<f32>;
@group(0) @binding(2) var env: texture_2d<f32>;
@group(0) @binding(3) var shadow_map: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) tint: vec4<f32>,
    @location(2) shadow: vec3<f32>,
};

fn mat_row(row: i32) -> mat4x4<f32> {
    return mat4x4<f32>(
        textureLoad(mats, vec2<i32>(0, row), 0),
        textureLoad(mats, vec2<i32>(1, row), 0),
        textureLoad(mats, vec2<i32>(2, row), 0),
        textureLoad(mats, vec2<i32>(3, row), 0),
    );
}

@vertex
fn vs_main(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>) -> VsOut {
    var out: VsOut;
    out.pos = mat_row(0) * vec4<f32>(position, 1.0);
    out.normal = (mat_row(1) * vec4<f32>(normal, 0.0)).xyz;
    // Row 2 = sun view-proj × model.
    let sc = mat_row(2) * vec4<f32>(position, 1.0);
    out.shadow = vec3<f32>(sc.xy * vec2<f32>(0.5, -0.5) + 0.5, sc.z);
    out.tint = color.v;
    return out;
}

struct ShadowVsOut {
    @builtin(position) pos: vec4<f32>,
};

@vertex
fn vs_shadow(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>) -> ShadowVsOut {
    var out: ShadowVsOut;
    out.pos = mat_row(2) * vec4<f32>(position, 1.0);
    return out;
}

@fragment
fn fs_shadow(in: ShadowVsOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.pos.z, 0.0, 0.0, 1.0);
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

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;
    let n = normalize(in.normal);
    // Two-sided lambert so thin planes light from both sides.
    let ndl = abs(dot(n, normalize(sun.xyz)));
    // Sky ambient, not a slice of the sun — see terrain.wgsl for why that
    // matters more than it sounds like it should.
    let horizon = textureLoad(env, vec2<i32>(2, 0), 0).rgb;
    let zenith = textureLoad(env, vec2<i32>(3, 0), 0).rgb;
    let up = n.y * 0.5 + 0.5;
    let lit = in.tint.rgb * (mix(horizon, zenith, up) * 0.42
        + sun_color * sun.w * ndl * shadow_factor(in.shadow));
    let dist = 1.0 / in.pos.w;
    let f = 1.0 - exp(-pow(max(dist * fog.a * 0.55, 1e-8), 2.0));
    let encode = textureLoad(env, vec2<i32>(7, 0), 0).r;
    return vec4<f32>(present(mix(lit, fog.rgb, f), encode), in.tint.a);
}
