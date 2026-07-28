# burysu — Natural-Language Assistant ("Muse") Design

Version 0.1 — Draft for review
Companion documents: [FSD](FSD.md), [UX Plan](UX.md), [Implementation Roadmap](IMPLEMENTATION.md)

## 1. Goal

Let a user type (or eventually speak) intent instead of driving controls:

- *"I want mountains and a lake."*
- *"Make it a moonscape."*
- *"Render a flyby through the mountains."*

The assistant — working name **Muse** — turns such phrases into concrete scene
edits and render actions. It must degrade gracefully down to a Raspberry Pi 5
with 4GB RAM, and must never make the core app depend on an LLM being present.

## 2. The Key Design Move: a Tiny Target Language

The hard problem is not running a language model — it is making the *output*
small and checkable enough that even weak models (or no model) succeed. The
engine already exposes a command API (FSD §6.3). Muse never emits raw engine
commands; it emits a **Scene Intent DSL**: a compact, versioned JSON document
drawn from a closed vocabulary, which a deterministic compiler expands into
engine commands + curated presets.

```json
{
  "v": 1,
  "intent": "compose",
  "actions": [
    { "op": "add",  "what": "terrain",     "style": "ridged_mountains", "scale": "large" },
    { "op": "add",  "what": "water_plane", "level": "valley_floor" },
    { "op": "sky",  "preset": "dusk" }
  ]
}
```

```json
{ "v": 1, "intent": "flyby",
  "path": { "kind": "through_valley", "target": "terrain_1", "duration_s": 12 },
  "quality": "preview" }
```

Why this shape wins on small hardware:

- **The aesthetic quality lives in presets, not in the model.** "moonscape"
  maps to a curated bundle (cratered heightmap filter + gray regolith material
  + black sky + harsh sun). A 0.6B model only has to *pick words from a menu*.
- **Constrained decoding makes tiny models reliable.** Local backends use
  grammar-constrained generation (llama.cpp GBNF / JSON-schema mode), so output
  is valid-by-construction; the cloud tier uses structured outputs.
- **Fully validatable.** A JSON-schema check + vocabulary check runs before
  anything touches the scene. Invalid → one repair round-trip → fall back to
  the rule-based parser (Tier 0). The app can never be wedged by model output.
- **Model-agnostic.** Every provider tier emits the same DSL, so providers are
  swappable plumbing, not architecture.

The DSL is deliberately *relative and semantic* (`level: "valley_floor"`,
`scale: "large"`) — the compiler resolves these against the actual scene
(e.g. water level = 30th percentile of terrain heights), which is exactly the
judgment small models are bad at and deterministic code is good at.

## 3. REPL-First: the DSL Runs the UI

*(The Poplog influence — see
[truedat101/poplog](https://github.com/truedat101/poplog), a maintained fork
of the classic Poplog incremental-compiler environment (Pop-11, Prolog, Common
Lisp, SML on one VM), validated on the Raspberry Pi 5.)*

If an LLM is too heavy for a deployment, the feature must not collapse to
nothing — so the DSL is not merely an LLM wire format. It is **the
application's command language**, with a human-typable surface syntax and an
interactive REPL:

```
> add terrain style=ridged_mountains scale=large
terrain-1 created (512², seed 40122)
> add water level=valley_floor
water-1 created at h=0.31
> sky dusk
> flyby through_valley terrain-1 duration=12s
path-1: 9 waypoints, 12.0s — play | export
> render 1080p
```

Principles borrowed from Poplog/Pop-11:

- **Incremental and interactive.** Each line parses → validates → executes
  immediately against live state; errors are positional and recoverable; the
  session is the workspace. No batch "run script" mental model required.
- **The UI is a client of the language.** Every palette click, lab Apply, and
  gizmo commit dispatches through the same DSL layer, and the console can echo
  it as a DSL line — a free macro recorder. A saved echo stream is a
  replayable script (`.muse` file), which also gives us deterministic
  scene-construction tests for free.
- **Tiny front-ends, one core.** Typed DSL text, natural-language phrases, and
  STT transcripts are all just *sources*: NL/STT feed the tiny intent engine
  (or an LLM tier) which emits DSL; typed DSL skips straight to the parser.
  One compiler, one validator, one undo story.

**The scaling consequence:** the interactive floor of the whole feature is a
keyword/grammar matcher plus the DSL parser itself — kilobytes, microseconds,
zero RAM pressure. It runs on anything that runs the app. LLM tiers are an
enhancement layered on top, never a requirement.

**STT** is just another text source. v1.0 wires the pipeline so any transcript
string can be submitted to the same chain; actual speech capture — Web Speech
API (cloud-backed in Chromium) or on-device whisper.cpp-class models — ships
post-1.0 as input providers, evaluated with the same tiering discipline as the
LLM backends.

**Exploration (recorded, not a v1.0 commitment): hosting the DSL on Poplog
itself.** Poplog's incremental compilers emit native code (x86-64/ARM64 incl.
Pi 5) and have no WASM target, so the in-browser build keeps its own small
Rust parser. Two credible integration shapes later: (a) a native
companion/kiosk build where Poplog hosts the REPL — potentially a full Pop-11
scripting environment — and drives the engine over the command API; (b)
aligning the surface syntax so scripts port between the two worlds.

