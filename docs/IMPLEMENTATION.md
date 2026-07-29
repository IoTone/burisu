# burysu — Implementation Roadmap

Version 0.2 — Draft for review
Companion documents: [FSD](FSD.md), [UX Plan](UX.md), [Assistant Design](ASSISTANT.md)

## 1. Stack Decision

**Rust → WASM (`wasm32-unknown-unknown`) + `wgpu` + `wasm-bindgen` for the engine;
TypeScript + Svelte + Vite for the UI shell.**

Why Rust/wgpu over the alternatives:

- `wgpu` is the most mature WebGPU abstraction that also runs **natively** — the
  same engine crate runs headless on desktop for shader golden-tests and fast
  iteration without a browser in the loop.
- C++/Emscripten + Dawn works but tooling friction (bindings, debugging, build
  times) is higher for a greenfield project.
- Pure TypeScript + raw WebGPU would satisfy the renderer, but the README commits
  to WASM, and CPU-side work (scene model, serialization, undo, picking,
  deterministic noise) benefits from Rust's performance and testability.

Why Svelte for UI: compiles away its framework, smallest runtime cost of the
mainstream options — relevant to the 4GB Pi 5 target and the ≤6MB payload budget
(FSD NFR-2). The UI talks to the engine only through the command/event API
(FSD §6.3), so this choice is reversible.

## 2. Repository Layout (target)

```
burysu/
├── crates/
│   ├── burysu-core/      # scene model, commands, undo, serialization (no GPU deps)
│   ├── burysu-gpu/       # wgpu renderer, WGSL shaders, terrain/erosion kernels
│   ├── burysu-muse/      # Scene Intent DSL schema + Tier-0 parser + DSL→command compiler
│   └── burysu-wasm/      # wasm-bindgen boundary, JS API surface
├── app/                  # Svelte + TS UI shell, Vite config
├── assets/               # presets (materials, skies, terrains), icons, font subset
├── tests/
│   ├── golden/           # committed reference images for shader/render tests
│   └── e2e/              # Playwright suites
├── bench/                # perf suite + Pi 5 release checklist scripts
└── docs/                 # FSD.md, UX.md, this file, ADRs
```

## 3. Milestones

Each milestone ends **demoable in a browser** and green in CI. The Pi 5 is
involved from M0, not saved for the end — it is the risk, so it goes first.

### M0 — ✅ (2026-07-23)  Foundation & Pi 5 spike (de-risk)
- Toolchain: workspace scaffolding, wasm-pack + Vite build, CI (fmt, clippy,
  tests, wasm build, size check against NFR-2).
- "Hello terrain": wgpu clear + a hardcoded displaced grid rendering in Chrome.
- **Pi 5 spike**: run it on real hardware (Chromium + V3DV), record adapter
  limits, fps, and quirks → publish `docs/pi5-findings.md`. This report can
  revise the FSD budgets before anything is built on top of them.
- Exit: triangle-to-terrain on both reference machines; budgets confirmed or amended.

### M1 — Terrain core ✅ (2026-07-23)
- Noise kernels (fBm, ridged, billow) as WGSL compute with CPU reference
  implementations for determinism tests. Diamond-square stays CPU-side by
  design: it is O(n²) midpoint displacement with no per-pixel octave loop
  (milliseconds at 512²), so a multi-pass GPU port buys nothing — it shares
  the upload path with PNG import.
- Heightmap texture pipeline, grid mesh + vertex displacement, orbit camera, sun
  lambert shading, wireframe toggle.
- Heightmap PNG import/export.
- Exit: seeded terrain generation < 1 s at 512² on Pi 5 (NFR-4 checkpoint).

### M2 — Document model & command API ✅ (2026-07-23)
- Scene graph, all v1.0 object types, transforms, picking.
- Command/event/query API frozen (FSD §6.3); undo/redo with tile-based terrain
  snapshots; `.burysu` serialization + round-trip property tests.
- Minimal debug UI (imgui-style throwaway) to drive it — real UI waits for M4.
- Exit: scripted Playwright test builds a scene via API, saves, reloads, compares.

