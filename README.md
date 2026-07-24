# Overview

burysu is a remake of the old KPT Bryce program, done in WASM, and made easy to run in a browser using WebGPU

## References

- KPT Bryce : https://en.wikipedia.org/wiki/Bryce_(software)
- Bryce 7 Pro / UltraScenery 2 https://www.daz3d.com/bryce-7-pro
- A video of Bryce 1: https://www.youtube.com/watch?v=MY8GPU5osx4

## Requirements

- Deploy in the browser
- Has basic generative terrain generation
- Has nice UX similar to the original bryce
- Can run on a low scale Raspi5 or similar in 4GB ram or less
- Use Browser WebGPU

## Getting Started

Prerequisites: Rust (stable) with the `wasm32-unknown-unknown` target, and
[wasm-pack](https://rustwasm.github.io/wasm-pack/). No Node required yet.

```sh
./scripts/build-web.sh                  # build WASM bundle into app/pkg + size check
python3 -m http.server -d app 8080      # then open http://localhost:8080
./scripts/check.sh                      # full pre-commit gate: fmt, clippy, tests,
                                        # wasm size budget, headless browser smoke
```

You should see a slowly orbiting fractal terrain ("hello terrain", milestone
M0). Requires a WebGPU-enabled browser; on a Raspberry Pi 5 follow
[bench/PI5-SPIKE.md](bench/PI5-SPIKE.md).

## Design

- [Functional Specification (FSD)](docs/FSD.md) — scope, requirements, architecture, budgets, risks
- [UX Plan](docs/UX.md) — design language, application anatomy, labs, flows, accessibility
- [Assistant Design](docs/ASSISTANT.md) — the "Muse" frontend: a REPL-first scene DSL that runs the UI (Poplog-inspired), text/STT intent parsing, tiered optional LLM backends, camera flyby
- [Implementation Roadmap](docs/IMPLEMENTATION.md) — stack decision, repo layout, milestones M0–M6 + M-AI
- [WebGPU Platform Notes](docs/WEBGPU-PLATFORM-NOTES.md) — bug catalog from bring-up: x86 vs Pi 5, driver bugs, workarounds, testing traps
- [Pi 5 Findings](docs/pi5-findings.md) — the Pi deep-dive with screenshots (compat mode, readback presentation, 30 fps on V3D)

Summary: Rust engine compiled to WASM using `wgpu` for WebGPU (scene model, terrain
generation, progressive ray-traced renderer), with a TypeScript/Svelte UI shell that
recreates the spirit of the Bryce workspace (tool palettes, preset rail, nano preview,
full-screen labs). Fully client-side and offline-capable; the Raspberry Pi 5 (4GB) is
the constraining reference target and gates releases.

## Testing

See [FSD §7](docs/FSD.md#7-testing-strategy): Rust unit/property tests, WGSL
golden-image compute tests (run natively via wgpu), Playwright end-to-end tests in
headless Chromium with WebGPU, and a scripted performance checklist executed on a
physical Raspberry Pi 5 before each release.

## Known Issues

TODO

