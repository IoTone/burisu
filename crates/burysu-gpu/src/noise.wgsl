// GPU noise kernels. These mirror burysu-core/src/terrain.rs op-for-op —
// the CPU implementation is the reference; tests compare the two within
// float tolerance (FSD §7). Compat-mode clean: ≤256 invocations/workgroup,
// storage buffers only in compute stages.

struct NoiseParams {
  seed: u32,
  octaves: u32,
  size: u32,
  kind: u32,        // 0 = fbm, 1 = ridged, 2 = billow
  frequency: f32,
  lacunarity: f32,
  gain: f32,
  // Large-scale structure — mirrors burysu_core::landform, which carries the
  // reasoning. 0 = plain, 1 = island, 2 = coast, 3 = rift, 4 = dome,
  // 5 = crater.
  shape: u32,
  land_amount: f32,
  land_radius: f32,
  land_warp: f32,
  _pad: f32,
};

// Storage, not uniform: V3D (Pi 5) GLES misreads uniform-struct members past
// the first 16-byte slot in compute stages — the f32 half of this struct came
// back as bit-cast garbage (pi5-findings.md, diag t25). Storage reads are
// correct on every backend we target.
@group(0) @binding(0) var<storage, read> P: NoiseParams;
@group(0) @binding(1) var<storage, read_write> heights: array<f32>;
// [i] = (min, max) per workgroup after reduce_pass1; [0] = global after pass2.
@group(0) @binding(2) var<storage, read_write> minmax: array<vec2f>;

// `lattice` comes from lattice.wgsl, prepended by noise.rs.

fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
  let xi = i32(floor(x));
  let yi = i32(floor(y));
  let xf = x - f32(xi);
  let yf = y - f32(yi);

  let u = xf * xf * (3.0 - 2.0 * xf);
  let v = yf * yf * (3.0 - 2.0 * yf);

  let a = lattice(xi, yi, seed);
  let b = lattice(xi + 1, yi, seed);
  let c = lattice(xi, yi + 1, seed);
  let d = lattice(xi + 1, yi + 1, seed);

  let ab = a + u * (b - a);
  let cd = c + u * (d - c);
  return ab + v * (cd - ab);
}

fn fbm(x: f32, y: f32) -> f32 {
  var freq = P.frequency;
  var amp = 1.0;
  var sum = 0.0;
  for (var octave = 0u; octave < P.octaves; octave++) {
    var n = value_noise(x * freq, y * freq, P.seed + octave);
    if (P.kind == 1u) {
      let r = 1.0 - abs(2.0 * n - 1.0);
      n = r * r;
    } else if (P.kind == 2u) {
      n = abs(2.0 * n - 1.0);
    }
    sum += n * amp;
    freq *= P.lacunarity;
    amp *= P.gain;
  }
  return sum;
}

// ---- large-scale structure (burysu-core/src/landform.rs) ----

const WARP_FREQ: f32 = 2.3;
const WARP_REACH: f32 = 0.18;
const RELIEF: f32 = 1.6;
const SHORE: f32 = 0.42;
const SEABED: f32 = 0.34;
// How much of the land's texture survives out at sea.
const SEA_DETAIL: f32 = 0.25;

// Sink the ground toward the sea without flattening it. Mirrors
// `landform::sink` in the Rust reference, which carries the reasoning: a mask
// multiplied into the height is a gain control on the whole octave stack, and
// a mask spends most of its area inside its own transition.
fn sink(h: f32, mask: f32, drop: f32) -> f32 {
  let relief = SEA_DETAIL + (1.0 - SEA_DETAIL) * sqrt(max(mask, 0.0));
  return h * relief - (1.0 - mask) * drop;
}
const KEEP: f32 = 0.46;
const BORDER: f32 = 0.46;
const CORNER: f32 = 0.55;

// Ascending edges only; a descending `smoothstep` is undefined in the lowered
// HLSL/GLSL intrinsic (docs/WEBGPU-PLATFORM-NOTES.md).
fn sstep(e0: f32, e1: f32, x: f32) -> f32 {
  let t = clamp((x - e0) / max(e1 - e0, 1e-6), 0.0, 1.0);
  return t * t * (3.0 - 2.0 * t);
}

