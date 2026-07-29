# burysu — Functional Specification Document (FSD)

Version 0.2 — Draft for review
Companion documents: [UX Plan](UX.md), [Implementation Roadmap](IMPLEMENTATION.md), [Assistant Design](ASSISTANT.md)

## 1. Purpose and Scope

burysu is a browser-based 3D landscape creation tool inspired by KPT Bryce. It lets a
user generate fractal terrain, compose a scene (terrain, water, primitives, sky), and
produce a ray-traced still image — entirely client-side, with no server component.

In scope for v1.0:

- Procedural terrain generation and editing
- Scene composition with a small set of object types
- Sky/atmosphere authoring
- Real-time preview viewport plus a progressive GPU ray-traced final render
- Save/load of scenes and export of rendered images, all local to the browser
- A scriptable command language (Scene Intent DSL) with an interactive REPL
  that can drive the entire UI, plus a natural-language assistant ("Muse") that
  turns phrases like *"mountains and a lake"* into that DSL, with pluggable
  local/remote LLM backends — LLMs optional by construction
- A minimal camera **flyby** capability: spline camera paths with preview-quality
  video export

Out of scope for v1.0 (possible later): keyframe animation beyond the camera
flyby, path-traced video, network/cloud rendering, plugin system, tree/vegetation
generators, import of external 3D model formats, multi-user collaboration.

## 2. Definitions

| Term | Meaning |
|---|---|
| Scene | The complete user document: objects, materials, sky, camera, render settings |
| Terrain | A heightmap-backed mesh object, the core Bryce primitive |
| Lab | A full-screen modal editor for one domain (Terrain Lab, Sky Lab, Material Lab) |
| Preview render | Rasterized WebGPU viewport rendering, interactive frame rates |
| Final render | Progressive GPU path/ray tracer producing the output image |
| Nano preview | Small always-rendered thumbnail showing an approximation of the final render |

## 3. System Overview

### 3.1 Target platforms

| Tier | Environment | Expectation |
|---|---|---|
| Tier 1 | Chrome/Edge/Chromium 121+ on desktop (Windows, macOS, Linux) | Full support |
| Tier 1 | Upstream-configured Chromium on Raspberry Pi 5, 4GB, WebGPU compatibility mode (GLES) | Full support at reduced defaults; see [pi5-findings.md](pi5-findings.md) — distro Chromium currently has no working WebGPU backend |
| Tier 2 | Firefox and Safari releases with WebGPU enabled | Best effort; tracked in CI |
| Unsupported | Browsers without WebGPU | Friendly capability page, no fallback renderer |

There is deliberately **no WebGL fallback**: WebGPU compute is load-bearing for
erosion and the final renderer, and maintaining two render paths would sink the project.

### 3.2 Architecture

```
┌────────────────────────────── Browser ──────────────────────────────┐
│                                                                     │
│  UI layer (TypeScript + DOM/CSS)                                    │
│    toolbars · labs · dialogs · preset browser · input handling      │
│           │  thin command API (wasm-bindgen)                        │
│           ▼                                                         │
│  Core engine (Rust → WASM)                                          │
│    scene graph & document model · undo/redo · terrain generation    │
│    (noise, erosion orchestration) · serialization · picking         │
│           │  wgpu                                                   │
│           ▼                                                         │
│  GPU layer (WebGPU / WGSL)                                          │
│    preview rasterizer · erosion & noise compute · progressive       │
│    ray tracer · sky model · readback for export & nano preview      │
│                                                                     │
│  Persistence: OPFS for scenes/autosave · File System Access /       │
│  download for import-export · IndexedDB for user presets            │
└─────────────────────────────────────────────────────────────────────┘
```

Technology choices (rationale in [IMPLEMENTATION.md](IMPLEMENTATION.md)):

- **Core**: Rust compiled to `wasm32-unknown-unknown`, `wgpu` for WebGPU, `wasm-bindgen`.
- **UI**: TypeScript + Svelte (compiles to minimal runtime — matters on the Pi 5).
  All 3D interaction happens in one `<canvas>` owned by the engine; the UI is DOM.
- **Build**: Vite + `wasm-pack`; single static-site output deployable to any host.

### 3.3 Ownership boundary

