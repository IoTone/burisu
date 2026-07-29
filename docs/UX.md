# burysu — UX Plan

Version 0.2 — Draft for review
Companion documents: [FSD](FSD.md), [Implementation Roadmap](IMPLEMENTATION.md), [Assistant Design](ASSISTANT.md)

## 1. Design North Star

Bryce (1994) was loved for a specific feeling: **a playful instrument, not an
engineering tool**. You opened it and thirty seconds later something beautiful was
on screen. The UI was a moody, sculpted environment of its own — dark slate,
beveled sphere-buttons, no OS chrome — and it made you want to *poke* things.

burysu's UX goal, ranked:

1. **Instant gratification** — a good-looking scene renders on first launch; every
   control gives immediate visual feedback.
2. **The Bryce mood, reinterpreted** — dark, sculptural, slightly weird; an homage
   in spirit, not a pixel copy.
3. **Modern expectations underneath** — undo everywhere, keyboard shortcuts,
   resizable panels, no modal dead-ends, accessibility.

## 2. Homage vs. clone (legal + design stance)

We recreate the *interaction ideas* (tool palettes as sculpted objects, labs,
nano preview, trackball camera) with **original artwork, original icons, original
name**. No Bryce assets, fonts, or icon shapes are copied; marketing copy says
"inspired by classic 90s landscape tools", not "Bryce clone".

## 3. Visual Language

| Token | Value (initial) | Notes |
|---|---|---|
| Canvas base | `#2E3440` → `#3B4252` vertical wash | The signature dark slate |
| Panel relief | soft outer dark / inner light bevels | CSS, not bitmaps — must scale |
| Accent | `#88C0D0` (glacier) | Selection, active tool |
| Warning accent | `#D08770` | Destructive, errors |
| Text | `#E5E9F0` on slate, min contrast 4.5:1 | Bryce's tiny gray text is *not* copied |
| Type | One humanist sans (e.g. Inter), 13px base UI | Single font file, subset |
| Iconography | Monoline glyphs inside circular "pebble" buttons | The sculpted feel comes from the pebble, so glyphs stay simple and legible |
| Motion | 120–180 ms ease-out; labs slide up like a drawer | Pi 5: all animation is compositor-only (transform/opacity) |

A `high-contrast` theme toggle flattens bevels and raises contrast — the original
Bryce was an accessibility nightmare; we keep the mood *and* pass WCAG AA.

## 4. Application Anatomy

Single window, two columns: the landscape, and the settings that shape it. The
prompt bar floats over the first rather than owning a third. Nothing takes the
screen over.

```
┌──────────────────────────────────────────────────────────────────────────┐
│ ◉ burysu  ↶ ↷ │ new save open script │ hm↓ hm↑    adapter · ?keys · ▶Render │  A
├────────────────────────────────────────────────┬─────────────────────────┤
│                                                │ ▾ SCENE                 │
│                                                │  [presets] [+ objects]  │
│                 3D VIEWPORT                    │ ▾ LAND                  │
│            (canvas, engine-owned)              │  generator · structure  │
│                                                │ ▾ PAINT                 │  B
│                       ┌────────┐               │  height · relief        │
│                       │ gizmo/ │               │ ▾ MATERIAL              │
│                       │ sel HUD│               │ ▸ SKY & LIGHT           │
│                       └────────┘               │ ▸ CAMERA                │
│        ╭─── ✦ describe… ────────────╮          │                         │
│        ╰────────────────────────────╯          │                         │
├────────────────────────────────────────────────┴─────────────────────────┤
│ 1 object · Ridged · seed 0 · 256² · undo 3   clear-day   ▸ terrain   60fps │  C
└──────────────────────────────────────────────────────────────────────────┘
```

- **A — Header.** Document state and document verbs: undo/redo, new/save/open,
  the `.muse` script recorder, heightmap import/export, the adapter in use, the
  shortcut sheet, and Render. Nothing here shapes the landscape — that is the
  settings column's job, and a control in two places is a control you look for
  twice.
- **B — Workspace.** The **viewport** takes the width; the **settings column**
  is every control that shapes the scene, in the order the engine applies
  them — scene, land, paint, material, sky, camera.

  The **assistant** floats over the viewport, centred, near the bottom, and the
  console takes the same space so only one of the two is ever up. It had a
  docked column of its own for a while and that was wrong twice over: a prompt
  belongs over the thing it is about, and a control used in bursts should not
  hold a fifth of the width permanently.

  Collapsible sections, not tabs. These are consecutive stages of one filter
  chain: bedding runs before the erosion filter, plants read the material, the
  water level is a percentile of the terrain's own heights. Tabs would sever
  those adjacencies or force the same control into two places. Several sections
  open at once, because tuning one stage almost always means watching another.
  Three are open at boot — a starting point, the ground, and what it is made
  of.
