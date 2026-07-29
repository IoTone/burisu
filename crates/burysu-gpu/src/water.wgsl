// Water surface.
//
// The plane is geometry; everything that makes it read as water is decided per
// fragment against the terrain underneath it. How far the bed is below the
// surface sets the colour, because that is what water actually does — it is
// not blue, it is clear and thick, and the blue is the depth of it. The last
// centimetre before the bed reaches the surface is the shoreline, and it is
// where the plane stops being water rather than a line drawn on it.
//
// Same V3D layout rules as the rest (pi5-findings.md): the only uniform block
// is a single vec4 (the object tint), matrices arrive in a rgba32float
// texture, and the fragment stage reads nothing but textures. That last rule
// is why the heightmap's normalisation range reaches this shader as
// environment texel 10, copied buffer-to-texture each frame, instead of being
// bound as the uniform the terrain shader reads it from — the CPU never learns
// those numbers, the GPU reduction writes them.

// The terrain's footprint in world units; see burysu_gpu::EXTENT.
const EXTENT: f32 = 2.0;

// How fast light is lost with depth. At the default height scale a valley is
// a few hundredths of a world unit deep, so this is large.
//
// Per channel, and steeply so, because that is the whole of what makes water
// read as *deep*. A single coefficient fades one colour into another and the
// eye reads it as a tinted sheet; real water takes red out within a metre or
// two, green over several, and blue over tens, which is why the sea goes
// green-then-blue-then-black rather than simply darker. Splitting the term is
// what stops a bay from looking like a puddle: the same bed under the same
// water darkens three times as fast in red as in blue, and the gradient does
// the depth cue by itself.
const ABSORPTION: vec3<f32> = vec3<f32>(92.0, 50.0, 33.0);
// Bed visible through the shallows; deep water is nearly all reflection.
const SHALLOW: vec3<f32> = vec3<f32>(0.09, 0.33, 0.31);
const DEEP: vec3<f32> = vec3<f32>(0.004, 0.028, 0.062);
// How much of the shallows a vertical bed keeps. Not zero: there is still
// water over a ledge, and pinning a cliff foot to exactly DEEP would put a
// hard dark ring wherever the steepness test happened to flip.
const SHELF_FLOOR: f32 = 0.15;
// How far out the shallows may reach, as a *horizontal* world distance — the
// same measure the surf uses, and for the same reason.
//
// Steepness alone was not enough, and the failure had a shape: a cliff foot
// came out dark, and then the water went light again a little further out.
// The bed flattens onto the seabed shelf as soon as the cliff ends, so the
// steepness test — which reads the bed under *this* fragment — says "gentle"
// out there and hands back the full shallows. The result is a dark collar
// hugging the rock with a pale band outside it, which is the opposite of what
// a cliff coast looks like.
//
// Distance to the waterline fixes it without a search, because the two
// quantities that make water read as shallow are the same two: `run` is small
// close inshore, and on a steep coast it is small only for the metre or two
// before the bed drops away. Out on the flat shelf beyond a cliff, `run` is
// large — the bed is nearly level, so the waterline is a long way off in
// horizontal terms even though the water is not deep. That is exactly the band
// that was lighting up.
//
// It also bounds the thing generally: light water is a fringe, and a fringe
// has a width.
const SHALLOW_REACH: f32 = 0.11;
const FOAM: vec3<f32> = vec3<f32>(0.82, 0.88, 0.90);
// How far inshore the surf reaches, as a *horizontal* world distance. Depth
// alone is the wrong measure: a wide flooded flat is a lagoon, and reading it
// as surf turns the whole basin white.
//
// Thin, because surf is a *line* — at this map's scale a line a few metres
// wide against a landscape kilometres across, and anything much broader stops
// reading as breaking water and starts reading as a white border drawn around
// the island.
//
// Thin is not the same as invisible, though. At 0.0034 the band was under a
// pixel at normal viewing distance and the ragged edge that makes it read as
// water had nowhere to happen: what survived was an aliased dotted line. A
// little over a pixel is enough for the swash to show, and still nowhere near
// a border.
const SURF: f32 = 0.0046;
// Ripple slope. Water is nearly flat; the reflection does the work.
const RIPPLE: f32 = 0.0022;
// The depth at which the bottom stops existing, in world units.
//
// One mask for everything that comes from below the surface — how much bed
// shows through, and whether the sun reaching the water is shadowed — and it
// reaches zero well *inside* the shallows, before the water visibly lightens
// toward the shore. Past this depth the sea is surface and nothing else: sky,
// glint, and the water's own colour.
//
// This is what removes the rectangle. The shadow map's casters include the
// seabed, which runs to the map's square edge, so at a low sun the "shadow"
// on the open sea was the shape of the terrain slab — a hard-edged
// parallelogram of darker water with no object in the scene that could have
// cast it. Fading the shadow out with the bottom that produced it is both the
// cheaper fix and the more honest one: below this depth the renderer has
// nothing true to say about what is down there, so it says nothing.
const SEEN: f32 = 0.030;
// Over what depth the surface fades in from nothing at the waterline. A
// fraction of SEEN: wide enough that the grazing band where the depth test is
// unreliable is covered by a gradient rather than by an edge, narrow enough
// that it stays a shoreline rather than becoming a transparent shelf.
const SHORE_FADE: f32 = 0.006;
// How fast the sea deepens past the edge of the map. The plane runs out to
// the horizon and the heightmap does not, so beyond the terrain's footprint
// there is no bed to be shallow over.
const OFFSHORE: f32 = 3.0;
/// Where the offshore ramp begins, as a fraction of the map's half-width.
///
/// Inside the footprint, so the bed is already below the surface by the time
/// the heightmap clamp takes over. Starting it much earlier than this does not
/// help: it makes the open sea deeper than the island's own shelf, and the
/// step between them is the map's rectangle showing through the water again —
/// only bigger.
const OFFSHORE_START: f32 = 0.82;

