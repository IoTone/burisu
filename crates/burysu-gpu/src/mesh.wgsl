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

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) tint: vec4<f32>,
};

@vertex
fn vs_main(@location(0) position: vec3<f32>, @location(1) normal: vec3<f32>) -> VsOut {
    let mvp = mat4x4<f32>(
        textureLoad(mats, vec2<i32>(0, 0), 0),
        textureLoad(mats, vec2<i32>(1, 0), 0),
        textureLoad(mats, vec2<i32>(2, 0), 0),
        textureLoad(mats, vec2<i32>(3, 0), 0),
    );
    let model = mat4x4<f32>(
        textureLoad(mats, vec2<i32>(0, 1), 0),
        textureLoad(mats, vec2<i32>(1, 1), 0),
        textureLoad(mats, vec2<i32>(2, 1), 0),
        textureLoad(mats, vec2<i32>(3, 1), 0),
    );
    var out: VsOut;
    out.pos = mvp * vec4<f32>(position, 1.0);
    out.normal = (model * vec4<f32>(normal, 0.0)).xyz;
    out.tint = color.v;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;
    let n = normalize(in.normal);
    // Two-sided lambert so thin planes light from both sides.
    let ndl = abs(dot(n, normalize(sun.xyz)));
    let ambient = 0.3;
    let lit = in.tint.rgb * sun_color * sun.w * (ambient + (1.0 - ambient) * ndl);
    let dist = 1.0 / in.pos.w;
    let f = 1.0 - exp(-pow(dist * fog.a * 0.55, 2.0));
    return vec4<f32>(mix(lit, fog.rgb, f), in.tint.a);
}