- **C — Bottom bar.** Information, and nothing you can press. The engine's own
  `status_line` (objects, generator, seed, resolution, undo depth), the sky, the
  selection, and the frame rate. A status line you can click is one you have to
  read twice to know whether you can.

Below 900px the settings column narrows but stays, because it is what you came
for; the prompt bar floats over the viewport at any width.

**What this replaced.** Three full-screen Labs that slid over the workspace with
Apply/Cancel, and a mode bar (*Create* / *Edit* / *Sky & Fog*) that swapped the
header palette and the preset rail together. Both were takeovers: you could not
see the erosion sliders and the material at the same time, and the mode you were
in decided what the left rail was for. The Apply/Cancel pair is a real loss and
a deliberate one — a panel that is always open cannot have it. Undo is what it
was, and every control here dispatches one ordinary undoable command.

## 5. The settings sections

Formerly the Labs. Same controls, no takeover: they are sections of the right
column, and the preview is the viewport that was always there.

### 5.1 Terrain Lab
- Generator stack — algorithm picker (fBm / ridged / billow / diamond-square),
  seed dice button, octaves/gain/lacunarity sliders; "New random" is one click.
- **No 2D heightmap paint view.** The original sketch had one, with a separate
  canvas showing the mask as flat colour. It went, for the same reason the Labs
  went: it is a second place to look at the thing you are already looking at.
  You paint on the landscape and you watch the landscape change — a mask
  rendered as a grey blob tells you where the brush went, which is what the
  brush ring already tells you, and it does not tell you the one thing you
  actually want to know, which is whether the result looks right. Sculpting and
  masks live in **§5.5 Paint**.
- Erosion filter block: on/off, then seven sliders — strength, gully size,
  coverage, detail spread, gully weight, rounding, sediment. No collapsed
  "advanced" drawer: a control worth shipping is worth showing, and one that
  has to be hidden is usually one that should have been a constant. The set
  was chosen by measurement, not taste — see the `ErosionFilter` doc comment
  for what was cut and why. Non-destructive, so every control is an ordinary
  undoable edit. Credits the technique inline —
  [Fast and Gorgeous Erosion Filter](https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html).
- Simulated erosion block: thermal and hydraulic **amounts**, one slider each.
  Deliberately not a "run it again" button: an amount can be taken back down,
  a button press can only ever add. The renderer re-derives the terrain from
  the generator each time, so the slider is reversible and undo is a
  two-integer patch rather than an embedded heightmap.
- Filters row: posterize/terrace, invert — each opens a small parameter
  popover with live preview and Apply.
- Import/export heightmap PNG buttons.

### 5.2 Sky Lab
- Dominant feature: a **sun position dome** widget — drag the sun around a
  hemisphere, see the viewport light change live (FR-SKY-4).
- Sliders: turbidity/haze, horizon bias, fog (color/density/height), cloud
  coverage/scale/altitude/softness.
- Preset shelf across the bottom (dawn/noon/dusk/night/alien…), click to apply,
  alt-click to overwrite a user slot.

### 5.3 Material Lab
- Layer list (≤4) with per-layer color/roughness controls and the Bryce-style
  drivers: altitude / slope / orientation response curves shown as small editable
  ramps.
- Live preview on a sphere + on the actual selected object in a mini viewport.
- Preset shelf with categories (rock, snow, sand, grass, water, glass, metal, weird).

### 5.4 The Muse (natural-language assistant)

Not a lab and not a chatbot window — a **summonable prompt bar** that drops
from the top of the viewport (`/` or the ✨ pebble in the top bar), in keeping
with Bryce's "magic assistant" spirit. Technical design in
[ASSISTANT.md](ASSISTANT.md).

```
┌───────────────────────────────────────────────────────────────┐
│ ✨  I want mountains and a lake▁                        [Esc] │
│     try: "moonscape" · "flyby through the valley" · "dusk"    │
├───────────────────────────────────────────────────────────────┤
│  PLAN                                     interpreted on-device│
│   • Add large ridged mountains                                 │
│   • Add a lake at the valley floor                             │
│   • Switch sky to Dusk                          ┌────┐         │
│                                                 │nano│         │
│  [ Apply ]   [ Refine… ]   [ Discard ]         └────┘         │
└───────────────────────────────────────────────────────────────┘
```

Rules that keep it trustworthy:

- **Nothing changes until Apply.** The plan card lists actions in plain words;
  the nano preview shows a speculative render of the result. Apply = one undo
  step; Ctrl+Z reverses the whole plan.