// Distance past the keep-out region: a box distance leaned toward a circle, so
// the corners lose more land than the edge midpoints and no isoline has a
// straight side. The two terms agree on the axes. See the Rust reference.
fn edge_distance(px: f32, py: f32) -> f32 {
  let qx = max(abs(px) - KEEP, 0.0);
  let qy = max(abs(py) - KEEP, 0.0);
  let boxed = sqrt(qx * qx + qy * qy);
  let round = max(sqrt(px * px + py * py) - KEEP, 0.0);
  return boxed * (1.0 - CORNER) + round * CORNER;
}

fn warp_pos(x: f32, y: f32) -> vec2f {
  if (P.land_warp <= 0.0) {
    return vec2f(x, y);
  }
  // Decorrelated seeds and offsets: one field driving both axes shears the
  // terrain along a diagonal instead of bending it.
  let wx = value_noise(x * WARP_FREQ + 11.3, y * WARP_FREQ + 5.1, P.seed ^ 0x9e3779b9u);
  let wy = value_noise(x * WARP_FREQ + 3.7, y * WARP_FREQ + 19.3, P.seed ^ 0x85ebca6bu);
  let reach = P.land_warp * WARP_REACH;
  return vec2f(x + (wx - 0.5) * reach, y + (wy - 0.5) * reach);
}

fn wobble(x: f32, y: f32) -> f32 {
  return value_noise(x * 1.7 + 7.1, y * 1.7 + 2.9, P.seed ^ 0xc2b2ae35u);
}

// The land/sea field. See burysu_core::terrain::continent.
fn continent(x: f32, y: f32) -> f32 {
  let a = value_noise(x * 1.55 + 31.7, y * 1.55 + 12.3, P.seed ^ 0x2545f491u);
  let b = value_noise(x * 3.30 + 5.9, y * 3.30 + 27.1, P.seed ^ 0x7feef5c3u);
  return a * 0.68 + b * 0.32;
}

fn shape_height(h: f32, x: f32, y: f32) -> f32 {
  if (P.shape == 0u || P.land_amount <= 0.0) {
    return h;
  }
  let px = x * 2.0 - 1.0;
  let py = y * 2.0 - 1.0;
  let wob = (wobble(x, y) - 0.5) * 2.0;
  let cont = continent(x, y);

  if (P.shape == 1u) {
    // The border keeps land off the map's edge and, harder, off its corners;
    // the coastline itself comes from thresholding the continent field,
    // because a radius can only ever draw a disc. See the Rust reference.
    let border = 1.0 - sstep(0.0, BORDER, edge_distance(px, py));
    let t = 0.66 - P.land_radius * 0.22;
    let d = cont * border - t;
    let mask = sstep(0.0, 0.07, d);
    let bed = (1.0 - sstep(-0.34, 0.0, d)) * SEABED * RELIEF;
    let shaped = sink(h, mask, KEEP * RELIEF) - bed;
    return h * (1.0 - P.land_amount) + shaped * P.land_amount;
  }
  if (P.shape == 2u) {
    let d = px * 0.83 + py * 0.56 + (cont - 0.5) * 1.5 + wob * 0.15
      - (P.land_radius - 0.7) * 2.0;
    let mask = sstep(-SHORE, SHORE, d);
    let bed = (1.0 - sstep(-SHORE * 2.4, -SHORE * 0.2, d)) * SEABED * RELIEF;
    let shaped = sink(h, mask, KEEP * RELIEF) - bed;
    return h * (1.0 - P.land_amount) + shaped * P.land_amount;
  }
  if (P.shape == 3u) {
    let d = abs(px * -0.56 + py * 0.83 + wob * 0.35);
    let trough = 1.0 - sstep(0.0, P.land_radius, d);
    return h - trough * P.land_amount * RELIEF * 0.55;
  }
  if (P.shape == 4u) {
    let r = (sqrt(px * px + py * py) + wob * 0.12) / P.land_radius;
    let rise = 1.0 - sstep(0.0, 1.0, r);
    return h + rise * rise * P.land_amount * RELIEF * 0.9;
  }
  // Crater: the rim is a bump in *r*, so it is a ring rather than a peak.
  let r = (sqrt(px * px + py * py) + wob * 0.10) / P.land_radius;
  let rim = exp(-((r - 1.0) * (r - 1.0)) * 9.0);
  let floor_mask = 1.0 - sstep(0.72, 1.0, r);
  return h + (rim * 1.15 - floor_mask * 0.95) * P.land_amount * RELIEF * 0.7;
}