### M3 — Sky, materials, preview renderer complete ✅ (2026-07-24)
Notes: hydraulic erosion ships as simplified superlinear downhill transport
(full water/sediment pipe model deferred to renderer polish); erosion and
brush edits are made undoable via whole-heightmap PNG snapshots in SetKind
commands — the tile-based optimization from M2's notes remains open if
snapshot size becomes a problem at 1024²+.
- Analytic sky model + fog + 2D cloud layer in the preview pipeline; shadow map.
- Procedural material system (altitude/slope/orientation, 4 layers) in preview.
- Erosion kernels (thermal, hydraulic) + brush compute path.
- Exit: preview parity checklist vs FSD §4.1–4.4; 30 fps default scene on Pi 5.

### M4 — Workspace UI 🔨 (build items complete 2026-07-24)
- Svelte shell: top palettes, preset rail, nano preview slot, bottom bar,
  gizmos, shortcut system, toasts, capability page (UX §4, §7, §8). ✅
- Terrain / Sky / Material Labs per UX §5. ✅
- Autosave + OPFS persistence, crash recovery. ✅
- Transform gizmo (screen-space translate handles) + numeric entry, drag
  coalesced to one undo (FR-SCN-2). ✅
- Notes: the engine (`burysu-wasm`) is now a pure command/event/query
  surface; the Svelte UI owns all DOM and speaks only that API. Node moved
  to nvm LTS for Vite. Deferred to their document fields / later: per-object
  rotate/scale gizmo modes, custom material layer editing, gizmo
  grid-snap presets. Sky/fog/cloud parameters are now fully designable
  (Sky Lab) and persist in the document.
- Exit: UX validation round 1 (hallway test, UX §10); full flow 6.2 works.
  **This is a human-in-the-loop step** — the build is ready for it.

### M-AI — Muse assistant & flyby (after M4) 🔨 (Tier 0 + REPL complete 2026-07-25)
- Scene Intent DSL schema + surface syntax + DSL→command compiler + preset
  bundles ("mountains", "lake", "moonscape", …) in `burysu-muse`. ✅
  - Compose + by-id manipulation verbs (move, remove, duplicate, rename,
    hide/show, lock/unlock); scene-relative resolution (`water
    level=valley_floor` = 30th-percentile of the live heightmap). ✅
- REPL console with UI-action echo and `.muse` script save/replay (FR-AST-8);
  replayed scripts double as deterministic scene-construction tests. ✅
  - `App::commit` choke point echoes every discrete edit to a transcript via
    `burysu-muse::echo`; console `save`/`load` writes/replays the `.muse`. ✅
  - **External control surface**: `burysu_repl(line) → structured JSON` exposed
    over a `?repl=ws://host:port` WebSocket bridge, so a separate process drives
    the engine (one line in, one result out; `created` ids to build-then-
    manipulate). Protocol + vocabulary in [CONSOLE.md](CONSOLE.md). ✅
- Tier 0 rule-based parser ✅; golden utterance suite (~100 phrases) in CI ✅
  (`burysu-muse/tests/golden.rs` — 91 positive + 15 nonsense, each also run
  through `plan()` to prove it compiles; caught and fixed two precision bugs:
  "clear skies" wiping the scene, and "torus" being mis-singularized). ✅
- Muse prompt bar UI, plan card, provenance caption (UX §5.4). ✅
- Tier 2 (OpenAI-compatible endpoint) and Tier 3 (Anthropic API,
  `claude-haiku-4-5`) behind one settings panel on the prompt bar, off by
  default. ✅ A tier is only a *source of actions*: it never sees the document,
  cannot emit a command, and its reply is a Scene Intent DSL array
  schema-validated in Rust (`plan_from_json`) before anything touches the
  scene — from there it is compiled by the same deterministic code as the
  offline parser. One repair retry, then Tier 0, which is always the floor.
  What leaves the device is the user's sentence and a two-line scene summary
  (`burysu_muse_context`), and nothing else.
- Tier 1 (wllama in-browser model) behind an experimental flag — promoted only
  if it passes the accuracy/latency gates in ASSISTANT.md §8.
- Flyby: Catmull-Rom camera paths with semantic generators (orbit, flyover,
  through-the-valley) and viewport playback. ✅ The valley path reads the
  terrain *as displayed* to find the low ground, and every path is lifted above
  the ground along the whole curve rather than only at its control points —
  clearing the keys is not enough when the keys are deliberately in the lowest
  ground on the map. A flyby is not an edit: it produces no commands, so undo
  has nothing to take back, and grabbing the camera stops it where it is.
  WebCodecs 720p30 export remains (NFR-11).
