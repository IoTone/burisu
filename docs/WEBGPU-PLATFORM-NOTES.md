# WebGPU platform notes — bugs found and what they taught us

Everything below was hit while bringing M0/M1 up on our two reference
machines (2026-07). Each entry: symptom → root cause → workaround → status.
Companion docs: [pi5-findings.md](pi5-findings.md) (Pi deep-dive with
screenshots), `app/diag.html` (the 30-test WebGPU bisect that isolated the
driver bugs — open it on any suspect device, results print to the console).

## The three platforms at a glance

| | x86_64 desktop (RTX 3080 Ti, snap Chromium) | Raspberry Pi 5 (V3D, upstream Chromium 151) | Genio 720 / Cortadodeck (Mali-G57, ungoogled-chromium 151) |
|---|---|---|---|
| WebGPU enabled by default | no — flags required | no — flags required | no — flags required, **and gated by secure-context (B11)** |
| Core WebGPU (Vulkan) | blocked by packaging (B2) | blocked by driver (B4) | not attempted — compat mode targeted directly |
| Working adapter today | SwiftShader (software) | V3D via **compatibility mode** (GLES) | Mali-G57 via **compatibility mode** (GLES), same recipe as Pi 5 |
| Canvas presentation | works | broken (B6) → readback fallback | **also broken (B6, confirmed 2026-08)** → readback fallback, now on by default with `?compat=1` |
| Uniform buffer semantics | correct | two silent driver bugs (B7, B8) | not yet isolated the same way — see B10 for what *was* found |
| Terrain lab result | renders, ~30 fps softwareº | renders, 30 fps @720p on hardware | renders correctly (B6+B10 both fixed); ~7-8fps via the readback path it actually ships on |

º the desktop's *hardware* path is one workaround away (B2) and would be
far faster; we simply haven't closed that loop yet.

## Bug catalog

### B1 — Linux Chromium ships WebGPU disabled (both platforms)
`navigator.gpu` exists but `requestAdapter()` returns null until
`chrome://flags` → `#enable-unsafe-webgpu` (+ `#enable-vulkan` on the
desktop path) or the equivalent CLI switches. Not a bug, but the first wall
every Linux user hits. **Status:** permanent until Chrome ships Linux WebGPU
by default (rolling out gradually, Intel Gen12+ first).

### B2 — snap Chromium can't see the NVIDIA Vulkan driver (x86_64)
**Symptom:** `chrome://gpu` says "WebGPU: Hardware accelerated" yet the
adapter is `google swiftshader`.
**Cause:** snap confinement. The `gpu-2404` content snap ships only Mesa
Vulkan ICD manifests (intel/radeon/nouveau/lvp…). snapd passes the NVIDIA
GL libraries through at `/var/lib/snapd/lib/gl/` but writes **no Vulkan ICD
manifest** for them, so Vulkan enumeration finds no NVIDIA device and Dawn
falls back to SwiftShader.
**Workarounds:** (a) non-snap Google Chrome .deb — reliable; (b) hand-write
an ICD manifest pointing at the passed-through driver and launch with
`VK_ICD_FILENAMES`/`VK_DRIVER_FILES` (kept at `~/burysu-nvidia-icd.json`).
**Status:** snap packaging gap; unresolved on our desktop (SwiftShader in
use). Worth an upstream report to snapcrafters.

### B3 — distro Chromium on the Pi has no working WebGPU backend at all
**Symptom:** `requestAdapter()` null in every configuration, including
`--use-webgpu-adapter=swiftshader`.
**Cause:** Debian/RPi packaging strips bundled SwiftShader and the Dawn
GLES backend; the remaining Vulkan backend rejects V3DV (B4). Three doors,
all closed.
**Workaround:** upstream-configured Chromium. Playwright's CDN publishes
plain linux-arm64 zips (`cdn.playwright.dev/builds/chromium/<rev>/…`,
~200 MB) — we run one from tmpfs since the Pi's SD card is full.
**Status:** permanent for distro builds until their packaging changes.

