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
//
// The grid is the hard ceiling on the scatter: a slot places at most one
// plant, so no density above "every slot takes" can do anything, and a slider
// whose top half is inert is worse than one that stops sooner. Density runs to
// 5, so the grid carries five times the slots the nominal cover needs —
// 394² ≈ 5 × 176².
const GRID: u32 = 394u;
// What the grid used to be, and what `density = 1` still means. Without this
// the same document would suddenly grow five times the plants; with it,
// raising the grid buys headroom and changes nothing else. Poisson thinning:
// five times the candidates at a fifth of the acceptance is the same scatter.
const SLOT_NORM: f32 = 5.0125;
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
    // How much flat ground is left bare, 0..1.
    bare_flats: f32,
    // Multiplier on every species' own steepness limit. 1 = as designed.
    steep_limit: f32,
    // Shore width, as a multiple of BEACH_ABOVE. Plants stay off the strand,
    // so a wider beach is a wider bare band — see `Sea` in the Rust reference.
    shore: f32,
    // How much of each species this palette grows: grass, shrub, tree.
    mix: vec4<f32>,
    // The material's own layer windows: [alt0, alt1, slope0, slope1] each.
    windows: array<vec4<f32>, 4>,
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

// The ground-cover layer's share of the material blend at this point.
//
// This is the *same* arithmetic `terrain.wgsl` runs to paint the fragment,
// with the same window softening — not an approximation of it. Plants standing
// on painted rock is the classic failure of a scatter that keeps its own idea
// of where the grass is, and the fix is not to tune two sets of thresholds
// into agreement but to have only one set. So: ask the material.
fn ground_cover(alt: f32, slope: f32) -> f32 {
    var wsum = 0.0;
    var cover = 0.0;
    for (var l = 0; l < 4; l++) {
        let r = V.windows[l];
        // Ascending edges only (docs/WEBGPU-PLATFORM-NOTES.md).
        let wa = smoothstep(r.x - 0.08, r.x + 0.08, alt)
            * (1.0 - smoothstep(r.y - 0.08, r.y + 0.08, alt));
        let ws = smoothstep(r.z - 0.06, r.z + 0.06, slope)
            * (1.0 - smoothstep(r.w - 0.06, r.w + 0.06, slope));
        let w = wa * ws + 1e-4;
        wsum += w;
        if (l == 0) {
            cover = w;
        }
    }
    return cover / max(wsum, 1e-6);
}

// The slope at which steepness alone has already taken the trees — the middle
// of the upper cutoff in `suitability`. It is the far end of the bare-flats
// slider: pushed all the way over, the ground that is too flat to plant meets
// the ground that is too steep, and what is left is a thin line of growth on
// the one grade in between.
const TREE_CEILING: f32 = 0.275;
// Half-width of the bare/planted transition. Sharper than this and the edge of
// the bare zone becomes a visible contour line drawn across the hillside.
const BARE_SOFT: f32 = 0.05;

// The strand, mirroring `terrain.wgsl`'s own beach band so the plants stop
// exactly where the sand starts rather than somewhere near it. Hand-maintained
// against that file, like ABSORPTION and UNDERWATER — the numbers are the same
// numbers and each site should name the other.
//
// Gated on steepness for the same reason the sand is: a cliff foot is not a
// beach, and ground that steep gets no sand and should get its plants back.
const BEACH_ABOVE: f32 = 0.030;

// How much of this texel is *not* strand. Nothing takes root on a beach: it is
// salt, it is sand, and it is rearranged by every tide.
fn off_the_beach(alt: f32, slope: f32) -> f32 {
    if (V.water_level < 0.0 || V.shore <= 0.0) {
        return 1.0;   // a dry scene has no shore to keep off
    }
    let gentle = 1.0 - smoothstep(0.14, 0.34, slope);
    let shelf = BEACH_ABOVE * V.shore * (0.35 + 1.35 * gentle);
    let above = alt - V.water_level;
    let sand = (1.0 - smoothstep(0.0, max(shelf, 1e-5), above)) * gentle;
    return 1.0 - clamp(sand, 0.0, 1.0);
}

