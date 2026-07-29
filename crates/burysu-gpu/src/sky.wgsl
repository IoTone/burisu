// Analytic sky dome (M3, FR-REN-1): fullscreen triangle, per-pixel view ray
// reconstructed from the inverse view-projection, gradient sky + sun disc.
// V3D-paranoid: no uniform blocks at all — the inverse VP arrives as a 4×1
// rgba32float texture (vertex), the environment as an 8×1 (fragment).
// Environment texels: 0 = sun_dir.xyz + intensity, 1 = fog rgb + density,
// 2 = horizon rgb, 3 = zenith rgb, 4 = sun color rgb,
// 5 = [time, cloud_coverage, cloud_scale, cloud_softness] (per frame).

@group(0) @binding(0) var invvp_tex: texture_2d<f32>;
@group(0) @binding(1) var env: texture_2d<f32>;
// The physical sky's view table (sky_lut.rs / atmosphere.wgsl): in-scattered
// radiance for every direction, in coordinates that do not depend on the
// camera — so moving the camera costs nothing and moving the sun costs one
// 192×108 pass.
@group(0) @binding(2) var skyview: texture_2d<f32>;

fn cloud_hash(p: vec2<i32>) -> f32 {
    var h: u32 = (bitcast<u32>(p.x) * 0x8da6b343u) ^ (bitcast<u32>(p.y) * 0xd8163841u);
    h ^= h >> 13u;
    h *= 0x7feb352du;
    h ^= h >> 16u;
    return f32(h & 0x00ffffffu) / f32(0x01000000u);
}

fn cloud_noise(p: vec2<f32>) -> f32 {
    let i = vec2<i32>(floor(p));
    let f = fract(p);
    let u = f * f * (3.0 - 2.0 * f);
    let a = cloud_hash(i);
    let b = cloud_hash(i + vec2<i32>(1, 0));
    let c = cloud_hash(i + vec2<i32>(0, 1));
    let d = cloud_hash(i + vec2<i32>(1, 1));
    return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
}

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) ray: vec3<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    var corners = array(vec2<f32>(-1.0, -3.0), vec2<f32>(3.0, 1.0), vec2<f32>(-1.0, 1.0));
    let ndc = corners[vi];
    let inv = mat4x4<f32>(
        textureLoad(invvp_tex, vec2<i32>(0, 0), 0),
        textureLoad(invvp_tex, vec2<i32>(1, 0), 0),
        textureLoad(invvp_tex, vec2<i32>(2, 0), 0),
        textureLoad(invvp_tex, vec2<i32>(3, 0), 0),
    );
    // Reversed-Z: the near plane is ndc z = 1 and z = 0 is infinity — which
    // cannot be unprojected at all, because its w is zero. So the ray runs from
    // the near plane to a point partway out; only its direction is used.
    let near = inv * vec4<f32>(ndc, 1.0, 1.0);
    let far = inv * vec4<f32>(ndc, 0.5, 1.0);
    var out: VsOut;
    // Unnormalized view ray; linear in NDC, so interpolation is exact.
    out.ray = far.xyz / far.w - near.xyz / near.w;
    out.pos = vec4<f32>(ndc, 0.0, 1.0); // reversed-Z: 0 is infinitely far
    return out;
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
    let d = normalize(in.ray);
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let horizon = textureLoad(env, vec2<i32>(2, 0), 0).rgb;
    let zenith = textureLoad(env, vec2<i32>(3, 0), 0).rgb;
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;

    // Radiance from the atmosphere model. A horizon-to-zenith gradient is two
    // colours somebody chose; this is what the air actually does with the
    // light, so sunset reddening, the bright ring around the sun and the blue
    // of twilight all come out of the same integral rather than being tuned in
    // one at a time.
    // Below the horizon the table is black, because the ray hits the planet —
    // but the dome is what you see *behind* the ground and the sea, and what
    // is there is the horizon sky. So the sample is clamped to the horizon
    // rather than blended into an authored fog colour, which was leaving a
    // pale band along the skyline that matched neither the sky above it nor
    // the water below.
    let d_sky = normalize(vec3<f32>(d.x, max(d.y, 0.0), d.z));
    var col = sample_skyview(skyview, d_sky, normalize(sun.xyz)) * SKY_EXPOSURE;

    // --- 2D cloud layer: fBm value noise on a virtual plane, wind-scrolled.
    let tc = textureLoad(env, vec2<i32>(5, 0), 0);
    let coverage = tc.y;
    let scale = max(tc.z, 0.05);
    let softness = max(tc.w, 0.02);
    if (d.y > 0.02 && coverage > 0.01) {
        let hit = d.xz / d.y * 0.35; // plane height 0.35 above eye, projected
        let uv = hit * 0.8 * scale + vec2<f32>(tc.x * 0.008, tc.x * 0.003);
        var amp = 0.55;
        var freq = 1.0;
        var n = 0.0;
        for (var o = 0; o < 4; o++) {
            n += amp * cloud_noise(uv * freq + f32(o) * 17.0);
            amp *= 0.5;
            freq *= 2.1;
        }
        let cover = smoothstep(1.0 - coverage - softness, 1.0 - coverage + softness, n);
        // Fade at the horizon and light clouds with the sun color.
        let fade = smoothstep(0.02, 0.15, d.y);
        let cloud_col = mix(horizon, sun_color * 0.9 + vec3<f32>(0.1), 0.6);
        col = mix(col, cloud_col, cover * fade * 0.85);
    }

    let cos_sun = dot(d, normalize(sun.xyz));
    // Disc + tight glow + broad forward scatter.
    let disc = smoothstep(0.9994, 0.9999, cos_sun) * 3.0;
    // 1e-8, not 0: pow(0, y) is indeterminate under the Finite Math Assumption.
    let toward_sun = max(cos_sun, 1e-8);
    let glow = pow(toward_sun, 180.0) * 0.5 + pow(toward_sun, 8.0) * 0.08;
    col += sun_color * sun.w * (disc + glow);

    let encode = textureLoad(env, vec2<i32>(7, 0), 0).r;
    return vec4<f32>(present(col, encode), 1.0);
}