- **Always answers.** If the configured backend is slow, offline, or produces
  garbage, the built-in parser answers instead, and the card says so.
- **Provenance is visible.** A small caption states where interpretation
  happened ("on-device" / "local server" / "cloud"), and tiers that leave the
  device are opt-in via Settings ▸ Assistant with a plain-language explanation.
- **Refine keeps context** on capable tiers ("make the mountains snowier"),
  and degrades to a fresh parse on Tier 0 — the button never disappears, the
  caption just sets expectations.
- Suggestion chips seed discoverability and double as our golden test phrases.
- **Console mode** (⌥ toggle in the bar): the same surface becomes a
  Poplog-style REPL — power users type DSL directly (`add terrain
  style=ridged_mountains`), see immediate results, and can turn on *echo* so
  every manual UI action prints as a DSL line (a live macro recorder;
  save-as-script). Natural language and the console are two skins over one
  language — see [ASSISTANT.md §3](ASSISTANT.md).

Flyby requests produce a plan card with a path overlay drawn in the viewport
(waypoints are draggable pebbles), a ▶ preview-playback button, and an
"Export video…" action wired to the render transport.

### 5.5 Paint

The one part of the document that is a decision rather than a rule. Everything
else here is a generator, an operator or a threshold; this is where you point.

- **Two brushes, four verbs.** *Height* raises and carves; *relief* softens and
  sharpens. Both are signed, so two chips carry four verbs and there is no
  eraser that behaves differently from the thing it erases. Relief is one
  kernel with a sign — positive walks each texel toward its local mean,
  negative walks it away — so sharpening is softening's exact inverse rather
  than a second filter chosen to look opposite.
- **Nothing else is a brush.** A brush is a direct instrument: you push the
  ground and the ground moves, under the cursor, while you draw. A target that
  changed which *rule* governs a region would be an indirect one — the result
  would depend on parameters in another panel — so it belongs to that operator,
  as a mask edited where the operator is edited. The tell is the panel: a
  direct target needs one word, an indirect one needs a sentence. See
  [ADR 0003](adr/0003-the-brush-moves-the-ground-and-nothing-else.md).
- **Three numbers and a polarity.** Strength, size, edge, and a ± toggle. There
  is no fourth number: size, edge and amount are the whole of a radial brush,
  and everything a paint program adds beyond them — texture, scatter, angle,
  jitter — exists to imitate a physical tip, which a mask saying *where a rule
  applies* has none of. The toggle is separate from the strength because a
  slider running −1 → 1 would put the useless value in the middle, give every
  magnitude two positions, and make "a bit stronger" mean two different drag
  directions depending on which half you were in.
- **The painted mask and the band's altitude window are one number.** A user has
  no reason to think of "where the altitude puts this band" and "where I painted
  it" as separate things, so they are resolved into the single weight the band
  reads. Positive paint is an *override* — interpolated toward a normalized
  target, so the three weights still sum to exactly one and no terrace appears
  along the edge of a stroke. Negative paint is a *removal*: it takes weight
  away without giving it to anyone, which the filter already reads as "less
  erosion here". Painting all three away is an off switch you can draw.
- **A tool, not a mode.** One toggle arms the brush; while armed the first mouse
  button paints and every other button still orbits, so the camera never becomes
  unreachable and there is nothing to escape from. A ring on the ground shows
  the reach, computed from the ray and the terrain it hits rather than guessed
  from the slider — a size indicator that is wrong at every angle but straight
  down is worse than none. It turns red when the polarity is negative.
  `[` and `]` resize it without leaving the viewport, because size is the one
  brush setting you change *between* strokes rather than before a run of them.
  They step geometrically: the radius spans fifty to one, so a fixed step is
  either useless at the small end or glacial at the large, and "a bit bigger"
  means a proportion when the thing is a circle. Stowed, the same two keys
  still swing the sun as they always did — which is what arming a tool means,
  the panel says which state you are in, and the sun now has two sliders of its
  own in the Sky Lab.
- **Strokes, not pixels.** The document stores the path and the brush, never the
  mask. Same choice the rest of the document makes, and the same four things
  bought: a scene file stays kilobytes, a whole drag is one undo step, the
  `.muse` transcript can print a stroke and read it back, and the mask is
  resolution-independent — the 256² you tune at and the 2048² you render at get
  the same painting rather than the same number of texels. A stroke is evaluated
  as the brush falloff over the path's own distance field, so how fast the
  pointer was sampled cannot change the result, and drawing slowly cannot dig
  deeper than drawing quickly.
- **Nothing is baked.** The generator, the beds, the gullies, the passes and the
  plants all stay live underneath; reseeding keeps the painting, and the painting
  survives a preset. This replaced a shift-click brush that wrote the heights and
  then snapshotted the whole terrain into an embedded PNG — one click destroyed
  every one of those.

