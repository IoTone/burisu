# burysu — Three-Panel Workspace: UI Design Proposal

Version 0.1 — Draft for review
Companion documents: [UX Plan](UX.md), [FSD](FSD.md), [Assistant Design](ASSISTANT.md),
[Console & Control Language](CONSOLE.md), [Implementation Roadmap](IMPLEMENTATION.md)

This document proposes replacing the current workspace — mode palettes in a
header, a context-sensitive preset rail, three full-screen Lab takeovers, and a
floating prompt bar — with a **fixed three-panel layout**: a persistent
assistant panel on the left, the viewport in the middle, and one consolidated
inspector on the right. It is a specification, not an implementation. No code
was changed to produce it.

**Stance on prior art (UX §2 restated).** Everything below is informed by
conventions in professional 3D and creative tools; none of it is a reproduction
of any product's interface. Where research is cited it is cited as *technique*
— why a pattern works — never as a layout to copy. The elevation strip in §3.6,
the section-index rail in §3.3, and the merged chat/console surface in §6 are
original to this design.

---

## 0. What the current UI actually is

Six facts drive every decision that follows. Each was verified in source.

1. **The canvas backing store is fixed at 1280×720 and there is no resize path.**
   `app/src/App.svelte` declares the canvas with `width="1280" height="720"`;
   `run()` in `crates/burysu-wasm/src/lib.rs` reads those attributes once and
   configures the wgpu surface with them; `crates/burysu-gpu/src/lib.rs`
   configures the surface exactly once in `Renderer::new` and exposes no
   swapchain resize. CSS (`max-width: 100%; max-height: 100%`) letterboxes it.
   **Consequence: panel widths cost nothing on the GPU, and the viewport cannot
   gain resolution by being given more room.** This is the single most important
   constraint on the layout, and it is favourable — a splitter drag is a CSS
   scale of a fixed bitmap, not a swapchain reallocation.

2. **All UI state arrives as one JSON snapshot.** `burysu_subscribe` pushes the
   whole scene, selection, undo depth, redo availability, a pre-joined status
   line, the last 200 transcript lines, and an error slot on *every* document
   change. `engine.js` parses it into one Svelte store. Every panel is a pure
   function of that store.

3. **Four exported engine seams are wired but unused.** `query()` (wrapping
   `burysu_query`) is never called from any component; the `replBridge` store is
   written by the WebSocket bridge and read by nothing; `snapshot.can_redo` is
   never used to disable anything; `snapshot.transcript` is pushed on every
   change and read by nothing (`Console.svelte` calls `burysu_transcript()` on
   demand instead). `burysu_erode` is exported and never called from JS.

4. **Undo grouping and gesture coalescing are already correct in the engine, and
   one caller gets it wrong.** `run_plan` wraps an applied Muse plan in
   `begin_group`/`end_group`, so a whole utterance is one undo step. But
   `MusePrompt.undoLast()` calls `undo()` once per `card.applied`. After a
   three-command plan it undoes the plan *and two unrelated preceding edits*.
   This is a live bug; the migration fixes it rather than porting it.

5. **`Lab.svelte` owns the gesture protocol.** Its root `pointerdown` calls
   `beginGesture()` and a window-level `pointerup` calls `endGesture()`. Without
   that pairing, `captureCoalesce()` returns false for every debounced tick and
   a three-second slider drag becomes twenty undo steps. Deleting the Labs
   without re-homing these listeners silently destroys undo.

6. **The wasm writes the fps readout by DOM id.** `set_text("fps", …)` in
   `lib.rs` targets `#fps`; `engine.js` re-reads that element every 5 s to emit
   the `bench:` console line that `bench/PI5-SPIKE.md` greps. The id is a
   contract with the engine *and* with the Pi benchmark harness.

---

## 1. Complete control inventory

Every interactive control in the shipped UI, what it drives, and where it goes.
"→ core" names the wasm export or command actually dispatched.

### 1.1 `TopBar.svelte`

| # | Control | Drives | New home |
|---|---|---|---|
| 1 | Mode: Create / Edit / Sky & Fog | local `mode` state only; gates the palette and the rail | **Deleted.** The right panel shows everything at once; a mode switch exists only to hide things. |
| 2 | Create pebbles ×8: water, ground, sphere, cube, cylinder, cone, torus, light | `dispatch add_object` with a kind payload | Right → **Objects**, as the `+` menu on the section header |
| 3 | duplicate | `dispatch duplicate_object` | Right → **Objects**, per-row |
| 4 | hide / show | `dispatch set_hidden` | Right → **Objects**, per-row |
| 5 | lock / unlock | `dispatch set_locked` | Right → **Objects**, per-row |
| 6 | delete | `dispatch remove_object` | Right → **Objects**, per-row |
| 7 | reseed | `editTerrain` → `burysu_set_kind` | Right → **Land** (merges with the Terrain Lab dice — *duplicate today*) |
| 8 | 256² / 512² | `editTerrain` → `burysu_set_kind` | Right → **Land** (*duplicate of Terrain Lab "Shape"*) |
| 9 | sky preset ×4 | `applySkyPreset` → `dispatch set_sky` | Right → **Sky** (*triplicate today: here, PresetRail, SkyLab*) |
| 10 | ⟲ sun / sun ⟳ (azimuth ∓15°) | `setSky` → `dispatch set_sky` | **Deleted as buttons.** Superseded by the Sky sun dome, which sets both angles continuously. Keyboard `[` `]` retained. |
| 11 | sun ↓ / sun ↑ (elevation ∓10°) | `setSky` → `dispatch set_sky` | **Deleted as buttons.** Same reason; keyboard `-` `=` retained. |
| 12 | flyby: orbit / over / valley | `burysu_flyby(kind, 12)` | Right → **Camera** |
| 13 | ⚗ {mode} lab | opens the Lab overlay | **Deleted.** There are no Labs. |
| 14 | undo ↶ | `burysu_undo` | **Header** |
| 15 | redo ↷ | `burysu_redo` | **Header** (and finally wired to `snapshot.can_redo` for its disabled state) |
| 16 | ☰ objects drawer toggle | opens `ObjectsDrawer` overlay | **Deleted.** The outliner is a permanent right-panel section. |
| 17 | new | `burysu_new` | **Header** file menu |
| 18 | save | `burysu_save` + blob download | **Header** file menu |
| 19 | open (file input) | `burysu_load` | **Header** file menu |
| 20 | hm ↓ export heightmap | `burysu_export_heightmap` | **Header** file menu (*duplicate of Terrain Lab*) |
| 21 | hm ↑ import heightmap | `burysu_import_heightmap` | **Header** file menu (*duplicate of Terrain Lab*) |

### 1.2 `PresetRail.svelte`

| # | Control | Drives | New home |
|---|---|---|---|
| 22 | Starter scenes ×8 (Alpine…Moonscape) | `burysu_apply_scene_preset` | Right → **Scene**, top of panel |
| 23 | Material presets ×4 (edit mode) | `editTerrain` → `burysu_set_kind` | Right → **Material** (*duplicate of Material Lab*) |
| 24 | Sky presets ×4 (sky mode) | `applySkyPreset` | Right → **Sky** (*duplicate*) |
| 25 | Nano preview tile | placeholder, M5 | Right → **Scene**, kept as the reserved M5 slot |

### 1.3 `BottomBar.svelte`

| # | Control | Drives | New home |
|---|---|---|---|
| 26 | "? keys" button | opens `ShortcutOverlay` | **Header** (bottom bar becomes control-free) |
| 27 | "▶ Render M5" | *inert `<span>`* | **Header**, as a real disabled button until M5 |
| 28 | status line / fps / adapter | read-only | **Split**: scene facts stay in the bottom bar, session/device state moves to the header (§4, §5) |

### 1.4 `ObjectsDrawer.svelte`

| # | Control | Drives | New home |
|---|---|---|---|
| 29 | row: select | `burysu_select` | Right → **Objects** |
| 30 | row: hide / show | `dispatch set_hidden` | Right → **Objects** |
| 31 | row: ✕ remove | `dispatch remove_object` | Right → **Objects** |
| — | lock glyph 🔒 | display only — **no unlock affordance in the drawer** | Right → **Objects**, becomes a real toggle |

### 1.5 `Lab.svelte` (frame)

| # | Control | Drives | New home |
|---|---|---|---|
| 32 | Apply | closes, keeps | **Deleted** — see §7 risk R4 |
| 33 | Cancel / Esc | unwinds undo to the depth recorded at open | **Deleted** — see §7 risk R4 |

### 1.6 `TerrainLab.svelte` — all via `editTerrain` → `burysu_set_kind`