### B4 — V3DV lacks Dawn's core-WebGPU Vulkan baseline (Pi)
**Symptom:** `Vulkan shaderUniform*ArrayDynamicIndexing required — While
initializing adapter (backend=BackendType::Vulkan)`.
**Cause:** Dawn hard-requires `shaderUniformBufferArrayDynamicIndexing` and
`shaderSampledImageArrayDynamicIndexing`; V3DV reports all four
`shader*ArrayDynamicIndexing` features `false` on Mesa 25.0 **and** 26.1 —
a driver/hardware gap, not a version lag.
**Workaround:** WebGPU **compatibility mode** (Dawn on the mature V3D
GLES 3.1 driver): `--use-angle=gles --use-webgpu-adapter=opengles
--enable-features=WebGPUCompatibilityMode`, and the app must request
`featureLevel: "compatibility"` (our `?compat=1` shim, until wgpu grows
native compat support).
**Status:** track V3DV per Mesa release; compat mode is the Pi story for
the foreseeable future. FSD §5 now mandates compat-clean shaders.

### B5 — naga (native wgpu) accepts WGSL that Dawn (every browser) rejects
**Symptom:** all native tests green; every browser blank with
`mixing '*' and '^' requires parenthesis`.
**Cause:** the WGSL spec requires parentheses when mixing certain operator
classes; Dawn enforces it, naga doesn't. Our lattice hash compiled natively
and failed to even parse in the browser — the compute pipeline died
silently, poisoning normalization and export.
**Lesson:** *native tests passing says nothing about browser shader
compilation.* A browser smoke test belongs in CI (Playwright, FSD §7).
**Status:** fixed in `noise.wgsl`; keep shaders Dawn-strict.

### B6 — Linux-GLES Chromium cannot composite WebGPU canvases (Pi, and confirmed also Genio 720)
**Symptom:** rAF loop at 60 fps, `first frame presented` logged, zero
render errors — and a permanently white canvas. GPU process spams
`Could not find SharedImageBackingFactory … WebgpuSwapChainTexture`.
**Cause:** no EGLImage-backed shared-image path for WebGPU swapchain
textures on Linux GL (known upstream: chromium graphics-dev, "Linux and
ChromeOS woes: WebGPU/Compat vs SharedImage"). GPU *execution* is fine —
compute results and readbacks are correct — the frames just never reach the
compositor. Not present on x86 (desktop GL/Vulkan interop path exists).
**Workaround:** our **readback presentation fallback** (`?present=readback`):
render offscreen (rgba8unorm-srgb), `copy_texture_to_buffer`, `map_async`,
blit via 2D-canvas `putImageData`. One frame in flight; the loop self-paces.
30 fps @720p on V3D. Bonus: the same path powers native golden-image tests.
**Status:** remove the fallback (and reclaim vsync presentation) when the
upstream fix lands; re-test per Chromium release.

**Confirmed on the Genio 720 / Cortadodeck (Mali-G57), 2026-08, `diag/webgpu-flicker-trace`:**
same bug class, different error text — `SharedImageManager::ProduceSkia:
Trying to Produce a Skia representation from a non-existent mailbox`,
**12,252 occurrences in one session's Chromium log**, one per rendered
frame, forever. Every JS-visible signal stayed clean throughout (`first
frame presented`, steady 60fps, zero `on_uncaptured_error`) — this is
*exactly* the "a running render loop is not visible output" trap this doc
already names below, and it cost real time again: earlier work this same
investigation reported the plain (non-readback) swapchain path as
"confirmed healthy independently" based only on those JS-visible signals
and `Page.captureScreenshot` (itself unreliable here, B12) — both of which
this bug is specifically invisible to. Only a **real compositor screenshot**
(`grim`, run directly on the board — `Page.captureScreenshot` is a
different, separately-broken mechanism, see B12) showed the actual blank
canvas and made it undeniable. **`grim` works reliably here and is the
correct tool for any future pixel verification on this hardware** —
install on demand: `nix --extra-experimental-features "nix-command flakes"
shell nixpkgs#grim -c grim output.png` (needs `XDG_RUNTIME_DIR=/run/user/0
WAYLAND_DISPLAY=wayland-1`).

**Fixed the resulting real deployment gap:** `readback` was previously
`true` only when the URL literally contained `present=readback` — meaning
loading the app with just `?compat=1` (the flag actually required to get
*any* working adapter on this hardware, B4) showed a permanently blank
canvas with **no indication anything was wrong**, to any real user, by
default. `run()` (`crates/burysu-wasm/src/lib.rs`) now defaults `readback`
to `true` whenever `compat=1` is present too, not just an explicit
`present=readback`; `present=direct` opts back into the swapchain path for
configurations where it's known to work (desktop SwiftShader/compat
testing, which never showed this bug — `graphics-dev` describes it as
specific to the Linux GL interop path compat mode selects on these boards).
**Verified via `grim`:** `?compat=1` alone now renders correctly on the
Genio 720, where it previously rendered nothing.

