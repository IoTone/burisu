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

// ---- lattice hash, identical to terrain.rs::lattice ----
// NB: WGSL requires parentheses when mixing '*' with '^'. naga (native)
// accepts the unparenthesized form but Dawn (every browser) rejects it —
// keep this file strict-parseable.
fn lattice(x: i32, y: i32, seed: u32) -> f32 {
  var h: u32 = (bitcast<u32>(x) * 0x8da6b343u)
             ^ (bitcast<u32>(y) * 0xd8163841u)
             ^ (seed * 0xcb1ab31fu);
  h ^= h >> 13u;
  h *= 0x7feb352du;
  h ^= h >> 15u;
  h *= 0x846ca68bu;
  h ^= h >> 16u;
  return f32(h & 0x00ffffffu) / f32(0x01000000u);
}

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

@compute @workgroup_size(16, 16)
fn noise_main(@builtin(global_invocation_id) gid: vec3u) {
  if (gid.x >= P.size || gid.y >= P.size) { return; }
  let inv = 1.0 / f32(P.size);
  heights[gid.y * P.size + gid.x] = fbm(f32(gid.x) * inv, f32(gid.y) * inv);
}

// ---- min/max reduction (feeds the normalization uniform) ----

const WGS: u32 = 256u;
const NUM_GROUPS: u32 = 64u;
var<workgroup> sh: array<vec2f, WGS>;

@compute @workgroup_size(256)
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