| # | Control | Kind field | New home |
|---|---|---|---|
| 34–37 | style chips: Ridged / fBm / Billow / Midpoint | `source.Procedural.kind` | Right → **Land** |
| 38 | 🎲 seed | `source.Procedural.seed` | Right → **Land** |
| 39 | octaves | `.octaves` | Right → **Land** |
| 40 | frequency | `.frequency` | Right → **Land** |
| 41 | lacunarity | `.lacunarity` | Right → **Land** |
| 42 | gain | `.gain` | Right → **Land** |
| 43 | height scale | `height_scale` | Right → **Land** |
| 44 | size 256 / 512 | `size` | Right → **Land** |
| 45 | structure shape ×6 (plain, island, coast, rift, dome, crater) | `source.Procedural.landform.shape` | Right → **Land**, above the generator |
| 46 | strength | `landform.amount` | Right → **Land** |
| 47 | size | `landform.radius` | Right → **Land** |
| 48 | warp | `landform.warp` | Right → **Land** |
| 49 | water on / off | add/remove a `WaterPlane` object | Right → **Water** |
| 50 | water level | `burysu_set_kind` on the water object | Right → **Water** |
| 51 | bedding on / off | `strata` ↔ null | Right → **Bedding** |
| 52 | bedding reset | writes `STRATA_DEFAULTS` | Right → **Bedding**, on the section header |
| 53 | amount | `strata.amount` | Right → **Bedding** |
| 54 | beds | `strata.steps` | Right → **Bedding** |
| 55 | dip | `strata.tilt` | Right → **Bedding** |
| 56 | erosion filter on / off | `erosion` ↔ null | Right → **Erosion**, header |
| 57 | erosion reset | writes `EROSION_DEFAULTS` | Right → **Erosion**, header |
| 58 | strength | `erosion.strength` | Right → **Erosion**, band-scoped (§3.6) |
| 59 | gully size | `erosion.scale` | Right → **Erosion**, band-scoped |
| 60 | coverage | `erosion.slope_onset` | Right → **Erosion**, band-scoped |
| 61 | protect flats | `erosion.flat_guard` | Right → **Erosion**, band-scoped |
| 62 | detail spread | `erosion.detail` | Right → **Erosion**, band-scoped |
| 63 | gully weight | `erosion.gully_weight` | Right → **Erosion**, band-scoped |
| 64 | rounding | `erosion.rounding` | Right → **Erosion**, band-scoped |
| 65 | concentration | `erosion.altitude_bias` | Right → **Erosion**, shared |
| 66 | sediment | `erosion.sediment` | Right → **Erosion**, shared |
| 67 | plants on / off | `vegetation` ↔ null | Right → **Plants**, header |
| 68 | plants reset | writes `VEGETATION_DEFAULTS` | Right → **Plants**, header |
| 69 | density | `vegetation.density` | Right → **Plants** |
| 70 | size | `vegetation.scale` | Right → **Plants** |
| 71 | bare flats | `vegetation.bare_flats` | Right → **Plants** |
| 72 | too steep | `vegetation.steep_limit` | Right → **Plants** |
| 73 | thermal passes | `thermal_passes` | Right → **Erosion**, simulated sub-group |
| 74 | hydraulic passes | `hydraulic_passes` | Right → **Erosion**, simulated sub-group |
| 75 | export PNG | `burysu_export_heightmap` | **Header** file menu (*duplicate of TopBar*) |
| 76 | import PNG | `burysu_import_heightmap` | **Header** file menu (*duplicate of TopBar*) |

### 1.7 `SkyLab.svelte` — all via `burysu_set_sky`