struct Color {
    v: vec4<f32>,
};

@group(0) @binding(0) var<uniform> color: Color;
// Row 0 = camera view-proj × model, row 1 = model, row 2 = sun view-proj × model.
@group(0) @binding(1) var mats: texture_2d<f32>;
// Environment table (Renderer::write_environment). Texel 0 = sun + intensity,
// 1 = fog + density, 2 = horizon, 3 = zenith, 4 = sun colour, 5 = time +
// clouds, 7 = gamma flag, 10 = heightmap (min, max, size), 11 = camera eye +
// terrain height scale.
@group(0) @binding(2) var env: texture_2d<f32>;
@group(0) @binding(3) var shadow_map: texture_2d<f32>;
@group(0) @binding(4) var heightmap: texture_2d<f32>;
@group(0) @binding(5) var skyview: texture_2d<f32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) world: vec3<f32>,
    @location(1) shadow: vec3<f32>,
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
    let p = vec4<f32>(position, 1.0);
    out.pos = mat_row(0) * p;
    out.world = (mat_row(1) * p).xyz;
    let sc = mat_row(2) * p;
    out.shadow = vec3<f32>(sc.xy * vec2<f32>(0.5, -0.5) + 0.5, sc.z);
    return out;
}

// A bed gradient in the units `terrain.wgsl`'s material windows use — one
// minus the surface normal's y — so that "gentle" means the same thing on
// both sides of the waterline. The argument of the inverse square root is
// never below one, so there is nothing to guard.
fn bed_steepness(s: f32) -> f32 {
    return 1.0 - inverseSqrt(1.0 + s * s);
}

struct Bed {
    height: f32,
    // Steepness of the bed, world units per world unit. The surf line is
    // where the ground *climbs out* of the water, so it needs the gradient
    // and not only the depth.
    slope: f32,
};

