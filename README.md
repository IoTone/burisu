# burysu

A remake of the spirit of **KPT Bryce** — the beloved 1990s 3D landscape
generator — built in Rust, compiled to WASM, rendered with WebGPU, and
running entirely in the browser. A Raspberry Pi 5 with 4 GB of RAM is a
first-class, release-gating target: if it doesn't run there, it doesn't ship.

![The burysu workspace on Raspberry Pi 5 hardware](docs/img/m4-workspace.jpg)
*The workspace running on a Pi 5's own V3D GPU: Create/Edit/Sky palettes,
context-sensitive preset rail, live viewport, status bar.*

## References

- KPT Bryce: https://en.wikipedia.org/wiki/Bryce_(software)
- Bryce 7 Pro / UltraScenery 2: https://www.daz3d.com/bryce-7-pro
- A video of Bryce 1: https://www.youtube.com/watch?v=MY8GPU5osx4

## Requirements

- Deploy in the browser
- Has basic generative terrain generation
- Has nice UX similar to the original Bryce
- Can run on a low scale Raspi5 or similar in 4GB ram or less
- Use Browser WebGPU

## Features

### Terrain
- Four generators — ridged multifractal, fBm, billow, diamond-square —
  computed in WGSL compute shaders (validated bit-close against CPU
  references), regenerating live as you drag sliders.
- **Erosion filter**: branching gullies and ridges, evaluated per point in a
  single compute pass — no simulation, no droplets. Seven sliders, each one
  kept because it measurably changes the picture across its whole range. It is a *filter*, so it
  applies over any generator or an imported heightmap, and it is
  non-destructive: the parameters live in the document and re-run after every
  regenerate, so dragging a slider never compounds and re-rolling the seed
  re-rolls the gullies. It also emits a ridge map, which the material uses to
  lay each preset's own sediment tone down the gully floors, at an opacity you
  control. Implements the technique in
  Rune Skovbo Johansen's [Fast and Gorgeous Erosion
  Filter](https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html).
  Gullies read best over a smooth base — 3–4 generator octaves.
- **Bedding**: flat-lying rock beds, terraced into the heights *before* the
  erosion filter, so gullies cut down through the benches rather than being
  laid over them. This is what a mountain is missing to be a mesa — fractal
  noise makes self-similar relief, and canyon country is not self-similar, it
  is stratigraphy. Three controls: amount, bed count (fewer means taller
  cliffs), and dip. Dip is the one that decides whether it reads as geology:
  level beds trace the terrain's own contours and look like a topographic map,
  and a few degrees of tilt turns the same bands into rock.
- **Erosion concentration**: which end of the hill the water works on. Alpine
  relief is cut from the top, where the ice and the runoff are; badlands and
  canyon country are cut from the bottom, where the base level is falling and
  the cliffs retreat upward. Mid-slope keeps the strength the slider says
  either way, so the control redistributes the carving rather than adding it.
- **Simulated erosion**: thermal (talus-gated) and hydraulic (simplified
  transport) GPU kernels, dialled as *amounts* rather than applied by repeated
  clicks — the passes live in the document and re-run over a fresh base, so the
  sliders go back down as well as up. **Brush sculpting** with shift+click
  (raise) / ctrl+click (carve); every stroke is an undoable command.
- 16-bit grayscale heightmap **PNG import/export**.

| ![Terrain Lab](docs/img/m4-terrain-lab.jpg) | ![Eroded terrain](docs/img/m3-eroded.jpg) |
|---|---|
| *Terrain Lab: generator stack + filters, viewport as live preview* | *After 3× hydraulic erosion — sediment fills the valleys* |

### Plants
- Grass, shrubs and trees, **placed and drawn entirely on the GPU**. A compute
  pass walks a jittered grid over the map, reads the finished heightmap, and
  appends what grows at each slot straight into the instance buffer — bumping
  the `instanceCount` word of that species' indirect-draw arguments as it goes.
  The render pass issues one `drawIndexedIndirect` per species and never learns
  how many plants it drew. Nothing is read back, nothing is uploaded per frame,
  and dragging the density slider costs one dispatch instead of pushing tens of
  thousands of transforms through the wasm boundary.
- Which species grow, and where, comes from the material preset and the ground:
  nothing takes root on rock, on a slope, or under water, and the windows echo
  the material's own so plants never stand on painted stone. So the document
  carries two numbers — how much and how big — and no transforms at all.
- Small solid meshes rather than alpha-tested billboards, because V3D has no
  hidden-surface removal: a discarded fragment costs exactly as much as a drawn
  one, so a cutout quad is more expensive than the geometry it stands in for.

### Atmosphere
- Analytic sky dome with a draggable **sun dome** widget, wind-scrolled 2D
  clouds, and distance fog. Four presets (clear-day, dusk, night, overcast)
  are starting points — the **Sky Lab designs every parameter**: sun
  brightness and color, horizon/zenith colors, fog color and density, and
  cloud coverage/scale/softness. Custom skies detach from their preset and
  save with the document.
- **Shadow mapping**: terrain and objects cast and receive sun shadows.
- One `set_sky` command relights the entire scene — sun, fog, sky, objects.

