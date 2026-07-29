// The erosion filter, mirroring burysu-core/src/erosion.rs op-for-op — that
// file is the reference and carries the explanation and the attribution; this
// one carries only what is different about running on the GPU. Compared
// against the reference in tests/erosion.rs.
//
// Technique: Rune Skovbo Johansen, "Fast and Gorgeous Erosion Filter" (2026),
// after Clay John and Felix Westin. Implemented from the published
// description, not from anyone's source.
// https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html
//
// `lattice` comes from lattice.wgsl, prepended by noise.rs.
//
// LAYOUT RULES (V3D / Pi 5): parameters arrive in a storage buffer, not a
// uniform — V3D misreads uniform-struct members past the first 16-byte slot
// in compute stages (pi5-findings.md, diag t25).

// One altitude band. Eight scalars, so the array stride below is a multiple
// of 16 whichever alignment rule the driver applies — this is not the place
// to find out that V3D disagrees (pi5-findings.md).
struct Zone {
  on: u32,
  strength: f32,
  gully_weight: f32,
  slope_onset: f32,
  flat_guard: f32,
  sediment: f32,
  // Plain scalars, never a vec: a `vec2f` here would give the struct 8-byte
  // alignment and push the array's offset somewhere `#[repr(C)]` does not
  // put it. Two f32 of slack instead, so the stride is 32 and 16-aligned
  // under every rule either side applies.
  _pad0: f32,
  _pad1: f32,
};

struct FilterParams {
  size: u32,
  seed: u32,
  // The reduced (min, max) of `f_src`, copied in from the reduction buffer
  // on the GPU. It rides in the params struct rather than its own binding:
  // compat mode allows only four storage buffers per compute stage
  // (pi5-findings.md), and we need src, dst, ridge, and this. Two scalars
  // rather than a vec2f, so there is no 8-byte alignment rule for the host
  // struct to disagree with.
  range_lo: f32,
  range_hi: f32,
  // Derived from `scale` on the host, not dialled — see
  // `erosion::effective_octaves` and `erosion::stencil_radius`. Shared by the
  // whole map because the scale is: interpolating it would step them.
  octaves: u32,
  stencil: u32,
  scale: f32,
  // Shared with the scale, and measured into that group — see the Rust
  // reference. All three describe what the gullies look like; the band
  // settings describe where and how much.
  detail: f32,
  rounding: f32,
  // Where the bands meet, in normalized input height, and the half-width of
  // the crossfade at both lines. Mirrors burysu-core/src/erosion.rs.
  treeline: f32,
  snowline: f32,
  blend: f32,
  // Bedded-rock shaping, applied to the input before anything else — see
  // burysu-core/src/strata.rs, which this mirrors.
  strata_amount: f32,
  strata_steps: f32,
  strata_tilt: f32,
  // Normalized height of the water, or −1 for a dry scene. Sixteen scalars, so
  // `zones` still starts on a 16-byte boundary — this took the pad's slot
  // rather than adding one.
  water_level: f32,
  // Shore width, as a multiple of BEACH_ABOVE — see the Rust reference's `Sea`.
  shore: f32,
  _pad0: f32,
  _pad1: f32,
  _pad2: f32,
  // Twenty scalars above, so `zones` starts at a 16-byte boundary. Plain
  // scalars only, here and in `Zone`: a `vec2f` or `vec3f` padding member
  // imposes an alignment `#[repr(C)]` does not, and the dispatch refuses the
  // buffer with a size that is four bytes short.
  zones: array<Zone, 3>,
};

@group(0) @binding(0) var<storage, read> F: FilterParams;
@group(0) @binding(1) var<storage, read> f_src: array<f32>;
@group(0) @binding(2) var<storage, read_write> f_dst: array<f32>;
// Ridge map: -1 in creases, +1 on ridges. Read by the terrain material to
// place sediment along the gully floors.
@group(0) @binding(3) var<storage, read_write> f_ridge: array<f32>;

// Fixed shaping constants — see the Rust reference for what each one buys.
const CELL_PITCH: f32 = 0.7;
const CELL_REACH: f32 = 1.5;
const CELL_FALLOFF: f32 = 2.0;
const NORMALIZE_ABOVE: f32 = 0.5;
const PIVOT_PHASE: f32 = 0.25;
const OCTAVE_ONSET: f32 = 1.25;
const INPUT_ROUNDING: f32 = 0.1;
const RIDGE_INPUT_ONSET: f32 = 2.24;
const RIDGE_OCTAVE_ONSET: f32 = 1.5;
// Half-width of the flat guard's rounded corner, as a fraction of the guard.
const FLAT_GUARD_SOFT: f32 = 0.5;
// Carving strength below which the ridge map fades out.
const RIDGE_ONSET: f32 = 0.05;
// Hand-maintained against terrain.wgsl's own beach band.
const BEACH_ABOVE: f32 = 0.030;

