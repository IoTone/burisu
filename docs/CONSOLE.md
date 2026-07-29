# The Console & Control Language

burysu has a command language that *is* the application, not a bolt-on. Every
palette click, lab Apply, and gizmo drag dispatches through the same frozen
command API (FSD §6.3); the console just puts a keyboard on that API, and an
external process can reach the very same seam over a socket.

This guide covers three things:

1. [Driving the console](#1-driving-the-console) — the interactive REPL in the app.
2. [The command language](#2-the-command-language) — the full vocabulary.
3. [External control](#3-external-control-the-websocket-bridge) — driving burysu from another program.

The design rationale lives in [ASSISTANT.md](ASSISTANT.md); this is the how-to.

---

## 1. Driving the console

Press **`` ` ``** (backtick) to toggle the console. It's a panel at the bottom
of the viewport with a scrollback and an input line.

- Type a command, press **Enter** — it runs immediately against the live scene.
- **↑ / ↓** walk your input history.
- **`clear`** (or `cls`) wipes the scrollback; **Esc** closes the panel.
- Results render inline: a plan lists what it did, `list` prints the scene, and
  errors show in red with the byte offset of the problem.

Two front doors, same language:

| | key | best for |
|---|---|---|
| **Console** | `` ` `` | precise typed commands, `list`, scripting, macros |
| **Muse bar** | `/` | one-shot natural-language scene description |

Everything you run is **undoable** like any edit — `undo` / `redo`, or the
normal keyboard shortcuts.

### The macro recorder — `.muse` scripts

Every discrete edit — whether you typed it, clicked a palette, or applied a lab
— is appended to a **transcript** as a re-parseable DSL line. That transcript
*is* a `.muse` script.

- **`save .muse`** downloads the whole transcript as `scene.muse`.
- **`load`** picks a `.muse` file and replays it line by line.
- **`reset`**, **`clear`** and **`cls`** clear the transcript and scrollback to
  start a fresh recording. All three are console-local and touch nothing in the
  scene: terminal words mean terminal things at a terminal prompt. The
  scene-clearing verb below is spelled the same as one of them, so it is
  reachable from the Muse bar (`/`) and the external `?repl=` bridge but
  deliberately **not** from this prompt, where people type `clear` by reflex.

Because the transcript is deterministic DSL, a saved script rebuilds the
same scene every time — which also makes it a free scene-construction test.
That was briefly untrue: the terrain echo recorded only the generator and
the palette, so a scene built in the Labs replayed without its structure,
bedding, erosion filter, plants, seed or octaves. It now records all of
them, and `echo::tests::a_built_terrain_survives_being_saved_and_replayed`
holds it to that.

**"The same scene" is to three decimals, and that is a choice.** A transcript
is a script a person reads and edits, and `move #3 to 0.10000000149011612 0 0.5`
is not a line anyone wants to edit — so each number is written to the precision
of the thing it describes: three decimals for a normalized parameter, four for
a paint coordinate (a mask texel is 1/512 across, so four resolves a fifth of
one), one for a bed count, which is a count. The cost does not accumulate:
rounding to a fixed number of decimals is idempotent, so replaying a transcript
and re-recording it gives back the same file, not a slightly different one each
time. `echo::tests::a_replayed_transcript_is_a_fixed_point` holds it to that.

Where exactness matters more than legibility — comparing two understandings,
handing a line to another process — ask for `Precision::Exact`
(`burysu-muse/src/print.rs`). It writes floats at full round-trip precision and
`parse` reads them back bit-identical; the console's plan replies carry it as
the `dsl` field.

**One printer, two readers.** The transcript is not written by a second
function that happens to produce similar text: `echo` lifts a `Command` to the
actions it would have come from and prints *those*, through the same
`print_action` a typed line goes through. Only the digit count differs. That is
what keeps a transcript a dialect of the language rather than a lookalike — the
two had drifted before, and every field the recorder dropped was a field only
the recorder knew about. Where a command has no preimage in the language (a
light, a camera, an imported heightmap, a primitive's payload), the transcript
says so in a `#` comment rather than writing a line that looks right.

Continuous gestures (dragging the gizmo, sweeping a lab slider) deliberately
*don't* record every intermediate frame — only the discrete result lands in the
transcript, so scripts stay clean. Terrain erosion records a faithful
`erode <kind> <amount>` line, which is also all the document holds — the passes
are re-derived, never baked — so it replays as intent.

---

## 2. The command language

A line is one of three things: a **compose** command, an **object** directive,
or a **natural-language** phrase. Case-insensitive. Leading filler words
(`add`, `make`, `a`, `an`, `the`, `some`, `please`, `i`, `want`) are ignored, so
`add a cube` and `cube` are the same. Blank lines and `#` comments are skipped.
Separate multiple commands with newlines or `;`.

### Compose — build the world

```
terrain <style> [scale=<scale>] [seed=<n>]
water [level=<level>] [shore=<n>]
sky <preset>
material <name>
erode [<kind>] [<amount>]
<shape> [xN | count=N]
clear                      # remove everything but the base terrain
```

**Terrain styles** (each carries a sensible default material; `moonscape` also
sets a night sky):

| style | aliases |
|---|---|
| `mountains` | mountain, ridged, ridged_mountains, peaks, alpine |
| `hills` | hill, rolling, rolling_hills, fbm |
| `dunes` | dune, desert, sand |
| `moonscape` | moon, lunar, craters |
| `volcano` | volcanic, lava |
| `snowy` | snow, arctic, glacier, ice |
| `plains` | plain, flat, prairie, plateau |

**Scale**: `small` (tiny, little, gentle, low) · `medium` (normal) · `large`
(big, huge, massive, tall, towering, high). Small/medium are 256², large is 512².

**Water level** resolves *against the actual terrain heights*, not a fixed
number — `valley_floor` is the 30th percentile of the current heightmap,
`shallow` the 15th, `deep` the 45th. Or give an absolute `level=0.0…1.0`.

```
water                      # fills to the valley floor of whatever terrain exists
water level=deep
water level=0.42
```

**Shore** (`shore=`, also spelled `beach=`) multiplies how far the beach
reaches: the sand, the flat apron the swash planes under it, and the bands
where nothing erodes and nothing takes root. A multiplier, not a width —
steepness still decides how much of it any stretch of coast gets, so a cliff
stays bare at every setting. `0` removes the sand entirely; the range runs to
`3`. **Left out, it does not move**, so a line that only changes the level
leaves a widened beach alone.

```
water shore=2.4            # a broad dissipative strand
water deep shore=0         # rock straight into the water
level shore=1.5            # move the beach without moving the water
```

**Sky presets**: `clear-day` (day, sunny, noon) · `dusk` (sunset, evening,
golden) · `night` (midnight, dark, starry) · `overcast` (cloudy, storm, grey).

**Materials**: `verdant` (grass, green, lush) · `desert` (sand, sandy) ·
`volcanic` (basalt, ash, lava, rocky) · `arctic` (snow, ice, white). Repaints
the current terrain.

**Erosion** kinds: `thermal` (default) · `hydraulic` (also `water`). Amounts:
`light` (20 passes) · `medium` (40) · `heavy` (80). Adds that many passes to
the terrain's stored amount, so repeated lines still compound the way they read
— and the Terrain Lab's sliders set the same number directly.

**Shapes**: `sphere` (ball, orb) · `cube` (box, block) · `cylinder` (pillar,
column) · `cone` · `torus` (donut, ring). Add several with `x3` or `count=3` —
they're placed in a ring.

```
terrain mountains scale=large seed=40122
material arctic
water level=deep
sky dusk
erode hydraulic heavy
sphere x5
```

### Objects — manipulate what's there

Objects are addressed by **id** (the `#` is optional). `list` shows them.

```
list                       # id · name · kind · hidden/locked flags
select <id> | select none
move <id> [to|by] x y z    # `to` is absolute (default), `by` is relative
remove <id>                # aliases: delete, rm
duplicate <id>             # aliases: copy, dup
rename <id> <name>
hide <id> | show <id>
lock <id> | unlock <id>
```

```
list
move #3 to 1 0 2
move 3 by 0 0.5 0
duplicate #3
rename 3 ridge
```

### History & help

```
undo · redo · help
```

### Natural language

Anything the parser doesn't recognize as a command is interpreted as a phrase
by the Tier-0 keyword engine (no LLM, microseconds, zero RAM) — it extracts
style, scale, water, sky, material, erosion, and primitives from free text:

```
mountains and a lake
a moonscape at dusk
towering snowy peaks with a deep lake
erode it heavily
```

The plan card (console or Muse bar) shows exactly how it understood you and
which keywords matched, so nothing is a black box. See ASSISTANT.md §4 for the
optional LLM tiers that layer on top emitting the *same* DSL.

---

## 3. External control: the WebSocket bridge

The REPL is a real API seam. Open the app with a `repl=` query parameter and it
connects to your WebSocket server, runs each line you send, and sends back a
structured JSON result — reconnecting with backoff so your driver can come and
go:

```
http://<host>:8080/?repl=ws://localhost:9001
```

(Combine with the Pi flags as needed, e.g. `?compat=1&present=readback&repl=…`.)

### Protocol

- **server → engine**: one REPL line per text frame. A frame may hold several
  newline-separated lines; they run in order.
- **engine → server**: one JSON frame per line — the result object below, with
  your input echoed back as `line` so replies correlate to requests.

### Result schema

Every result has `kind` and `ok`. The rest depends on `kind`:

| `kind` | fields |
|---|---|
| `plan` | `source` (`"dsl"`\|`"nl"`), `understood` (bool), `echo` (action descriptions), `dsl` (the same actions as canonical DSL), `created` (`[{id,name,kind}]`), `applied` (count), `notes` |
| `list` | `objects` (`[{id,name,kind,hidden,locked}]`) |
| `select` | `selected` (id or `null`) |
| `undo` / `redo` | `ok` — `false` means nothing to do |
| `help` | `text` |
| *(any)* | `error` (string) on failure |

`echo` and `dsl` are the same understanding for two different readers.
`echo` is prose to show a person; `dsl` is the language, newline-separated,
and it *is* a program — send it back and you get the same actions. A driver
that took a phrase should keep the `dsl` and send that next time instead of
guessing again, and a driver that logs what happened should log the `dsl`,
because it replays.

```
→ towering snowy peaks and a deep lake
← {"kind":"plan","source":"nl","echo":["Shape towering snowy peaks","Add water at a deep level"],
   "dsl":"terrain snowy scale=large\nwater deep","applied":2}
```

The `created` ids are the contract that lets a driver **build, then
manipulate**:

```
→ terrain mountains scale=large
← {"line":"terrain mountains scale=large","kind":"plan","understood":true,
   "created":[{"id":1,"name":"terrain","kind":"terrain"}],"applied":1}
→ move #1 to 0 1 0
← {"line":"move #1 to 0 1 0","kind":"plan","understood":true,"applied":1}
→ list
← {"line":"list","kind":"list","objects":[{"id":1,"name":"terrain",…}]}
```

### Driver sketch (Node, no dependencies)

```js
import { WebSocketServer } from 'ws';
const wss = new WebSocketServer({ port: 9001 });
wss.on('connection', (sock) => {
  const send = (line) => sock.send(line);
  sock.on('message', (buf) => {
    const r = JSON.parse(buf);
    console.log(r.line, '→', r.kind, r.ok ? '' : r.error ?? '');
    // react to r.created ids, drive the next command, …
  });
  send('terrain mountains scale=large');
  send('water level=deep');
  send('sky dusk');
  send('list');
});
```

Any language works — it's plain WebSocket text frames and JSON. The same seam
is what a native companion REPL (the Poplog build discussed in ASSISTANT.md §3)
drives through.

### In-page JS API

If you're embedding rather than driving remotely, the WASM module exports the
same thing directly (wrapped in `app/src/engine.js`):

```js
import { repl, transcript, clearTranscript } from './engine.js';
const r = repl('terrain mountains scale=large'); // → the result object
const script = transcript();                       // → the whole .muse body
```


## 6. The tunable layers

The compose verbs above say *what* to build. These adjust the layers of the
filter chain, and every option is optional — **unset means unchanged**, so a
line can move one number without restating the rest of the layer. That is also
what makes the macro recorder work: a transcript is a sequence of small edits.

```
preset alpine|foothills|canyon|monument|island|fjord|ashfields|moonscape

structure island|coast|rift|dome|crater|plain [amount=0.9] [size=0.7] [warp=0.5]
structure off

bedding [off] [amount=0.7] [beds=9] [dip=0.35]

filter [off] [gully=0.11] [lower=0.55] [upper=0.74] [blend=0.08]
filter zone=valley|hillside|summit [on|off]
       [strength=0.7] [protect=0.8] [sediment=0.55]

plants [off] [density=0.85] [size=1.0] [bare=0.4]

level level=0.42            # moves the water that is there
level deep                  # …including by semantic name
water level=0.42            # adds one if there is none, otherwise moves it
water shore=2.4             # widen the beach, leaving the level where it is
```

`structure` is the one that changes what kind of *place* the map is: fractal
noise is statistically the same everywhere, so a generator alone only ever
makes one kind of landscape. `warp` bends everything the generator draws and is
the cheapest large improvement available.

`filter` is the erosion **filter** — gullies and ridges. `erode` is the
*simulated* passes (thermal, hydraulic). They are different operators and the
console keeps them under different words.

`protect` on the filter is the slope below which nothing is carved at all.
Which end of the hill carves hardest is the *regions'* job — `filter
zone=valley strength=` and `filter zone=summit strength=` — rather than a
separate global tilt. `peaks` and `lowlands` are accepted as bare words and
name the region they were always reaching for.

The filter carves in three altitude regions — `valley`, `hillside`, `summit` —
because a grain of rock is stripped from the top, carried down the side, and
dropped at the bottom, and the three want different settings for that reason.
Without a `zone` the region options land on all three at once, which is how the
line read before the regions existed; with one they land on that region alone.

`lower` and `upper` are the two altitudes between them, in normalized relief.
They default to the two heights the **material palette** changes colour at, so
the region you tune is the region you can see, and they follow the palette when
it changes unless you have moved them yourself. `blend` is the half-width of
the crossfade. The older spellings — `treeline`, `snowline`, and
`lowland`/`montane`/`alpine` — all still parse.

The settings are interpolated across the lines and the filter is evaluated
once per texel, so there is one gully system on the map and the bands change
its character rather than its existence.

`gully` and `concentration` are **not** band options and ignore a `zone`.
The gully size cannot be one: the octave count and the slope stencil are both
derived from it as whole numbers, and interpolating it steps them — measured
at up to seven texels of relief, falling on an altitude isoline. That is a
terrace following the treeline, which is what the bands exist to avoid.

`sediment` is a band option, because deposition does not follow the carving —
debris leaves the summits and arrives in the valleys. Its *tone* is regional
too, and comes from the material palette rather than the console.

`off` means two different things and the `zone` decides which: `filter off`
removes the filter, `filter zone=summit off` stops that one region and leaves the
rest carving. Retuning a band that is off does not switch it back on — only
`on` does that.

```
filter zone=summit strength=1.3 sediment=0.1 # deep cuts, bare scoured rock
filter zone=valley off                        # nothing carves in the bottoms
filter gully=0.06                             # finer gullies, whole map
filter treeline=0.35 snowline=0.9             # move where the bands meet
```

`bare` on `plants` is the mirror of `protect`: the grade below which nothing
*grows*. The scatter has always refused to climb past a slope; this is the
other end, and at 1.0 the two meet, leaving a band of growth on the one grade
that drains without sliding. `density` runs to 5, not 1 — 1 is an ordinary
cover and the rest is headroom.

Natural language reaches most of this too — "make it a fjord", "a rift valley",
"forested hills", "trees on the slopes", "bare mountains", "layered rock". A
scene name wins over a terrain style when the two collide, unless the phrase
asks for a style.