| ![Dusk](docs/img/m3-dusk.jpg) | ![Sky Lab](docs/img/m4-sky-design.jpg) |
|---|---|
| *Dusk preset* | *Sky Lab: custom clouds, fog, and sky colors* |

### Water
- Water is a **surface**, not a blue plane: the shader reads the terrain
  underneath each fragment and colours it by how deep the water is there, so
  shallows are green and the depths are nearly black, and raising the level
  darkens the whole lake rather than just moving its edge. Fresnel-weighted sky
  reflection (the same horizon-to-zenith ramp the sky dome draws, so the two
  cannot drift), sun glint, and crossing wave trains whose octaves fade out at
  the distance where they stop being resolvable — the horizon stays glassy
  instead of ringing with moiré.
- The surf line is the *horizontal* run to where the bed breaks the surface,
  not the depth: surf gathers on steep shores and a wide flooded flat stays a
  lagoon.
- The plane carries out past the terrain, so one object and one control is a
  lake below the ridges and a sea above them.

### Materials
- Four-layer procedural materials blended by altitude and slope windows;
  presets: verdant, desert, volcanic, arctic.

| ![Desert material](docs/img/m3-desert.jpg) | ![Material Lab](docs/img/m4-material-lab.jpg) |
|---|---|
| *Desert preset retracks eroded geometry automatically* | *Material Lab: layer windows visualized* |

### Scene & workspace
- Scene graph with terrain, water planes, ground plane, primitives
  (sphere/cube/cylinder/cone/torus), point lights, cameras — all placed,
  transformed, hidden, locked, duplicated, and deleted through undoable
  commands (depth 256).
- **Analytic click picking** (ray vs. exact shapes + heightfield march),
  selection highlighting, arrow-key nudging.
- **Starter scenes** in the Create rail — Alpine, Foothills, Red Canyon,
  Monument, Island, Fjord, Ashfields, Moonscape. The rail used to list the four
  generators, which is a menu of implementation details: "ridged multifractal"
  is not a place, and the settings that make a canyon a canyon are spread over
  four panels. Each preset is ordinary commands, so it lands as one undo step
  and every part of it is reachable by hand afterwards; the seed survives, so
  switching between them shows the same land under different conditions.
- Bryce-style workspace: three mode palettes, preset rail, full-screen
  **Labs** (live preview + Apply/Cancel via the undo stack), objects
  drawer, toasts, `?` shortcut overlay.
- **Autosave + crash recovery**: the scene autosaves to origin-private
  OPFS storage every 60 s and on tab-hide; after a crash, the next launch
  offers to restore.
- Documents save/load as versioned **`.burysu`** JSON.

![Crash recovery](docs/img/m4-recovery.jpg)
*The disaster drill: SIGKILL the browser, relaunch, restore the autosave.*

### Console & control language
- A **REPL console** (`` ` ``) and a **natural-language bar** (`/`) that both
  speak one command language: `terrain mountains scale=large`, `water
  level=deep`, `move #3 to 1 0 2`, `list`, `undo` — or just *"mountains and a
  lake at dusk"*. The natural-language tier is a keyword engine (no LLM,
  microseconds, zero RAM); optional LLM backends layer on top emitting the
  same DSL.
- **Semantic, scene-relative vocabulary**: `water level=valley_floor` resolves
  to the 30th percentile of the *actual* terrain heights, not a fixed number.
- **Camera flyby**: `orbit the scene`, `fly over the mountains`, `fly through
  the valley` — or the three buttons on the top bar. Catmull-Rom paths through
  control points a generator places, and the valley generator reads the terrain
  as displayed to find the low ground. Every path is lifted clear of the ground
  along the whole curve, not just at its keys: the valley path deliberately
  puts its keys in the lowest ground on the map, and the spline between two
  such points otherwise sails straight through the ridge between them.
- **Optional LLM tiers**, off by default and configured on the prompt bar. A
  tier only supplies *actions* in the same closed vocabulary; the reply is
  schema-validated in Rust before anything touches the scene and then compiled
  by the same deterministic code as the offline parser, so a bad model can be
  unhelpful but never wrong about your document. One repair retry, then Tier 0,
  which is always the floor. Your sentence and a two-line scene summary are all
  that leave the machine.
- **Macro recorder**: every discrete edit — typed, clicked, or applied in a lab
  — is echoed to a transcript you can **save as a replayable `.muse` script**
  and load back.
- **External control surface**: open the app with `?repl=ws://host:port` and an
  outside program drives the engine over WebSocket — one line in, one
  structured JSON result out (with the `created` ids to build-then-manipulate).
  Full protocol and vocabulary in [docs/CONSOLE.md](docs/CONSOLE.md).

### Engine
- Rust → `wasm32-unknown-unknown` with `wgpu`; the same crates run natively
  for headless GPU tests (noise/erosion kernels validated against CPU
  references, offscreen golden-pixel rendering).
