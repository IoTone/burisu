// The lattice hash, shared by every terrain kernel. Prepended to the noise
// and erosion shader sources at module-creation time (see noise.rs) so there
// is exactly one copy of it, matching burysu-core/src/terrain.rs::lattice
// op-for-op — integer mixing only, so CPU and GPU agree bit for bit.
//
// NB: WGSL requires parentheses when mixing '*' with '^'. naga (native)
// accepts the unparenthesized form but Dawn (every browser) rejects it —
// keep this strict-parseable.
fn lattice(x: i32, y: i32, seed: u32) -> f32 {
  var h: u32 = (bitcast<u32>(x) * 0x8da6b343u)
             ^ (bitcast<u32>(y) * 0xd8163841u)
             ^ (seed * 0xcb1ab31fu);
  h ^= h >> 13u;
  h *= 0x7feb352du;
  h ^= h >> 15u;
  h *= 0x846ca68bu;
  h ^= h >> 16u;
  // Reciprocal multiply, not division: 2^-24 is exactly representable, and
  // WGSL only guarantees division to 2.5 ULP. See the Rust twin.
  return f32(h & 0x00ffffffu) * (1.0 / 16777216.0);
}