| # | Control | Field | New home |
|---|---|---|---|
| 77 | sun dome (SVG pointer drag) | `sun_azimuth`, `sun_elevation` | Right → **Sky** |
| 78 | ↺ preset (drop overrides) | `params = null` | Right → **Sky**, on the section header, shown only when detached |
| 79 | sun brightness | `params.sun_intensity` | Right → **Sky** |
| 80 | sun color | `params.sun_color` | Right → **Sky** |
| 81 | horizon color | `params.horizon` | Right → **Sky** |
| 82 | zenith color | `params.zenith` | Right → **Sky** |
| 83 | fog color | `params.fog_color` | Right → **Sky** |
| 84 | fog density | `params.fog_density` | Right → **Sky** |
| 85 | cloud coverage | `params.cloud_coverage` | Right → **Sky** |
| 86 | cloud scale | `params.cloud_scale` | Right → **Sky** |
| 87 | cloud softness | `params.cloud_softness` | Right → **Sky** |
| 88 | sky presets ×4 | `preset`, `params = null` | Right → **Sky** (*the surviving copy of #9 / #24*) |

### 1.8 `MaterialLab.svelte`

| # | Control | Drives | New home |
|---|---|---|---|
| 89 | material presets ×4 | `editTerrain` → `burysu_set_kind` | Right → **Material** (*the surviving copy of #23*) |
| — | layer windows ×4 | read-only, `burysu_material_layers` | Right → **Material**, unchanged |

### 1.9 `MusePrompt.svelte`

| # | Control | Drives | New home |
|---|---|---|---|
| 90 | prompt input | `askTier` then `burysu_muse` | **Left panel**, composer |
| 91 | apply | as above | **Left panel**, composer |
| 92 | card: undo | `burysu_undo` × `applied` — **buggy, see §0.4** | **Left panel**, per-turn, fixed to one call |
| 93 | ⚙ tier settings | localStorage via `muse-tiers.js` | **Left panel**, header popover |
| 94–97 | tier select, endpoint, model, API key | localStorage | **Left panel**, header popover |

### 1.10 `Console.svelte`

| # | Control | Drives | New home |
|---|---|---|---|
| 98 | console input | `burysu_repl` | **Left panel**, composer in Console mode |
| 99 | ↑ / ↓ history | local | **Left panel** |
| 100 | `clear` / `cls` / `reset` (scrollback-local) | local | **Left panel** |
| 101 | save .muse | `burysu_transcript` | **Header** file menu |
| 102 | load .muse | replays each line through `burysu_repl` | **Header** file menu |
| 103 | reset transcript | `burysu_clear_transcript` | **Header** file menu |
| 104 | ✕ close | closes the overlay | **Deleted** — the panel is permanent; the mode toggle replaces it |

### 1.11 `Gizmo.svelte` / `TransformHud.svelte` / overlays

| # | Control | Drives | New home |
|---|---|---|---|
| 105 | 3 axis drag handles (shift snaps) | `burysu_set_transform` | **Viewport overlay**, unchanged |
| 106–114 | 9 numeric fields (pos/rot/scale × xyz) | `burysu_set_transform` | Right → **Objects**, as the selection's transform block |
| 115 | shortcut overlay scrim / Esc | local | Unchanged, opened from the header |
| 116 | recovery: Restore | `restoreAutosave` → `burysu_load` | Unchanged (top-centre banner) |
| 117 | recovery: Discard | `discardAutosave` | Unchanged |

### 1.12 Engine-side controls with **no UI at all**

These live in `attach_input` in `crates/burysu-wasm/src/lib.rs` and are reachable
only from the keyboard or the canvas.

| Input | Effect | Status |
|---|---|---|
| drag / wheel / click on canvas | orbit / dolly / pick | Fine — viewport-native |
| shift+click / ctrl+click | brush raise / carve, fixed radius 0.12, amount ±0.12 | **Partly unreachable.** FR-TER-4 specifies raise/lower/smooth/flatten/noise with size, strength and falloff. Two of five brushes exist and none of the three parameters is exposed. Flagged, not solved here. |
| `1`–`4` | noise kind | Duplicated by the Land chips |
| `r` | reseed | Duplicated |
| `g` | 256²/512² | Duplicated |
| `m` | cycle material | Duplicated |
| `s`, `[`, `]`, `-`, `=` | sky preset, azimuth, elevation | Duplicated by Sky |
| `t` / `h` | +40 thermal / hydraulic passes | Duplicated by the two sliders |
| `w` | **wireframe** | **Unreachable from the UI.** `wireframe` lives on `App` in Rust and is not in the snapshot, so no panel can even display its state — only the pre-joined `status_line` mentions it. Needs a one-field engine change (§7 step 0). |
| `d` | renderer debug dump to console | Developer-only; leave as is |
| `z` / `y` | undo / redo | Duplicated by the header |
| `Delete` | remove selection | Duplicated by Objects |
| arrows | nudge selection 0.05 | Duplicated by the transform fields |

### 1.13 Reachability gaps found

Recorded because a "fully featured" panel must not inherit them silently.

- **No "+ terrain".** The Create palette has eight pebbles and terrain is not one
  of them. A terrain arrives only from boot, `burysu_new`, a scene preset, or the
  Muse. The new Objects `+` menu adds it.
- **No rename.** `Command::RenameObject` and the console `rename` verb exist; no
  UI reaches them. The Objects rows become editable.
- **No unlock from the outliner.** The drawer shows a padlock and offers no way
  to remove it; only the TopBar Edit palette can, and only for the selection.
- **Terrain has no transform.** Both `Gizmo` and `TransformHud` exclude terrain
  (`isTerrain` guard), so a terrain object's position, rotation and scale are
  unreachable everywhere. Preserved as-is — moving a terrain is not currently
  meaningful to the renderer — but it should be an explicit decision, not an
  accident of a guard clause.
- **`PointLight` colour/intensity and `Camera` fov have no controls.** Both are
  document fields with no editor. Out of scope for the move; listed so the gap is
  on the record.
- **`burysu_query` has no caller.** The read side of the frozen API (FSD §6.3) is
  wired to nothing.

### 1.14 Duplication ledger (what the move removes)

| Control | Copies today | After |
|---|---|---|
| Sky presets | 3 (TopBar, PresetRail, SkyLab) | 1 |
| Material presets | 2 (PresetRail, MaterialLab) | 1 |
| Terrain size 256/512 | 2 (TopBar, TerrainLab) | 1 |
| Reseed | 2 (TopBar, TerrainLab dice) | 1 |
| Heightmap import/export | 2 (TopBar, TerrainLab) | 1 (header) |
| Sun azimuth/elevation | 2 (TopBar step buttons, SkyLab dome) | 1 (dome) |
| Undo/redo | 2 UI copies + keys | 1 UI copy + keys |
| Object hide / remove | 2 (TopBar Edit, ObjectsDrawer) | 1 |

Twelve buttons and two sections disappear without a single capability being lost.

---

## 2. The three-panel layout

### 2.1 Anatomy

```
┌───────────────────────────────────────────────────────────────────────────────┐
│ ◉ burysu   scene.burysu •   ↶ ↷   ▤ File ⌄        ▶ Render   ?   ⬤ V3D · rb  │ HEADER 36px
├────────────────┬─┬──────────────────────────────────┬─┬──────────────────────┤
│                │ │                                  │ │ ▸ scene              │
│   ASSISTANT    │▐│                                  │▐│ ▾ land               │
│                │▐│                                  │▐│   ▭▭▭▭ shape chips   │
│  turn          │▐│          VIEWPORT                │▐│   octaves     8 ──○─ │
│  turn          │ │      (fixed 1280×720,            │ │ ▸ bedding        on  │
│  turn          │ │       letterboxed)               │ │ ▾ erosion        on  │
│                │ │                                  │ │   ▓ band strip       │
│                │ │      ┌────────┐                  │ │   strength  0.7 ─○── │
│                │ │      │ gizmo  │                  │ │ ▸ plants        off  │
│ ─────────────  │ │      └────────┘                  │ │ ▸ material           │
│ ✦│› muse ▾ ▸  │ │                                  │ │ ▸ water          on  │
│ [               ]│                                  │ │ ▸ sky                │
│                │ │                                  │ │ ▸ objects         4  │
│                │ │                                  │ │ ▸ camera             │
├────────────────┴─┴──────────────────────────────────┴─┴──────────────────────┤
│ 4 objects · ridged seed 40122 · 512² · lake 0.35 · dusk 2° · undo 12 · 58 fps │ FOOTER 26px
└───────────────────────────────────────────────────────────────────────────────┘
      320px       6px            1fr                6px         360px
```

### 2.2 Widths and resize

| Panel | Min | Default | Max | Notes |
|---|---|---|---|---|
| Left (assistant) | 280 | 320 | 520 | Below 280 the plan-card action lists wrap to two lines each |
| Splitters | 6 each | — | — | 6px visual, 12px pointer target via a transparent pseudo-element |
| Middle (viewport) | 480 | 1fr | — | 480 keeps a 16:9 letterbox at 480×270, which is the floor at which the gizmo handles (≈40px of screen-space axis) stay grabbable |
| Right (inspector) | 320 | 360 | 560 | 320 is set by the erosion band bay: 28px strip + 10px gutter + 258px slider track + 24px panel padding |

**Minimum viable three-panel width: 1152 CSS px** (280 + 6 + 480 + 6 + 320 + 60
of chrome). A Pi 5 on a 1920×1080 display has ample headroom; a 1280×720 display
fits with the panels at their minimums.

**Mechanism.** The workspace is one CSS grid whose column template reads two
custom properties (`--left-w`, `--right-w`) set on the container. A splitter is a
`separator`-role element that captures the pointer on `pointerdown` and writes
the property directly on `pointermove` — **no CSS transition on width**, because
width is a layout property and animating it would relayout the whole workspace
every frame on a Pi. Both widths persist to `localStorage`. Double-clicking a
splitter restores its default. Keyboard: arrows move 16px, `Home`/`End` jump to
min/max, with `aria-valuenow`/`valuemin`/`valuemax` in pixels.

**Collapse.** Each side panel has a collapse control in its own header (not in
the app header — a panel owns its own visibility). Collapsed, it becomes a 28px
rail carrying the panel's glyph and, for the right panel, the section-index dots
from §3.3. Clicking the rail restores the last width. `Ctrl+\` and `Ctrl+Shift+\`
toggle left and right.

### 2.3 Narrow viewports

Two breakpoints, replacing the single `max-width: 900px` rule in `App.svelte`.

- **< 1152px** — the left panel auto-collapses to its rail. Pressing `/` or
  `` ` `` expands it as an *overlay* over the left edge of the viewport (not a
  grid column), 320px wide, dismissed on Escape or on click-through. The right
  panel keeps its column. Rationale: the inspector is the working surface; the
  assistant is summonable and always was (`/` in UX §5.4).
- **< 900px** — both side panels become overlays. The grid degrades to
  header / viewport / footer, matching today's behaviour at the same breakpoint.
  Only one overlay may be open at a time.

At every width the header and footer stay full-bleed and never wrap. The header's
state cluster elides right-to-left (adapter description first, then the
presentation-mode chip) using the same `text-overflow` treatment `BottomBar`
already applies to `.adapter`.

### 2.4 The viewport and the WebGPU canvas — the real constraint

This is where a three-panel refactor usually goes wrong, so it is specified
exactly.

**Keep the fixed backing store.** The canvas keeps `width="1280" height="720"` as
element attributes and keeps `max-width: 100%; max-height: 100%`. Because those
attributes give the element an intrinsic 16:9 ratio, the two max-constraints
letterbox it inside the middle column at any column width, preserving aspect with
no JavaScript. The middle column is a flex container centring a single child —
which is what `.viewport-wrap` already is.

**Why not resize the canvas to fill the column.** It would require, in order: a
new `Renderer::resize` that reconfigures the surface; reallocation of the depth
target, the shadow map's dependent state, and — on the Pi path — the offscreen
colour texture *and* the readback staging buffer, plus a new `ImageData` of the
right size in `start_readback_loop`. On V3D, reallocating a swapchain and a
mapped readback buffer mid-drag is exactly the kind of stall the project's own
notes warn about. A splitter drag would fire it dozens of times. **Do not do
this as part of a layout change.**

**What to do instead, later and separately.** Pick the backing size *once at
boot* from the device tier (FSD §5 already mandates device-tier defaults):
1280×720 on desktop, 960×540 on Pi-class adapters. That is one number read before
`Renderer::new`, no resize path, no per-frame cost. If live resize is ever wanted
it must be debounced to pointer-up, gated off by default on Pi, and it needs its
own ADR.

**Overlay geometry is already safe.** `Gizmo.svelte` computes NDC→screen from
`canvas.getBoundingClientRect()` and takes aspect from `canvas.width /
canvas.height` (constant 1.7778). Both stay correct at any column width, provided
the gizmo SVG and `TransformHud` remain inside a positioned wrapper that contains
the canvas. **The migration must not lift them out of `.viewport-wrap`.**

**Cost summary.** A splitter drag costs one CSS relayout of three grid columns
and a bitmap scale of a 1280×720 canvas. It issues no GPU commands, allocates
nothing, and does not touch the wasm. This is the cheapest possible outcome and
it is a direct consequence of the engine having no resize path.

### 2.5 Pi 5 cost review of the layout itself

| Item | Verdict |
|---|---|
| Splitter drag | Free (see above). Must not animate width. |
| `backdrop-filter` on panels | **Banned.** V3D pays full rate for a blur over a large surface every frame. The current `color-mix(... transparent)` translucency on Lab/Console/Drawer also disappears — docked panels are opaque. |
| Large `box-shadow` | Removed. `Lab.svelte`'s `-12px 0 30px` shadow was for a floating overlay; a docked panel needs a 1px border. This follows the "elevation by contrast" guidance in §8.4. |
| Panel open/close animation | Compositor-only (`transform`/`opacity`) or none. No height or width transitions. `prefers-reduced-motion` disables all of it. |
| Everything mounted at once | **The one genuine new cost.** Today exactly one Lab is mounted; the new inspector has ten sections. Mitigated by rendering collapsed sections as a header row only (§3.4) and by the default-open set being three sections. |
| `snapshot.transcript` | 200 lines serialized into every snapshot and parsed by `JSON.parse` on every slider tick, read by nobody. Trim it to a length field unless the echo view (§6.5) is on. Free win. |
| Gizmo rAF loop | Unchanged: 4 `burysu_project` calls per frame while a non-terrain object is selected. Not made worse; noted. |

---

## 3. Right panel — information architecture

### 3.1 What has to fit

Roughly 90 controls after the erosion filter grows to three altitude bands
(§3.6): scene presets, 12 land controls, 3 bedding, 31 erosion (21 band-scoped sliders,
3 band enables, 5 shared, 2 simulated), 4 plants, 1 material, 2 water, 11 sky, an
outliner of *n* rows with 9 transform fields, and 3 camera controls.

### 3.2 The choice: multi-open sections, not tabs, not a mode switch, not a flat stack

Four candidates were considered.

**Tabs (Land / Look / Sky / Scene) — rejected.** Tabs are for parallel,
equal-weight, mutually exclusive views, and they earn their keep by holding a
fixed footprint so the layout never reflows [6]. Neither condition holds here.
The settings are not alternatives: they are consecutive stages of one filter
chain, and the pipeline order is load-bearing knowledge the project has gone out
of its way to document — bedding runs *before* the erosion filter so gullies cut
down through the benches; plants read the material's ground-cover layer; the
water level is a percentile of the terrain's own heights, which is precisely why
`TerrainLab` puts the water control next to the terrain rather than under "add
object". Tabs would sever those adjacencies or force the duplication the brief
forbids. Tabs also hide state: a user on the Erosion tab cannot see that plants
are on. And there is no selection-driven reason for tabs — Maya and Blender need
a tab column because an inspector must retarget between arbitrary node types;
burysu has one terrain, one sky, and one selection.

**An exclusive accordion (one section open) — rejected** for the same reason,
more sharply. Closing Bedding to open Erosion asserts they are alternatives.

**A flat scrolling stack, everything expanded — rejected.** Ninety controls at
~28px per row is roughly 2,600px of scroll. The user loses the map, and the
research is explicit that dense professional panels need chunking into a small
number of scannable groups rather than one long list [5].

**Chosen: a single scrolling stack of collapsible sections, several open at
once, disclosure state persisted per section.** It preserves pipeline order and
adjacency, shows every group's on/off state without opening anything, and lets a
user keep Erosion and Plants open together to tune them against each other. Its
one real weakness — the "vertical churn" of content shifting when a section
opens [6] — is answered directly in §3.3.

### 3.3 Answering vertical churn

Three mechanisms, none of which is a tab.

1. **A sticky section-index rail.** A 20px-tall strip pinned to the top of the
   panel carrying one short word per section. It scroll-anchors on click and
   highlights the section currently in view, driven by an `IntersectionObserver`
   (no rAF, no scroll listener). This restores tabs' random access without tabs'
   exclusivity or their hiding, and it is what the collapsed 28px rail shows.
2. **Scroll anchoring on toggle.** Opening or closing a section pins the
   *toggled header's* viewport position, so the row you clicked does not move.
   Content below reflows; content above and at the pointer does not.
3. **A small default-open set.** Scene, Land and Objects open on first run.
   Everything else is a one-line header. First paint is about 400px of content.

### 3.4 Section anatomy — and the "no redundant labelling" rule made concrete

Every section is one header row plus, when open, its body. The header row carries
**four things and no decoration**:

```
▾ erosion                                    on  ↺  ?
▸ plants                                    off
▸ objects                                     4
```

- the disclosure triangle,
- the section name, written **once** and never repeated inside the body,
- the section's live state — `on`/`off` for optional stages, a count for
  Objects, `custom` for a detached sky — which doubles as the enable toggle
  where one exists,
- a reset control, present only when the section is on and its values differ
  from defaults, and a `?` disclosure for the explanatory prose.

This single row replaces, in today's UI, a `<h3>` plus a `.chips` row containing
an on/off button plus a reset button — three rows collapsed to one, five times
over (bedding, erosion, plants, water, sky).

Specific applications of the rule:

- **Delete "Presets" as a heading.** A row of scene swatches is self-evidently a
  set of presets. The section is named for what it *is* — `scene` — and the
  swatches follow. Same for the material chips (the section is `material`; the
  chips need no "Preset" heading above them) and the sky chips.
- **Delete "Layers" as a heading** in Material: the four rows already label
  themselves `alt` and `slope`.
- **Delete the "Heightmap" section entirely.** Import and export of a PNG are
  file operations and belong in the header's file menu, not in a terrain
  inspector. Two controls move, one section disappears.
- **Delete "Shape" as a section.** Height scale and resolution are two properties
  of the land; they belong at the bottom of `land`, not under a heading whose
  name collides with `structure`'s shapes.
- **Never write a unit twice.** The label says the name, the right-aligned value
  says the number and its unit. `protect flats … 24°`, not `protect flats (deg) …
  24 deg`. This is already `TerrainLab`'s pattern and it is correct.
- **Never prefix a control with its section.** `strength`, not `erosion
  strength`; `density`, not `plant density`. The header already said it.
- **Prose is disclosed, not printed.** `TerrainLab` currently carries twelve
  explanatory paragraphs inline. They are good writing and they must survive, but
  in a 360px column they consume more vertical space than the controls do. Each
  moves behind the section header's `?`, which expands the prose in place and
  remembers its state per section. Nothing is deleted.

### 3.5 Order and rationale

Top to bottom the panel is the pipeline, because that is the order in which the
result is actually built and the order the codebase's own comments argue for.

| # | Section | Contents | Why here |
|---|---|---|---|
| 1 | **scene** | 8 starter-scene swatches; the reserved nano-preview tile (M5) | One click is a whole landscape. It is the fastest path to something good and therefore belongs first (UX §1 "instant gratification"). |
| 2 | **land** | structure shape ×6, strength, size, warp · generator chips ×4, seed, octaves, frequency, lacunarity, gain · height scale, resolution | **Structure before generator** — a deliberate reorder of today's panel. The generator picks the *texture* of the relief and is statistically the same everywhere; the landform decides what kind of *place* the map is. The README makes exactly this argument, and the panel should not contradict it. |
| 3 | **bedding** | amount, beds, dip | Runs before the erosion filter in the kernel chain, so it sits above it in the panel. |
| 4 | **erosion** | the three-band filter (§3.6) · shared: blend, concentration, sediment · simulated: thermal, hydraulic | The densest group. Filter and simulated passes share one section with a rule between them, because they are both weathering — but they keep the distinct names the console insists on (`filter` vs `erode`). |
| 5 | **plants** | density, size, bare flats, too steep | Placed from the finished heights, after all carving. |
| 6 | **material** | 4 preset chips, 4 read-only layer windows | Painted over the finished geometry; the plant scatter reads it. |
| 7 | **water** | on/off, level | After material, because the material reads the waterline (beaches, wet strand, altitude measured from the water up). |
| 8 | **sky** | 4 presets, sun dome, brightness, sun colour, horizon, zenith, fog colour, fog density, cloud coverage/scale/softness | A scene singleton, not part of the terrain chain; it lights everything above it. |
| 9 | **objects** | `+` add menu (incl. terrain), outliner rows with select/rename/hide/lock/duplicate/delete, and the selection's transform block | Absorbs `ObjectsDrawer`, `TransformHud` and the whole TopBar Edit palette. |
| 10 | **camera** | orbit / flyover / through-valley, duration | A way of looking, not an edit — it produces no commands and undo has nothing to take back. Last, and visually separated. |

**Selection behaviour.** When an object is selected, `objects` opens if closed and
its transform block appears. The panel scrolls to it **once per selection
change**, never on every snapshot. Terrain selection scrolls nowhere — the
relevant sections are already the ones above.

### 3.6 The erosion altitude bands — the densest group

The filter is becoming three altitude bands — **lowland** (below the treeline),
**montane**, and **alpine** (above the snowline) — each with its own enable and
its own seven shape controls (strength, gully size, coverage, protect flats,
detail spread, gully weight, rounding), plus five shared controls (treeline,
snowline, blend width, concentration, sediment). That is 21 band-scoped sliders,
3 band enables, and 5 shared controls in one section.

**Model binding.** This maps exactly onto the in-flight core types:
`ErosionShape` carries the seven per-band values (`strength`, `scale`, `detail`,
`gully_weight`, `rounding`, `slope_onset`, `flat_guard`); `ErosionZone` is
`{ on, shape }`; `ErosionFilter` holds `zones: [ErosionZone; 3]` indexed by
`LOWLAND`/`MONTANE`/`ALPINE` plus the five shared fields `treeline`, `snowline`,
`blend`, `altitude_bias` (labelled *concentration* in the UI) and `sediment`.
`ZONE_NAMES` is the authoritative spelling for the band words, so the panel and
the control language cannot drift.

**A first version already exists** in `TerrainLab.svelte`: a horizontal chip
strip of three band names, one on/off button scoped to the *selected* band, the
seven shape sliders, and treeline/snowline/blend as three ordinary sliders. It
is correct and it works. What follows is a refinement of it, and the three things
it changes are the three things a flat chip strip cannot do: show every band's
enabled state at once, put the two boundaries on the axis they belong to, and let
the user compare a parameter across bands without switching.

#### Why the obvious layouts fail

- **Three stacked sub-sections, one per band.** Writes `strength` three times,
  `gully size` three times, and so on — twenty-one labels for seven distinct
  concepts. This is the exact redundancy the brief forbids, and at 21 sliders
  open it is 600px of near-identical rows in which it is genuinely hard to see
  which one you are dragging.
- **A 7×3 matrix of mini-sliders.** Fits the labels once, but a usable slider
  track in a 360px panel split three ways is under 80px, which destroys the
  precision the erosion controls need (gully size steps at 0.005 over a 0.03–0.5
  range).
- **A plain segmented tab strip over one control set.** Right idea, wrong
  execution: a mode switch whose only state indicator is a highlighted segment is
  how people spend ten minutes editing the wrong thing.

#### The proposal: an elevation strip that *is* the band selector

One set of seven sliders, scoped to a selected band, with the selector drawn as
the thing it actually represents — an altitude axis.

```
  ▾ erosion                                   on  ↺  ?

   ╔═══╗   strength           0.72  ──────○────────
   ║ ● ║a                                                ← alpine, enabled, SELECTED
   ╠═══╣   gully size        0.110  ───○───┊──┊─────
   ║ ○ ║m  coverage           0.85  ─────○─┊──┊─────     ┊ = the other two bands'
   ╠═══╣   protect flats       24°  ──○────┊──┊─────         values, as ghost ticks
   ║ ● ║l  detail spread       1.4  ────○──┊──┊─────
   ╚═══╝   gully weight       0.60  ──────○┊──┊─────
           rounding           0.18  ──○────┊──┊─────
     │
   snowline / treeline drag on the strip
   ─────────────────────────────────────────────────
           blend                0.12 ───○───────────
           concentration     lowlands ──○───────────
           sediment            0.55  ──────○────────
   ─────────────────────────────────────────────────
           thermal               40  ────○──────────
           hydraulic              0  ○───────────────
```

**The strip.** A 28px-wide, ~120px-tall vertical control on the left of the
section body, divided into three segments in altitude order: alpine on top,
montane, lowland at the bottom. It carries no text. It answers four questions at
once:

- *Which bands exist, and in what order* — geometry, because it is an altitude
  axis and the bands are altitude ranges.
- *Which band am I editing* — the selected segment is filled with the accent and
  a 1px rule runs from it into the slider bay, physically pointing at the
  controls it owns. Selection is also carried by segment height: nothing else in
  the panel looks like this, so it cannot be mistaken for a tab strip.
- *Which bands are on* — a dot per segment, filled when enabled, hollow when not.
  Clicking the dot toggles; clicking the segment selects. A disabled band's bay
  dims to the muted ink but keeps its values and stays editable, because turning
  a band off must not wipe it — the same "an amount you can dial back down, not a
  tally" principle the simulated-erosion passes already follow.
- *Where the boundaries are* — the snowline and treeline are the two lines
  *between* the segments and are dragged there directly, with a numeric readout
  appearing beside the line during the drag. This is the same move the Sky Lab
  already makes with the sun dome: a spatial quantity gets a spatial control
  instead of a slider. It removes two sliders from the section and makes the
  relationship ("the treeline is the bottom of montane") impossible to
  misunderstand.

**The seven sliders.** Written once, in the fixed order above. Each track carries
two small ghost ticks at the other two bands' values for that same parameter.
This is the one thing a band selector normally destroys — you can no longer
compare across bands — and restoring it costs two absolutely positioned 2px marks
per track, drawn from data the panel already has. It makes the whole 21-value
group scannable without opening anything, and it makes "the alpine band is
carving harder than the lowland" a visible fact rather than a remembered one.

**Shared controls below a rule.** `blend` (boundary softness — dragging it
thickens both lines on the strip live), `concentration` and `sediment` are
properties of the stack, not of a band, so they sit below a horizontal rule with
no sub-heading. The rule is the grouping; a heading would be redundant with the
fact that they are visibly not in the bay.

**Simulated passes below a second rule.** `thermal` and `hydraulic`, unchanged.

**Result:** twelve slider rows and one graphic for a model with 26 parameters,
inside a section whose header is still one line. No label is written twice. The
band a control belongs to is stated by position and by the pointer rule, never by
a prefix.

**Accessibility.** The strip is a `radiogroup` of three radios with accessible
names "lowland / montane / alpine" and `aria-checked`; up/down arrows move
between bands, `Space` toggles the focused band's enable. (An accessible name is
not visible redundancy — the rule bans repeated *printed* labels, not screen
reader text.) The boundary handles are `slider`-role with `aria-valuetext` in
degrees or normalized altitude, following the wording convention `TerrainLab`
already uses for angles. Each ghost tick is `aria-hidden`; the comparison is
offered to sighted users as a scanning aid and to everyone else by moving between
bands.

**Persistence.** The selected band is UI state in `localStorage`, never in the
document. Two users opening the same `.burysu` must see the same scene.

**Companion change required, flagged not designed here.** The control language
must be able to name a band — something of the shape `filter alpine strength=…`
and `filter lowland off` — or the macro recorder cannot record what the panel can
set, and a saved `.muse` script rebuilds a different scene. CONSOLE.md makes
exactly this argument about the tunable layers; the same argument applies with
more force to 21 new numbers. The UI must not ship ahead of the vocabulary.

### 3.7 Density and typography

Following the density guidance in §8.4 — professional panels are in the "execute"
phase and want stable modules, clear categories and a predictable scan rhythm,
not premium whitespace.

| Token | Value | Note |
|---|---|---|
| Base UI type | 13px / 1.5 | Unchanged from `App.svelte` |
| Section header | 12px, sentence case, ink | **Not** the current 11px uppercase 0.12em muted `<h3>`. A header the eye skips is not a header; uppercase letterspaced micro-type is a decoration, and it is now the panel's primary navigation. |
| Control label | 12px, muted | Unchanged |
| Control value | 12px, ink, tabular numerals | Unchanged; `font-variant-numeric: tabular-nums` already used and must be kept so values do not jitter during a drag |
| Explanatory prose | 11px, muted, disclosed | Unchanged size, new placement |
| Section header row | 32px | Comfortable click target |
| Label+value row | 18px | |
| Slider row | 22px | 18 + 4 |
| Control group gap | 10px | Matches `TerrainLab`'s existing `label { margin-bottom: 10px }` |
| Panel padding | 12px | |
| Focus ring | 2px accent, 1px offset | Already global in `App.svelte`; must survive |

Colour tokens are unchanged (`--bg #2e3440` … `--accent #88c0d0`). Two rules from
the dark-UI research [9] are already satisfied and must stay satisfied: the
backgrounds are soft slate rather than pure black (no halation), and the accent
is a desaturated glacier blue rather than a saturated hue that vibrates against
it. The new rule the docked layout adds is **elevation by contrast, not by
shadow**: panels separate from the viewport with a 1px `--line` border and a
one-step background shift (`--bg-deep` for chrome, `--bg` for the viewport
surround), never a drop shadow. That is both the accessible choice and the cheap
one on V3D.

---

## 4. Header

36px, full-bleed, `--bg-deep`, 1px bottom border. Three clusters: identity and
document on the left, primary action in the centre-right, system state hard
right. It is **the session and document bar** — it says what you have open, what
you can do to the file, and whether the machine underneath is healthy. It carries
no scene parameters.

| Element | Shows | Data source |
|---|---|---|
| Mark `◉ burysu` | — | static |
| Document name | `scene.burysu`, or `untitled` | **New shell state.** The model has no document name: `burysu_save()` returns bare JSON and the download is always hard-coded `scene.burysu`. `loadSceneFile` already receives `file.name` and only uses it in a toast. Promote it to a `docName` store. No engine change. |
| Dirty dot `•` | unsaved changes | `snapshot.undo_depth` compared to the depth recorded at the last save/load/new. All available today. |
| Autosave chip | `autosaved 14:32` | **Small addition to `persistence.js`**: it already tracks `lastSaved` internally; export a writable holding the last successful write time. Nothing else changes. |
| ↶ undo | one step or one group | `burysu_undo`; disabled when `snapshot.undo_depth === 0` |
| ↷ redo | | `burysu_redo`; disabled from `snapshot.can_redo` — **wired for the first time** |
| **File ⌄** menu | New · Open… · Save · — · Import heightmap PNG… · Export heightmap PNG · — · Save .muse script · Load .muse script… · Reset transcript · — · Export image (M5) | `burysu_new`, `burysu_load`, `burysu_save`, `burysu_import_heightmap`, `burysu_export_heightmap`, `burysu_transcript`, replay via `burysu_repl`, `burysu_clear_transcript`. Every one exists today; the last is a stub. |
| **▶ Render** | primary button | No engine call exists — the progressive tracer is M5. Ships **disabled with an "M5" affordance and a tooltip**, in its final position, rather than as today's inert `<span>` hiding in the footer. |
| `?` | opens `ShortcutOverlay` | moved from the footer |
| State: adapter | `V3D (Mesa)` etc., truncated with a full-text tooltip | `adapterInfo` store |
| State: presentation | `rb` chip when the readback path is active | `location.search` contains `present=readback`. The shell can read this itself — the wasm currently only logs it. |
| State: compatibility | `compat` chip | `location.search` contains `compat=1` |
| State: control bridge | dot + `ws` when an external driver is attached | **`replBridge` store, currently written and rendered nowhere.** It is genuinely important state — something else may be driving the document — and this is its home. |
| State: assistant tier | `T0` / `T2` / `T3` chip | `muse-tiers.loadSettings().tier`. Read-only here; the settings themselves live on the assistant panel, because they configure the assistant, not the scene. |

fps is deliberately *not* in the header — see §5.

---

## 5. Bottom info bar

26px, full-bleed, `--bg-deep`, 1px top border, 12px type. **No interactive
elements at all**: `? keys` and the fake Render span both move to the header.
Where the header is session state, the footer is **scene and performance
readout** — the two things you glance at while working, never click.

### 5.1 What is available

| Fact | Source | Show? |
|---|---|---|
| Object count | `snapshot.scene.objects.length` | **Yes** |
| Terrain generator, seed, resolution | `scene.objects[…].kind.Terrain.source.Procedural` and `.size` | **Yes** |
| Landform shape | `…Procedural.landform.shape` | **Yes**, when not `plain` |
| Water present + level | `firstWater(snapshot)` | **Yes** |
| Sky preset + sun elevation | `scene.sky` | **Yes** |
| Custom-sky flag | `scene.sky.params != null` | **Yes**, as a `custom` marker on the sky group |
| Selection | `snapshot.selected` + the object | **Yes** |
| Undo depth | `snapshot.undo_depth` | **Yes** |
| fps / ms per frame | `#fps`, written by the wasm | **Yes** — and the element id must survive |
| Adapter | `adapterInfo` | **No** — moved to the header as device state |
| Wireframe | only inside the pre-joined `status_line` string | **Yes, once the engine exposes it** (§7 step 0) |
| Triangle count | derivable as `size² × 2` | Optional; cheap and honest |
| Memory | — | **Not available.** wgpu reports no allocation totals and `performance.memory` is Chromium-only and unreliable. UX §4-C aspires to a memory readout; it should be struck or deferred to an explicit engine-side budget counter. |

### 5.2 Layout

```
4 objects · ridged · seed 40122 · 512² · rift · lake 0.35 · dusk 2° · #3 cube · undo 12    58 fps (17.2 ms)
```

Left group: scene facts, middle-dot separated, elided from the right as width
shrinks. Right group: fps, accent-coloured, tabular numerals. Below 1100px the
scene group truncates from the right; fps never truncates, because on a Pi it is
the number that matters.

**Do not parse `status_line`.** The engine builds a pre-joined human string in
`App::status()`; the footer should compose its own text from `snapshot.scene`,
which it already has, so that each fact can be styled and elided individually.
`status_line` then has exactly one remaining consumer (nothing), and the
wireframe flag it uniquely carries is the reason for the one engine change in
§7.

---

## 6. Left panel — the assistant

### 6.1 One panel, two modes

`docs/UX.md` §5.4 already states the principle: natural language and the console
are "two skins over one language." Today they are two components that cannot be
open simultaneously — `App.svelte` renders `MusePrompt` only when
`!consoleOpen`. As a docked panel they become **one surface with one scrollback
and one composer**, and a mode toggle on the composer row.

- **Muse mode** (default): free text. `/` focuses it. Submission goes through
  `askTier` → `burysu_muse`, exactly as today.
- **Console mode**: typed DSL and control directives. `` ` `` focuses it and
  switches mode. Submission goes through `burysu_repl`. `↑`/`↓` walk history;
  `clear`/`cls`/`reset` clear the scrollback only — the deliberate refusal to let
  a terminal reflex wipe the scene must be preserved verbatim.

Both keyboard entries keep working and now mean "focus here, in this mode"
rather than "open one thing and close the other."

### 6.2 Turns

The scrollback is an append-only list of turns; a turn is the submitted line plus
one result. Both `burysu_muse` and `burysu_repl` return the same family of
objects, so one renderer covers both, keyed on `kind`:

| Result | Rendered as |
|---|---|
| `plan`, understood | the input in quotes; `actions` (from `Action::describe`) as a list; a provenance badge from `source` (`typed DSL` / `understood via keywords` / the tier label); `matched` keywords in mono; `created` ids as chips; `notes` as sub-lines; an undo control when `applied > 0` |
| `plan`, not understood | the miss card and its suggestion, `--danger` rule |
| `list` | the object table, each row selectable — clicking it calls `burysu_select` and the right panel's Objects section follows |
| `help` | the `HELP` block, monospace |
| `undo` / `redo` | one line: "undone" / "nothing to undo" |
| `select` | "selected #3" / "selection cleared" |
| any `error` | one `--danger` line |

`Console.svelte` already implements every one of these; the work is moving them
into a shared turn component rather than writing them.

### 6.3 Pending state and "streaming"

There is nothing to stream. Tier 2 and Tier 3 are single non-streaming `fetch`
calls returning under 200 tokens of JSON; `askTier` awaits the whole body. So the
panel shows a **pending turn**: the input echoed immediately, a status line
("asking the local endpoint…"), and the composer disabled. This is the
transparency-through-status-indicator pattern the AI-layout research calls for
[7] and it costs one boolean. Do not add SSE for a 200-token reply.

On tier failure the pending turn resolves to a two-part result: a muted note —
"tier failed: {error} — used the offline engine" (the `tierError` string already
exists) — followed by the Tier-0 card. The user sees both that the tier fell over
and that they still got an answer. That is the whole trust story of FR-AST-3, and
today it is squeezed into a footnote under a floating bar.

### 6.4 Undo of an assistant action — bug fix, not a port

An applied plan is wrapped in `begin_group`/`end_group` by `run_plan`, so **one**
`burysu_undo()` unwinds the entire utterance. `MusePrompt.undoLast()` loops
`card.applied` times and therefore eats `applied − 1` unrelated earlier edits.
The new per-turn undo calls `undo()` exactly once, and disables itself once the
turn is no longer the top of the stack (detectable by recording
`snapshot.undo_depth` at apply time and comparing). The research is emphatic that
a prominent, reliable way to revert an AI-driven change is a requirement rather
than a nicety [7]; a revert control that also destroys adjacent work is worse
than none.

### 6.5 Echo — the macro recorder made visible

`snapshot.transcript` carries the last 200 DSL lines of *every* discrete edit,
from any source — palette clicks, section sliders, REPL lines, plans. Nothing
reads it. UX §5.4 describes exactly the feature it enables: an **echo toggle**
that appends those lines to the same scrollback as dim, non-interactive ghost
turns, so a user tuning the erosion sliders watches the equivalent `filter …`
lines appear, and can then save the session as a replayable `.muse` script. The
panel is where the language is; this is where the recorder belongs.

Echo is **off by default** and, when off, the shell should ask the engine to omit
the transcript array from the snapshot — 200 strings serialized and
`JSON.parse`d on every slider tick, for nobody, is a real Pi cost.

### 6.6 Keeping the right panel in sync

**Reactivity is already free.** Every inspector section derives from
`$snapshot`; anything the assistant applies re-renders the right panel with no
wiring. The problem is not synchronisation, it is *noticing*: a plan that sets
the sky while the user is scrolled to Erosion changes the panel invisibly.

Three mechanisms, in increasing intrusiveness, and the third is deliberately not
adopted:

1. **A "changed" chip on the card.** Each turn maps its commands to section keys
   in the shell — `SetSky` → `sky`; `AddObject`/`RemoveObject`/`DuplicateObject`
   → `objects`; `SetKind` on a terrain → whichever of `land` / `bedding` /
   `erosion` / `plants` / `material` actually differs between the previous and
   new kind; `SetKind` on a water plane → `water`; `SetTransform` → `objects`.
   The card shows, for example, `changed: land · sky`. This is derived entirely
   in the shell from data it already has.
2. **Click-to-reveal.** Clicking a chip (or an individual action line) scrolls
   the right panel to that section, opening it if collapsed, and flashes the
   changed rows for ~600ms — a border-colour transition on an already-composited
   element, disabled under `prefers-reduced-motion`. Cheap and compositor-only.
3. **Auto-scroll on apply — rejected.** Moving someone's inspector because the
   assistant did something takes the panel away from them mid-task, and a plan
   often touches three sections at once, so there is no single right target. The
   chip offers the jump; the user takes it.

Tier settings live in a popover on the panel's own header, not in the right
panel and not in the scrollback: they configure the assistant, not the document.
The existing ⚙ content moves across unchanged, including the privacy paragraph,
which should stay exactly as written.

---

## 7. Migration plan

Mechanical and ordered. Each step is independently reviewable and, except where
noted, leaves the app working.

**Step 0 — one engine change (optional but recommended).**
Add `wireframe` to the JSON in `App::notify` in `crates/burysu-wasm/src/lib.rs`.
One field. It is the only engine change this proposal needs, and it unblocks both
the footer indicator and a real wireframe toggle for a shortcut that is otherwise
unreachable from the UI. Everything else is shell-only.

**Step 1 — shell state module.**
New `app/src/ui.js`: panel widths, collapse flags, per-section open state, the
selected erosion band, the assistant panel mode, echo on/off, `docName`, and the
undo depth at last save — all persisted to `localStorage` where appropriate. Pure
addition; nothing imports it yet.

**Step 2 — extract shared primitives.**
New `app/src/components/ui/`: `Section`, `Slider`, `Chips`, `Toggle`, `Swatch`,
`ColorRow`, `Splitter`. Today `TerrainLab` and `SkyLab` each re-implement the
slider markup and the debounce/coalesce dance independently.
**⚠ Highest-risk step.** `Slider` must preserve the existing timing exactly:
`captureCoalesce()` is called synchronously on `input`, *while the pointer is
still down*, and the resulting boolean is closed over by the 150ms timeout.
Calling it inside the timeout instead — the natural-looking refactor — opens a
fresh undo step for the last tick of every drag. Port the mechanism verbatim and
add a test that a simulated drag leaves `undo_depth` incremented by exactly one.

**Step 3 — the grid shell.**
Rewrite `App.svelte`'s markup as header / (left · splitter · viewport · splitter
· right) / footer, driven by the two width custom properties.
**⚠ Constraint:** `<canvas id="viewport">` keeps its `width`/`height` attributes
and its CSS max-constraints, and `Gizmo` and `TransformHud` stay inside the same
positioned wrapper as the canvas. Both read `#viewport`'s bounding rect every
frame; lifting them out of the wrapper silently misplaces every gizmo handle.

**Step 4 — `Header.svelte`.**
Absorb the TopBar `.doc` cluster, the file menu, undo/redo (now wired to
`can_redo`), Render, `?`, and the state cluster including `replBridge`. Delete
`TopBar.svelte` — its palettes are gone, its file ops are here.

**Step 5 — `Inspector.svelte` + `sections/`.**
Ten section components carrying markup moved from `TerrainLab`, `SkyLab`,
`MaterialLab`, `PresetRail`, `ObjectsDrawer` and `TransformHud`. Then delete
`Lab.svelte`, `TerrainLab.svelte`, `SkyLab.svelte`, `MaterialLab.svelte`,
`PresetRail.svelte`, `ObjectsDrawer.svelte`.
**⚠ `Lab.svelte` owns the gesture protocol.** Its root `pointerdown` →
`beginGesture()` and its window `pointerup`/`pointercancel` → `endGesture()` must
move to the inspector root, or every debounced slider drag becomes one undo step
per 150ms tick. This is invisible in a screenshot and obvious in use; test it
explicitly.

**Step 6 — the erosion band group.**
The document model already has the band fields, and `TerrainLab.svelte` already
has a working flat version (chip strip + one scoped toggle + three boundary
sliders). This step **replaces the chip strip with the elevation strip**, adds
the per-band enable dots, moves treeline and snowline onto the strip as draggable
boundaries, and adds the cross-band ghost ticks. The seven shape sliders and
their edit paths port across unchanged. Land it *after* the control language can
name a band (§3.6), so the macro recorder can record what the panel sets.

**Step 7 — `Chat.svelte`.**
Merge `MusePrompt` and `Console` into one scrollback, one composer, one mode
toggle, tier popover, echo toggle. Delete both originals.
**⚠ Fix `undoLast` (§6.4) during the move — do not port the loop.**

**Step 8 — `BottomBar.svelte` → info only.**
Remove the two controls; compose the scene readout from `snapshot.scene` rather
than `status_line`.
**⚠ Keep `<span id="fps">`.** The wasm writes into it by id via `set_text`, and
`engine.js` re-reads it every 5s to emit the `bench:` line that
`bench/PI5-SPIKE.md` greps. Renaming or removing it breaks the Pi benchmark
harness and the fps display, silently, with no error anywhere.

**Step 9 — keyboard ownership.**
Move the `keydown` handler out of `App.svelte`'s `onMount` into the shell module
so `/` and `` ` `` mean "focus the assistant panel in this mode", and add
`Ctrl+\` / `Ctrl+Shift+\` for panel collapse. The wasm's own `keydown` listener
already bails out on `INPUT`/`TEXTAREA`, so a focused composer keeps swallowing
`1`–`4`, `r`, `s`, `w` correctly — verify this still holds when the composer is
permanently on screen, because a persistent panel makes an always-focused input
much more likely than a summoned bar did.

**Step 10 — trim the snapshot.**
Omit `transcript` unless echo is on.

**Step 11 — docs.**
`UX.md` §4 (the anatomy diagram) and §5 (Labs → the inspector; the Muse bar → the
panel); `CONSOLE.md` §1 ("a panel at the bottom of the viewport" is no longer
true); `README.md`'s workspace bullet and screenshot captions;
`ShortcutOverlay`'s groups. Re-shoot `docs/img/m4-workspace.jpg`.

### Risk register

| | Risk | Mitigation |
|---|---|---|
| R1 | Slider refactor breaks undo coalescing (step 2) | Port the timing verbatim; add a drag test asserting `undo_depth` grows by one |
| R2 | Gesture listeners lost with `Lab.svelte` (step 5) | Re-home on the inspector root in the same commit; same test as R1 |
| R3 | `#fps` id lost (step 8) | Keep the id; it is an engine and benchmark contract |
| R4 | **Apply / Cancel semantics disappear.** A Lab session was one Cancel that unwound to the depth recorded at open. Docked panels have no session boundary. | Accept as a deliberate loss. Undo grouping and gesture coalescing already make a drag one step, and the panel is always live, which is the point. There is no cheap replacement: reconstructing "revert this section to its values when I opened it" needs a snapshot API the document does not have, short of walking the undo stack. **Call it out in the hallway test rather than assuming it is fine.** |
| R5 | Gizmo/HUD misplaced by DOM restructuring (step 3) | Keep them inside the canvas's positioned wrapper |
| R6 | Ten sections mounted where one Lab used to be | Collapsed sections render a header row only; three open by default; measure first paint on the Pi before and after |
| R7 | Erosion bands land before the DSL can name them | Sequence step 6 after the vocabulary change; otherwise the macro recorder silently drops 21 parameters and saved scripts rebuild a different scene |
| R8 | Persistent composer swallows single-key shortcuts | The wasm handler already skips `INPUT`; re-verify with the panel always present |

---

## 8. Design research

Web research conducted with the `pi-research` skill. Findings are used as
technique and rationale; no interface is reproduced.

### 8.1 Panel systems in DCC tools

Houdini's interface is a modular pane system in which rectangular panes hold
editor or view tabs, freely split and resized, with per-task desktop presets. Its
notable mechanic is **tab linking**: panes follow the last selected node by
default, but a tab can be pinned or assigned to a channel so several network
contexts stay visible at once
([SideFX documentation](https://www.sidefx.com/docs/houdini/basics/panes.html))
[1]. Substance 3D Painter uses a workflow-ordered panel set — assets, layer
stack, properties, viewport — reorderable and hideable
([Adobe documentation](https://experienceleague.adobe.com/en/docs/substance-3d-painter/using/interface/interface))
[2]. Maya splits attribute editing in two by intent: a deep, tabbed Attribute
Editor for node-level work and a compact text-based Channel Box for rapid
animation, both supporting pinning to hold context across selection changes
([Autodesk documentation](https://help.autodesk.com/cloudhelp/2023/ENU/Maya-Basics/files/GUID-67A58D31-4722-4769-B3E6-1A35B5B53BED.htm))
[3].

**What burysu takes.** The pinning mechanic exists because those tools retarget
an inspector across arbitrary node types, and users lose context when the
inspector follows selection. burysu does not have that problem — one terrain, one
sky, one selection — which is a substantive reason it needs neither tabs nor
pinning, and a reason the multi-open stack in §3.2 is a defensible simplification
rather than an omission. The Maya split *is* borrowed in spirit: the footer's
compact scene readout and the right panel's full controls are the same
"glanceable summary vs deep editor" division, applied to a much smaller model.

### 8.2 Information architecture

Progressive disclosure resolves the power-versus-simplicity tension by deferring
advanced or rarely used features to a second layer while keeping frequent
controls visible
([Nielsen Norman Group](https://www.nngroup.com/articles/progressive-disclosure/))
[4]. Chunking — grouping settings into meaningful semantic sets bounded by
whitespace, rules or typography — keeps working-memory load manageable, with a
practical target of roughly 3–7 top-level categories each holding 3–5 settings
([chunking principle](https://uxuiprinciples.com/en/principles/chunking)) [5].

**What burysu takes.** The `?` prose disclosure on each section header (§3.4) is
progressive disclosure applied to twelve paragraphs of genuinely valuable
explanation that must not occupy a 360px column by default. The ten-section
structure sits just above the 3–7 guidance, which is the reason the sticky
section-index rail (§3.3) exists: it re-chunks ten sections into one scannable
strip. Note also the tension this creates with the project's own stated position
in UX §5.1 — "no collapsed advanced drawer: a control worth shipping is worth
showing." That position is about *controls* and it is kept: every control is one
disclosure triangle away, none is hidden behind an "advanced" flag. Only the
prose is deferred.

### 8.3 Tabs versus accordions

Tabs suit parallel, equal-weight views and hold a fixed footprint that keeps the
layout from reflowing — valuable for spatial orientation in dense interfaces.
Accordions suit sequential or optional content, and their cost is "vertical
churn": expanding content shifts everything below it, which can disorient users
([tabs vs accordions](https://www.onething.design/post/tabs-vs-accordions)) [6].

**What burysu takes.** This is the decision in §3.2 and the source names both
sides of it. burysu's content is sequential (a filter chain) and largely optional
(bedding, erosion, plants and water are each on/off), which is the accordion
case; the churn cost is real and is paid down by scroll anchoring on toggle, a
sticky index, and a small default-open set. Tabs' fixed footprint is the one
genuine thing given up, and it is recovered partially by the index rail.

### 8.4 AI assistants beside a canvas

Effective AI integration in creative tools means embedded, context-aware
components inside a human–AI collaboration zone rather than a standalone chatbot;
split-pane layouts with the canvas in one pane and assistant output in the other;
transparency through explicit status indicators (thinking / listening) and
context pointers; granular feedback controls placed in close proximity to the
generated content; and prominent undo/redo affordances so users can revert
AI-driven changes with confidence
([AI interface layout principles](https://uxresources.info/pages/designing-effective-layouts-for-ai-interfaces/))
[7].

**What burysu takes.** The docked left panel is the split-pane arrangement; §6.3
is the status indicator; §6.6's "changed: land · sky" chip is a context pointer
and it also puts the revert affordance adjacent to the content it reverts, which
is the proximity requirement. The undo emphasis is why §6.4 treats the existing
over-undo loop as a blocking bug rather than a tidy-up: an assistant whose undo
control damages neighbouring work fails the one guarantee this pattern rests on.
burysu is already ahead of the general advice in one respect — every assistant
action goes through the same frozen command API as a mouse click, so "revert the
AI's change" is not a special mechanism at all, just undo.

### 8.5 Density, typography and dark UI

Professional interfaces should choose density by task phase: understanding
benefits from whitespace, but executing and browsing want density built on stable
modules, clear categories and a predictable scan rhythm
([UI density guide](https://www.draftroom.studio/articles/ui-density-control-guide))
[8]. For dark UIs: avoid pure black backgrounds, which cause halation around
text; desaturate accent colours so they do not vibrate against dark grounds;
convey depth by *elevation through contrast* — lighter background layers and
subtle borders — rather than drop shadows; hold WCAG minimums of 4.5:1 for normal
text and 3:1 for large text; and keep focus states highly visible for keyboard
users
([dark mode accessibility](https://www.accessibilitychecker.org/blog/dark-mode-accessibility/))
[9]. Further reading on high-density design without overload:
[Rethinking density in UX](https://www.linkedin.com/pulse/rethinking-density-ux-how-design-high-information-without-de-souza-uc92e)
[10].

**What burysu takes.** The token table in §3.7. The existing palette already
satisfies the halation and saturation guidance (`#2e3440` ground, desaturated
`#88c0d0` accent) — which is worth recording so a future restyle does not
regress it. The elevation-by-contrast rule is what removes `Lab.svelte`'s heavy
drop shadow and the translucent `color-mix` panel backgrounds, and it is
simultaneously the accessible choice and the cheap one on V3D. The task-phase
framing supports raising the section header from 11px uppercase muted micro-type
to 12px sentence-case ink: once headers are the panel's navigation, they are
being *scanned*, and scanning is the execute phase.

### Sources

1. https://www.sidefx.com/docs/houdini/basics/panes.html
2. https://experienceleague.adobe.com/en/docs/substance-3d-painter/using/interface/interface
3. https://help.autodesk.com/cloudhelp/2023/ENU/Maya-Basics/files/GUID-67A58D31-4722-4769-B3E6-1A35B5B53BED.htm
4. https://www.nngroup.com/articles/progressive-disclosure/
5. https://uxuiprinciples.com/en/principles/chunking
6. https://www.onething.design/post/tabs-vs-accordions
7. https://uxresources.info/pages/designing-effective-layouts-for-ai-interfaces/
8. https://www.draftroom.studio/articles/ui-density-control-guide
9. https://www.accessibilitychecker.org/blog/dark-mode-accessibility/
10. https://www.linkedin.com/pulse/rethinking-density-ux-how-design-high-information-without-de-souza-uc92e

**Coverage note.** Live research returned no substantive material on the historic
KPT Bryce interface itself (its sculpted control clusters and lab pattern) or on
Blender's Properties-editor tab column. The Bryce reading in this document
therefore rests on the project's own record — UX §1–2, and the references in
`README.md` — and no claim about either interface is sourced to research that
does not exist. The Blender comparison in §8.1 is deliberately omitted for the
same reason.

---

## 9. Open questions for review

1. **R4 — losing Apply/Cancel.** Is a per-Lab escape hatch worth reconstructing,
   or does gesture-coalesced undo genuinely cover it? This is the one behaviour
   the proposal removes without replacing, and the hallway test (UX §10, M4) is
   the right instrument.
2. **Land ordering.** §3.5 puts structure above the generator, reversing today's
   panel, on the strength of the project's own argument that structure is what
   makes a place. Worth confirming against how people actually work.
3. **Brush controls.** FR-TER-4 specifies five brushes with size, strength and
   falloff; two exist with none of the three exposed. The three-panel layout has
   room for a brush section but the engine has no parameters to bind. Scope it
   separately.
4. **Memory readout.** UX §4-C promises one and nothing can supply it. Strike
   from the UX plan, or add an engine-side allocation counter.
5. **Erosion band vocabulary.** §3.6 requires a band-scoped `filter` syntax
   before the panel ships. Who owns that change, and does it force a
   `DSL_VERSION` bump?