// The terrain beneath a world-space xz. Bilinear, so the shoreline follows the
// surface being drawn instead of stepping between texels — a stair-stepped
// waterline is the one place point sampling is unmissable — and the gradient
// comes out of the same four texels for nothing.
fn bed_at(p: vec2<f32>, hm: vec4<f32>, height_scale: f32) -> Bed {
    let size = max(hm.z, 2.0);
    let uv = (p / EXTENT + 0.5) * (size - 1.0);
    let base = floor(uv);
    let f = uv - base;
    let last = i32(size) - 1;
    let i0 = clamp(vec2<i32>(base), vec2<i32>(0), vec2<i32>(last));
    let i1 = clamp(i0 + vec2<i32>(1), vec2<i32>(0), vec2<i32>(last));
    let h00 = textureLoad(heightmap, vec2<i32>(i0.x, i0.y), 0).r;
    let h10 = textureLoad(heightmap, vec2<i32>(i1.x, i0.y), 0).r;
    let h01 = textureLoad(heightmap, vec2<i32>(i0.x, i1.y), 0).r;
    let h11 = textureLoad(heightmap, vec2<i32>(i1.x, i1.y), 0).r;
    let raw = mix(mix(h00, h10, f.x), mix(h01, h11, f.x), f.y);
    let unit = height_scale / max(hm.y - hm.x, 1e-6);
    // Past the map's edge the clamp would smear the border texel out to the
    // horizon, so the whole sea would take the depth of whatever happened to
    // be on the rim. It drops away instead.
    // The offshore ramp starts *inside* the footprint, not at its edge.
    //
    // Starting it at the rim meant the bed there was whatever the border texel
    // happened to be, and where that was above the waterline the water was
    // discarded for a ring around the whole map — an island with a halo of
    // sky at its shoreline. Beginning the descent before the edge means the
    // bed is already below the surface by the time the clamp takes over.
    // Two things wrong with the obvious `max(|x|,|z|)` and a hard corner at
    // the start of the ramp, and both of them draw a square on the sea:
    //
    // The max-norm's contours *are* squares, so the depth changes along four
    // straight lines. Leaning it toward the Euclidean norm rounds them — the
    // two agree exactly on the axes, so the ramp still begins at the same
    // distance off each edge, and they differ most on the diagonals, so the
    // corners simply deepen sooner. Same argument as the island's border.
    //
    // And `max(x - start, 0)` has a crease: the depth is flat, then linear,
    // with a discontinuous derivative at the join. Under a slow absorption
    // that was a soft gradient nobody noticed. Under a fast one it is a visible
    // line. Squaring the ramp against a smoothstep makes the descent start
    // from nothing.
    let q = abs(p) / (EXTENT * 0.5);
    let edge = mix(max(q.x, q.y), length(q), 0.5);
    let ramp = smoothstep(OFFSHORE_START, 1.0, edge);
    let beyond = ramp * max(edge - OFFSHORE_START, 0.0);

    // Texel-space gradient → world, via the world size of one texel.
    let per_texel = (size - 1.0) / EXTENT;
    let g = vec2<f32>(
        mix(h10 - h00, h11 - h01, f.y),
        mix(h01 - h00, h11 - h10, f.x),
    ) * unit * per_texel;

    var out: Bed;
    // No terrain in the scene means no bed to be above: the water is open
    // sea. Without this the plane is punched full of holes in the shape of a
    // heightmap that is not being drawn.
    let has_terrain = textureLoad(env, vec2<i32>(6, 0), 0).b;
    out.height = select(-1e3, (raw - hm.x) * unit - beyond * OFFSHORE, has_terrain > 0.5);
    // A ramp rather than a step. The step made `run = depth / slope` collapse
    // right at the map edge, so the surf saturated into a hard white square.
    out.slope = length(g) + beyond * OFFSHORE;
    return out;
}

