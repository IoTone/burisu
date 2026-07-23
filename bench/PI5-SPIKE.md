# Pi 5 Spike — M0 checklist

> **Executed 2026-07-23 — results in [docs/pi5-findings.md](../docs/pi5-findings.md).**
> Short version: hardware WebGPU works only via **compatibility mode** (upstream
> Chromium + `--use-angle=gles --enable-unsafe-webgpu --use-webgpu-adapter=opengles
> --enable-features=WebGPUCompatibilityMode`, page opened with `?compat=1`);
> the §2 flags below are insufficient on distro Chromium (Dawn rejects V3DV,
> no bundled SwiftShader, no GLES backend). Add `&present=readback` to the
> URL — WebGPU canvas compositing is broken on Linux-GLES Chromium, so the
> app blits frames through a 2D canvas instead. Verified: **30 fps at 720p
> on the V3D compat adapter** (12 fps SwiftShader floor).

Goal (IMPLEMENTATION.md M0): run "hello terrain" on a real Raspberry Pi 5
(4GB) under Chromium + V3DV Vulkan, record what works, and confirm or amend
the FSD §5 budgets **before** anything is built on top of them. Findings go in
`docs/pi5-findings.md` (template at the bottom).

## 1. Build & serve (on any machine)

```sh
./scripts/build-web.sh
python3 -m http.server -d app 8080
# Pi browses to http://<host-ip>:8080
```

(Or build on the Pi itself — only Rust + wasm-pack needed, no Node.)

## 2. Enable WebGPU on the Pi

1. Raspberry Pi OS (64-bit, Bookworm+), Mesa with V3DV. Verify Vulkan first:
   `sudo apt install vulkan-tools && vulkaninfo --summary`
   → expect a `V3DV` / `VideoCore` device. If this fails, stop — the browser
   won't do better than the driver.
2. Chromium (the newer the better): in `chrome://flags` enable
   - `#enable-unsafe-webgpu`
   - `#enable-vulkan`
   then relaunch. Check `chrome://gpu` → "WebGPU: Hardware accelerated".
3. If WebGPU stays unavailable, retry from a terminal:
   `chromium-browser --enable-unsafe-webgpu --enable-features=Vulkan`
4. **Record exact Chromium + Mesa versions** — quirks are version-specific.

## 3. Measure

Open the page. It shows everything we need:

| Reading | Where | Feeds |
|---|---|---|
| Adapter vendor/description | HUD line under the canvas | pi5-findings |
| Full limits JSON | "Adapter limits" expander — copy verbatim | device-tier defaults (FSD §5) |
| Sustained fps + ms/frame | HUD, updates every 60 frames — read after 30 s | NFR-3 check |
| First-frame time | DevTools console: timestamp of `burysu: first frame presented` relative to page load | NFR-1 input |
| Memory | `chrome://system` or `free -h` before/after, plus DevTools → Memory | NFR-7/8 sanity |

Also note: thermal throttling (`vcgencmd measure_temp` after 5 min), any
console errors/warnings, and whether the page survives 10 minutes untouched.

## 4. Judgment call

- ≥ 30 fps at 1280×720 → budgets stand; proceed to M1.
- 15–30 fps → budgets stand but flag: reduce default grid/shadow tier for Pi.
- < 15 fps or no hardware adapter → stop and amend FSD §5 / rethink the
  Pi-tier strategy before M1. This is exactly what the spike is for.

## Template for docs/pi5-findings.md

```markdown
# Pi 5 Findings (M0 spike) — <date>
- Hardware: Pi 5 <RAM>GB, active cooling: <y/n>
- OS / Mesa / Chromium: <versions>
- vulkaninfo summary: <device line>
- WebGPU adapter: <HUD line>
- Limits (verbatim JSON): <paste>
- fps @1280×720: <n> fps (<n> ms/frame), after <n> min; temp <n>°C
- First frame: <n> ms after load
- Memory: <before/after>
- Quirks / errors: <list>
- Verdict vs FSD §5 budgets: [confirmed | amended: <what>]
```
