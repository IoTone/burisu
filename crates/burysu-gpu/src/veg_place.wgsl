// Vegetation placement. The render half is `vegetation.wgsl`; this is the
// compute pass that decides what grows where.
//
// The CPU never sees an instance. A compute pass walks a jittered grid over the
// map, reads the finished heightmap, decides at each slot whether anything
// grows there and what, and appends it to a shared instance buffer — bumping
// the `instanceCount` word of that species' indirect-draw arguments as it goes.
// The render pass then issues one `drawIndexedIndirect` per species. Nothing
// is read back, nothing is uploaded per frame, and changing the density slider
// costs one dispatch rather than a scatter of tens of thousands of transforms
// through the wasm boundary.
//
// LAYOUT RULES (V3D / Pi 5):
//   * The heightmap arrives as a **texture**, in both stages. Compatibility
//     mode allows *zero* storage buffers in a vertex stage, and only four in a
//     compute stage — spending one on the heights when a texture fetch does
//     the same job would leave nothing for the output.
//   * Instance data is one 8-byte vertex stream: `unorm16x2` for position and
//     a `uint32` unpacked here in the shader. Not `unorm8x4` — V3D charges
//     vertex-pull cost per *component*, so four attributes of one byte each
//     cost four times what one word costs, and the unpacking is free ALU.
//   * `firstInstance` is 0 in every draw. Non-zero requires the
//     `indirect-first-instance` feature, which compatibility mode does not
//     have; each species' slice is reached by offsetting the vertex buffer
//     binding instead, which is not a feature and cannot be missing.
//
// `lattice` comes from lattice.wgsl, prepended by the Rust side.

// Slots per side of the placement grid. Every slot is one *candidate*; the
// density test decides how many become plants.
const GRID: u32 = 128u;
const EXTENT: f32 = 2.0;
const SPECIES: u32 = 3u;
// Words per drawIndexedIndirect argument block: index count, instance count,
// first index, base vertex, first instance.
const ARG_WORDS: u32 = 5u;

struct VegParams {
    seed: u32,
    // Capacity of each species' slice of the instance buffer. Placement stops
    // appending when a slice is full, so a density slider cranked to the top
    // thins out rather than corrupting the buffer.
    slice: u32,
    _pad0: u32,
    _pad1: u32,
    density: f32,
    scale: f32,
    height_scale: f32,
    map_size: f32,
    // Nothing grows below the waterline. Normalized height units, or −1 when
    // there is no water in the scene.
    water_level: f32,
    _pad2: f32,
    _pad3: f32,
    _pad4: f32,
    // How much of each species this palette grows: grass, shrub, tree.
    mix: vec4<f32>,
    // (min, max) of the heightmap, copied in from the normalisation uniform on
    // the GPU — the CPU has never seen these numbers.
    range: vec2f,
};

@group(0) @binding(0) var<storage, read> V: VegParams;
@group(0) @binding(1) var<storage, read_write> instances: array<u32>;
@group(0) @binding(2) var<storage, read_write> args: array<atomic<u32>>;
@group(0) @binding(3) var heightmap: texture_2d<f32>;

// Normalized height at a heightmap texel.
fn height_texel(x: i32, y: i32) -> f32 {
    let last = i32(V.map_size) - 1;
    let p = clamp(vec2<i32>(x, y), vec2<i32>(0), vec2<i32>(last));
    let raw = textureLoad(heightmap, p, 0).r;
    return (raw - V.range.x) / max(V.range.y - V.range.x, 1e-6);
}

// Normalized height and world-space slope at a point in [-1,1]².
fn ground(p: vec2f) -> vec2f {
    let last = V.map_size - 1.0;
    let uv = (p / EXTENT + 0.5) * last;
    let i = vec2<i32>(floor(uv));
    let f = uv - floor(uv);
    let h00 = height_texel(i.x, i.y);
    let h10 = height_texel(i.x + 1, i.y);
    let h01 = height_texel(i.x, i.y + 1);
    let h11 = height_texel(i.x + 1, i.y + 1);
    let h = mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y);
    // Texel-space gradient → world, then to the same 1 − normal.y the
    // material windows use, so "where grass grows" means the same thing to
    // the scatter as it does to the paint.
    let per_texel = last / EXTENT;
    let g = vec2f(
        mix(h10 - h00, h11 - h01, f.y),
        mix(h01 - h00, h11 - h10, f.x),
    ) * V.height_scale * per_texel;
    let slope = 1.0 - normalize(vec3f(-g.x, 1.0, -g.y)).y;
    return vec2f(h, slope);
}