// Value noise and the exact gradient of the same interpolation, from one set
// of four lattice samples.
//
// The waves used to be crossing sine trains, and crossing sine trains are
// *periodic*: however many you add and however you rotate them, the sum
// repeats, and on a plane that runs to the horizon the repeat is plainly
// visible as corduroy. A warp helped and did not fix it. Noise does not
// repeat, its gradient is what a normal wants anyway, and it costs four hashes
// instead of a transcendental.
fn noise_d(p: vec2<f32>, seed: u32) -> vec3<f32> {
    let i = floor(p);
    let f = p - i;
    let u = f * f * (3.0 - 2.0 * f);
    let du = 6.0 * f * (1.0 - f);
    let ix = i32(i.x);
    let iy = i32(i.y);
    let a = lattice(ix, iy, seed);
    let b = lattice(ix + 1, iy, seed);
    let c = lattice(ix, iy + 1, seed);
    let d = lattice(ix + 1, iy + 1, seed);
    let k = a - b - c + d;
    return vec3<f32>(
        a + (b - a) * u.x + (c - a) * u.y + k * u.x * u.y,
        ((b - a) + k * u.y) * du.x,
        ((c - a) + k * u.x) * du.y,
    );
}

// Surface normal from three scrolling noise layers.
//
// `footprint` is how much world the pixel covers, and each layer fades out
// where its own wavelength stops being resolvable — an ocean reaching the
// horizon is nothing but sub-pixel detail, and detail smaller than a pixel is
// not detail, it is shimmer.
fn ripple_normal(p: vec2<f32>, t: f32, footprint: f32) -> vec3<f32> {
    var slope = vec2<f32>(0.0);
    var freq = 22.0;
    var amp = 1.0;
    var drift = vec2<f32>(0.31, 0.17);
    for (var i = 0u; i < 3u; i++) {
        let atten = exp(-footprint * freq * 0.0055);
        if (atten > 0.004) {
            let n = noise_d(p * freq + drift * t, 0x2545f491u + i * 0x9e3779b9u);
            slope += n.yz * (amp * freq * atten);
        }
        freq *= 2.37;
        amp *= 0.5;
        // Each layer drifts elsewhere, so nothing travels as a block.
        drift = vec2<f32>(drift.y * -1.6, drift.x * 1.3);
    }
    return normalize(vec3<f32>(-slope.x * RIPPLE, 1.0, -slope.y * RIPPLE));
}

// Rafts of bubbles, 0 = clear water, 1 = solid foam.
//
// A cellular (Worley-ish) field: every lattice cell owns one raft with its own
// jittered centre, its own radius and — this is the part that matters — its
// own life. The raft blooms and dissipates in place on a period of its own,
// so patches appear and go out where they are instead of the whole band
// sliding along the shore. Scrolling a foam texture is the thing that reads as
// CG: real foam does not travel, it *happens* and then stops being there.
//
// The sampling frame is squashed along one axis. Foam does not scatter evenly
// — breaking waves put it down in lines, and Langmuir circulation gathers it
// into windrows tens of metres apart aligned with the wind — so the rafts come
// out as streaks rather than as polka dots.
//
// Nine cells and three hashes each. Called only within a few widths of the
// shoreline; see the guard at the call site.
fn foam_rafts(p: vec2<f32>, t: f32) -> f32 {
    let q = vec2<f32>(p.x * 190.0 + p.y * 55.0, p.y * 320.0 - p.x * 90.0);
    let base = floor(q);
    var out = 0.0;
    for (var dy = -1; dy <= 1; dy++) {
        for (var dx = -1; dx <= 1; dx++) {
            let cell = base + vec2<f32>(f32(dx), f32(dy));
            let ix = i32(cell.x);
            let iy = i32(cell.y);
            let jx = lattice(ix, iy, 0x9e3779b9u);
            let jy = lattice(ix, iy, 0x85ebca6bu);
            let own = lattice(ix, iy, 0xc2b2ae35u);
            let d = length(q - (cell + vec2<f32>(jx, jy)));
            // Half the cycle dead, so there is genuinely clear water between
            // rafts rather than a floor of grey everywhere. The period varies
            // per cell, which is what stops the whole field from pulsing.
            let life = smoothstep(0.0, 0.55, sin(t * (0.7 + own * 1.5) + own * 39.5));
            let radius = 0.42 + jx * 0.55;
            out = max(out, (1.0 - smoothstep(0.0, radius, d)) * life);
        }
    }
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
//
// The sea is the one surface that runs off the end of the shadow map. The
// terrain is inside it by construction, but the water plane goes to the
// horizon, and the island's shadow at a low sun is far longer than the map is
// wide — so the shadow stopped dead at the map's border and drew a straight
// diagonal cut across the sea, which reads as a rectangle around the terrain
// and is the sort of thing that cannot be unseen. Off the edge there is no
// information either way, so the honest answer is to let the shadow lose
// confidence as it approaches the border rather than to assert lit.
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
            let stored = textureLoad(shadow_map, q, 0).r;
            sum += select(1.0, 0.0, stored < sc.z - 0.0025);
        }
    }
    // Distance to the nearest border of the map, in shadow-map units.
    let border = min(min(sc.x, 1.0 - sc.x), min(sc.y, 1.0 - sc.y));
    return mix(1.0, sum / 4.0, smoothstep(0.0, 0.10, border));
}