### 3.1 The control surface (implemented)

*(User-facing how-to — every command, `.muse` macros, worked examples — lives in
[CONSOLE.md](CONSOLE.md). This section is the design record.)*

The REPL is a real API seam, not just a UI affordance — one line of text in, one
structured result out — so an external process can drive the engine exactly as a
human at the console does. Three access points, one code path:

- **In-browser console** — the `` ` `` (backtick) panel. Type a line, see the
  result; `save .muse` downloads the macro transcript, `load` replays one.
- **JS API** — `burysu_repl(line: string) -> json`, plus `burysu_transcript()`
  / `burysu_clear_transcript()` for the macro recorder. Exported from the WASM
  module; wrapped as `repl()` / `transcript()` in `app/src/engine.js`.
- **WebSocket bridge** — open the app with `?repl=ws://host:port`. It connects
  to that server and speaks the protocol below, reconnecting with backoff. This
  is the seam a native companion (the Poplog build, §3 above) drives through.

**A line is one of:** typed DSL (`terrain mountains scale=large`), a
natural-language phrase (`a moonscape by a lake`), or a control directive —
`list`, `help`, `undo`, `redo`, `select <id>` / `select none`. Manipulation
verbs address objects by id: `move #3 to 1 0 2`, `remove #3`, `duplicate #3`,
`rename #3 ridge`, `hide #3` / `show`, `lock #3` / `unlock`.

**The result** is a JSON object. Every result carries `kind` and `ok`; the rest
depends on `kind`:

| `kind`   | fields |
|----------|--------|
| `plan`   | `source` (`"dsl"`\|`"nl"`), `understood`, `echo` (action descriptions), `created` (`[{id,name,kind}]`), `applied` (count), `notes` |
| `list`   | `objects` (`[{id,name,kind,hidden,locked}]`) |
| `select` | `selected` (id or null) |
| `undo` / `redo` | `ok` (false = nothing to do) |
| `help`   | `text` |
| *(any)*  | `error` (string) on failure |

The `created` ids are the contract that lets a driver build then manipulate:
`terrain mountains` → `{created:[{id:0,…}]}` → `move #0 to 0 1 0`. Because every
line routes through the frozen command API (FSD §6.3), each is atomic and
undoable, and each discrete edit — from the REPL, the palettes, or a lab — is
appended to the transcript as a re-parseable DSL line. That transcript *is* the
`.muse` script: deterministic, replayable, and diffable.

**WebSocket framing.** Server→engine: one REPL line per text frame (or several
newline-separated lines, run in order). Engine→server: one JSON frame per line —
the result object above with the input echoed back as `line` so replies
correlate to requests. Comment lines (`#…`) and blanks in a replayed `.muse` are
skipped.

## 4. Provider Tiers

One interface, four backends, selected in Settings ▸ Assistant. Every tier is
optional except Tier 0, which is always present.

**Built as of this writing: 0, 2 and 3.** `app/src/muse-tiers.js` offers three
choices — offline, an OpenAI-compatible endpoint, and the Anthropic API — and
**Tier 1 (in-browser wllama) is designed and not implemented**; the row below
is a specification, not a description. Two other gaps between this table and
the code are worth stating rather than discovering: there is **no
grammar-constrained decoding** on any tier (a tier is given `VOCABULARY` as a
system prompt and its reply is un-fenced and handed to serde, which rejects
anything that is not an `Action`), and Tier 3's "structured outputs" means the
same thing. The safety argument is unaffected — it rests on serde and the
shared compiler, not on the model being well-behaved — but the *quality*
column assumes a constraint that is not there, and an unconstrained model on a
growing vocabulary gets worse rather than better. `print_action`
(`burysu-muse/src/print.rs`) is the groundwork: a canonical form for every
action, checked against the published vocabulary by
`print::tests::the_published_vocabulary_names_every_op_and_no_others`, which is
what a grammar would have to be generated from.

| Tier | Backend | Client footprint | Latency (est.) | Pi 5 (4GB) | Network | Quality |
|---|---|---|---|---|---|---|
| **0 — Intent parser** | Rule/keyword grammar, in-app (Rust) | ~50 KB | < 10 ms | ✅ always on | none | Handles the catalog phrases + simple composition |
| **1 — In-browser LLM** | wllama (llama.cpp-WASM, CPU+SIMD), e.g. Qwen3-0.6B-Instruct Q4 | 350–700 MB one-time download, cached in OPFS; ~0.5–1 GB RAM while loaded | 2–8 s desktop | ⚠️ off by default (RAM + ~20–40 s latency) | none after download | Good within DSL, with grammar constraint |
| **2 — Local endpoint** | OpenAI-compatible URL (Ollama, llama.cpp-server, LM Studio) on LAN/localhost, 3–8B model | ~0 | 1–3 s (server-dependent) | ✅ client side is free — **best Pi story** | LAN only | Very good |
| **3 — Cloud (BYO key)** | Anthropic API, default `claude-haiku-4-5` with structured outputs | ~0 | 1–3 s | ✅ | internet, opt-in | Best; also enables freeform "refine" dialogue |