The Rust core is the single source of truth for the document. The UI never mutates
scene state directly; it issues **commands** (`create_terrain`, `set_sun_azimuth`,
`apply_erosion`, …) and subscribes to **change events**. This keeps undo/redo,
serialization, and rendering consistent, and makes the UI layer replaceable.

## 4. Functional Requirements

Requirements are numbered `FR-<area>-<n>`. "Shall" = required for v1.0.

### 4.1 Terrain (TER)

- **FR-TER-1** The system shall generate heightmap terrains at 256², 512² (default),
  and 1024² resolution.
- **FR-TER-2** Generation algorithms shall include: fBm (Perlin/simplex), ridged
  multifractal, billow, and diamond-square, each with seed, octaves, lacunarity,
  gain, and amplitude parameters.
- **FR-TER-3** The system shall provide GPU-based erosion filters: thermal and
  hydraulic, with iteration count and strength parameters, previewable before
  apply. The iteration counts shall live in the document as *amounts* and be
  re-derived from the generator, so they can be lowered as well as raised.
- **FR-TER-3a** The system shall provide a non-simulated **erosion filter** that
  adds branching gullies and ridges in a single compute pass over any heightmap,
  with its parameters held in the document and re-applied after every regenerate
  (non-destructive). It shall carve in three altitude regions — **valley**,
  **hillside** and **summit**, the three stages of a sediment budget — whose
  boundaries default to the two altitudes the active material palette changes
  colour at, so the region being tuned is the region that can be seen. See
  [ADR 0004](adr/0004-erosion-regions-are-a-sediment-budget.md). It shall also emit a ridge map that places sediment in the
  gully floors, at an opacity the user controls. Its octave count shall be
  derived from the map resolution rather than dialled, so no setting can ask
  for detail the map cannot carry.
  Technique: Rune Skovbo Johansen, *Fast and Gorgeous Erosion Filter* (2026),
  after Clay John's *Eroded Terrain Noise* and Felix Westin's fork —
  <https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html>. Implemented from the published description; see
  `crates/burysu-core/src/erosion.rs` for what we do differently and why.
  Rationale for this requirement and the FR-TER-3 amendment above:
  [ADR 0001](adr/0001-erosion-as-a-filter-not-a-bake.md). For why the octave
  count is derived rather than dialled, and which controls were cut:
  [ADR 0002](adr/0002-controls-are-cut-by-measurement.md).
- **FR-TER-4** The system shall support brush editing of the terrain with
  size/strength/falloff, applied via compute shader at interactive rates and
  held in the document as strokes rather than as pixels, so it is
  non-destructive and resolution-independent. **Two brushes, both signed**:
  *height* raises and carves, *relief* softens and sharpens. Between them these
  are the two independent things a hand can do to a surface — where it is, and
  how crisply it is cut — and anything further is a rule, which belongs to the
  operator that owns it rather than to the brush. See
  [ADR 0003](adr/0003-the-brush-moves-the-ground-and-nothing-else.md).
- **FR-TER-5** The system shall import a grayscale PNG (8/16-bit) as a heightmap and
  export the current heightmap as 16-bit PNG.
- **FR-TER-6** All destructive terrain operations shall participate in undo/redo.

### 4.2 Scene and objects (SCN)

- **FR-SCN-1** Object types: terrain, water plane, infinite ground plane, sphere,
  cube, cylinder, cone, torus, directional light (sun — exactly one, owned by the
  sky), point light, camera.
- **FR-SCN-2** Objects shall support translate / rotate / scale via viewport gizmos
  and numeric entry, with snapping.
- **FR-SCN-3** The system shall support duplicate, delete, hide, and lock per object;
  selection by click and marquee; multi-selection with group transform.
- **FR-SCN-4** Undo/redo shall cover all document mutations, minimum depth 64 steps.
- **FR-SCN-5** A scene shall support at least 100 objects and 4 terrains within the
  memory budget (§5).

### 4.3 Materials (MAT)

- **FR-MAT-1** Materials shall be procedural, driven by the Bryce-style inputs:
  altitude, slope, and orientation, blending up to 4 layers (color, roughness,
  metalness-lite) — no image texture authoring in v1.0.
- **FR-MAT-2** The system shall ship ≥ 24 material presets (rock, snow, sand, grass,
  water, glass, metal, "weird" category as a nod to the original).
- **FR-MAT-3** Users shall be able to tweak and save presets locally (IndexedDB).
- **FR-MAT-4** Water materials shall support reflectivity, transparency, and a
  procedural wave normal parameter.

