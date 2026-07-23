# WebGPU platform notes — bugs found and what they taught us

Everything below was hit while bringing M0/M1 up on our two reference
machines (2026-07). Each entry: symptom → root cause → workaround → status.
Companion docs: [pi5-findings.md](pi5-findings.md) (Pi deep-dive with
screenshots), `app/diag.html` (the 30-test WebGPU bisect that isolated the
driver bugs — open it on any suspect device, results print to the console).

## The two platforms at a glance

| | x86_64 desktop (RTX 3080 Ti, snap Chromium) | Raspberry Pi 5 (V3D, upstream Chromium 151) |
|---|---|---|
| WebGPU enabled by default | no — flags required | no — flags required |
| Core WebGPU (Vulkan) | blocked by packaging (B2) | blocked by driver (B4) |
| Working adapter today | SwiftShader (software) | V3D via **compatibility mode** (GLES) |
| Canvas presentation | works | broken (B6) → readback fallback |
| Uniform buffer semantics | correct | two silent driver bugs (B7, B8) |
| Terrain lab result | renders, ~30 fps softwareº | renders, 30 fps @720p on hardware |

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

### B6 — Linux-GLES Chromium cannot composite WebGPU canvases (Pi)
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
