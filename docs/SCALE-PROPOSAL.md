# Worlds bigger than the tabletop — authoring & baking

This doc owns the **offline authoring/baking** side: what burisu needs in order
to author worlds larger than a bounded tabletop, and to publish them as an asset
pack a downstream runtime can load. A prior draft over-built a speculative
pyramid on a height-space re-tune it treated as a gate; this revision is grounded
in the code's actual state.

**burisu stays a standalone tool.** Its FSD purpose — a standalone Bryce-style
v1.0 terrain tool — is intact. The export/baking seam is **additive**: everything
below makes a *better standalone tool first* (world-space generators, biome
fields, arid landforms, 3D features), and a chunked export falls out of that.
burisu is **not** pivoted into an export factory for any particular consumer.

---

## TL;DR

burisu is **far more complete than the earlier draft assumed** (M0–M4.10 done;
see `IMPLEMENTATION.md`). The scale work, in priority order: **(1) the chunked
export pipeline — glTF-per-chunk, format locked**, **(2) large worlds** →
world-space generators + world/biome fields, **(3) the genuinely-3D features**
(caves/overhangs, which a heightfield cannot make), **(4) the arid landforms**
(mesas mostly built; canyons built; **dunes against bordering mountains** is
new), **(5) cheap cleanups**. The height-space re-tune the old Step 0 gated
everything on is **not needed** — verified below.