### 4.4 Sky and atmosphere (SKY)

- **FR-SKY-1** The sky shall be an analytic model (Hosek–Wilkie or Preetham class)
  parameterized by sun azimuth/elevation, turbidity/haze, and horizon color bias.
- **FR-SKY-2** Fog: color, density, base height, falloff — consistent between
  preview and final render.
- **FR-SKY-3** A 2D procedural cloud layer (coverage, altitude, scale, softness)
  shall render in both preview and final render.
- **FR-SKY-4** The sun shall act as the primary light; moving it in the Sky Lab
  updates the viewport in real time.
- **FR-SKY-5** ≥ 12 sky presets shall ship (dawn, noon, dusk, night, alien, …).

### 4.5 Rendering (REN)

- **FR-REN-1** Preview: rasterized WebGPU pipeline with sun light + shadow map,
  fog, sky background, wireframe and shaded modes.
- **FR-REN-2** Final render: progressive GPU ray tracer (WGSL compute) supporting
  shadows, reflection, refraction, sky lighting, and DoF-free pinhole camera;
  minimum 1 bounce specular, target 4.
- **FR-REN-3** Render resolutions: viewport-size, 1280×720, 1920×1080, 2560×1440,
  plus custom up to 4096×4096 (guarded by a GPU-memory estimate check).
- **FR-REN-4** Rendering shall be progressive (usable image within seconds, refines
  over time), pausable, resumable, and cancellable; the page shall stay responsive.
- **FR-REN-5** Export as PNG; optional JPEG with quality slider.
- **FR-REN-6** The nano preview shall re-render (low sample count, ≤128px) within
  2 s of any scene change, debounced.

### 4.6 Documents and persistence (DOC)

- **FR-DOC-1** Scene format: versioned JSON (`.burysu`), heightmaps embedded as
  base64 16-bit PNG or stored as OPFS siblings; forward-compatible via version field.
- **FR-DOC-2** Autosave to OPFS every 60 s and on visibility loss; crash recovery
  prompt on next launch.
- **FR-DOC-3** Save-to-file and open-from-file via File System Access API where
  available, download/upload fallback otherwise.
- **FR-DOC-4** Everything works offline after first load (installable PWA, cached
  assets); no network calls are required for any feature.

### 4.7 Application shell (APP)

- **FR-APP-1** On launch with no recovered document, the app shall present a default
  scene (one terrain, ground plane, pleasant sky) within the load budget (§5) —
  never an empty screen. This mirrors Bryce's "instant gratification" ethos.
- **FR-APP-2** A capability check shall run before engine init; failure shows a
  diagnostic page naming the missing feature (WebGPU, required limits).
- **FR-APP-3** Keyboard shortcuts shall exist for all frequent operations
  (specified in the UX plan) and be shown in a help overlay (`?`).

### 4.8 Natural-language assistant (AST)

Design detail in [ASSISTANT.md](ASSISTANT.md); requirements summarized here.

- **FR-AST-1** The system shall accept natural-language scene requests and
  translate them into a validated, versioned **Scene Intent DSL** (closed
  vocabulary JSON), compiled deterministically into engine commands + presets.
- **FR-AST-2** Provider tiers: (0) built-in rule-based intent parser — always
  available, offline, < 10 ms; (1) optional in-browser small LLM via
  llama.cpp-WASM with grammar-constrained output; (2) optional user-configured
  OpenAI-compatible local endpoint (e.g. Ollama); (3) optional cloud API with
  user-supplied key (default `claude-haiku-4-5`, structured outputs).
- **FR-AST-3** All tiers shall emit the same DSL; DSL output shall be
  schema-validated before use, with one repair retry, then fallback to Tier 0.
- **FR-AST-4** No scene mutation shall occur before the user approves a
  human-readable plan card; an applied plan shall be a single undo group.
- **FR-AST-5** The core application shall be fully functional with every LLM
  tier disabled (Tier 0 only).
- **FR-AST-6** Tier 1 model downloads shall require explicit consent showing
  size, be cached in OPFS, and be disabled by default on low-memory (Pi-class)
  devices.
- **FR-AST-7** Only the user's utterance and a compact scene summary shall ever
  leave the device, and only on tiers 2–3; the UI shall label which tier
  answered each request.