- A frozen JSON **command/event/query API** (FSD §6.3) is the only way
  anything mutates the document — the Svelte UI speaks it today, the Muse
  natural-language assistant will speak it next (see
  [docs/ASSISTANT.md](docs/ASSISTANT.md)).
- Runs on the Pi 5's V3D GPU via WebGPU **compatibility mode** with a
  readback presentation fallback, and survives that driver's quirks by
  construction — see the war stories below.

## Getting started

Prerequisites: Rust (stable) with the `wasm32-unknown-unknown` target,
[wasm-pack](https://rustwasm.github.io/wasm-pack/), and Node ≥ 18
(`nvm install --lts` works; the build script finds nvm installs).

```sh
./scripts/build-web.sh                    # wasm-pack + vite build into app/dist (+ size gate)
python3 -m http.server -d app/dist 8080   # open http://localhost:8080
```

Development loop:

```sh
./scripts/check.sh    # full gate: fmt, clippy, tests, wasm build, size budget,
                      # headless-browser smoke test
cd app && npm run dev # Vite dev server for UI work (expects app/pkg from wasm-pack)
```

WebGPU on Linux Chromium is behind flags: enable `#enable-unsafe-webgpu`
(and `#enable-vulkan`) in `chrome://flags`.

### Raspberry Pi 5

The Pi needs an upstream-configured Chromium (the distro build has no
working WebGPU backend) and two URL parameters:

```sh
chrome --use-angle=gles --enable-unsafe-webgpu --use-webgpu-adapter=opengles \
  --enable-features=WebGPUCompatibilityMode \
  'http://<host>:8080/?compat=1&present=readback'
```

Full setup, measurements, and the reasons behind every flag:
[docs/pi5-findings.md](docs/pi5-findings.md) and
[bench/PI5-SPIKE.md](bench/PI5-SPIKE.md).

## Design

- [Functional Specification (FSD)](docs/FSD.md) — scope, requirements, architecture, budgets, risks
- [UX Plan](docs/UX.md) — design language, application anatomy, labs, flows, accessibility
- [Console & Control Language](docs/CONSOLE.md) — how to use the REPL, the full command vocabulary, `.muse` macros, and the WebSocket external-control protocol
- [Assistant Design](docs/ASSISTANT.md) — the "Muse": a REPL-first scene DSL (Poplog-inspired), text/STT intent parsing, tiered optional LLM backends, camera flyby
- [Implementation Roadmap](docs/IMPLEMENTATION.md) — stack decision, repo layout, milestones
- [WebGPU Platform Notes](docs/WEBGPU-PLATFORM-NOTES.md) — the bug catalog from bring-up: x86 vs Pi, driver bugs, workarounds, testing traps
- [Pi 5 Findings](docs/pi5-findings.md) — the Pi deep-dive with screenshots

## Status

| Milestone | | |
|---|---|---|
| M0 | Foundation & Pi 5 spike | ✅ |
| M1 | Terrain core (GPU noise, camera, PNG I/O) | ✅ |
| M2 | Document model, command API, undo, picking | ✅ |
| M3 | Sky, shadows, clouds, materials, erosion | ✅ |
| M4 | Svelte workspace, Labs, gizmos, autosave/recovery | 🔨 build complete; UX hallway test remaining |
| M4.6 | Landforms (bedding, concentration), water surface, debt paydown | ✅ |
| M4.7 | GPU-placed, indirectly-drawn vegetation | ✅ |
| M-AI | Muse assistant (Scene Intent DSL, REPL, LLM tiers) & flyby | 🔨 Tier 0, REPL, LLM tiers and flyby done; WebCodecs export remains |
| M5 | Progressive ray-traced final renderer | — |
| M6 | Hardening & 1.0 | — |

## Testing

See [FSD §7](docs/FSD.md#7-testing-strategy). In practice today: 38+ native
tests (unit, GPU-vs-CPU kernel validation on any adapter including CI's
lavapipe, offscreen pixel assertions), a headless-browser smoke test that
catches Dawn-only shader failures, and scripted-click verification on a
physical Pi 5 with screenshot pixel checks — because a running frame loop
is *not* evidence of visible output (we learned that the hard way).

## Known issues

- On Pi 5 / Linux-GLES, Chromium cannot composite WebGPU canvases yet, so
  the app presents through a readback path (`?present=readback`) at ~30 fps;
  native swapchain presentation returns when the upstream fix lands.
- The V3D driver misreads multi-slot uniform structs and silently drops some
  draws; all shipped shaders follow defensive layout rules
  ([details](docs/WEBGPU-PLATFORM-NOTES.md)). `diag.html` (served from the
  app) runs a 30-test WebGPU bisect on any suspect device.
- Hydraulic erosion is a simplified transport model (full water/sediment
  pipe model planned with renderer polish).
- Vegetation is not depth-sorted. Front-to-back ordering does matter on V3D —
  it has no hidden-surface removal — but a GPU radix sort per frame costs more
  than the overdraw it saves at this instance count. First thing to revisit if
  the scatter grows.
- Water does not refract what is under it — the bed's colour comes from the
  depth, not from reading the frame behind the surface. That needs a copy of
  the colour target, which the Pi tier cannot spare.