### B7 — V3D misreads multi-slot uniform structs in fragment & compute stages
**Symptom:** the f32 half of our noise params came back as bit-cast copies
of the u32 half (denormals like `3.2e-43`); a fragment shader read
`sun.y = 2.0` from a member that held `0.65`.
**Cause (empirical):** uniform-struct members past the first 16-byte slot
alias back to slot 0 in fragment and compute stages (diag t21, t25). Vertex
stages read the same structs correctly (t22, t24). Root cause presumably in
the ANGLE/Tint GLSL emission × V3D driver combination; invisible on x86 and
SwiftShader.
**Workaround:** compute parameters moved to a **read-only storage buffer**
(storage reads are correct in every stage we tested).

### B8 — some multi-member uniform structs silently kill V3D vertex draws
**Symptom:** valid pipeline, no validation errors, uniforms verified
byte-correct via readback — and zero fragments emitted. The hardest bug of
the batch: every individual feature (indexed draws, vertex texture fetch,
uniforms after a mat4, interstage structs, two dispatches per pass…) passed
in isolation (diag t1–t24); only shapes close to the real shader failed
(t11/t14/t27a/t28a). A `mat4x4` member is one trigger but not the only one.
**Workaround (the "paranoid layout", diag t30 validates it):**
- every uniform block is a **single vec4**;
- the mvp matrix travels as a **4×1 rgba32float texture**, rebuilt with
  `textureLoad` in the vertex shader;
- the fragment stage binds **no uniform blocks at all** (sun folded into
  per-vertex lighting).
Costs nothing on other platforms; codified in the `terrain.wgsl` header.
**Status:** needs a minimal upstream repro against Mesa/ANGLE at some
point; our diag page is most of the way there.

### B9 — wgpu's browser backend gaps (all platforms)
- `Queue::on_submitted_work_done` is literally `unimplemented!()` in
  wgpu 24's WebGPU backend — panics at runtime, cascading into RefCell
  poison. Portable fence instead: copy 8 bytes to a MAP_READ staging buffer
  and await `map_async` (resolves only after prior queue work completes).
- Browser-side validation errors are swallowed by wgpu's error scopes —
  nothing in the console. Install `device.on_uncaptured_error` and log
  (done in `burysu-wasm`); without it, B7/B8-class bugs are undetectable.
- Futures returned from renderer methods must be `'static` (no `&self`
  borrows) or the rAF loop's `RefCell` re-borrow panics.

### B10 — every GPU-mutating edit races the render loop, not just boot (Mali-G57 / Genio 720)

**Symptom (`diag/webgpu-flicker-trace` investigation, 2026-08):** on the
Cortadodeck 720 board, a scene that renders correctly at boot would, after a
preset click / slider drag / sky edit / paint stroke, briefly show a
"lighting artifact," then flatten to a plane, then lose the terrain
entirely — a three-stage collapse, not a single glitch frame. Reproduced
both hands-off (nothing but boot) and interactively (any edit), non-
deterministically.