@compute @workgroup_size(8, 8)
fn noise_main(@builtin(global_invocation_id) gid: vec3u) {
  if (gid.x >= P.size || gid.y >= P.size) { return; }
  let inv = 1.0 / f32(P.size);
  let u = f32(gid.x) * inv;
  let v = f32(gid.y) * inv;
  // Warp first — the fractal is evaluated somewhere else — then impose the
  // structure at the position the sample really is, so an island's shore stays
  // on the map rather than following the warp off the edge.
  let w = warp_pos(u, v);
  heights[gid.y * P.size + gid.x] = shape_height(fbm(w.x, w.y), u, v);
}

// ---- min/max reduction (feeds the normalization uniform) ----

const WGS: u32 = 128u;
const NUM_GROUPS: u32 = 64u;
var<workgroup> sh: array<vec2f, WGS>;

@compute @workgroup_size(128)
fn reduce_pass1(@builtin(local_invocation_index) li: u32,
                @builtin(workgroup_id) wg: vec3u) {
  let count = P.size * P.size;
  var mn = 3.4e38;
  var mx = -3.4e38;
  var i = wg.x * WGS + li;
  while (i < count) {
    let h = heights[i];
    mn = min(mn, h);
    mx = max(mx, h);
    i += WGS * NUM_GROUPS;
  }
  sh[li] = vec2f(mn, mx);
  workgroupBarrier();
  var stride = WGS / 2u;
  while (stride > 0u) {
    if (li < stride) {
      sh[li] = vec2f(min(sh[li].x, sh[li + stride].x), max(sh[li].y, sh[li + stride].y));
    }
    workgroupBarrier();
    stride /= 2u;
  }
  if (li == 0u) { minmax[wg.x] = sh[0]; }
}

@compute @workgroup_size(64)
fn reduce_pass2(@builtin(local_invocation_index) li: u32) {
  sh[li] = minmax[li];
  workgroupBarrier();
  var stride = NUM_GROUPS / 2u;
  while (stride > 0u) {
    if (li < stride) {
      sh[li] = vec2f(min(sh[li].x, sh[li + stride].x), max(sh[li].y, sh[li + stride].y));
    }
    workgroupBarrier();
    stride /= 2u;
  }
  if (li == 0u) { minmax[0] = sh[0]; }
}

// ---- erosion (M3) — mirrors terrain.rs::erode_reference op-for-op ----
// mode 0 = thermal (talus-gated linear), 1 = simplified hydraulic
// (superlinear downhill transport). Ping-pong: read `heights`, write
// `erode_dst`; the host swaps roles between passes.

struct ErodeParams {
  size: u32,
  mode: u32,
  _a: u32,
  _b: u32,
  talus: f32,
  rate: f32,
  // Where the water sits, in normalized height units, or −1 for no water.
  // Only the beach pass reads it.
  water: f32,
  // Shore width, as a multiple of the built-in beach band. Only the beach pass
  // reads it too.
  shore: f32,
};

@group(0) @binding(3) var<storage, read> EP: ErodeParams;
@group(0) @binding(4) var<storage, read> erode_src: array<f32>;
@group(0) @binding(5) var<storage, read_write> erode_dst: array<f32>;

fn erode_at(x: i32, y: i32) -> f32 {
  let n = i32(EP.size);
  return erode_src[u32(clamp(y, 0, n - 1)) * EP.size + u32(clamp(x, 0, n - 1))];
}