// See terrain.wgsl — the shader owns gamma, because compatibility mode will
// not let a view do it.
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
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    let sun = textureLoad(env, vec2<i32>(0, 0), 0);
    let fog = textureLoad(env, vec2<i32>(1, 0), 0);
    let horizon = textureLoad(env, vec2<i32>(2, 0), 0).rgb;
    let zenith = textureLoad(env, vec2<i32>(3, 0), 0).rgb;
    let sun_color = textureLoad(env, vec2<i32>(4, 0), 0).rgb;
    let t = textureLoad(env, vec2<i32>(5, 0), 0).r;
    let hm = textureLoad(env, vec2<i32>(10, 0), 0);
    let eye_hs = textureLoad(env, vec2<i32>(11, 0), 0);

    let bed = bed_at(in.world.xz, hm, eye_hs.w);
    let depth = in.world.y - bed.height;
    // Above the waterline there is no water. The depth test hides most of
    // this already — dry ground is always nearer the camera than the plane
    // behind it — but discarding puts the edge exactly on the contour rather
    // than on whichever triangle happened to win.
    if (depth <= 0.0) {
        discard;
    }

    let to_eye = eye_hs.xyz - in.world;
    let view = normalize(to_eye);
    // Not distance — *screen footprint*. A flat plane seen edge-on compresses
    // without receding, so the horizon band packs hundreds of wavelengths into
    // one pixel while still being close by; attenuating on distance alone
    // leaves exactly that band ringing with moiré. Dividing by how far from
    // edge-on we are is the cheap stand-in for the derivative we are not
    // allowed to take here (a `discard` above makes control flow non-uniform).
    //
    // The square root is the part that took a bug to find. A pixel's footprint
    // on a grazing plane is *anisotropic*: long along the view direction,
    // ordinary across it. Dividing by `view.y` uses the long axis for both, so
    // water seen edge-on — a basin behind a ridge, a bay past a headland —
    // filtered every ripple away, the normal collapsed to exactly vertical,
    // and the surface became a perfect mirror returning one flat sliver of
    // horizon sky. It reads as a white hole with nothing behind it, and it is
    // the reason that patch looked like a gap in the world rather than water.
    // The geometric mean of the two axes is `across / sqrt(view.y)`, which is
    // both the right answer and a much gentler one.
    let footprint = length(to_eye) / max(sqrt(abs(view.y)), 0.05);
    var n = ripple_normal(in.world.xz, t, footprint);
    // Seen from below, the surface faces the other way — and what it shows is
    // not the sky but the water above it. Without this the underside is a flat
    // horizon-coloured lid, because `dot(n, view)` goes negative, Fresnel pins
    // at one, and the reflection clamps to the horizon.
    let submerged = eye_hs.y < in.world.y;
    if (submerged) {
        n = vec3<f32>(-n.x, -n.y, -n.z);
    }
    // How much of the bottom is still in play here. Everything below the
    // surface is gated on this — see SEEN.
    let seen = 1.0 - smoothstep(0.0, SEEN, depth);
    // A shadow is information about the bottom, so it fades with the bottom.
    let lit = mix(1.0, shadow_factor(in.shadow), seen);

    // What comes up through the water: the bed, dimmed by how much of it
    // there is to look through — and by whether there is a bed there at all.
    //
    // `SHALLOW` stands in for light coming back off the bottom, and a wall is
    // not a bottom. Where the ground drops into the water steeply there is
    // barely any shallow water to be lit: the face takes the sun at grazing
    // incidence, scatters what it does return sideways rather than up, and
    // sees less sky because the cliff above is in the way. A fjord wall meets
    // the sea in dark blue, not in a teal fringe.
    //
    // Only the *shallow end* of the ramp is attenuated. The exponential is
    // untouched, because path length is path length whatever the bed is doing
    // — and because `absorbed.g` is also the alpha below, so rescaling it
    // would opacify the cliff foot and hide the submerged ground exactly where
    // `terrain.wgsl` has already painted it rock rather than sand.
    //
    // Same smoothstep edges as `terrain.wgsl`'s `gentle`, deliberately: that
    // is where the ground stops laying down a beach, so it is where the water
    // should stop claiming one. The two are a hand-maintained pair, like
    // ABSORPTION and UNDERWATER.
    let gentle = 1.0 - smoothstep(0.14, 0.34, bed_steepness(bed.slope));
    // How near the waterline this is, horizontally — the same `run` the surf
    // measures itself against below.
    let run = depth / max(bed.slope, 0.04);
    let inshore = 1.0 - smoothstep(SHALLOW_REACH * 0.35, SHALLOW_REACH, run);
    let shelf = SHELF_FLOOR + (1.0 - SHELF_FLOOR) * gentle * inshore;
    let absorbed = vec3<f32>(1.0) - exp(-depth * ABSORPTION);
    let body = mix(mix(DEEP, SHALLOW, shelf), DEEP, absorbed)
        * sun_color * sun.w * (0.30 + 0.70 * lit);
    // One scalar for everything that needs "how much water is there" rather
    // than "what colour is it". Green: it sits between the two extremes, so
    // neither the red channel's very short reach nor blue's very long one
    // stands in for the whole.
    let opacity = absorbed.g;

    // What comes off it. Schlick against a water-ish F0; at a grazing angle
    // this is nearly all of the surface, which is why a lake is a mirror from
    // the shore and a window from above.
    let facing = max(dot(n, view), 0.0);
    let fresnel = 0.02 + 0.98 * pow(max(1.0 - facing, 1e-8), 5.0);
    let bounce = reflect(-view, n);
    // The sky table itself, so a reflection and the sky it reflects are the
    // same numbers rather than two approximations of each other.
    let sky = sample_skyview(skyview, bounce, normalize(sun.xyz)) * SKY_EXPOSURE;
    let glint = pow(max(dot(bounce, normalize(sun.xyz)), 1e-8), 220.0) * 2.2 * lit;

    var surface = mix(body, sky, fresnel) + glint * sun_color * sun.w;
    if (submerged) {
        // Looking up through it: the deep tint, lit from above, with the
        // sky only at the steepest angles (Snell's window, approximated).
        surface = mix(DEEP * sun_color * sun.w * 2.5, sky, fresnel * 0.5);
    }

    // Shoreline. Measured as the horizontal run from here to where the bed
    // breaks the surface, so surf gathers on steep shores and a wide flooded
    // flat stays a lagoon. The waves move the line about rather than leaving a
    // contour of the heightmap drawn across the beach.
    var foam = 0.0;
    // Only near the line. There are no derivatives in here — every read is a
    // `textureLoad` — so the non-uniform branch is legal, and it keeps
    // twenty-odd hashes off every pixel of open ocean.
    if (run < SURF * 6.0) {
        // How far up the beach the water is reaching, right here, right now.
        //
        // Was one sine. A sine is *periodic*, and against a coastline the eye
        // finds the period immediately — the surf came out as evenly spaced
        // scallops, which is the most reliable tell that a shoreline was drawn
        // rather than run. Two noise fields drifting at different rates and in
        // different directions: a slow one that advances and retreats the
        // whole line, a faster one that makes it ragged along its length.
        let swash = noise_d(in.world.xz * 5.5 + vec2<f32>(t * 0.06, t * -0.04), 0x51ed270bu).x;
        let ragged = noise_d(in.world.xz * 34.0 + vec2<f32>(t * -0.21, t * 0.13), 0x27d4eb2du).x;
        let wash = SURF * (0.45 + 2.1 * swash) * (0.45 + 1.2 * ragged);
        let band = 1.0 - smoothstep(0.0, max(wash, 1e-6), run);
        // …and then break it. A continuous band of any width is the other
        // tell; real surf is rafts of bubbles with clear water between them.
        foam = band * foam_rafts(in.world.xz, t);
        surface = mix(
            surface,
            FOAM * sun_color * sun.w * (0.35 + 0.65 * lit),
            foam * 0.88,
        );
    }

    // Selection. This shader never uses the tint as a colour, so the usual
    // push-toward-white would be invisible on water; the renderer raises the
    // tint's alpha above 0.6 instead (`object_color`), and the highlight is
    // drawn here.
    let selected = step(0.6, color.v.a);
    surface = mix(surface, vec3<f32>(0.82, 0.92, 1.0), selected * 0.24);

    // Shallow water lets the bed through; deep water and foam do not.
    //
    // The far end has to reach 1 — *exactly* 1, and before the shore lightens.
    // Six percent short sounds like nothing, but the body of deep water is
    // nearly black and the bed under it is a lit sandy surface, so six percent
    // of the second over the first is clearly visible: the seabed's ridges
    // showed through water that had already absorbed everything, and the sea
    // read as a varnish over the terrain rather than as depth. So the ceiling
    // is not a number the absorption happens to approach, it is the same
    // `seen` mask the shadow uses, which reaches zero by construction.
    //
    // **And the near end has to reach zero, for two reasons.** Water of no
    // depth is not visible — the physics is trivial and the shader was getting
    // it wrong, holding 38% opacity right up to the waterline and then stopping
    // dead. That step is also where the shoreline flickers: the beach terrace
    // planes the strand to meet the plane at about a third of a degree, so the
    // two surfaces graze rather than cross, and no amount of depth precision or
    // bias orders a grazing contact reliably — the error is amplified by
    // 1/tan(0.34°), about a hundred and seventy fold, straight into horizontal
    // position. What removes the artefact is not winning the argument but
    // making it invisible: if the water contributes nothing where it is
    // shallowest, then whichever surface the depth test happens to pick, the
    // pixel is the same. This is the standard shoreline depth-fade, with the
    // depth taken from the bed we already sampled rather than from a second
    // pass over the depth buffer.
    //
    // The foam sits outside the fade. Surf is *at* the waterline by definition,
    // and fading it out with the water it breaks on would delete it.
    let edge = smoothstep(0.0, SHORE_FADE, depth);
    let alpha = clamp(mix(1.0, mix(0.38, 0.94, opacity), seen) * edge + foam * 0.5, 0.0, 1.0);

    let dist = 1.0 / in.pos.w;
    let f = 1.0 - exp(-pow(max(dist * fog.a * 0.55, 1e-8), 2.0));
    // Same haze the terrain and the dome use — see terrain.wgsl.
    let haze = sample_skyview(skyview, -view, normalize(sun.xyz)) * SKY_EXPOSURE;
    let encode = textureLoad(env, vec2<i32>(7, 0), 0).r;
    return vec4<f32>(
        present(mix(surface, haze, f), encode),
        clamp(alpha, 0.0, 1.0),
    );
}
