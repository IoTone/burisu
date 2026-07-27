// Vegetation rendering. The placement half is `veg_place.wgsl`, which is where
// the design and the layout rules are written down; this file draws what it
// put in the instance buffer.
//
// One `drawIndexedIndirect` per species, instance data as a single 8-byte
// vertex stream, and the terrain height looked up per vertex from the same
// heightmap texture the placement pass read — so a plant cannot end up
// hovering over ground that moved after it was placed.

const EXTENT: f32 = 2.0;

// Row 0 = camera view-proj, row 1 = sun view-proj.
@group(0) @binding(0) var mvp_tex: texture_2d<f32>;
@group(0) @binding(1) var env: texture_2d<f32>;
@group(0) @binding(2) var shadow_map: texture_2d<f32>;
@group(0) @binding(3) var hm: texture_2d<f32>;
// The terrain's normalisation uniform, verbatim: x = height min, y = max,
// z = heightmap size, w = height scale. A single vec4, which is the only
// uniform shape V3D reads reliably — and a storage buffer is not reachable
// from a vertex stage in compatibility mode at all.
struct Norm { v: vec4<f32> };
@group(0) @binding(4) var<uniform> norm: Norm;

struct VegVsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) tint: vec3<f32>,
    @location(2) shadow: vec3<f32>,
    /// Per-vertex: leaves are slightly see-through, wood is not.
    @location(3) opacity: f32,
};

fn mat_row(row: i32) -> mat4x4<f32> {
    return mat4x4<f32>(
        textureLoad(mvp_tex, vec2<i32>(0, row), 0),
        textureLoad(mvp_tex, vec2<i32>(1, row), 0),
        textureLoad(mvp_tex, vec2<i32>(2, row), 0),
        textureLoad(mvp_tex, vec2<i32>(3, row), 0),
    );
}

fn terrain_height(unit: vec2<f32>) -> f32 {
    let size = max(norm.v.z, 2.0);
    let uv = clamp(unit, vec2<f32>(0.0), vec2<f32>(1.0)) * (size - 1.0);
    let i = vec2<i32>(floor(uv));
    let f = uv - floor(uv);
    let last = i32(size) - 1;
    let a = clamp(i, vec2<i32>(0), vec2<i32>(last));
    let b = clamp(i + vec2<i32>(1), vec2<i32>(0), vec2<i32>(last));
    let h00 = textureLoad(hm, vec2<i32>(a.x, a.y), 0).r;
    let h10 = textureLoad(hm, vec2<i32>(b.x, a.y), 0).r;
    let h01 = textureLoad(hm, vec2<i32>(a.x, b.y), 0).r;
    let h11 = textureLoad(hm, vec2<i32>(b.x, b.y), 0).r;
    let raw = mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y);
    return (raw - norm.v.x) / max(norm.v.y - norm.v.x, 1e-6) * norm.v.w;
}

// Species palettes, in linear light. Two tones each; the per-plant tint byte
// picks between them, which is what stops a meadow reading as one flat colour.
fn species_color(species: u32, t: f32) -> vec3<f32> {
    if (species == 0u) {
        return mix(vec3<f32>(0.055, 0.130, 0.028), vec3<f32>(0.115, 0.190, 0.040), t);
    }
    if (species == 1u) {
        return mix(vec3<f32>(0.038, 0.072, 0.030), vec3<f32>(0.080, 0.105, 0.038), t);
    }
    return mix(vec3<f32>(0.020, 0.055, 0.022), vec3<f32>(0.045, 0.080, 0.028), t);
}