fn erode_xfer(h_from: f32, h_to: f32) -> f32 {
  let d = h_from - h_to;
  if (EP.mode == 0u) {
    return max(d - EP.talus, 0.0) * EP.rate * 0.25;
  }
  return pow(max(d, 1e-8), 1.5) * EP.rate * 0.25;
}

@compute @workgroup_size(8, 8)
fn erode_main(@builtin(global_invocation_id) gid: vec3u) {
  if (gid.x >= EP.size || gid.y >= EP.size) { return; }
  let x = i32(gid.x);
  let y = i32(gid.y);
  let h = erode_at(x, y);
  var delta = 0.0;
  var offs = array(vec2<i32>(1, 0), vec2<i32>(-1, 0), vec2<i32>(0, 1), vec2<i32>(0, -1));
  for (var k = 0; k < 4; k++) {
    let hn = erode_at(x + offs[k].x, y + offs[k].y);
    delta += erode_xfer(hn, h) - erode_xfer(h, hn);
  }
  erode_dst[gid.y * EP.size + gid.x] = h + delta;
}

// ---- the beach terrace ----
//
// A beach is *flat*. Not gently sloping — flat, near enough, for the part of
// it the water actually reaches, because that part is a surface the swash has
// planed level rather than ground the sea happens to have stopped at. Every
// procedural shoreline that skips this reads the same way: the land keeps its
// hillside gradient straight into the water, the sand is a stripe painted
// across a slope, and the eye files it as a coloured contour line.
//
// So the seaward half of the beach band becomes an apron rising by a few
// centimetres over its whole width, and the inland half is the ramp that
// carries the apron back up to whatever the terrain was doing anyway.
//
// Where the ground is steep this does almost nothing, and that is the point:
// `above` crosses the whole band inside a texel or two on a cliff, so there is
// no apron to build. Beach width follows the shelf without being told to.
const BEACH_FLAT: f32 = 0.040;
// How much the apron itself rises across its width. Not zero — a dead-level
// apron ponds water and reads as a table — but a small fraction of the drop it
// replaces.
const BEACH_LIP: f32 = 0.0050;

fn terrace(h: f32, water: f32, shore: f32) -> f32 {
  let flat = BEACH_FLAT * shore;
  let above = h - water;
  if (above <= 0.0 || above >= flat * 2.0 || flat <= 0.0) {
    return h;
  }
  // The apron: measured from the waterline, so it meets the water at exactly
  // the water's own height and there is no step where the two join. The lip
  // scales with the width so a wide strand stays as gently graded as a narrow
  // one rather than becoming a table.
  let apron = water + BEACH_LIP * shore * clamp(above / flat, 0.0, 1.0);
  // …and hand back to the real terrain across the inland half.
  return mix(apron, h, sstep(flat, flat * 2.0, above));
}

@compute @workgroup_size(8, 8)
fn beach_main(@builtin(global_invocation_id) gid: vec3u) {
  if (gid.x >= EP.size || gid.y >= EP.size) { return; }
  if (EP.water < 0.0) { return; }
  let i = gid.y * EP.size + gid.x;
  let range = minmax[0];
  let span = max(range.y - range.x, 1e-6);
  // The heights buffer is in raw generator units; the water level is a
  // fraction of the range. Normalize, terrace, and put it back — so every
  // consumer downstream (the drawn surface, the water's idea of the bed, the
  // scatter, the picker) sees one shoreline rather than four.
  let unit = (heights[i] - range.x) / span;
  heights[i] = range.x + terrace(unit, EP.water, EP.shore) * span;
}

// ---- painted masks ----
//
// Two channels, both signed: height displaces, relief sharpens or softens.
// Nothing else in the renderer reads them (ADR 0003).
//
// This replaced a single-click gaussian brush that wrote the heights and then
// had the host snapshot the whole terrain into an embedded PNG. That made one
// shift-click destroy the generator, the bedding, the erosion filter, the
// simulated passes and the plants — everything the document knew about how the
// landscape was made. Strokes are re-applied from the document on every
// rebuild instead, so nothing upstream is lost and every stroke is still there
// to undo.
struct PaintParams {
  size: u32,
  _a: u32,
  _b: u32,
  _c: u32,
  // Ground: how deep a full-strength stroke digs, as a fraction of the
  // terrain's own relief. Smooth: how far toward the local average one pass
  // pulls. Both come from the host so the constants live in one place — the
  // Rust reference — rather than in two that can drift.
  amount: f32,
  _d: f32,
  _e: f32,
  _f: f32,
};

