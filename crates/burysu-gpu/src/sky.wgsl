// Analytic sky dome (M3, FR-REN-1): fullscreen triangle, per-pixel view ray
// reconstructed from the inverse view-projection, gradient sky + sun disc.
// V3D-paranoid: no uniform blocks at all — the inverse VP arrives as a 4×1
// rgba32float texture (vertex), the environment as an 8×1 (fragment).
// Environment texels: 0 = sun_dir.xyz + intensity, 1 = fog rgb + density,
// 2 = horizon rgb, 3 = zenith rgb, 4 = sun color rgb.

@group(0) @binding(0) var invvp_tex: texture_2d<f32>;
@group(0) @binding(1) var env: texture_2d<f32>;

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
    let near = inv * vec4<f32>(ndc, 0.0, 1.0);
    let far = inv * vec4<f32>(ndc, 1.0, 1.0);
    var out: VsOut;
    // Unnormalized view ray; linear in NDC, so interpolation is exact.
    out.ray = far.xyz / far.w - near.xyz / near.w;
    out.pos = vec4<f32>(ndc, 1.0, 1.0); // far plane
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let d = normalize(in.ray);
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let horizon = textureLoad(env, vec2<i32>(2, 0), 0).rgb;
    let zenith = textureLoad(env, vec2<i32>(3, 0), 0).rgb;
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;

    var col = mix(horizon, zenith, pow(clamp(d.y, 0.0, 1.0), 0.6));
    // Below the horizon, sink into haze.
    col = mix(fog.rgb, col, smoothstep(-0.06, 0.02, d.y));

    let cos_sun = dot(d, normalize(sun.xyz));
    // Disc + tight glow + broad forward scatter.
    let disc = smoothstep(0.9994, 0.9999, cos_sun) * 3.0;
    let glow = pow(max(cos_sun, 0.0), 180.0) * 0.5 + pow(max(cos_sun, 0.0), 8.0) * 0.08;
    col += sun_color * sun.w * (disc + glow);

    return vec4<f32>(col, 1.0);
}
