# Pi 5 Findings (M0 spike) — 2026-07-23

- Hardware: Raspberry Pi 5 Model B Rev 1.0, **8 GB** RAM (note: FSD budgets
  target the 4 GB model; memory numbers below are informative, not the gate),
  SD card 4 GB, cooling not verified (no throttling observed).
- OS / kernel: DietPi (Debian 13 trixie), 6.18.33+rpt-rpi-2712
- Mesa: 26.1.2-1~bpo13+1 (trixie-backports; behavior identical on 25.0.7 rpt)
- Browsers tested: distro Chromium 146.0.7680.153 (Debian/RPi build) — **fails**;
  upstream Chromium 151.0.7922.34 (Playwright build, linux-arm64) — **works**
- vulkaninfo summary: `V3D 7.1.7.0`, driverName `V3DV Mesa`
- WebGPU adapter: V3D hardware via **compatibility mode (GLES backend)**;
  adapter info fields are blank, identified by limits fingerprint
  (`maxTextureDimension2D=4096` = V3D; SwiftShader reports 8192)
- fps @1280×720: **60 fps (16.7 ms/frame), vsync-capped**, sustained 3 min,
  0 render errors; temp 47.2 → 50.5 °C, `throttled=0x0`
- First frame: ~260 ms after page JS start (~82 ms after adapter acquired)
- Memory: system used 1322 → 1862 MB with browser+app running (browser binary
  itself lived in tmpfs for this test, which inflates the delta)
- Verdict vs FSD §5 budgets: **confirmed — proceed to M1**, with the
  compatibility-mode amendments below.

## The one-sentence result

Hardware-accelerated WebGPU **executes** on Pi 5 today through Chromium's
**WebGPU compatibility mode** (Dawn on OpenGL ES over the mature V3D GLES 3.1
driver) in an **upstream-configured Chromium** — but **canvas presentation
does not**: see the correction below. The core Vulkan path and the distro
browser are both dead ends for now.

## ✅ Resolution (M1): readback presentation + driver workarounds = 30 fps on V3D

The gaps below are now mitigated and terrain renders on Pi hardware:
**V3D compat adapter, 1280×720, 30 fps (33 ms/frame)** via the readback
presentation fallback (`?present=readback`), with GPU compute noise
(≤1 frame per 512² regen) and wireframe both verified by screenshot.
SwiftShader floor on the same setup: 12–13 fps. Launch recipe:

```sh
chrome --use-angle=gles --enable-unsafe-webgpu --use-webgpu-adapter=opengles \
  --enable-features=WebGPUCompatibilityMode \
  'http://<host>:8080/?compat=1&present=readback'
```