@group(0) @binding(6) var<storage, read> PP: PaintParams;
// Two channels, ground then smooth, at PAINT_RES² each. Fixed resolution:
// burysu_core::paint::PAINT_RES, asserted equal on the host.
@group(0) @binding(7) var<storage, read> paint_mask: array<f32>;

const PAINT_RES: i32 = 512;

// Bilinear, edges clamped. Mirrors `Masks::sample` in the Rust reference,
// including the texel-*centre* convention: uv 0 is the middle of the first
// texel, so a stroke drawn on the edge of the map lands on the edge of the
// map.
fn mask_at(channel: u32, uv: vec2f) -> f32 {
  let n = PAINT_RES;
  let base = i32(channel) * n * n;
  let last = f32(n - 1);
  let fx = uv.x * last;
  let fy = uv.y * last;
  let x0 = clamp(i32(floor(fx)), 0, n - 1);
  let y0 = clamp(i32(floor(fy)), 0, n - 1);
  let x1 = min(x0 + 1, n - 1);
  let y1 = min(y0 + 1, n - 1);
  let tx = clamp(fx - f32(x0), 0.0, 1.0);
  let ty = clamp(fy - f32(y0), 0.0, 1.0);
  let a = paint_mask[base + y0 * n + x0];
  let b = paint_mask[base + y0 * n + x1];
  let c = paint_mask[base + y1 * n + x0];
  let d = paint_mask[base + y1 * n + x1];
  let top = a + tx * (b - a);
  let bot = c + tx * (d - c);
  return top + ty * (bot - top);
}

// The mask's own uv: texel centres over the terrain grid, so the painting
// lands where the pointer was rather than half a texel off it.
fn paint_uv(gid: vec3u) -> vec2f {
  let inv = 1.0 / f32(max(PP.size, 2u) - 1u);
  return vec2f(f32(gid.x) * inv, f32(gid.y) * inv);
}

// Raise and carve. Scaled by the terrain's current relief rather than by an
// absolute height, for the same reason the talus threshold is a slope: the
// generator's output range depends on its octaves and its landform, so a fixed
// figure would gouge a plain and scratch a mountain range.
@compute @workgroup_size(8, 8)
fn ground_main(@builtin(global_invocation_id) gid: vec3u) {
  if (gid.x >= PP.size || gid.y >= PP.size) { return; }
  let range = minmax[0];
  let span = max(range.y - range.x, 1e-6);
  heights[gid.y * PP.size + gid.x] += mask_at(0u, paint_uv(gid)) * span * PP.amount;
}

// Soften: one 3×3 box average, mixed in by the mask. Reads the erosion
// ping-pong pair, because a neighbourhood operator cannot run in place.
@compute @workgroup_size(8, 8)
fn smooth_main(@builtin(global_invocation_id) gid: vec3u) {
  if (gid.x >= PP.size || gid.y >= PP.size) { return; }
  let i = gid.y * PP.size + gid.x;
  let h = erode_src[i];
  // Signed: positive walks the texel toward the local mean (a blur), negative
  // walks it away (an unsharp mask). One kernel, one sign — see
  // `burysu_core::paint::apply_smooth`, which this mirrors.
  let w = mask_at(1u, paint_uv(gid)) * PP.amount;
  if (w == 0.0) {
    erode_dst[i] = h;
    return;
  }
  let n = i32(PP.size);
  var sum = 0.0;
  for (var dy = -1; dy <= 1; dy++) {
    for (var dx = -1; dx <= 1; dx++) {
      let sx = u32(clamp(i32(gid.x) + dx, 0, n - 1));
      let sy = u32(clamp(i32(gid.y) + dy, 0, n - 1));
      sum += erode_src[sy * PP.size + sx];
    }
  }
  erode_dst[i] = h + (sum / 9.0 - h) * w;
}