- Note on FR-AST-4: the "one undo group" half is done. The "no mutation before
  approval" half is *deliberately not* how the bar behaves — it applies, then
  shows what it did with one-press undo, which reads better for edits this
  cheap to reverse. Worth revisiting with the hallway test rather than
  assuming.
- Exit: the three headline phrases work end-to-end on Tier 0 alone, offline,
  on the Pi 5 ✅; flyby export ≥ 1× real time at 720p30 on the Pi 5 (NFR-11).

### M4.5 — Erosion filter ✅ (2026-07-26)
Technique: Rune Skovbo Johansen, [Fast and Gorgeous Erosion Filter](https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html)
(2026), descended from Clay John's *Eroded Terrain Noise* and Felix Westin's
fork. Implemented from the published description, not from anyone's source —
the structure, naming and constants are ours, and the deviations are listed in
the `burysu-core/src/erosion.rs` header.
- Per-point erosion filter (`burysu-core/src/erosion.rs` + `erosion.wgsl`,
  GPU/CPU parity tested) over the heights buffer: directional stripe waves
  blended from jittered cell pivots, octaves that branch off each other, and
  a mask that closes on flat ground and on already-cut ridges and floors.
- Non-destructive — parameters live in `ObjectKind::Terrain::erosion` and
  re-run after every generate, so undo is the ordinary `SetKind`.
- Two additions the original technique doesn't need, both because we filter a
  grid rather than differentiate an analytic function: the slope is read over
  a stencil sized to the gully wavelength, and `effective_octaves` drops
  octaves that fall under Nyquist for the map size.
- The control set was cut from thirteen parameters to seven by measurement:
  each was swept over its slider range and scored by mean per-channel
  difference in a rendered frame. Octave count was the clearest cut — past
  the Nyquist limit it changed nothing, which at the default gully scale was
  five eighths of its travel, a control that goes dead with no indication.
  Lacunarity, gain, flow persistence and flow reach became constants at their
  best-measured values; ridge and crease rounding, the two weakest controls,
  became one `rounding`. `ErosionFilter` carries `#[serde(default)]` so
  documents from either side of the change still load.
- Ridge map output places sediment in the gully floors: each material preset
  carries its own alluvium tone (`material_sediment`), deposited where the
  crease is deep and the landform has flattened, at a user-set opacity.
- Material layer selection reads a slope averaged over five points rather than
  one. Gullies are a few texels wide, so a single-point slope crosses the
  grass/rock/snow windows within one valley and scatters the material into
  random patches; the lighting normal is still the one-step difference.
- Simulated erosion (thermal, hydraulic) became non-destructive the same way:
  `ObjectKind::Terrain::{thermal_passes, hydraulic_passes}` are amounts the
  renderer re-runs over a fresh base, so the Lab shows sliders instead of
  apply-again buttons and undo no longer carries a heightmap PNG.

### M4.6 — Landforms, water, and the debt the audits found ✅ (2026-07-26)
- **Bedding** (`burysu-core/src/strata.rs` + the shared filter pass): height
  terraced into rock beds with a dipping bedding plane, ahead of the erosion
  filter in the chain. Mesas, buttes and canyon walls, from an operator that is
  four lines of arithmetic — because the thing fractal noise cannot make is not
  more detail, it is stratigraphy.
- **Erosion concentration** (`ErosionFilter::altitude_bias`): one signed
  control moving the carving between the peaks and the lowlands, neutral at
  mid-slope. Alpine relief and badlands are the same filter with opposite bias.
- Both have CPU references, WGSL twins, and parity cases in the erosion suite.
- Muse styles `mesa` and `canyon` (with `butte`, `plateau`, `badlands`,
  `gorge`, `tableland`, `ravine` as surface words). A style now owns the
  *landform* — the bedding and the concentration — while the Erosion panel
  keeps owning the weathering, so asking for mountains after a canyon actually
  stops being a canyon.
- **Water as a surface** rather than a translucent quad: depth-graded colour
  read from the terrain underneath, Fresnel sky reflection off the sky dome's
  own ramp, sun glint, swell-warped wave trains with screen-footprint LOD, and
  a surf line measured as the horizontal run to the waterline. The plane runs
  past the map, so one control is a lake or a sea.
- Debt paid down, each with a test: the grid↔heightmap remap (integer division
  gave zero gradients on coarse maps and a periodic error on fine ones), the
  compatibility-mode workgroup limits, the remaining `pow(0, y)` sites, the
  stale `terrain.wgsl` fork `diag.html` was calling verbatim, GPU suites that
  reported success having skipped everything, undo grouping (FR-AST-4) and
  gesture coalescing for Lab sliders, scene-relative water levels resolving
  against the generator instead of the screen, per-object GPU resources rebuilt
  on every document change, and a shadow map re-rendered every frame to arrive
  at the same texture.