- **FR-AST-8** The DSL shall have a human-typable surface syntax and an
  interactive REPL console (Poplog-style incremental execution: each line
  validates and executes immediately with positional errors). All UI actions
  shall dispatch through the DSL layer and be echoable as DSL lines; an echo
  stream shall be saveable and replayable as a script (`.muse`).
- **FR-AST-9** The intent pipeline shall accept any transcript string as
  input, so STT is a pluggable text source; speech capture providers
  themselves (Web Speech API, on-device whisper-class) are post-1.0.

### 4.9 Camera flyby (FLY)

- **FR-FLY-1** Camera paths: Catmull-Rom spline through waypoints, with
  semantic generators `orbit`, `through_valley`, and `flyover`; generated
  paths shall enforce a terrain-collision margin and remain user-editable.
- **FR-FLY-2** Real-time preview-quality playback in the viewport.
- **FR-FLY-3** Export to H.264/VP9 via WebCodecs at preview quality, 720p30
  default (1080p30 where the device tier allows).
- **FR-FLY-4** Path-traced video export is out of scope for v1.0.

## 5. Non-Functional Requirements

Budgets are measured on the two reference machines: a mid-range x86 laptop and a
**Raspberry Pi 5 (4GB) running Chromium with WebGPU compatibility mode (Dawn on
the V3D GLES driver)** — the Pi is the constraining target and gates releases.
The M0 spike ([pi5-findings.md](pi5-findings.md)) showed the core Vulkan path is
blocked (V3DV lacks Dawn's `shader*ArrayDynamicIndexing` baseline) while compat
mode executes GPU work at full speed; therefore all shipped shaders must be
compat-clean (notably: no storage buffers in vertex shaders, 4096² texture cap,
≤256 compute invocations/workgroup), and the app requests adapters core →
compatibility → SwiftShader (with a visible software-rendering notice).
**Presentation (M1):** Chromium on Linux-GLES cannot yet composite WebGPU
canvas swapchains, so the Pi uses the implemented **readback presentation
fallback** (`?present=readback`: offscreen render → map → 2D-canvas blit),
delivering 30 fps at 720p on V3D hardware. Shipped shaders additionally follow
the V3D uniform-layout rules (single-vec4 uniform blocks, matrices via
texture, params via storage buffer in compute) — see pi5-findings.md.

| ID | Requirement | Target (Pi 5) |
|---|---|---|
| NFR-1 | Cold load (cache miss) to interactive default scene | ≤ 8 s (≤ 4 s on laptop) |
| NFR-2 | Total compressed payload (WASM + JS + assets) | ≤ 6 MB |
| NFR-3 | Viewport frame rate, default scene, 1280×720 | ≥ 30 fps (≥ 60 laptop) |
| NFR-4 | 512² terrain generation (fBm, 8 octaves) | ≤ 1 s |
| NFR-5 | Hydraulic erosion, 512², 200 iterations | ≤ 5 s |
| NFR-6 | Final render 1280×720: first coherent image | ≤ 10 s |
| NFR-7 | WASM linear memory ceiling | ≤ 512 MB |
| NFR-8 | GPU memory ceiling | ≤ 1 GB |
| NFR-9 | Idle behavior | No GPU/CPU work when scene unchanged and no render in progress |
| NFR-10 | Privacy | No telemetry; no network I/O post-load except assistant tiers 2–3, which are explicit opt-in and send only the utterance + scene summary (FR-AST-7) |
| NFR-11 | Assistant latency | Tier 0 ≤ 10 ms; tiers 1–3 respond or fail over ≤ 20 s; flyby preview export ≥ 1× real time at 720p30 on Pi 5 |

Device-tier defaults: on adapters reporting low limits (Pi-class), default terrain
512², shadow map 1024², render tile size reduced. Detected once at startup, user-
overridable in settings.

## 6. Key Technical Designs

### 6.1 Terrain pipeline

Heightmaps live as `r16uint`/`r32float` GPU textures with a CPU-side mirror in the
Rust core (for picking, serialization, undo). Generation and erosion run as WGSL
compute passes GPU-side; brush strokes are compute dispatches on the dirty region.
Undo for terrain uses tile-level copy-on-write snapshots (64×64 tiles) rather than
full-map copies, to respect NFR-7.

Meshing: a static grid mesh indexed per resolution with vertex displacement in the
vertex shader from the heightmap texture — no CPU remeshing on edits. Preview LOD:
skirt-free geo-clipmap style downsampling for distant terrain (Pi 5 headroom).

### 6.2 Final renderer

A wavefront-lite progressive tracer in WGSL compute:

- Terrain intersected by heightfield ray-marching (quadtree max-mip acceleration);
  primitives by analytic intersection; no general BVH needed at v1.0 object counts.
- Tile-based dispatch (e.g. 128×128 tiles, 1 sample/frame) keeps each submission
  short so the compositor and UI never stall — critical on the Pi.
- Accumulation buffer `rgba32float`; tonemap + sRGB encode on present/export.
- Sky model evaluated inline for miss rays and for sun/sky direct lighting.

### 6.3 WASM/JS interface (sketch)

```
init(canvas): EngineHandle
engine.dispatch(command: Command)        // JSON-serializable, undoable commands
engine.subscribe(cb: (Event) => void)     // sceneChanged, renderProgress, error…
engine.query(q: Query): Result            // pick(x,y), objectProperties(id), stats()
engine.beginRender(settings) / pause / resume / cancel
engine.exportImage(): Promise<Blob>
engine.saveScene(): Uint8Array / loadScene(bytes)
```

Commands and events are the contract; the FSD freezes the shape, the roadmap's M2
freezes the schema.

### 6.4 Error handling

- GPU device loss: engine detains document state (CPU mirror), attempts device
  re-acquisition, replays GPU resources; user sees a toast, not data loss.
- Out-of-memory guards: allocations above budget are refused with a user-facing
  message ("1024² terrain needs ~X MB; your device tier suggests 512²").
- All engine panics trap to a diagnostic overlay with a copyable report; autosave
  makes the worst case a 60-second loss.

## 7. Testing Strategy

| Layer | Approach |
|---|---|
| Rust core | Unit tests for scene model, commands, undo, serialization round-trips; property tests for noise determinism (same seed ⇒ same terrain, across platforms) |
| WGSL | Compute-shader golden tests: run kernel headlessly (native wgpu), read back, compare against committed references with tolerance |
| Renderer | Low-sample golden images per feature (shadow, refraction, fog, sky) at 256², perceptual-diff threshold |
| Integration | Playwright against headless Chromium with WebGPU: load app, build scene via UI, render, assert exported image hash-class |
| Performance | Benchmark suite runs in CI on x86; a scripted checklist runs on a physical Pi 5 before each release (NFR table above is the gate) |
| Compatibility | CI matrix: latest Chrome, Firefox, Safari Technology Preview |

## 8. Risks

| Risk | Likelihood | Impact | Mitigation |
|---|---|---|---|
| WebGPU on Pi 5 (V3DV) immature: missing limits, driver bugs | High | High | **Realized in M0** ([pi5-findings.md](pi5-findings.md)): Dawn rejects V3DV (missing `shader*ArrayDynamicIndexing`); mitigated via compat mode (GLES), which hits 60 fps. Residual risk: dependence on upstream Chromium builds and wgpu compat-mode support; track V3DV and distro Chromium each release |
| Progressive tracer too slow on Pi 5 | Medium | High | Tile sizing, resolution caps, half-res + upscale option; preview renderer is always available as "draft export" |
| Firefox/Safari WebGPU gaps (limits, WGSL features) | Medium | Medium | Restrict to core WGSL, no optional features; Tier-2 CI catches regressions |
| 4 GB RAM: browser + WASM + GPU shared memory on Pi | Medium | High | Hard ceilings (NFR-7/8), tile-based undo, 16-bit heightmaps, no full-scene CPU copies |
| Scope creep toward full Bryce parity | High | Medium | v1.0 scope frozen in §1; parity items live in a post-1.0 wishlist |
| In-browser LLM (Tier 1) too slow/heavy on real hardware | Medium | Low | It's optional and off by default on Pi-class; tiers 0/2/3 cover the feature; accuracy/latency gates in ASSISTANT.md §8; floor is the REPL/DSL itself (FR-AST-8) |
| Scene Intent DSL vocabulary creep | Medium | Medium | Vocabulary versioned with schema + compiler in one crate; additions require a schema version bump and golden-suite update |
| Trademark/trade-dress proximity to Bryce | Low | Medium | Original name/assets/icons; "inspired by", never "clone of"; see UX plan §2 |