// Altitude as the material means it — height above the waterline. Mirrors
// `land_altitude` in the Rust reference, which carries the reasoning. Dry
// scenes take the identity, so they are bit-identical to before.
fn land_altitude(h: f32) -> f32 {
  if (F.water_level < 0.0) { return h; }
  return clamp((h - F.water_level) / max(1.0 - F.water_level, EPS), 0.0, 1.0);
}

// How much of this texel is not strand. Mirrors `off_the_beach` in the Rust
// reference: nothing erodes a beach, and the ridge map it would otherwise leave
// there gets painted as alluvium on ground with no gullies in it.
fn off_the_beach(h: f32, slope: f32) -> f32 {
  if (F.water_level < 0.0 || F.shore <= 0.0) { return 1.0; }
  let gentle = 1.0 - smoothstep(0.14, 0.34, slope);
  let shelf = BEACH_ABOVE * F.shore * (0.35 + 1.35 * gentle);
  let sand = (1.0 - smoothstep(0.0, max(shelf, 1e-5), h - F.water_level)) * gentle;
  return 1.0 - clamp(sand, 0.0, 1.0);
}
// Promoted out of the UI — see the Rust reference for the measurements.
const STRATA_RISER: f32 = 0.34;
const LACUNARITY: f32 = 2.0;
const GAIN: f32 = 0.62;
const ASSUMED_SLOPE: f32 = 1.5;
const EPS: f32 = 1e-6;
const TAU: f32 = 6.2831853;

// `x` floored at zero with a corner of half-width `k` rounded onto it. Mirrors
// `soft_floor` in the Rust reference, which carries the reasoning. `k <= 0`
// takes the same early return on both sides, so a guard of zero is bit-exact
// against the `max` this replaced.
fn soft_floor(x: f32, k: f32) -> f32 {
  if (k <= 0.0) { return max(x, 0.0); }
  let h = clamp(0.5 + 0.5 * x / k, 0.0, 1.0);
  return x * h + k * h * (1.0 - h);
}

fn ease_out(t: f32) -> f32 {
  let v = 1.0 - clamp(t, 0.0, 1.0);
  return 1.0 - v * v;
}

fn round_toe(t: f32, width: f32) -> f32 {
  if (width <= 0.0 || t >= width) {
    return t - 0.5 * width;
  }
  return 0.5 * t * t / width;
}

fn pow_inv(t: f32, power: f32) -> f32 {
  // `max` because pow lowers to exp2(y*log2(x)) and log2(0) is -inf, which
  // the Finite Math Assumption makes indeterminate rather than zero.
  return 1.0 - pow(max(1.0 - clamp(t, 0.0, 1.0), 1e-8), power);
}

// Sedimentary bedding: flat treads, short risers, dipping across the map.
// Mirrors burysu_core::strata::stratify — that file carries the reasoning.
fn stratify(height: f32, uv: vec2f) -> f32 {
  if (F.strata_amount <= 0.0) {
    return height;
  }
  let d = F.strata_tilt * 0.5 * ((uv.x - 0.5) + (uv.y - 0.5));
  let v = (height + d) * F.strata_steps;
  let band = floor(v);
  let f = v - band;
  // Ascending edges only; a descending smoothstep is undefined in the
  // lowered intrinsic (docs/WEBGPU-PLATFORM-NOTES.md).
  let t = clamp((f - (1.0 - STRATA_RISER)) / STRATA_RISER, 0.0, 1.0);
  let riser = t * t * (3.0 - 2.0 * t);
  let terraced = (band + riser) / F.strata_steps - d;
  return height + (terraced - height) * F.strata_amount;
}

fn jitter2(x: i32, y: i32, seed: u32) -> vec2f {
  return vec2f(lattice(x, y, seed) - 0.5, lattice(x, y, seed ^ 0x68bc21ebu) - 0.5);
}

