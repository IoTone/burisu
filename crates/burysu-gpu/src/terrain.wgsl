// M0 "hello terrain": grid displaced by a heightmap texture in the vertex
// shader (no CPU remeshing — FSD §6.1), sun lambert + height/slope color ramp.

struct Uniforms {
    mvp: mat4x4<f32>,
    sun_dir: vec4<f32>,
    // x: grid n (vertices per side), y: extent, z: height scale, w: time
    params: vec4<f32>,
};

@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var heightmap: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) height: f32,
};

fn height_at(x: i32, z: i32) -> f32 {
    let n = i32(u.params.x);
    return textureLoad(heightmap, vec2<i32>(clamp(x, 0, n - 1), clamp(z, 0, n - 1)), 0).r;
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32) -> VsOut {
    let n = u32(u.params.x);
    let x = i32(vi % n);
    let z = i32(vi / n);
    let extent = u.params.y;
    let hs = u.params.z;

    let h = height_at(x, z);
    let fx = (f32(x) / f32(n - 1u) - 0.5) * extent;
    let fz = (f32(z) / f32(n - 1u) - 0.5) * extent;

    let step = extent / f32(n - 1u);
    let dx = (height_at(x + 1, z) - height_at(x - 1, z)) * hs / (2.0 * step);
    let dz = (height_at(x, z + 1) - height_at(x, z - 1)) * hs / (2.0 * step);

    var out: VsOut;
    out.pos = u.mvp * vec4<f32>(fx, h * hs, fz, 1.0);
    out.normal = normalize(vec3<f32>(-dx, 1.0, -dz));
    out.height = h;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let normal = normalize(in.normal);
    let ndl = max(dot(normal, normalize(u.sun_dir.xyz)), 0.0);
    let slope = 1.0 - normal.y;

    let grass = vec3<f32>(0.23, 0.32, 0.16);
    let rock = vec3<f32>(0.42, 0.38, 0.35);
    let snow = vec3<f32>(0.92, 0.93, 0.95);

    var albedo = mix(grass, rock, smoothstep(0.05, 0.25, slope));
    let snowiness = smoothstep(0.62, 0.78, in.height) * (1.0 - smoothstep(0.15, 0.4, slope));
    albedo = mix(albedo, snow, snowiness);

    let ambient = 0.25;
    let lit = albedo * (ambient + (1.0 - ambient) * ndl);
    return vec4<f32>(lit, 1.0);
}
