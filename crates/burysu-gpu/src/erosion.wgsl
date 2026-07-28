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

// One altitude band. Padded to 48 bytes — twelve scalars — so the array
// stride below is a multiple of 16 whichever alignment rule the driver
// applies. WGSL and `#[repr(C)]` agree on a stride of 48 for an all-scalar
// struct of this size, and this is not the place to find out that V3D does
// not (pi5-findings.md).
struct Zone {
  octaves: u32,      // derived from this band's scale, not dialled
  stencil: u32,      // gradient half-stencil, in texels; likewise derived
  on: u32,
  _pad0: u32,
  strength: f32,
  scale: f32,
  detail: f32,
  gully_weight: f32,
  rounding: f32,
  slope_onset: f32,
  flat_guard: f32,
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
  // Where the bands meet, in normalized input height, and the half-width of
  // the crossfade at both lines. Mirrors burysu-core/src/erosion.rs.
  treeline: f32,
  snowline: f32,
  blend: f32,
  altitude_bias: f32,
  // Bedded-rock shaping, applied to the input before anything else — see
  // burysu-core/src/strata.rs, which this mirrors.
  strata_amount: f32,
  strata_steps: f32,
  strata_tilt: f32,
  _pad: f32,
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
// Promoted out of the UI — see the Rust reference for the measurements.
const STRATA_RISER: f32 = 0.34;
const LACUNARITY: f32 = 2.0;
const GAIN: f32 = 0.62;
const ASSUMED_SLOPE: f32 = 1.5;
const EPS: f32 = 1e-6;
const TAU: f32 = 6.2831853;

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

/// Height offset (x) and ridge map (y) for one band at one point. `height` is
/// the input normalized to [0,1] and `grad` its gradient at *this band's*
/// gully scale.
fn erosion_at(Z: Zone, uv: vec2f, height: f32, grad: vec2f) -> vec2f {
  let altitude = clamp(height * 2.0 - 1.0, -1.0, 1.0);

  // Where the carving concentrates: 1 at mid-altitude for any bias, swinging
  // to 0 and 2 at the ends. Shared across the bands — see the Rust reference.
  let bias = max(1.0 + F.altitude_bias * altitude, 0.0);

  var strength = Z.strength * Z.scale * bias;
  var freq = 1.0 / (Z.scale * CELL_PITCH);
  var fade = altitude;
  var carved = 0.0;
  var rounding_scale = 1.0;

  let slope = max(length(grad), EPS);
  // The foot of the ramp — see the Rust reference.
  let open = max(slope - Z.flat_guard, 0.0);
  let input_rounding = Z.rounding * INPUT_ROUNDING * Z.slope_onset;
  var mask = ease_out(round_toe(open * Z.slope_onset, input_rounding));

  // The ridge map runs the same recursion without the rounding or the gully
  // weighting, and starts at zero rather than at the altitude — see the Rust
  // reference for why.
  var ridge_mask = ease_out(open * Z.slope_onset * RIDGE_INPUT_ONSET);
  var ridge = 0.0;

  let assumed = ASSUMED_SLOPE * Z.strength * TAU;
  var flow = grad / slope * assumed;

  for (var octave = 0u; octave < Z.octaves; octave++) {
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

    let octave_rounding = Z.rounding * rounding_scale * OCTAVE_ONSET;
    let opens = ease_out(round_toe(steepness * OCTAVE_ONSET, octave_rounding));
    mask = pow_inv(mask, Z.detail) * opens;

    ridge = mix(ridge, w.x, ridge_mask);
    ridge_mask *= ease_out(steepness * RIDGE_OCTAVE_ONSET);

    strength *= GAIN;
    freq *= LACUNARITY;
    rounding_scale *= LACUNARITY;
  }

  return vec2f(carved, ridge * (1.0 - ridge_mask));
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

  // Each band's offset, weighted by its share of this altitude. Height is an
  // offset, so the bands simply add: a band that is off contributes nothing
  // and its ground keeps the shape it came in with, faded by the same ramp.
  //
  // Zero strength stays a real off switch, ridges included — leaving the ridge
  // map populated would keep the material painting alluvium down gullies that
  // are not there. The weight test skips against exactly zero because
  // `smoothstep` saturates exactly; see the Rust reference.
  let w = zone_weights(h);
  var e = vec2f(0.0);
  for (var b = 0u; b < 3u; b++) {
    let Z = F.zones[b];
    if (Z.on == 0u || w[b] <= 0.0 || Z.strength <= 0.0) { continue; }
    e += erosion_at(Z, uv, h, grad_at(x, y, i32(Z.stencil), inv_range)) * w[b];
  }

  let i = gid.y * F.size + gid.x;
  f_dst[i] = h + e.x;
  f_ridge[i] = e.y;
}