## 6. Core Flows

### 6.1 First launch (the 30-second promise)
1. Capability check passes → default scene fades in: terrain + ground + dusk sky.
2. Nano preview starts tracing immediately — the user sees "the pretty version"
   forming in the corner within ~2 s.
3. A dismissible 3-step coach-mark tour points at: Create palette → trackball →
   Render button. No account, no dialog, no template chooser.

### 6.2 Make a landscape
Create ▸ terrain pebble → terrain drops into scene at origin, selected →
double-click (or Edit ▸ Terrain Lab) → randomize/erode/paint → Apply →
pick a material preset from the rail → Sky & Fog ▸ drag sun → ▶ Render.

### 6.3 Render & export
▶ starts progressive render **in the viewport itself** (Bryce-style: the
workspace becomes the render, refining pass by pass). UI stays live; ⏸/⏹ and
"Save image…" appear; Esc returns to editing, render resumable from the transport.

### 6.4 Recover
Reopen after crash/close → "Restore last session?" toast → one click back.

### 6.5 Speak a scene (Muse)
`/` → type "I want mountains and a lake" → plan card + speculative nano
preview → Apply → refine by hand or by follow-up phrase ("moonscape instead")
→ "flyby through the mountains" → path overlay appears → ▶ preview → Export
video. The whole flow works offline on Tier 0; richer phrasing works as the
user steps up tiers in Settings.

## 7. Input Model

| Input | Action |
|---|---|
| LMB drag (empty) | Trackball orbit |
| MMB / Space+drag | Pan |
| Wheel / pinch | Dolly |
| LMB click | Select; drag gizmo handles to transform |
| B | Arm / stow the brush |
| LMB drag (brush armed) | Paint the armed channel; a whole drag is one undo step |
| Any other button (brush armed) | Still orbits — the brush takes one button, not the viewport |
| [ / ] | Swing the sun — or, while the brush is armed, resize it by a quarter |
| G / R / S | Grab (move) / rotate / scale selected, axis keys X/Y/Z |
| Ctrl+Z / Ctrl+Shift+Z | Undo / redo |
| Ctrl+D, Del | Duplicate, delete |
| 1 / 2 / 3 | Create / Edit / Sky&Fog palette |
| T / K / M | Terrain Lab / Sky Lab / Material Lab (for selection) |
| / | Summon the Muse prompt bar · Esc dismisses |
| Ctrl+R | Start/resume render · Esc: back to edit |
| Ctrl+S / Ctrl+O / Ctrl+E | Save / open / export image |
| ? | Shortcut overlay |

Touch (tablet-class): one-finger orbit, two-finger pan/pinch, long-press select,
toolbar buttons sized ≥40px. Touch is Tier-2 polish, not a v1.0 gate.

## 8. Feedback & Status Rules

- Every slider affects the viewport within one frame (preview pipeline), and the
  nano preview within 2 s (debounced re-trace) — the two-speed feedback loop is
  the product's heartbeat.
- Long operations (erosion, big renders) show progress *in place* with a cancel
  affordance; the UI thread never blocks (engine work is async by construction).
- Errors are toasts with a plain-language sentence and one action ("Terrain too
  large for this device — use 512²?"). Panics show the diagnostic overlay (FSD §6.4).
- The status readout (fps/memory) is always visible in C — on a Pi 5 the user can
  *see* when they're near the ceiling instead of hitting a wall.

## 9. Accessibility

- All controls reachable by keyboard; visible focus ring (accent color).
- ARIA labels on pebble buttons (icon-only otherwise); labs are focus-trapped
  dialogs with proper roles.
- Contrast: AA in default theme, AAA-leaning in high-contrast theme.
- No information conveyed by color alone (selection = ring + brightness).
- Reduced-motion media query disables lab slide/scale animations.
- Sliders: arrow-key steps, Shift for fine, numeric entry on double-click.

## 10. UX Validation Plan

| Stage | Method |
|---|---|
| M2 (workspace shell) | Hallway test, 5 users: "make any landscape and render it" — success = unaided completion < 5 min |
| M4 (labs) | Task-based test per lab; measure time-to-first-pleasing-terrain |
| M5 (Pi 5) | Same tasks on the Pi 5 — perceived responsiveness questionnaire; any "feels stuck" moment is a bug |
| M-AI (Muse) | "Make this scene using only the prompt bar" — success = the three headline phrases (mountains+lake, moonscape, flyby) need no manual-tool fallback |
| Ongoing | Nano preview honesty check: side-by-side nano vs final render must "look like the same picture" to testers |