The journey in five frames (all captured from the Pi's monitor via scrot):

| | |
|---|---|
| ![blank canvas](img/m1-blank-canvas.jpg) | **The white void** — 60 fps HUD, zero errors, zero pixels: Linux-GLES Chromium can't composite WebGPU canvases |
| ![first light](img/m1-readback-first-light.jpg) | **First light** — readback fallback delivers the clear color; the V3D draw still produces nothing |
| ![SwiftShader terrain](img/m1-terrain-swiftshader.jpg) | **First terrain** — app + fallback proven on SwiftShader (12 fps) |
| ![V3D terrain](img/m1-terrain-v3d.jpg) | **V3D hardware** — 30 fps after the uniform-layout workarounds below |
| ![wireframe](img/m1-wireframe-v3d.jpg) | **Wireframe nav view** on V3D |

### V3D driver bugs found (and the layout rules that dodge them)

Isolated with the self-checking WebGPU bisect in `app/diag.html` (t1–t30) —
run it on any suspect device; each test prints pass/fail to the console:

1. **Multi-slot uniform structs are misread in fragment and compute
   stages** — members past the first 16-byte slot alias back to slot 0
   (diag t21, t25: the f32 half of the noise params came back as bit-cast
   copies of the u32 half). Fix: noise params moved to a read-only
   **storage buffer**; storage reads are correct everywhere.
2. **Several multi-member uniform-struct shapes silently kill vertex
   draws** (no validation errors — the pipeline is "valid", fragments just
   never appear; diag t11/t14/t27a/t28a). A mat4x4 member is one trigger
   but not the only one. Fix: every uniform block is a **single vec4**, and
   the mvp matrix travels as a **4×1 rgba32float texture** read with
   `textureLoad` in the vertex shader (diag t30 validates the full design).
3. The fragment stage now binds **no uniform blocks at all** (sun applied
   per-vertex; normals are per-vertex anyway).

These rules cost nothing on desktop (native tests still pass bit-identical)
and are documented in the `terrain.wgsl` header.

## Historical: the blank-canvas investigation (M1)

The fps/console numbers below are real GPU work (compute kernels validate
against the CPU reference, buffer readbacks return correct data, the render
pass runs at 60 Hz) but **none of it ever reached the screen**. Every
configuration tested (compat/V3D, SwiftShader, Vulkan-composite,
`--disable-gpu-compositing`) leaves the canvas white, with the GPU process
logging:

```
Could not find SharedImageBackingFactory with params:
usage: …|WebgpuRead|WebgpuSwapChainTexture|WebgpuWrite, format: RGBA_8888
```

Chromium on Linux-GLES has no shared-image backing for WebGPU swapchain
textures yet (needs EGLImage-backed shared images; discussed in
[chromium graphics-dev: "Linux and ChromeOS woes: WebGPU/Compat vs
SharedImage"](https://groups.google.com/a/chromium.org/g/graphics-dev/c/kwV8-rK_AbM)).
Desktop presentation (including SwiftShader) is unaffected — verified
rendering + working PNG export there.

Lessons + consequences:
- **A running rAF loop, 60 fps HUD, and `first frame presented` are not
  evidence of visible output.** Verification must screenshot actual pixels
  (scrot + canvas-region pixel check, as now done).
- Pi visual output needs one of: (a) the upstream Chromium fix landing, or
  (b) an app-side **readback presentation fallback** — render to an
  offscreen texture, map to CPU, blit via 2D-canvas `putImageData`.
  **Option (b) is now implemented** (`?present=readback`) and delivers
  30 fps at 720p on the V3D compat adapter (see Resolution above).
- Dawn parses WGSL strictly to spec (e.g. mixing `*` and `^` without
  parentheses is an error) while native naga accepts it — native tests
  passing does not mean the browser will even compile the shader. A
  browser-side smoke test belongs in CI eventually (Playwright, FSD §7).

## Why core WebGPU fails (and will keep failing for a while)

Dawn's Vulkan backend hard-requires `shaderUniformBufferArrayDynamicIndexing`
and `shaderSampledImageArrayDynamicIndexing`
(`dawn/native/vulkan/PhysicalDeviceVk.cpp`). V3DV reports all four
`shader*ArrayDynamicIndexing` features as `false`, on both Mesa 25.0.7 and
26.1.2 — a driver/hardware gap, not a version lag. Result: the V3D Vulkan
adapter is rejected at enumeration, regardless of flags.

The distro Chromium (146, Debian/RPi packaging) fails harder: Vulkan rejected
as above, SwiftShader not bundled (stripped by packaging), GLES backend
unavailable → `requestAdapter()` returns null for every configuration we
tried, including `--use-webgpu-adapter=swiftshader`.

## The working recipe

```sh
# upstream chromium (Playwright CDN publishes linux-arm64 zips, ~200 MB)
curl -L -o cr.zip https://cdn.playwright.dev/builds/chromium/1234/chromium-linux-arm64.zip
unzip cr.zip
chrome-linux/chrome \
  --use-angle=gles \
  --enable-unsafe-webgpu \
  --use-webgpu-adapter=opengles \
  --enable-features=WebGPUCompatibilityMode \
  'http://<host>:8080/?compat=1'
```

All four pieces are required:

| Piece | Why |
|---|---|
| upstream build | distro build lacks the Dawn GLES backend and SwiftShader |
| `--use-angle=gles` | Pi has no desktop GL; without it the GPU process fails `eglInitialize` and everything lands on software paths |
| `--use-webgpu-adapter=opengles` + `WebGPUCompatibilityMode` | expose the GLES-backed compat adapter |
| `?compat=1` (app-side shim) | wgpu requests a core adapter by default; the shim forces `featureLevel: "compatibility"` in `requestAdapter()`. Track wgpu upstream compat-mode support to remove it. |

SwiftShader control run (software floor): 17–19 fps at 720p in one
configuration, vsync-capped 60 fps in another — usable as a fallback but not
as the product experience.

## Compat adapter limits that constrain the design

Features (6): `float32-blendable`, `texture-compression-astc`,
`texture-compression-etc2`, `texture-compression-astc-sliced-3d`,
`texture-component-swizzle`, `dual-source-blending`.

Key limits (full JSON in the page's "Adapter limits" expander):

| Limit | Value | Consequence |
|---|---|---|
| maxTextureDimension2D | 4096 | heightmaps/render targets cap at 4096² on Pi |
| maxUniformBufferBindingSize | 64 KB | fine for our uniform layout |
| maxStorageBufferBindingSize | 128 MB | bounds compute scratch buffers |
| maxComputeWorkgroupSizeX/Y | 256 | M1 noise kernels: use ≤16×16 workgroups |
| maxComputeInvocationsPerWorkgroup | 256 | same |
| **maxStorageBuffersInVertexStage** | **0** | no storage buffers in vertex shaders — heightmap-as-texture displacement (current design) is the right pattern; storage textures in vertex are OK (8) |
| maxStorageBuffersInFragmentStage | 4 | note for the progressive renderer |
| maxBufferSize | 2 GB | non-issue |

Compatibility mode also carries API restrictions beyond limits (e.g. around
texture view aliasing and cube arrays); M1+ WGSL should be written
compat-clean and CI-validated against these limits.

## Amendments adopted into FSD §5 / §9

1. Pi tier targets **WebGPU compatibility mode**; all shipped shaders must be
   compat-compatible. Desktop tiers may use core features behind capability
   checks.
2. Pi deployment requires an upstream-configured Chromium until either V3DV
   implements `shader*ArrayDynamicIndexing` (→ core path) or distro Chromium
   ships the Dawn GLES backend + compat mode. Revisit each Mesa/Chromium
   release.
3. `requestAdapter` fallback ladder in the app: core → compatibility →
   SwiftShader (with a visible "software rendering" notice).

## M1 checkpoint (NFR-4), same setup — 2026-07-23

Seeded 512² generation on the Pi, measured from keypress to GPU-fence
resolution (`burysu: regen …` console lines), still at 60 fps vsync with
0 panics/render errors, 48 °C:

| Kind | 512² regen |
|---|---|
| fBm / Ridged / Billow (WGSL compute) | ≤ 1 ms reported* |
| DiamondSquare (CPU WASM + upload) | 14 ms |

\* the map_async-based fence may resolve optimistically fast on Dawn's GLES
backend; even taking a full frame (16.7 ms) as the upper bound, NFR-4
(≤ 1 s) passes with ~60× headroom.

- `dietpi` user must be in `render` + `video` groups (was not by default —
  without it V3DV silently disappears and only llvmpipe enumerates).
- `mesa-vulkan-drivers` was not installed by default on DietPi.
- lightdm autologin was enabled for the spike
  (`/etc/lightdm/lightdm.conf.d/50-burysu-autologin.conf`).
- Upstream Chromium was unpacked to tmpfs (`/dev/shm/burysu-cr`) because the
  4 GB SD card has no room; it evaporates on reboot.