// Directional stripe noise. Returns (cosine, sine, across.x, across.y).
fn stripes(p: vec2f, dir: vec2f, seed: u32) -> vec4f {
  let across = vec2f(-dir.y, dir.x) * (CELL_PITCH * TAU);
  let pivot_phase = PIVOT_PHASE * TAU;
  let floor_bias = exp(-CELL_FALLOFF * CELL_REACH * CELL_REACH);

  let cell = floor(p);
  let frac = p - cell;

  var sum = vec2f(0.0);
  var weight_sum = 0.0;
  for (var j = -1; j <= 2; j++) {
    for (var i = -1; i <= 2; i++) {
      let jitter = jitter2(i32(cell.x) + i, i32(cell.y) + j, seed);
      let to_p = frac - vec2f(f32(i), f32(j)) - jitter;
      let weight = exp(-CELL_FALLOFF * dot(to_p, to_p)) - floor_bias;
      if (weight > 0.0) {
        weight_sum += weight;
        let phase = dot(to_p, across) + pivot_phase;
        sum += vec2f(cos(phase), sin(phase)) * weight;
      }
    }
  }

  let interpolated = sum / max(weight_sum, EPS);
  let len = max(length(interpolated), 1.0 - NORMALIZE_ABOVE);
  return vec4f(interpolated / len, across);
}

/// Height offset (x) and ridge map (y) at one point, for an already-blended
/// shape. `height` is the input normalized to [0,1] and `grad` its gradient at
/// the gully scale.
fn erosion_at(Z: Zone, uv: vec2f, height: f32, grad: vec2f) -> vec2f {
  let altitude = clamp(height * 2.0 - 1.0, -1.0, 1.0);

  var strength = Z.strength * F.scale;
  var freq = 1.0 / (F.scale * CELL_PITCH);
  var fade = altitude;
  var carved = 0.0;
  var rounding_scale = 1.0;

  let slope = max(length(grad), EPS);
  // The foot of the ramp — see the Rust reference.
  // Rounded, not clipped — see `soft_floor` in the Rust reference for why a
  // plain `max` puts a crease along every protected region's edge.
  let open = soft_floor(slope - Z.flat_guard, Z.flat_guard * FLAT_GUARD_SOFT);
  let input_rounding = F.rounding * INPUT_ROUNDING * Z.slope_onset;
  var mask = ease_out(round_toe(open * Z.slope_onset, input_rounding));

  // The ridge map runs the same recursion without the rounding or the gully
  // weighting, and starts at zero rather than at the altitude — see the Rust
  // reference for why.
  var ridge_mask = ease_out(open * Z.slope_onset * RIDGE_INPUT_ONSET);
  var ridge = 0.0;

  let assumed = ASSUMED_SLOPE * Z.strength * TAU;
  var flow = grad / slope * assumed;

  for (var octave = 0u; octave < F.octaves; octave++) {
    var dir = vec2f(0.0, 1.0);
    let flow_len = length(flow);
    if (flow_len >= EPS) {
      dir = flow / flow_len;
    }
    let w = stripes(uv * freq, dir, F.seed ^ (octave * 0x9e3779b9u));

    let across = w.zw * -freq;
    let steepness = abs(w.y);

    let step = select(-1.0, 1.0, w.y >= 0.0) * strength * Z.gully_weight;
    flow += across * step;

    let faded = mix(fade, w.x * Z.gully_weight, mask);
    carved += faded * strength;
    fade = faded;

    let octave_rounding = F.rounding * rounding_scale * OCTAVE_ONSET;
    let opens = ease_out(round_toe(steepness * OCTAVE_ONSET, octave_rounding));
    mask = pow_inv(mask, F.detail) * opens;

    ridge = mix(ridge, w.x, ridge_mask);
    ridge_mask *= ease_out(steepness * RIDGE_OCTAVE_ONSET);

    strength *= GAIN;
    freq *= LACUNARITY;
    rounding_scale *= LACUNARITY;
  }

  // Sediment opacity is folded into the ridge map — see the Rust reference.
  // `ridge_gate` in the Rust reference, which carries the reasoning: the ridge
  // map is otherwise independent of strength, so without this it steps from
  // full to nothing the instant a region's carving reaches zero — and because
  // the regions crossfade by altitude, that step is a contour line.
  let gate = smoothstep(0.0, RIDGE_ONSET, Z.strength);
  return vec2f(carved, ridge * (1.0 - ridge_mask) * Z.sediment * gate);
}

fn f_at(x: i32, y: i32) -> f32 {
  let n = i32(F.size);
  return f_src[u32(clamp(y, 0, n - 1)) * F.size + u32(clamp(x, 0, n - 1))];
}

// The input, normalized and bedded. Every read of the height field goes
// through here — including the gradient stencil, so the erosion filter steers
// off the *terraced* surface and gullies cut down through the benches instead
// of being laid over them.
fn h_at(x: i32, y: i32, inv_range: f32) -> f32 {
  // Clamp the *coordinate*, not just the index. The bedding plane dips across
  // the map, so evaluating it at a coordinate off the edge gives a different
  // bed than the texel actually being read — a stencil that reaches past the
  // border would take a clamped height and an unclamped bed, and the two
  // disagree by up to a whole band all the way round the map.
  let n = i32(F.size);
  let cx = clamp(x, 0, n - 1);
  let cy = clamp(y, 0, n - 1);
  let h = (f_at(cx, cy) - F.range_lo) * inv_range;
  return stratify(h, vec2f(f32(cx), f32(cy)) / f32(F.size));
}