### M4.7 — Vegetation ✅ (2026-07-26)
- Grass, shrub and tree scatter, placed by a compute pass and drawn with one
  `drawIndexedIndirect` per species. The CPU never sees an instance: placement
  reads the same heightmap texture the terrain is displaced from, appends into
  a shared instance buffer, and raises the `instanceCount` word of the indirect
  arguments with an atomic. Changing the density is one dispatch; moving the
  camera is nothing.
- `firstInstance` is 0 in every draw — non-zero needs `indirect-first-instance`,
  which compatibility mode does not have — so each species' slice is reached by
  offsetting the instance vertex buffer instead.
- Instance data is one 8-byte vertex stream (`unorm16x2` position and a packed
  `uint32`), because V3D charges vertex-pull cost per *component*: four
  one-byte attributes cost four times what one word does, and the unpacking is
  free ALU.
- The species mix belongs to the material preset (`material_vegetation`) and
  the altitude/slope windows echo the material's own layer windows, so plants
  never stand on painted rock. Nothing grows below the waterline.
- Deliberately absent, each for a hardware reason written down in `veg.rs`: no
  alpha test or billboards (V3D has no HSR or Forward Pixel Kill, so a
  discarded fragment is paid for in full), no LOD chain (three draws is 0.6% of
  Arm's 500-draw budget), no per-frame depth sort (a GPU radix sort costs more
  than the overdraw it saves at this count — and it *is* the first thing to
  revisit, because front-to-back ordering genuinely matters on this hardware).

### M4.8 — Structure, shore and shading ✅ (2026-07-26)
The presets were eight ways of saying "mountains", because a generator is only
a *basis* and every basis is statistically the same everywhere.
- **`burysu-core/src/landform.rs`** — a non-fractal layer over the generator:
  island, coast, rift, dome, crater, plus a domain warp. CPU reference and WGSL
  twin, with every shape swept in the noise parity suite. Island and coast take
  the *seabed* down past the shore as well as the land, because masking to zero
  leaves the whole sea at one depth and the map's own rectangle visible in it.
- The eight starter scenes rebuilt on it: a canyon is a rift, a shield volcano
  is a dome, an impact basin is a crater, and an island is land with an edge.
- **The shore.** The material reads the water level: sand on gentle ground near
  the line and under the shallows, bare rock where the shore is a cliff, and a
  wet strand that darkens and takes a sheen. Altitude for the material is
  measured *above the waterline* — without that, a seabed squeezes the land
  into the top of the normalised range and every window moves with it.
- **Sky ambient.** Was a flat fraction of the sun colour, which made every
  shadow the sun's own hue; now a hemisphere between horizon and zenith, with
  the erosion filter's curvature map as cheap occlusion. Applied to terrain,
  objects and plants.
- **Vegetation follows the paint.** The placement kernel evaluates the same
  four-layer blend the fragment shader does and uses the ground-cover layer's
  share as density, instead of keeping its own windows to be tuned into
  agreement — the failure mode the research names as the usual one.
- Water: scrolling noise instead of crossing sine trains (which are periodic,
  and read as corduroy on a plane running to the horizon), and the level is a
  control in the Terrain Lab rather than something only a preset could set.
- `scripts/smoke-web.sh` could fail the gate after *passing*: an EXIT trap's
  last exit status is the script's, and Chromium sometimes still holds files
  under its profile when the trap removes it.

### M4.9 — A physical sky ✅ (2026-07-27)
- `atmosphere.wgsl` + `sky_lut.rs`: Rayleigh, Mie and ozone integrated through
  an Earth atmosphere, factored into three tables after the shape Hillaire
  published in 2020 — transmittance (256×64) and multiple scattering (32×32),
  which depend only on the air, and a sky-view table (192×108) rebuilt when the
  sun moves. Written from the published description; the constants are the
  standard Earth ones.
- Every ambient term in the renderer now reads that table in the direction the
  surface faces, aerial perspective reads it in the direction the camera looks,
  and the water's reflection reads it directly. The authored `horizon`/`zenith`
  and `fog_color` parameters are no longer what anything is lit by.