// How much of species `s` belongs at this altitude and slope. Windows rather
// than thresholds, so the edge of a meadow fades instead of stopping.
fn suitability(s: u32, alt: f32, slope: f32) -> f32 {
    // Ascending edges only (docs/WEBGPU-PLATFORM-NOTES.md).
    // These windows deliberately echo the *material's* — the grass layer in
    // `material_layers` gives up at slope 0.28 and altitude 0.55 — because
    // plants standing on painted rock is the one mistake a scatter cannot
    // recover from. Vegetation is a little more conservative than the paint,
    // so it sits inside the green rather than on its edge.
    if (s == 0u) {
        // Grass: low and level, and the first thing to give up on a slope.
        return (1.0 - smoothstep(0.38, 0.54, alt)) * (1.0 - smoothstep(0.13, 0.26, slope));
    }
    if (s == 1u) {
        // Shrub: further up and onto rougher ground than grass will hold.
        return (1.0 - smoothstep(0.52, 0.72, alt)) * (1.0 - smoothstep(0.22, 0.40, slope));
    }
    // Tree: needs soil, so it wants the low flat ground grass has — but not
    // the very bottom, which is where the water is.
    return smoothstep(0.02, 0.10, alt)
        * (1.0 - smoothstep(0.34, 0.50, alt))
        * (1.0 - smoothstep(0.10, 0.21, slope));
}

// Dynamic indexing of a vector is legal WGSL, but this is one of the shapes
// naga and Dawn have disagreed about before, and a branch costs nothing here.
fn mix_of(s: u32) -> f32 {
    if (s == 0u) { return V.mix.x; }
    if (s == 1u) { return V.mix.y; }
    return V.mix.z;
}

@compute @workgroup_size(64)
fn place_main(@builtin(global_invocation_id) gid: vec3u) {
    let slot = gid.x;
    if (slot >= GRID * GRID) {
        return;
    }
    let cell = vec2<i32>(i32(slot % GRID), i32(slot / GRID));

    // Jittered grid: an even spread with none of the lattice showing. Three
    // independent hashes — position, species roll, and the per-plant variation
    // the vertex shader unpacks.
    let jx = lattice(cell.x, cell.y, V.seed);
    let jy = lattice(cell.x, cell.y, V.seed ^ 0x51ed270bu);
    let roll = lattice(cell.x, cell.y, V.seed ^ 0x27d4eb2du);
    let vary = lattice(cell.x, cell.y, V.seed ^ 0x165667b1u);

    let unit = (vec2f(f32(cell.x), f32(cell.y)) + vec2f(jx, jy)) / f32(GRID);
    let p = (unit - 0.5) * EXTENT;

    let g = ground(p);
    let alt = g.x;
    let slope = g.y;
    if (alt <= V.water_level) {
        return;
    }

    // One roll decides both whether anything grows and what it is: the three
    // suitabilities are laid end to end and the roll lands in one of them or
    // past all of them. That keeps a slot from growing a bush *and* a tree,
    // and it means the density control genuinely thins the whole scatter
    // rather than thinning each species independently.
    var acc = 0.0;
    var chosen = SPECIES;
    let want = roll / max(V.density, 1e-6);
    for (var s = 0u; s < SPECIES; s++) {
        acc += suitability(s, alt, slope) * mix_of(s);
        if (chosen == SPECIES && want < acc) {
            chosen = s;
        }
    }
    if (chosen == SPECIES) {
        return;
    }

    let index = atomicAdd(&args[chosen * ARG_WORDS + 1u], 1u);
    if (index >= V.slice) {
        // Full. The count is left over its slice; the draw clamps it, and the
        // scatter reads as "as much as would fit" rather than as garbage.
        return;
    }

    // Position as two unorm16 in one word, and the per-plant variation in
    // another: 8 bytes, one vertex stream, no per-component pull cost.
    let q = clamp(unit, vec2f(0.0), vec2f(1.0)) * 65535.0;
    let packed_pos = u32(q.x) | (u32(q.y) << 16u);
    // 8 bits of yaw, 8 of size, 8 of tint, 8 spare.
    let yaw = u32(jx * 255.0);
    // The byte carries the *final* multiplier, in [0, 2] — the vertex stage
    // cannot read these parameters (no storage buffers there in compatibility
    // mode), so the user's scale is folded in here rather than passed along.
    let size = u32(clamp(V.scale * (0.55 + vary * 0.85), 0.0, 2.0) * 127.5);
    let tint = u32(roll * 255.0);
    let packed_var = yaw | (size << 8u) | (tint << 16u) | (chosen << 24u);

    let at = (chosen * V.slice + index) * 2u;
    instances[at] = packed_pos;
    instances[at + 1u] = packed_var;
}