**Not in this plan: M5, the ray tracer.** FR-REN-2 remains an FSD v1.0 item and
is unbuilt, but it is deliberately **out of scope here** — see
[Explicitly out of scope](#explicitly-out-of-scope). The fast rasterised preview
(FR-REN-1) is what this plan builds on.

---

## Current state — grounding the plan in what is built

Read against `IMPLEMENTATION.md` (M0–M4.10 ✅, M5/M6 pending). What already
exists and the scale proposal can stand on:

- **Strata → mesas/canyons (M4.6):** bedding terraces heights into dipping rock
  beds *ahead of* the erosion filter — *"the thing fractal noise cannot make is
  not more detail, it is stratigraphy."* Muse styles `mesa`, `canyon`, `butte`,
  `plateau`, `badlands`, `gorge`, `ravine`, `tableland` already exist.
- **Erosion filter (M4.5) + simulated erosion:** Johansen's fast filter
  (directional stripe waves, gully floors, sediment deposition) plus
  non-destructive thermal/hydraulic passes. `altitude_bias` moves carving
  peak↔lowland (alpine relief ↔ badlands).
- **Landforms (M4.8):** island, coast, rift, dome, crater + domain warp.
- **Water as a surface (M4.6):** depth-graded colour, Fresnel sky reflection,
  swell-warped waves, surf line; runs past the map (lake ↔ sea).
- **GPU-driven vegetation (M4.7):** compute placement + `drawIndexedIndirect`
  per species, atomic `instanceCount`, placement reads the same heightmap the
  terrain is displaced from — the compute→indirect→vertex-pull architecture,
  already built.
- **Hillaire physical sky (M4.9):** `atmosphere.wgsl` + `sky_lut.rs`, Rayleigh/
  Mie/ozone, `Rgba16Float` transmittance (256×64) + multiscatter (32×32) +
  sky-view (192×108), manual bilinear, no samplers. **Mobile-safe by
  construction** — no `FLOAT32_FILTERABLE` dependency, so it runs on every tier.
- **Muse NL assistant + document model + UI** (M2/M4/M-AI).

---

## Critical correction: Step 0 (height-space re-tune) is NOT needed

The earlier draft gated everything on a Step 0 that re-tuned the height space.
**Both justifications are gone**, verified against the code:

1. **The stack prerequisite is dead.** `LAYERS-PROPOSAL` is not a plan to build
   — its own status line reads *"Nothing here is built, and most of it should
   not be."* Its short-answer argues *against* the reorderable operator stack,
   frames the height-space fix as a **prerequisite for that stack**, and its one
   actionable recommendation (an `Action→text` printer) **already shipped in
   M4.10** (`print.rs`). No stack → no height-space prerequisite.
2. **Export already normalizes.** `export_heightmap` (`lib.rs:1600`) reads back
   the raw buffer and runs it through `Heightmap::from_raw` (`terrain.rs:137`),
   which calls `normalize01` — the doc-comment says *"Normalized to [0,1]."* So
   the **undefined inter-stage height space never reaches export.** Published
   height is `normalized[0,1] × terrain_height_scale`
   (`= DEFAULT_TERRAIN_HEIGHT_SCALE`, `scene.rs`) — a well-defined world space.

**Conclusion:** the undefined height space is a benign wart of the fixed
inter-stage working buffer, *not* a gate. It costs nothing to leave. The
world-space-generators half of the old Step 0 is justified independently by
tiling/baking a large world (see "World / biome richness"). The re-tune itself
still isn't needed: export normalizes, and the generators work in
world-normalized space.

---

## The export seam: glTF-per-chunk (format locked)

The headline new export is **one `.glb` per chunk**, with these best practices
(from glTF 2.0 / 3D Tiles / meshoptimizer literature):

- **Compression.** Layer **`KHR_mesh_quantization`** (16-bit positions/UVs, the
  lightweight baseline — maps to wgpu `VertexFormat` like `Unorm16`/`Snorm16`/
  `Unorm10_10_10_2`) **under `EXT_meshopt_compression`** (GPU-ready, ~1 GB/s
  SIMD decode, octahedral-encoded normals). The right pair for *streaming*
  terrain: fast decode beats ratio on mobile. Reserve `KHR_draco_mesh_compression`
  (50–80% smaller, but a heavy decoder) for static, load-once assets only.
- **Materials.** **Metallic-roughness** (not specular-glossiness), with
  **`KHR_texture_basisu`** / KTX2 + Basis Universal transcoded to **ASTC/ETC2**
  — 3–5× smaller than JPG and GPU-readable without an intermediate decode, which
  is what a bandwidth-bound mobile GPU wants.
- **Chunk grid + world origin.** Each chunk's geometry lives in **local
  chunk-space** with a **node transform** giving its world origin (**floating
  origin** — critical: large world coords destroy FP precision and jitter on
  mobile). A **deterministic filename scheme** (`{level}/{x}/{y}.glb`, 3D-Tiles
  implicit-tiling style) lets a consumer prefetch by arithmetic, no manifest
  parse.
- **Navmesh + collision** ride **inside each chunk `.glb`** as **atomic** data
  (extra invisible primitives, or the `OMI_collider` extension / `extras`), so
  physics and visuals never desync on stream-in. Simplified primitives for most
  collision; trimesh only for complex features. Recast/Detour **tiled** navmesh,
  one tile per chunk, with edge-connectivity for cross-chunk pathing.
- **Pitfalls to bake out.** Stitch heightmap **edges** between chunks (shared
  sample rows); **LOD skirts** for cross-LOD gaps; **reversed-Z** depth (mobile
  z-fighting is worse than PC); 16-bit (not 8-bit) UVs for splat maps.

Export already has defined normalized heights (`normalized[0,1] ×
terrain_height_scale`); the work is the asset-pack format + chunk grid + the
3D-feature meshes.

**Defaults (overridable before the first bake):** 64×64 heightmap samples per
chunk (world size = 64 × units-per-sample, configurable); implicit
`{level}/{x}/{y}.glb` tiling, which generalises to a quadtree LOD later; navmesh
and collision atomic per chunk (`OMI_collider` for collision, navmesh as a Detour
tile in `extras`) so there are no sidecar files to desync.

---

## Genuinely-3D features — the real new authoring capability

The heightfield cannot make caves, overhangs, arches, or true karst. That is the
genuine 3D gap, and the path is **SDF authoring → offline mesh extraction**:

- Author cave/overhang/rock-shelter as SDF features over the heightfield
  (location-fields: curvature, flow-accumulation, cliff-base mark *where* they
  go — a deterministic, parity-tested extension of the existing mask discipline).
- Extract meshes offline; attach them to the heightfield chunks in the export
  pack. The SDF is an **authoring** representation only — what ships is
  triangles, so a consumer never has to raymarch.

This is the substantive new authoring work. **Gully** is the heightfield-feasible
2.5D member of the same family (high flow-accumulation + concave curvature →
sediment channel) and is largely already produced by the erosion filter's ridge
map.

---

## Arid landforms — mesas, canyons, dunes against bordering mountains

- **Mesas — mostly built; extend with caprock.** Strata (M4.6) already makes the
  flat-topped beds. The **new** piece is a **caprock hardness model**: a
  per-elevation-band hardness/erodibility map that modulates the erosion filter,
  so the resistant cap protects the flat top while softer rock below undercuts
  and collapses into steep cliffs (differential weathering). It layers onto the
  existing bedding + `altitude_bias` concentration.
- **Canyons — already built.** The erosion filter (M4.5) + the rift landform
  (M4.8) + Muse `canyon`/`gorge`/`ravine` already do fluvial incision
  (stream-power-style hydraulic erosion). Near-vertical walls are
  heightfield-feasible; **true overhang** needs the SDF path above.
- **Dunes against bordering mountains — NEW.** An **aeolian sand-transport
  operator**: a wind vector (direction + magnitude, noise-perturbed) drives sand
  across the heightfield, with **wind-shadow deposition** — where higher terrain
  stands upwind within a search radius, transport capacity drops and sand
  deposits, producing climbing dunes / sand ramps against the mountain barrier's
  leeward base. Heightfield-friendly (it adds sand on top of the base). Rendered
  with **ripple normals** blended shallow/steep by slope and aligned to wind.

These are authoring operators; the masks they produce (sand/arid/sediment/snow/…)
are published with the export so a consumer's material blender can drive off
them.

---

## World / biome richness

Continuous **moisture / temperature / flow / curvature** fields drive biome
distribution, and are what a consuming runtime's material auto-blending needs.
With large worlds in scope, this is on the plan, not deferred:

- **World-space generators** — so the same deterministic operators tile/bake a
  large world (not just a bounded tabletop). **Honest cost, verified:** the
  landform concepts in `landform.rs` (`LandShape::{Island, Coast, Rift, Dome,
  Crater}`, `shape()` at line 274) are all built on a **bounded [-1,1]² box**
  (`px = x*2-1`, the comment says *"the map is [-1,1] on both axes"*):
  `edge_distance`/corner-vs-edge, a *"rift line through the middle,"*
  radial-from-center. None of that survives tiling — these have to be
  **re-derived** for world-space (edge-based shapes rethink for a tiling world;
  center-based shapes get world-space centers), touching ~875 preset lines +
  `shape()`. This is distinct from the (dead) height-*units* re-tune: export
  normalizes the *units*; the generators' problem is bounded-box *geometry*, not
  units.
- **Climate/biome fields** — temperature (latitude + adiabatic lapse), moisture
  (wind + rain shadow), plus flow/curvature from erosion. These decide *which*
  material a region gets. `altitude_bias` + the Muse styles are the proto-biome
  seed already in the tree.

For bounded preset islands, hand-author the regions; the fields earn their keep
on a large world.

---

## Cheap cleanups (independent, zero-risk)

- **The 5× `sync_to_texture` per rebuild** ✅ **DONE** — branch
  `cleanup/sync-to-texture-collapse` (off `main`). Verified, then applied: the
  full chain `regenerate → apply_erosion_filter → erode(Thermal) →
  erode(Hydraulic) → beach` in `sync_scene` called `sync_to_texture` (2 full-map
  buffer→texture copies + a `queue.submit`) once each — up to 5 syncs/rebuild.
  Traced every bind group + WGSL kernel: nothing between the steps reads the
  render textures (`hm_texture`/`ridge_texture`/`norm_buf`); the only texture
  reader is `vegetation.place`, which runs *after* the chain. Queue submission
  order serializes the compute, so the 4 intermediate syncs are pure waste. A
  `suppress_sync` flag set around the chain + one real sync before
  `vegetation.place` collapses them. Standalone/brush use unaffected (flag is
  `false` elsewhere). **fmt + clippy `-D warnings` clean; 195 tests green with
  `BURYSU_REQUIRE_GPU=1`** (incl. `render_offscreen` chain/vegetation/beach/
  shadow coverage, `erosion` CPU↔GPU parity, `gpu_noise`).
- **Mask triple-invention** — the material `alt/slope` windows, vegetation
  `bare_flats/steep_limit`, and erosion `treeline/snowline/blend` reinvent the
  same altitude/slope `Window`. Unify into one vocabulary. Small internal
  cleanup, no user-visible effect.
- **The 4-storage-binding compat-mode ceiling** (noted in `LAYERS-PROPOSAL`)
  bounds any new GPU kernel — keep it as a hard rule.

## Workflow & test discipline

- **Branch off `main`** — `feature/erosion-filter` is 3 PR-merges stale (PRs
  #6/#18/#19 merged to `main` are absent there); new work goes off `main`, not
  that branch.
- **Preserve the green baseline** — ~196 tests pass, `cargo fmt` clean,
  `cargo clippy --workspace --all-targets -- -D warnings`. CI runs the GPU/CPU
  parity suites on **lavapipe with `BURYSU_REQUIRE_GPU=1`**, so a *skipped* GPU
  parity test is a *failure*, not a silent skip — new operators (fields, caprock,
  aeolian dunes) must ship **CPU-ref + WGSL-twin + parity cases**, like the
  existing erosion suite.

---

## Sequenced plan

| # | Work | Status | Note |
|---|---|---|---|
| 1 | **Export seam** — **glTF-per-chunk, locked**; heightfield-chunk + 3D-feature-mesh + navmesh/collision export | 🔴 | Format decided (best practices above). Not blocked by height space. |
| 2 | **5× sync cleanup** — collapse rebuild to one `sync_to_texture` | ✅ | Verified `lib.rs:1740` + ~1185–1270. Zero-risk, any time. |
| 3 | **World-space generators + world/biome fields** — moisture/temperature/flow/curvature; world tiling | 🔴 | **Real cost:** re-derive `landform.rs`'s bounded-box shapes (island/coast/rift/dome/crater) for world-space — ~875 preset lines. Drives biome distribution + material masks. |
| 4 | **3D features** — SDF authoring → offline mesh extraction (caves/overhangs/karst) | 🔴 | The real new authoring capability. Feeds Step 1's mesh export. |
| 5 | **Arid landforms** — caprock hardness (mesas); aeolian dune operator (dunes against mountains) | 🟡/🔴 | Mesas/canyons built (M4.6); caprock + dunes are the new bits. |
| 6 | **Mask unification** — one `Window` vocabulary | 🟡 | Internal cleanup; triple-invention is real but low-urgency. |

Status: ✅ done · 🟡 in place/needs-extension · 🔴 not started.

---

## Decisions (resolved this round)

**First: burisu stays a standalone tool** (its FSD purpose — a standalone
Bryce-style v1.0 terrain tool — is intact). The export seam is **additive**, not
a pivot into an export factory: the work above makes a better standalone tool
*first*. With that framing:

1. **Export format = glTF-per-chunk** (one `.glb` per chunk). Best practices
   above; no longer a blocker.
2. **Large worlds are in scope** → world-space generators + world/biome fields
   are on the plan (Step 3).
3. **The ray tracer is not in this plan** (below).

---

## Explicitly out of scope

- **M5 — the progressive GPU ray tracer (FR-REN-2).** Still an FSD v1.0 item,
  still unbuilt, and deliberately **not scheduled by this proposal.** It is
  orthogonal to everything above: nothing in the export seam, the world-space
  generators, the 3D features, or the arid operators depends on it, and it
  would be the single largest piece of new render work in the tree. The
  rasterised preview (FR-REN-1) is what this plan renders through. If the ray
  tracer is picked up later it gets its own proposal.
- **Runtime consumption of the baked packs** — streaming, collision at runtime,
  navmesh at runtime, stylisation, and anything network-facing belong to
  whatever consumes the export, not to burisu.

---

## Prior art (reference only)

- **Terrain/landforms:** Houdini `HeightField Strata`/`HeightField Erode`; World
  Machine Erosion (Rock Hardness, sediment carry); Gaea (Canyonizer/Shear,
  resolution-independent erosion data maps); the AeoLiS aeolian-transport model;
  Alan Zucconi's *Journey* sand-shader series; the stream-power law (E = KAᵐSⁿ).
- **glTF export:** glTF 2.0 `KHR_mesh_quantization`, `EXT_meshopt_compression`,
  `KHR_draco_mesh_compression`, `KHR_texture_basisu`; 3D Tiles implicit tiling;
  `OMI_collider`; Recast/Detour tiled navmesh.