// The steepness limit, sanitized. Every upper slope cutoff below is written as
// its designed value times this, so the species keep their order — scrub holds
// a bank a conifer slides off, at any setting of the slider.
fn steep() -> f32 {
    return clamp(V.steep_limit, 0.3, 1.6);
}

// How much the flat-ground control leaves standing here.
//
// Written so that 0 is *exactly* 1.0 rather than nearly — the slider's left
// end has to be the old behaviour bit for bit, or turning a new control to
// zero would still change the scene, which is the fastest way to make a
// parameter untrustworthy.
fn flats_kept(slope: f32) -> f32 {
    let b = clamp(V.bare_flats, 0.0, 1.0);
    // Against the *moved* ceiling, not the designed one: the far end of this
    // slider means "meets the steepness limit", and the steepness limit is now
    // something the user can drag. Measuring against a constant would make the
    // two sliders cross — a band of growth below the flats knee and above the
    // steep one, which is nothing at all.
    let knee = b * TREE_CEILING * steep();
    let open = smoothstep(knee - BARE_SOFT, knee + BARE_SOFT, slope);
    return 1.0 - b * (1.0 - open);
}

// How much of species `s` belongs here. All three scale with the ground cover
// — that is what keeps them off the rock — and differ only in what *else* they
// want on top of it.
fn suitability(s: u32, alt: f32, slope: f32, cover: f32) -> f32 {
    if (s == 0u) {
        // Grass is the ground cover. Nothing further to say.
        return cover;
    }
    if (s == 1u) {
        // Shrub reaches out past the meadow onto ground the paint has only
        // partly covered — hence the root, which lifts small values — but
        // gives up on a real slope.
        let l = steep();
        return sqrt(max(cover, 0.0)) * (1.0 - smoothstep(0.34 * l, 0.55 * l, slope));
    }
    // Tree wants a *slope*, and this is the one that surprises people: forest
    // is thinnest on the flattest ground and thickest on the gentle hillside
    // above it. Flat ground is where water stands and where soil goes to
    // silt — it is meadow, marsh or field — while a slight grade drains, holds
    // its soil, and is too much trouble to clear. So the tree band peaks off
    // the level and falls away again before the ground turns to rock. The
    // upper cutoff here is what `TREE_CEILING` names.
    // *Both* edges move with the limit, which is the whole point of it being
    // one control. Scaling only the upper one squeezed the window shut from
    // one side instead of sliding it down the hill: the band opened at 22.3°
    // at every setting from 0.6 to 1.6, and below about 0.5 the upper edge
    // overtook the lower one and the trees vanished entirely rather than
    // moving to gentler ground. The shrub above was always right — it scales
    // both — and the tree was the odd one out.
    //
    // At the default of 1.0 this is exactly the arithmetic it replaces, so no
    // scene that was not already broken moves.
    let l = steep();
    let grade =
        smoothstep(0.035 * l, 0.115 * l, slope) * (1.0 - smoothstep(0.19 * l, 0.36 * l, slope));
    return cover * smoothstep(0.02, 0.10, alt) * grade;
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
    // Same remap the material uses: altitude means height above the waterline,
    // or the windows move with the seabed and the meadow ends up on the peaks.
    var land_alt = alt;
    if (V.water_level >= 0.0) {
        land_alt = clamp((alt - V.water_level) / max(1.0 - V.water_level, 1e-3), 0.0, 1.0);
    }
    let cover = ground_cover(land_alt, slope);
    // Applied to every species, not just the trees: the control is "no plants
    // on the flats", and grass answering a question about trees would be the
    // scatter keeping two ideas of the same ground again.
    let flats = flats_kept(slope);
    // …and off the strand, for every species. Nothing takes root on a beach:
    // it is salt, it is sand, and the tide rearranges it. Measured against the
    // *unremapped* altitude, because the beach is a fact about the waterline
    // rather than about height above it.
    let shore = off_the_beach(alt, slope);
    var acc = 0.0;
    var chosen = SPECIES;
    let want = roll * SLOT_NORM / max(V.density, 1e-6);
    for (var s = 0u; s < SPECIES; s++) {
        acc += suitability(s, land_alt, slope, cover) * mix_of(s) * flats * shore;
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