**Cause:** every mutation in the app funnels through exactly one choke
point, `App::after_change()` (`crates/burysu-wasm/src/lib.rs`) →
`Renderer::sync_scene()`, which submits fresh GPU work (terrain
regenerate/erosion/beach, the sky-LUT chain) and returns immediately — it
does not wait for any of it to land. The `requestAnimationFrame` render
loop (`start_surface_loop`, and independently `start_readback_loop` for the
B6 fallback) runs on its own schedule with **zero knowledge that a mutation
just happened**, and keeps sampling `hm_texture`/`norm_buf`/the skyview LUT
every tick regardless. On core WebGPU backends the queue's same-timeline
ordering guarantee papers over this completely; on this Dawn/Mali
GLES-compatibility-mode combination — which requires Dawn to *synthesize*
`glMemoryBarrier` calls in software rather than relying on native pass
barriers — that guarantee is demonstrably unreliable (see B5/B7/B8, and the
7 separate instances of this exact hazard class found and fixed earlier in
the same investigation: chained compute dispatches sharing one pass,
missing fences between separate `queue.submit()` calls, the sky-LUT's
render-to-texture-then-sample chain, the native paint-stroke path). A
*single* instance of this — the very first boot-time generation — had
already been fixed with an explicit `wait_idle().await` before the render
loop starts. Every subsequent edit for the rest of the app's life recreated
the identical, still-unguarded race: reading a torn heightmap explains the
lighting artifact (bad normals), reading it with a stale/mismatched
min-max norm buffer explains the flattening, and a fully degenerate
min==max explains the disappearance (NaN/zero displacement, culled).

A full sweep of both crates (`grep` for every `self.renderer.<mutating
method>` call site in `burysu-wasm`, and every caller of `regenerate`/
`apply_erosion_filter`/`erode`/`beach`/`import_heightmap`/
`write_environment` in `burysu-gpu`) confirms `after_change()` is the
*only* non-boot entry point — there is no other GPU-mutating path to find.

**Fix:** `App` gained `render_gate: bool` + `render_gate_epoch: u32`.
`after_change()` arms the gate on every call (bumping the epoch) and spawns
two futures: one that clears it when `Renderer::wait_idle()` resolves, one
that clears it after a 2500ms safety timeout (mirrors the existing
JS-side `waitIdle()` race — a fence that never resolves, e.g. a lost
device, must freeze rendering for at most this long, not forever). The
epoch stops a stale timeout from clearing a gate a *later* edit just armed.
Both `start_surface_loop` and `start_readback_loop` check the gate each
tick and skip presenting/blitting while it's set — the compositor or 2D
canvas simply keeps showing the last good frame instead of a torn one.

**Verification:** rebuilt, launched real Chromium on the board against the
actual Mali-G57/Dawn/GLES stack (see B11/B12 for what it took to get a
working session), then drove two rapid-fire UI stress bursts over the
DevTools protocol — 8 scene-preset switches, then 16 mixed terrain/
noise-kind/land-shape/material/water clicks ending on the Moonscape/
DiamondSquare path — at 40–50ms between actions (no settle time at all,
well past anything a human would produce) with screenshots at 6
checkpoints from immediately-after-burst through +3.3s of settling. Zero
console errors or exceptions; zero visible corruption at any checkpoint,
either burst.

**Status:** fixed on `diag/webgpu-flicker-trace`, uncommitted. Given B10 is
provably the only remaining unguarded GPU-mutation path (the sweep above),
and native GLES testing (same investigation, `examples/gles_stress.rs`, 600
rounds including under concurrent GPU load) found zero raw compute-level
corruption on this exact driver, B10 is the strongest candidate yet for
having *been* the investigation's residual ~25% autonomous-failure rate,
not just another layer narrowing it — though a non-deterministic bug is
never provably closed by a finite stress test.