Notes:

- **Tier 1 runs on CPU, not WebGPU, on purpose.** The GPU belongs to the
  renderer; WebGPU LLM runtimes (WebLLM) would contend with the viewport and
  are unproven on the Pi's V3DV driver. CPU inference via WASM SIMD threads is
  slower but non-interfering, and DSL outputs are short (< 200 tokens).
- **Tier 2 is the recommended path for Pi 5 users**: the Pi runs burysu, a
  desktop/homelab box runs Ollama. Running Ollama *on the same 4GB Pi* next to
  Chromium is not supported guidance (a 3B Q4 model alone wants ~2 GB).
- **Tier 3 cost**: a request is roughly 1.5K input tokens (system prompt is
  cached) + ~200 output ≈ **$0.002–0.003 per command** at Haiku 4.5 pricing —
  effectively free at hobbyist volumes. Key stored locally, never bundled.
- Tier 0 is also the **silent fallback** for every other tier (timeout,
  invalid output after repair, endpoint unreachable), so the feature always
  responds with *something* — worst case, its best-effort parse plus a note.

### Provider contract

```
interface MuseProvider {
  id: "builtin" | "local-llm" | "endpoint" | "cloud"
  available(): Availability          // ready | needs-download | needs-config | unsupported-device
  interpret(utterance, sceneSummary): Promise<IntentDoc>   // must resolve/reject < 20 s
}
```

`sceneSummary` is a ~300-token digest of the current scene (object list, sizes,
active sky) so requests like "make the mountains taller" and "the lake" resolve
against reality. Prompt + few-shot examples + vocabulary are shared across
tiers 1–3; only transport differs.

## 5. The Flyby (new capability this drives)

"Render a flyby" needs a minimal camera-animation capability, which was
previously out of scope. Scoped tightly:

- **Path model**: Catmull-Rom spline through waypoints, with three semantic
  generators the DSL can name — `orbit(target)`, `through_valley(terrain)`
  (follows the low-elevation channel of the heightmap), and
  `flyover(terrain, altitude)`. Terrain-collision margin enforced by the
  compiler; user can drag waypoints afterward like any other scene edit.
- **Playback**: real-time preview-quality playback in the viewport (this is
  just the existing preview renderer + an animated camera).
- **Export**: preview-quality frames encoded to H.264/VP9 via **WebCodecs**,
  720p30 default. On the Pi 5 this renders faster than real time at preview
  quality; on desktop it's trivial. **Path-traced video is explicitly
  post-1.0** — at ~10 s+/frame it is not viable on the target hardware.
- Keyframe animation of anything other than the camera stays out of scope.

## 6. Interaction Contract (summary — full UX in [UX.md §5.4/§6.5](UX.md))

1. User summons the Muse bar (`/` or the ✨ pebble), types intent.
2. Provider returns an IntentDoc; the compiler renders a **plan card** in plain
   language: *"Add large ridged mountains · Add a lake at the valley floor ·
   Switch sky to Dusk"* with a nano-preview refresh.
3. **Apply** executes it as **one undo group**; **Refine** keeps the dialogue
   open (tiers 2–3); **Discard** drops it. Nothing mutates the scene before
   Apply.
4. The card labels which tier answered ("interpreted on-device") — honesty
   about where text went is part of the trust story.

## 7. Privacy & Requirements Impact

- FSD NFR-10 ("no network post-load") gains two explicit, opt-in exceptions:
  Tier 2 (user-configured LAN URL) and Tier 3 (user-supplied API key). Both
  are labeled in the UI at the moment of use; tiers 0–1 keep the promise
  absolutely. Utterance + scene summary are the only data sent — never
  heightmaps, renders, or files.
- New FSD requirements: **FR-AST-1…9** (assistant, REPL, STT pipeline) and
  **FR-FLY-1…4** (flyby); see [FSD §4.8–4.9](FSD.md).
- New risks: model-download size on metered connections (mitigate: explicit
  size prompt before Tier 1 download); DSL vocabulary creep (mitigate: the
  vocabulary is versioned with the schema and compiler in one crate).

## 8. Validation Plan

- **Golden utterance suite**: ~100 phrases → expected IntentDocs, run against
  Tier 0 in CI and against tiers 1–3 in a scheduled job; per-tier accuracy is
  tracked and gates enabling a tier by default.
- Latency budgets asserted per tier on both reference machines during the
  milestone spike (M-AI in [IMPLEMENTATION.md](IMPLEMENTATION.md)).
- UX test: "make this scene with only the Muse" — success = no manual-tool
  fallback needed for the three headline phrases.