@vertex
fn veg_vs(
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(4) opacity: f32,
    @location(2) packed_pos: u32,
    @location(3) packed_var: u32,
) -> VegVsOut {
    let unit = vec2<f32>(f32(packed_pos & 0xffffu), f32(packed_pos >> 16u)) / 65535.0;
    // Bitwise operands must be unary expressions in WGSL, hence the parens.
    let yaw = f32(packed_var & 0xffu) / 255.0 * 6.2831853;
    // The placement pass folded the user's scale into this byte, in [0, 2].
    let size = f32((packed_var >> 8u) & 0xffu) / 127.5;
    let tint = f32((packed_var >> 16u) & 0xffu) / 255.0;
    let species = (packed_var >> 24u) & 0xffu;

    let t = textureLoad(env, vec2<i32>(5, 0), 0).r;
    // Wind. The phase runs along the map so gusts travel across it rather
    // than every plant nodding together, and the sway is proportional to
    // height above the ground so nothing detaches from its own base.
    let gust = sin(t * 1.6 + unit.x * 9.0 + unit.y * 5.0) * 0.5
        + sin(t * 2.7 + unit.y * 13.0) * 0.2;
    let lean = gust * 0.10 * position.y * position.y;

    let c = cos(yaw);
    let s = sin(yaw);
    let scaled = position * size;
    let spun = vec3<f32>(
        scaled.x * c - scaled.z * s + lean,
        scaled.y,
        scaled.x * s + scaled.z * c + lean * 0.6,
    );

    let base = vec3<f32>(
        (unit.x - 0.5) * EXTENT,
        terrain_height(unit),
        (unit.y - 0.5) * EXTENT,
    );
    let world = vec4<f32>(base + spun, 1.0);

    var out: VegVsOut;
    out.pos = mat_row(0) * world;
    let n = vec3<f32>(normal.x * c - normal.z * s, normal.y, normal.x * s + normal.z * c);
    out.normal = n;
    out.tint = species_color(species, tint);
    out.opacity = opacity;
    let sc = mat_row(1) * world;
    out.shadow = vec3<f32>(sc.xy * vec2<f32>(0.5, -0.5) + 0.5, sc.z);
    return out;
}

fn shadow_factor(sc: vec3<f32>) -> f32 {
    if (sc.x < 0.0 || sc.x > 1.0 || sc.y < 0.0 || sc.y > 1.0 || sc.z > 1.0) {
        return 1.0;
    }
    let dim = i32(textureDimensions(shadow_map).x);
    let base = vec2<i32>(sc.xy * f32(dim));
    var sum = 0.0;
    for (var dy = 0; dy < 2; dy++) {
        for (var dx = 0; dx < 2; dx++) {
            let q = clamp(base + vec2<i32>(dx, dy), vec2<i32>(0), vec2<i32>(dim - 1));
            sum += select(1.0, 0.0, textureLoad(shadow_map, q, 0).r < sc.z - 0.0025);
        }
    }
    return sum / 4.0;
}

fn encode_srgb(c: vec3<f32>) -> vec3<f32> {
    let lo = c * 12.92;
    let hi = 1.055 * pow(max(c, vec3<f32>(1e-8)), vec3<f32>(1.0 / 2.4)) - 0.055;
    return select(hi, lo, c <= vec3<f32>(0.0031308));
}

fn present(c: vec3<f32>, encode: f32) -> vec3<f32> {
    if (encode > 0.5) {
        return encode_srgb(c);
    }
    return c;
}

@fragment
fn veg_fs(in: VegVsOut) -> @location(0) vec4<f32> {
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;
    // Two-sided: these are thin things and the far side of a blade is lit by
    // what comes through it, not by nothing.
    let ndl = abs(dot(normalize(in.normal), normalize(sun.xyz)));
    // Sky ambient, not a slice of the sun — see terrain.wgsl for why that
    // matters more than it sounds like it should.
    let horizon = textureLoad(env, vec2<i32>(2, 0), 0).rgb;
    let zenith = textureLoad(env, vec2<i32>(3, 0), 0).rgb;
    let up = normalize(in.normal).y * 0.5 + 0.5;
    let lit = in.tint * (mix(horizon, zenith, up) * 0.42
        + sun_color * sun.w * ndl * shadow_factor(in.shadow));
    let dist = 1.0 / in.pos.w;
    let f = 1.0 - exp(-pow(max(dist * fog.a * 0.55, 1e-8), 2.0));
    let encode = textureLoad(env, vec2<i32>(7, 0), 0).r;
    return vec4<f32>(present(mix(lit, fog.rgb, f), encode), in.opacity);
}