// Central-difference gradient over a stencil `r` texels wide. A function
// rather than inline because each band reads the slope at its own scale.
// Divisors follow the span actually sampled, so clamped edges stay unbiased.
fn grad_at(x: i32, y: i32, r: i32, inv_range: f32) -> vec2f {
  let n = i32(F.size);
  let span_x = f32(max(min(x + r, n - 1) - max(x - r, 0), 1));
  let span_y = f32(max(min(y + r, n - 1) - max(y - r, 0), 1));
  let scale = f32(F.size);
  return vec2f(
    (h_at(x + r, y, inv_range) - h_at(x - r, y, inv_range)) / span_x * scale,
    (h_at(x, y + r, inv_range) - h_at(x, y - r, inv_range)) / span_y * scale,
  );
}

// The three band weights at a normalized altitude — lowland, montane, alpine.
// Differences of one monotone ramp, so they sum to exactly one with no clamp
// and no divide; see `zone_weights` in the Rust reference for why that has to
// be exact.
fn zone_weights(height: f32) -> vec3f {
  let lo = F.treeline - F.blend;
  let hi = F.treeline + F.blend;
  // Ascending edges only (docs/WEBGPU-PLATFORM-NOTES.md).
  let tree = smoothstep(lo, hi, height);
  let snow = smoothstep(F.snowline - F.blend, F.snowline + F.blend, height);
  return vec3f(1.0 - tree, tree - snow, snow);
}

// The shape to carve this texel with: the three bands interpolated at this
// altitude, or `on == 0` where no band is live. Mirrors `banded` in the Rust
// reference, which carries the reasoning for the live/character split.
fn blended(height: f32) -> Zone {
  let w = zone_weights(height);
  var out = Zone(0u, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
  var live = 0.0;
  for (var b = 0u; b < 3u; b++) {
    let z = F.zones[b];
    // Zero, not an epsilon: `smoothstep` saturates exactly, so outside the
    // crossfade a band's weight is 0.0 and this skips it.
    if (z.on == 0u || w[b] <= 0.0) { continue; }
    let k = w[b];
    out.strength += z.strength * k;
    out.gully_weight += z.gully_weight * k;
    out.slope_onset += z.slope_onset * k;
    out.flat_guard += z.flat_guard * k;
    out.sediment += z.sediment * k;
    live += k;
  }
  if (live <= 0.0) { return out; }
  // The character is the average of the *live* bands, so switching one off
  // does not drag the others' numbers toward zero and change what their
  // gullies look like. The strength is deliberately left un-normalised — it
  // is the amount, and it has to fade out across the crossfade rather than
  // end on a contour.
  let inv = 1.0 / live;
  out.gully_weight *= inv;
  out.slope_onset *= inv;
  out.flat_guard *= inv;
  out.sediment *= inv;
  out.on = 1u;
  return out;
}

@compute @workgroup_size(8, 8)
fn erosion_main(@builtin(global_invocation_id) gid: vec3u) {
  if (gid.x >= F.size || gid.y >= F.size) { return; }
  let x = i32(gid.x);
  let y = i32(gid.y);

  // Normalize against the reduced range: the fade target is altitude-based,
  // so the filter has to know where the peaks and valleys are.
  let inv_range = 1.0 / max(F.range_hi - F.range_lo, EPS);
  let h = h_at(x, y, inv_range);
  let uv = vec2f(f32(gid.x), f32(gid.y)) / f32(F.size);

  // One evaluation, of a shape interpolated across the bands — so there is
  // one gully system on the map and the bands change its character rather
  // than its existence. Zero strength stays a real off switch, ridges
  // included: leaving the ridge map populated would keep the material
  // painting alluvium down gullies that are not there.
  let grad = grad_at(x, y, i32(F.stencil), inv_range);
  let keep = off_the_beach(h, length(grad));
  let Z = blended(land_altitude(h));
  var e = vec2f(0.0);
  if (Z.on != 0u && Z.strength > 0.0) {
    e = erosion_at(Z, uv, h, grad) * keep;
  }

  let i = gid.y * F.size + gid.x;
  // Back into the units this arrived in — mirrors the Rust reference, which
  // carries the reasoning: a later reduction re-deriving the range is what let
  // an edit to one altitude region rescale the whole map.
  f_dst[i] = F.range_lo + (h + e.x) / inv_range;
  f_ridge[i] = e.y;
}