- A sky preset became a sun elevation plus an aerosol density. That is what
  makes a preset a *time of day* under a physical model, and the sky test
  caught the gap: setting only the preset name left the sun where it was and
  produced four identical skies.
- Still to come: the sun's own irradiance should be attenuated by the same
  transmittance table (so a low sun is dimmer and redder on the ground, not
  just in the sky), and the second sky kind the roadmap wants — an explicit
  choice of lighting model in the Sky Lab.

### M4.10 — The language, and the mesh that was hiding the work ✅ (2026-07-28)
Two things that were true of the code and not of the documentation.

- **`burysu-muse/src/print.rs`** — `Action → String`, the inverse the parser
  never had. Round-trip, idempotence and totality, plus coverage taken from
  serde's own unknown-variant error, so `VOCABULARY` and the round-trip corpus
  cannot fall behind the enum by hand (LAYERS-PROPOSAL §0.8.4, §2.2). Every
  golden utterance round-trips, which is what makes the typed and spoken
  surfaces one language rather than two. Floats print at shortest-round-trip
  precision, so the transcript's three decimals stayed put and no document,
  preset or golden moved; the rounding is now an argued decision with a test
  pinning that it is a *fixed point* — save/load/save returns the same file.
  Two defects found on the way: `rename 5 north ridge` named the object
  `north`, and `NaN`/`inf` parsed as legal numbers and survived every clamp.
- **The display grid follows the map** (`grid_for`, `burysu-gpu/src/lib.rs`).
  FSD §6.1 has always said "indexed per resolution"; the code pinned it at 256
  while the map went to 2048, which above 256² made the *mesh* the limit rather
  than the data — on a product whose headline filter carves gullies a few
  texels across. Measured as frame high-frequency energy: a 256² map is already
  fully resolved at grid 256 (so the default scene is unchanged, to the pixel),
  and a 512² map gains 21% by matching. 1024 gains another 6% for 42 MB of
  index buffers, so it waits for the device-tier switch. `MACRO_SPAN` is now a
  fraction of the map rather than a count of vertices — left as a count it
  would have narrowed with resolution and scattered the material exactly where
  the new detail is. The wireframe index list is built on first use.
- Three UI defects the browser found while checking the above: the brush ring
  never appeared (`canvasEl` was not `$state`, so the child that draws it never
  received the canvas); the sun could be dragged but not set, and the dome
  clamps at 2°, so once dragged it could not return below the horizon where the
  `night` preset lives; and the gizmo and sun dome claimed ARIA roles they
  could not honour.

### M5 — Final renderer
- Progressive tracer: heightfield ray-march + analytic primitives, shadows,
  reflection/refraction, sky lighting; tile-based dispatch; pause/resume/cancel;
  PNG/JPEG export; nano preview switches from raster-approx to true low-spp trace.
- Exit: NFR-6 (first coherent 720p image ≤ 10 s on Pi 5); golden-image suite green.

### M6 — Hardening & 1.0
- Device-tier defaults, GPU-loss recovery, OOM guards, PWA/offline, high-contrast
  theme, reduced-motion, ARIA pass.
- Preset content pass: 24 materials, 12 skies. (Starter *scenes* landed with
  M4.7 — eight of them, in `burysu-core/src/presets.rs`.)
- Pi 5 release checklist run (full NFR table), perf fixes, docs, tagged v1.0.

## 4. Post-1.0 Wishlist (explicitly deferred)

Full keyframe animation and path-traced video (preview-quality camera flybys
ship in v1.0 — see M-AI), STT/voice input providers for the Muse (the pipeline
accepts transcripts from day one — FR-AST-9), Tier-1 on-by-default, a native
companion build hosting the REPL on the Poplog VM
([truedat101/poplog](https://github.com/truedat101/poplog) — see ASSISTANT.md
§3), vegetation/rock scatter, image-texture materials,
heightmap-from-DEM import, multiple cameras, network render farm, WebGL fallback
(only if WebGPU reach stays poor), Boolean/meta-object modeling (Bryce's
lattice/boolean tricks).

## 5. Working Agreements

- Every architectural decision that changes an FSD section gets a short ADR in
  `docs/adr/`; the FSD is updated in the same PR. Index and format:
  [`docs/adr/README.md`](adr/README.md).
- The Pi 5 NFR table is the release gate — a feature that can't fit the Pi tier
  ships behind the device-tier switch or not at all.
- No merges that grow the compressed payload past NFR-2 without an ADR.