**Update (same investigation, immediately after):** `Renderer::wait_idle()`
— the fence `render_gate` depends on — turned out to have two of its own
gaps, found by inventorying *every* `queue.submit()` in `burysu-gpu` and
checking each is covered:
- `Vegetation::place()` (`crates/burysu-gpu/src/veg.rs`) is its own
  `queue.submit()`, entirely uncovered — a torn read of `args_buf` (the
  `drawIndexedIndirect` arguments `draw()` issues every frame) is the same
  hazard class again, just in a third subsystem. Fixed with a
  `Vegetation::fence()` (needed `args_buf` to gain `COPY_SRC`, same as
  B10's original sky-LUT fix needed it on the LUT texture) and added to
  `wait_idle()`.
- `self.noise.fence()` — the terrain half of `wait_idle()` — fenced on
  `minmax_buf`, which is `generate()`'s *own* internal compute output, not
  what the render pass samples. `sync_to_texture()` is a *separate*,
  *later* submission that copies the result into `hm_texture`/
  `ridge_texture`/`norm_buf` — and Dawn has no reason to barrier those
  textures just because an unrelated later operation read `minmax_buf`.
  **A fence only proves what it itself reads; proving a different resource
  in the same subsystem landed proves nothing about the one that matters.**
  Fixed with `Renderer::terrain_texture_fence()`, which reads one texel
  each of `hm_texture`/`ridge_texture` plus `norm_buf` directly (needed
  `COPY_SRC` added to `create_hm_texture`'s usage flags).

**Re-verification:** 20 consecutive fresh hands-off boots (`Page.navigate`
+ screenshot via `?present=readback`, zero interaction) — 20/20 clean,
zero console errors. For comparison, the *previous* checkpoint on this
exact hands-off-boot test (before this update, `wait_idle()` still fencing
the wrong terrain resource) was 6/8 (75%). This is the first checkpoint in
the whole investigation with a clean batch at this sample size.

**Second update, immediately after (rule 5 applied to its own fix):**
`Vegetation::fence()` above had the identical mistake in miniature —
`place()`'s compute pass writes *both* `args_buf` and `instance_buf` (the
per-instance transforms `draw()`'s vertex stage reads), but the fence only
read `args_buf` back. Writing two resources from one compute pass doesn't
mean a fence on one of them proves the other landed. Fixed: `fence()` now
copies from both (`instance_buf` gained `COPY_SRC`). Re-verified: 10 more
hands-off boots (10/10 clean, unaffected as expected — the default boot
scene has no vegetation) plus a vegetation-cycling stress burst (12 rapid
preset switches alternating vegetation on/off, forcing a fresh
`PlacementKey` most clicks) — clean, zero errors.

**Third round of verification — every remaining structural path exercised:**
heightmap-size switching (256²↔512², which rebuilds `hm_texture`/
`ridge_texture` from scratch plus all three dependent bind groups —
terrain, terrain-shadow, vegetation — interleaved with preset changes,
zero settle time) came back clean, zero console output of any kind. A
60-action fully-randomized soak (seeded, covering every category at once:
scene presets, both sizes, all 4 noise kinds, all 6 land shapes, all 4
materials, water) with a screenshot checkpoint every 10 actions plus a
final settle — 0 `NOT_FOUND` (every button resolved), 0 exceptions, every
one of 7 checkpoints visually correct across a wide range of genuinely
different scenes (islands with internal lakes, a lit water surface with
sun-glitter reflections, a lava-glowing volcano crater, ridged/DiamondSquare
terrain in different materials).

### B11 — `navigator.gpu` is silently absent when the page isn't a secure context

**Symptom:** all four of B4's compat-mode flags applied
(`--use-angle=gles --enable-unsafe-webgpu --use-webgpu-adapter=opengles
--enable-features=WebGPUCompatibilityMode`), `chrome://gpu`-equivalent
(`SystemInfo.getInfo` via CDP) reports `"webgpu": "enabled"` and a correct
Mali-G57/ANGLE adapter — yet `navigator.gpu` is `undefined` in the page,
`boot()`'s `if (!navigator.gpu)` branch fires, and the app never even
fetches the `.wasm` binary (silently — `bootError` is a store, not a
console message, so nothing prints).

**Cause:** WebGPU is a powerful-feature API gated on secure contexts like
any other (HTTPS or `localhost`), independent of every GPU-process/Dawn
flag. Serving the app from a LAN IP (`http://10.0.0.135:8080/`, a
convenient way to develop against the board from a desktop) is *not* a
secure context, so Blink strips `navigator.gpu` from the page before any
of the WebGPU-specific flags are even consulted. This is orthogonal to B1
(the Linux-Chromium-ships-WebGPU-disabled wall) and easy to mistake for a
Mali/driver problem, since the GPU process itself initializes fine.

**Workaround:** add `--unsafely-treat-insecure-origin-as-secure=<origin>`
(exact scheme+host+port, e.g. `http://10.0.0.135:8080`) to the Chromium
command line. Serving from `localhost` on the device itself sidesteps this
entirely, at the cost of having to get the build onto the device first.

**Status:** permanent (working as designed, upstream); document the flag,
don't chase it as a bug.

### B12 — `Page.captureScreenshot` over CDP is unreliable for a real WebGPU swapchain on Wayland/Mali

**Symptom:** with the app genuinely running — `burysu: first frame
presented` logged, steady 60fps, zero render errors, the physical panel
correct — `Page.captureScreenshot` over the DevTools protocol returns a
uniformly blank white image, every time, indefinitely.

**Cause:** presumed the same family of issue as B6 (no reliable
EGLImage/shared-image path from a GPU-composited WebGPU canvas back through
Chromium's own software screenshot-capture path on Linux/Wayland) — B6 was
about the compositor never receiving the frame at all; this is about
DevTools' *own* capture mechanism, a separate code path, also not
receiving it, even though the compositor clearly did (the panel is
correct). Not investigated further at the Chromium-internals level; noted
as a tooling trap so it isn't mistaken for a render bug during future CDP-
driven testing.

**Workaround:** the app's own `?present=readback` fallback (B6) renders
offscreen and blits via a plain 2D-canvas `putImageData` — an ordinary
raster surface, which `Page.captureScreenshot` *does* capture correctly.
Use `?present=readback` for any CDP-screenshot-based verification on this
platform, independent of whether B6 itself is relevant to what's being
tested.

**Status:** tooling limitation, not an app bug. Verify the real swapchain
path via console signals (first-frame marker, steady fps, zero errors) and
the readback path via pixels.

## Testing traps that cost us real time

- **A running render loop is not visible output.** 60 fps HUD + zero errors
  coexisted with a blank screen for two whole milestones. Verify pixels:
  scrot + crop + pixel-variance check, or the offscreen readback test
  (`tests/render_offscreen.rs`).
- **Adapter selection is a trap under `--use-webgpu-adapter=opengles`:**
  a plain (core) `requestAdapter()` returns *SwiftShader*, and only
  `featureLevel: "compatibility"` returns V3D. Our first bisect ran
  entirely on SwiftShader and "passed" everything. Fingerprint the adapter
  by limits (`maxTextureDimension2D`: 4096 = V3D, 8192 = SwiftShader) —
  info fields are blank in compat mode.
- Headless Chromium: WebGPU canvases screenshot blank (compositing
  artifact), `--virtual-time-budget` stalls `requestAdapter`, and hardware
  Vulkan is unavailable — headless is only good for console-marker smoke
  tests on SwiftShader.
- `xdotool key --window` (XSendEvent) is ignored by Chromium; focus the
  window and use plain `xdotool key` (XTEST).
- snap quirks (x86): private `/tmp` (outputs vanish), hidden dirs invisible
  to `--user-data-dir` (SingletonLock collisions), `pkill -f <pattern>`
  matching the SSH command's own shell.

## Rules we now build by

1. Shaders are written Dawn-strict and V3D-paranoid (single-vec4 uniform
   blocks, matrices via texture, storage buffers for compute params) — the
   constrained platform sets the dialect, everyone else runs it for free.
2. Every claim of "it renders" is backed by pixels, not frame counters.
3. `app/diag.html` rides along in the repo: before blaming our code on a
   new device, run the bisect and read the console.
4. **The render loop must never sample a resource a mutation just submitted
   a write to, without an explicit wait between them (B10).** Do not rely
   on WebGPU's same-queue ordering guarantee alone on this class of
   GLES-compatibility backend — it is implemented as software-synthesized
   barriers (Dawn's own docs call implicit device synchronization
   "heavy-handed"), and this investigation found it unreliable at three
   different granularities (intra-pass, cross-submission, cross-render-pass
   sampling) before finding it unreliable at a fourth (mutation vs. an
   independently-scheduled render loop). Every GPU-mutating entry point
   funnels through one choke point on purpose (`after_change()`) specifically
   so a single gate can guard all of them — keep it that way; a second
   mutation path that bypasses it silently reopens B10.
5. **A fence proves only what it itself reads.** `wait_idle()` fenced
   `minmax_buf` believing it thereby proved `hm_texture` had landed — two
   different resources, written by two different submissions, in the same
   subsystem. It didn't. Before trusting a fence to guard resource X,
   confirm the fence's own copy/read touches X, not a sibling that merely
   happens to be produced around the same time.

## WGSL house rules

Distilled from the bug catalog above plus a spec audit. Every one of these has
either already bitten us or is the same shape as something that has.

4. **Never call `pow` with a base that can reach zero.** WGSL specifies `pow`
   as computed via `exp2(y * log2(x))`, and `log2(0)` is −∞ — which the
   Finite Math Assumption converts into an *indeterminate value*, permitted to
   be anything and permitted to differ between two evaluations of the same
   expression. Write `pow(max(x, 1e-8), y)`, or use algebra: `x * x` and
   `x * sqrt(x)` are both cheaper than `pow` as well as safer. A negative base
   is outside the domain entirely.
5. **`smoothstep` edges always ascend**; write descending ramps as
   `1.0 - smoothstep(lo, hi, x)`. Note the reason, because it generalises:
   WGSL itself only makes `edge0 == edge1` indeterminate, but implementations
   lower `smoothstep` onto the HLSL/GLSL intrinsic, and *those* languages
   declare reversed edges undefined. **Any builtin whose backend counterpart
   has a narrower domain can be UB in practice while looking defined in the
   spec.**
6. **Parenthesise every `&`, `^`, `|`, `<<`, `>>` operand that is not a bare
   identifier, literal, index or unary expression** — and never chain `<<`,
   `<` or `==` with itself. This is a grammar consequence, not a style
   preference: bitwise expressions take *unary* operands, so `a * b ^ c` and
   `a + b & c` cannot parse at all. naga accepts some of these; Dawn does not
   (bug B5).
7. **Compute workgroups are 8×8 (64 invocations).** Compatibility mode's
   *default* limit is 128, not 256, and so is the per-dimension maximum. Every
   kernel is 8×8 or smaller, and the reduction that genuinely wants a wide
   workgroup uses 128. We used to ship 16×16 (256) and a 256-wide reduction,
   which worked on the Pi only because its adapter reported above the floor —
   an accident, not a guarantee. `burysu_gpu::compat_limits()` now *requests*
   the compatibility floor, so a kernel that outgrows it fails to create its
   pipeline on the desktop, where someone will see it.
8. **No `var<storage>` reachable from a `@vertex` entry point.**
   `maxStorageBuffersInVertexStage` is **0** in compatibility mode, and the
   effective limit is the *minimum* of that and the per-stage limit — so
   raising `max_storage_buffers_per_shader_stage` cannot buy vertex access.
   wgpu 24's `Limits` has no field for it, so nothing catches this: it
   validates natively, passes every test, and draws nothing on the Pi.
9. **Derivatives go in uniform control flow.** naga compiles fragment
   uniformity analysis out entirely (`DISABLE_UNIFORMITY_REQ_FOR_FRAGMENT_STAGE`);
   Dawn makes a violation a shader-creation error. So `fwidth`, `dpdx`,
   `dpdy` and `textureSample` under a varying-dependent branch pass every
   native test and blank the browser. Hoist them above the branch, or use
   `textureSampleLevel` / `textureSampleGrad` / `textureLoad`, which carry no
   uniformity requirement. Compat additionally forbids the `*Fine` variants.
10. **One stage owns gamma, and it is named.** The pipeline works in linear
   light and the sRGB transfer function must be applied exactly once. An
   `-srgb` target does it in hardware; a canvas cannot, because
   `getPreferredCanvasFormat` is specified to return only `rgba8unorm` or
   `bgra8unorm` and there is no sRGB canvas format in WebGPU at all. **The
   obvious workaround — an sRGB *view* via `viewFormats` — is unavailable
   here:** a view differing only in sRGB-ness requires the
   `core-features-and-limits` feature, and compatibility mode is defined as
   having no features. So the shader encodes when the target will not
   (`shader_must_encode`, env texel 7). Every colour literal in a shader, and
   every clear value, is therefore linear.
11. **Bit-identical CPU/GPU hashing means integer operations only.** No
   floats, no transcendentals, and scale by a power-of-two reciprocal rather
   than dividing — WGSL guarantees division only to 2.5 ULP, `sqrt` is not
   correctly rounded, and `sin`/`cos` carry an absolute error of 2⁻¹¹, about
   half the mantissa.
12. **Guard every division and every `normalize`.** `normalize` of a
   zero-length vector is out of domain, hence indeterminate. `clamp` with
   `low > high` is unspecified between two different formulations.
13. **A shader defends its own invariants.** Relying on a clamp several crates
   away means the guarantee is invisible at the point that needs it.
