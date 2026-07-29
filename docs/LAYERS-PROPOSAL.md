# A stack for the terrain chain, and an IR over it — design investigation

Status: **investigation and proposal. Nothing here is built, and most of it
should not be.**
Companion documents: [FSD](FSD.md) · [IMPLEMENTATION](IMPLEMENTATION.md) ·
[ASSISTANT](ASSISTANT.md) · [CONSOLE](CONSOLE.md) ·
[WEBGPU-PLATFORM-NOTES](WEBGPU-PLATFORM-NOTES.md) · [pi5-findings](pi5-findings.md)

Read against `dd01c2a` **plus the uncommitted working tree** (twelve files, the
banded erosion filter). That in-flight work changes the answer to both
questions, so it is treated as fact throughout and flagged where it is not yet
committed.

---

## The short answer

**On the stack.** The terrain chain is already a stack: fixed order, six
entries, one instance of each. Of the three things "make it a layer stack"
would buy — *reordering*, *masks*, *more than one instance of an operator* —
only the third is both valuable and currently unreachable. Masks have just been
built, narrowly and well, inside the erosion filter (§0.5). Reordering is worth
the least and costs the most: every ordering decision in the chain is argued in
a comment, and the arguments are good.

Before any of it, one thing has to be fixed that is not a feature: **the chain
has no defined height space** (§0.4). Units in the working buffer depend on
which stages ran. In a fixed chain that is a wart; in a stack where a user
inserts an operator in the middle, it means the inserted operator silently
changes what every operator above it means. That is the largest hidden cost
here, it is a re-tune rather than a refactor, and a stack built without it does
not have the property the project cares most about.

**On the IR.** The Muse already has an IR — `Action` — and the proposal to
"expand it into a simple deterministic IR" would build a second one. What is
missing is a **printer**: there is no `Action → text` function anywhere in the
crate. `echo` prints `Command`s, one step further downstream, and it is neither
total nor lossless — it currently drops three terrain fields (§0.8.1) and emits
an `add` line for a `SetKind` (§0.8.2). Fixing that is small, independent of
everything else, and is the property harness that would catch a stack migration
dropping a field — which is exactly the failure the echo path has already had
once.

The working tree also shows the project has *already* solved sub-entity
addressing for a closed set (`filter zone=alpine on strength=1.3`, §0.6). That
is most of the answer to question 2, and it generalises to an open set only by
replacing names with stable ids.

---

## Part 0 — What is actually there

### 0.1 The pass chain, in order

`Renderer::sync_scene` (`burysu-gpu/src/lib.rs:1008`) is the single entry point.
It finds the first visible terrain (`lib.rs:1028–1031`), builds a cache key
(`lib.rs:1067–1075`), and on a miss re-runs the whole chain from a fresh base
(`lib.rs:1076–1122`). The governing rule is stated at `lib.rs:1077–1080`:
*everything downstream of the generator is non-destructive; the whole chain
re-runs over a freshly generated base every time any part of the key changes.*

| # | Stage | Entry | Reads | Writes |
|---|---|---|---|---|
| 1 | **Generate** (spectral) | `lib.rs:1083` → `regenerate` `lib.rs:1392` → `NoiseGen::generate` `noise.rs:852`† | `params_buf` (storage, not uniform — V3D B7, `noise.rs:118–127`) | `heights_buf` (**raw units**), `minmax_buf` |
| | | `noise_main` @8×8 (`noise.wgsl:169`), then `reduce_pass1` @128 (`noise.wgsl:188`) and `reduce_pass2` @64 (`noise.wgsl:214`). **Landform shape and domain warp are fused into this kernel** (`noise.wgsl:102` `warp_pos`, `noise.wgsl:125` `shape_height`) — not separate passes. |
| 1′ | **Generate** (diamond-square) | `noise.rs:853–857` | — | CPU `generate_raw`, then `upload`; reduction only |
| 1″ | **Import PNG** | `lib.rs:1086–1092` → `import_heightmap` `lib.rs:1401` → `upload` `noise.rs:905` | PNG bytes | as above. Power of two in [64, 2048] (`lib.rs:1402`) |
| 2 | **Bedding + erosion filter** (one fused pass) | `lib.rs:1097–1109` → `apply_erosion_filter` `lib.rs:1419` → `erosion_filter` `noise.rs:606`† | `fp_buf`, `heights_buf` | `heights_b` (scratch, **normalised units**), `ridge_buf` |
| | | Early-out clears the ridge buffer when filter and bedding are both off. The reduced `(min,max)` is copied **into the params struct's tail on the GPU** rather than bound (§1.3). `erosion_main` @8×8 (`erosion.wgsl:270`). Then `heights_b → heights_buf` and a re-reduce. |
| 3 | **Thermal relaxation** ×`thermal_passes` | `lib.rs:1112–1114` → `erode` `lib.rs:1428` → `NoiseGen::erode` `noise.rs:495`† | `ep_buf`, the pair | the other of the pair |
| | | True ping-pong via two pre-built bind groups, every dispatch inside **one** compute pass. Odd count ⇒ copy home. Capped at `MAX_SIM_PASSES = 240` (`lib.rs:45`, applied `lib.rs:1060–1061`). |
| 4 | **Hydraulic relaxation** | `lib.rs:1115–1117` | same | same. Order argued at `lib.rs:1110–1111`: thermal decides where the loose material is, hydraulic where it goes |
| 5 | **Beach** | `lib.rs:1120` → `beach` `lib.rs:1435` → `NoiseGen::beach` `noise.rs:568`† | `heights_buf` (**raw units again**), `minmax_buf`, `ep_buf` | `heights_buf` **in place** |
| | | Last, deliberately (`lib.rs:1118–1119`). A no-op dispatch when `water < 0` rather than a CPU branch, *because the alternative is a second cache key* (`noise.rs:557–567`). |
| — | **Publish** | `sync_to_texture` `lib.rs:1576` | `heights_buf` | `hm_texture`; bumps `terrain_generation`; sets `shadow_dirty` |
| — | **Scatter** (downstream) | `lib.rs:1128–1154` | finished heights | vegetation instances, keyed on `terrain_generation` (`lib.rs:1138–1147`) |

† line numbers in `noise.rs` are pre-working-tree; the functions are unchanged
in shape, the parameter packing is not (§0.5).

### 0.2 The cache key

```rust
// burysu-gpu/src/lib.rs:31–39
type TerrainKey = (
    TerrainSource, u32 /*size*/, Option<Strata>, Option<ErosionFilter>,
    u32 /*thermal*/, u32 /*hydraulic*/, i32 /*water × 4096*/,
);
```

Compared with `!=` on the whole tuple (`lib.rs:1076`) — **all or nothing**.
There is no notion of "entry 3 changed". The water level is quantised to
1/4096 so that dragging the slider is a handful of rebuilds rather than one per
frame (`lib.rs:1062–1066`). That quantisation is the project's existing answer
to cache-key thrash and the right precedent for any float in a stack key.

### 0.3 The live GPU footprint of one terrain

`heights_buf`, `heights_b`, `ridge_buf`, `hm_texture`, `ridge_texture` — five
full-map allocations at `size² × 4`, plus a 512-byte `minmax_buf`
(`noise.rs:754–770`, `noise.rs:354–365`, `noise.rs:433–440`,
`lib.rs:1528–1529`). At 512² that is 5 MiB; at 1024², 20 MiB. Against NFR-8's
1 GB ceiling this is nothing. **Memory is not the Pi constraint here — binding
count and dispatch time are.**

### 0.4 There is no defined height space

This is the finding that shapes everything else.

- The generator writes **raw, un-normalised** units (`terrain.rs:81–83`,
  `noise.rs:803`).
- The erosion filter normalises its input against the reduced range and writes
  **normalised** values (`erosion.wgsl:270–301`: `h = h_at(...)` is
  `(f_at − range_lo) · inv_range`, and `f_dst[i] = h + e.x`).
- The beach kernel assumes **raw** units, normalises locally, terraces, and
  converts back (`noise.wgsl:318–325`).
- `Heightmap::from_raw` normalises again on readback (`terrain.rs:74–78`).

It works only because a min/max reduction runs after every stage and every
consumer re-derives a range from it. The consequence: **the units in the
working buffer between stages depend on which stages ran.** It also costs a
two-dispatch reduction per stage, one of them 64 workgroups over the whole map
(`noise.rs:742–752`) — an N-entry stack would pay 2N.

### 0.5 A stack already exists inside the erosion filter (uncommitted)

Twelve files are modified in the working tree. The change replaces the flat
`ErosionFilter` with three altitude bands and carries it all the way through
core → GPU → DSL → parser → echo → presets → parity tests.

```rust
// burysu-core/src/erosion.rs (uncommitted)
pub struct ErosionFilter {
    pub zones: [ErosionZone; 3],       // lowland, montane, alpine
    pub treeline: f32, pub snowline: f32, pub blend: f32,
    pub altitude_bias: f32, pub sediment: f32,   // shared, deliberately
}
pub struct ErosionZone { pub on: bool, pub shape: ErosionShape }  // 7 controls
```

This is a layer stack, built narrowly and built well, and it has already
settled six conventions this proposal would otherwise have to invent:

1. **Masks read the input surface, never the operator's own output.** From the
   doc comment: *"Where the lines are measured. On the filter's input surface —
   the generator output, normalized and bedded — not on its own result. The
   alternative is a filter whose mask depends on its own output, which is
   either an iteration or a lie."* That is the mask rule, already written down.
2. **Weights are an exact partition of unity by construction.** `zone_weights`
   is written as differences of one monotone ramp so the three sum to one for
   any lines and any blend width, *"with no clamp and no divide"* — because a
   partition that dipped to 0.9 in a crossfade would leave a terrace following
   the treeline. Any general opacity system must satisfy an analogue or it
   leaks. The kernel mirrors it (`erosion.wgsl:258–268`).
3. **A disabled band costs nothing.** `if (Z.on == 0u || w[b] <= 0.0 ||
   Z.strength <= 0.0) { continue; }` (`erosion.wgsl:294`), with the CPU side
   using a shared `WEIGHT_EPS` so both drop the same texels.
4. **Shared parameters stay shared, and the reason is stated.**
   `altitude_bias` and `sediment` are not per-band: *"the bias is a smooth
   global tilt across the whole relief and per-band it would collapse into a
   second strength slider; the sediment is an opacity on the material, and
   per-band control of it comes free anyway, because a band that is off
   deposits no ridge."* Deciding what an entry owns versus what the stack owns
   is the central design question of any layer system, and it has been answered
   once here on the merits.
5. **Migration is `#[serde(from = "Wire")]`** — an all-`Option` shim struct that
   distinguishes "absent" from "present and equal to the default", read on the
   way in and never written out. `FORMAT_VERSION` does not move.
6. **The binding count did not change.** `erosion.wgsl` still has exactly four
   storage bindings (`erosion.wgsl:63–68`); three bands' worth of parameters
   went into the params *struct* as `zones: [ZoneUniforms; 3]`
   (`noise.rs:29–44`, `noise.rs:85`). **Grow the params storage buffer, never
   the binding count** is now a demonstrated pattern, not a hope (§1.3).

Two consequences the proposal must not ignore:

- **The order of the three bands is not user-editable, and correctly so.** It
  is a fact about hillsides, not a preference. Every ordering decision in the
  existing chain has that character: thermal before hydraulic
  (`lib.rs:1110–1111`), beach last (`lib.rs:1118–1119`), bedding before gullies
  (`scene.rs:58–61`). **Order-freedom is being proposed for a chain whose order
  has reasons.**
- **The cost multiplier is real but bounded.** With the default lines
  (treeline 0.55, snowline 0.74, blend 0.08) the two crossfades are disjoint,
  so at most **two** bands are active at any texel — one outside the fades,
  two inside. Three only if the lines are closer together than `2 × blend`.
  So the filter is now ~1–2× its old per-texel cost, not 3×. A general stack
  permitting N gullies operators has no such bound.

### 0.6 Sub-entity addressing already exists in the DSL

Also in the working tree, and directly relevant to Part 2:

```
filter concentration=-0.5 sediment=0.3 treeline=0.41 snowline=0.83 blend=0.08
filter zone=alpine on strength=1.3 gully=0.07 protect=0.2
filter zone=lowland off strength=0.2 gully=0.25 protect=1.4
```

- **Addressing is by name from a closed set**: `Zone::from_word` accepts
  `lowland|lowlands|low|valley|valleys|green|below`, `montane|mid|middle|
  slopes|brown|rock`, `alpine|high|peaks|summit|summits|snow|white|above`
  (`dsl.rs`). Names work *because the set is closed, fixed and small*.
- **Unqualified means all**: no `zone=` and the shape controls go through
  `set_all` (`compile.rs`), *"an unqualified 'deeper gullies' means deeper
  everywhere, which is how it read before bands"*.
- **`on`/`off` change meaning with scope**: without a zone, `off` clears the
  whole filter; with one, it switches that band and leaves the filter standing
  (`compile.rs`). Both keywords survive alongside the zone rather than being
  folded into it, and mixing them is a parse error (`parse.rs`).
- **Retuning a disabled band does not silently re-enable it**: *"Only an
  explicit keyword moves the switch"* (`compile.rs`).
- **The echo is total by construction**: *"one line per band, always, even
  where the three agree: a transcript that only printed the bands that differ
  would replay differently depending on what the defaults happened to be when
  it was read back"* (`echo.rs`). And the shared line is emitted **first**,
  *"because this line is also what creates the filter on replay, so the band
  lines below it always have something to land on"* — an explicit ordering
  constraint on canonical output.

That last pair is exactly the canonical-printing discipline Part 2 argues for,
already articulated in the codebase. The proposal's job is to name it as an
invariant and test it, not to invent it.

### 0.7 The same mask vocabulary has now been invented three times

- **Material layers**: `MaterialLayer { color, alt: [f32;2], slope: [f32;2] }`,
  four per preset, blended by an altitude window and a slope window with fixed
  0.08 / 0.06 smoothstep half-widths (`material.rs:8–12`, `material.rs:136–144`).
- **Vegetation**: `steep_limit`, `bare_flats`, plus altitude/slope windows
  deliberately echoing the material's (`scene.rs:174–207`; IMPLEMENTATION.md
  M4.8: *"the placement kernel evaluates the same four-layer blend the fragment
  shader does"*).
- **Erosion bands**: altitude windows deliberately aligned to the verdant
  palette's own lines — *"the band you are editing should be the band you can
  see"* — with the same 0.08 default half-width.

Three independent arrivals at *"an altitude window and a slope window with a
smoothstep crossfade"* is the shape of the answer. **A terrain mask type should
be that shape and should be the same type all three use.** That unification is
worth more than reordering is.

### 0.8 Defects found while reading (all present at the current tree)

> **Status update.** All five have since been addressed, in the order this
> document recommended (step 0 of §1.7). 1 and 2 were fixed with the banded
> filter and the paint work. 3 and 4 were fixed together by adding the missing
> printer (§2.2): `burysu-muse/src/print.rs` turns an `Action` back into a
> line, which made the vocabulary checkable — `all_ops()` derives the complete
> variant list from serde's own unknown-variant error, so a variant added
> tomorrow fails the test rather than silently widening the gap. The three
> decimals in 3 are now an argued decision with a test pinning both the bound
> and, more importantly, that it is a *fixed point*. 5 is now stated in
> ASSISTANT.md §4 rather than left to be discovered. Two further defects
> surfaced while writing the printer and are fixed: `rename` kept only the
> first word of a name, and `NaN`/`inf` parsed as legal numbers.

Independent of any proposal. Two are in the echo path, which is what Part 2
depends on.

1. **`echo` drops three terrain fields.** `echo_kind` destructures
   `source, size, material, strata, erosion, vegetation, ..` (`echo.rs:44–55`);
   `thermal_passes`, `hydraulic_passes` and `height_scale` fall into the `..`.
   The Terrain Lab's thermal/hydraulic sliders write through `burysu_set_kind`
   (`TerrainLab.svelte:469–475` → `burysu-wasm/src/lib.rs:467`), so a `.muse`
   transcript of a Lab session replays a terrain with **no simulated erosion**.
   `height_scale` is lost the same way: `echo` re-derives `scale=large|medium`
   from `size` alone (`echo.rs:56`), so 0.45 replays as 0.55 or 0.78. This is
   the same class of defect the assistant audit already caught once
   (`echo.rs:63–68`) and which CONSOLE.md:54 still promises is fixed.
2. **`echo` emits an `add` line for a `SetKind`.** The catch-all is
   `other => vec![format!("add {}", kind_word(other))]` (`echo.rs`), reached
   from both `AddObject` and `SetKind` (`echo.rs:12–13`). `SetKind` on a
   primitive echoes `add cube`, which on replay adds an object instead of
   changing one — exactly the bug that was fixed for water and is still live
   for every other kind.
3. **The transcript is lossy to three decimals.** Every numeric echo is `{:.3}`.
   CONSOLE.md:54 says a saved script "rebuilds the same scene every time"; it
   rebuilds it to 3 dp. Fine as a decision, but it has to *be* a decision
   (§2.2).
4. **`VOCABULARY` is hand-maintained prose** (`dsl.rs:20–47`) with nothing
   checking it against `Action`. The banded-filter change added `zone`,
   `treeline`, `snowline` and `blend` to `Action::Filter`; the vocabulary
   string a model is shown must track that by hand.
5. **The docs claim assistant capabilities the code does not have.**
   ASSISTANT.md §4 and FR-AST-2 describe four tiers including an in-browser
   wllama tier and grammar-constrained decoding. `muse-tiers.js:18–22` has
   three tiers, and there is no constrained decoding — the reply is a system
   prompt plus an unfence regex (`muse-tiers.js:59`). An unconstrained model on
   a growing vocabulary gets strictly worse, so this should be reconciled
   before the vocabulary grows again.

---

## Part 1 — The stack

### 1.1 Naming: do not call them layers

`layer` is taken twice over, both user-facing: material layers (≤4, with their
own list UI, UX.md §5.3) and the four-layer blend the vegetation kernel reads.
CONSOLE.md §6 additionally titles the tunable parameters "the tunable layers",
meaning a third thing.

The codebase's own word for a chain entry is **operator**: *"the strata
operator shapes the input the filter then cuts into"* (`lib.rs:1095–1096`),
*"an operator that is four lines of arithmetic"* (IMPLEMENTATION.md M4.6). Use
`Op`/**operator** for entries and **stack** for the ordered list; reserve
`layer` for materials. Free now, permanent ambiguity later.

### 1.2 Shape

Two structural kinds, and the distinction belongs in the type rather than in a
runtime check — this is where the naive "every layer has a blend mode and an
opacity" design goes wrong.

- A **source** produces a field from its parameters alone; it combines with the
  stack below via a blend mode.
- A **modifier** is a function *of* the stack below. There is nothing to blend.
  `opacity` and a mask mean a lerp between its input and its output. Giving a
  modifier `Blend::Multiply` is meaningless, and a schema that permits it will
  be asked to define it.

```rust
pub struct OpId(pub u32);        // allocated like ObjectId; never reused

pub struct StackEntry {
    pub id: OpId,
    pub name: String,            // user-facing, non-unique, never authoritative
    pub enabled: bool,
    pub mask: Option<Mask>,
    pub seed_offset: u32,        // XORed into the terrain seed
    pub op: Op,
}

pub enum Op {
    Source { blend: Blend, opacity: f32, kind: SourceKind },
    Modify { amount: f32,                kind: ModifyKind },
}

pub enum SourceKind { Noise(NoiseParams), Constant(f32) }

pub enum ModifyKind {
    Terrace(Strata),
    Gullies(ErosionFilter),      // still the only producer of the ridge map
    Relax { kind: ErosionKind, passes: u32 },
    Beach,                       // reads the scene's water level
}

pub enum Blend { Replace, Add, Max, Min, Multiply }
```

**Blend modes: five, and no more.** `Add` is a signed offset; `Max`/`Min` are
the union and intersection that build islands and plateaus; `Multiply` scales
relief; `Replace` is what a base does. The Photoshop family beyond that —
screen, overlay, soft-light, dodge — are defined on colour in [0,1] and have no
meaning on a height field whose range is not [0,1] (§0.4). Shipping them means
shipping controls nobody can predict, which the erosion control audit
(IMPLEMENTATION.md M4.5 — thirteen controls cut to seven *by measurement*)
established the project does not do.

**Masks: one type, shared with materials and vegetation** (§0.7):

```rust
pub struct Window { pub lo: f32, pub hi: f32, pub soften: f32 }

pub enum Mask {
    Height(Window),      // of the stack below, in the defined space
    Slope(Window),       // gradient magnitude of the stack below
    Curvature(Window),   // the ridge/crease field the gullies operator emits
    Noise(NoiseParams),
    Water { above: bool },
    // deliberately absent: Output(OpId) — see §1.3
}
```

The mask always reads **the stack below the operator, never the operator's own
output** — the rule §0.5.1 already states. Resist `Mask::And`/`Or` until
something needs it; a single window is what all three existing systems use.

### 1.3 `Mask::Output(OpId)` has nowhere to live — this is release-gating

`compat_limits()` (`lib.rs:2269–2276`) *requests*
`wgpu::Limits::downlevel_defaults()`, whose
`max_storage_buffers_per_shader_stage` is **4**
(`wgpu-types-24.0.0/src/lib.rs:1345`). Requesting it is deliberate: a kernel
that outgrows the compatibility floor then fails to create its pipeline on the
desktop, *"where someone will see it"* (WEBGPU-PLATFORM-NOTES rule 7). The
limit is per *shader stage*, summed across bind groups, so a second bind group
buys nothing.

The gullies kernel uses exactly four: `F` (params), `f_src`, `f_dst`, `f_ridge`
(`erosion.wgsl:63–68`). The existing code works to stay there — the reduced
`(min,max)` rides in the params struct's tail, filled by a GPU-side buffer
copy, *"because compat mode allows only four storage buffers per compute stage
… and we need src, dst, ridge, and this"* (`erosion.wgsl:40–47`), with the
alignment of that field itself load-bearing and documented
(`erosion.wgsl:41–45`). The banded change then added three bands' parameters
without touching the count (§0.5.6).

So: **an operator-output mask has no binding.** Three ways out, in order:

1. **Analytic masks only** — Height, Slope, Curvature (from `f_ridge`), Noise,
   Water. All computable in-kernel from `f_src` plus scalars in the params
   buffer; `Noise` needs only the lattice hash, which every shader already
   includes (`lattice.wgsl`, prepended at `noise.rs:110` and `noise.rs:268`).
   **Zero new bindings, zero new memory.** Recommended.
2. **Pre-fill `f_dst` with the mask.** `f_dst` is `read_write` and the kernel
   writes `f_dst[i]` exactly once, at the end (`erosion.wgsl:299`), so a
   per-texel read of `f_dst[i]` at the top is safe. Still four bindings; costs
   one full-map write per masked pass. This is the escape hatch if output masks
   ever become necessary.
3. **One `aux` slot per pass.** Generalise `f_ridge` into a slot that is either
   "ridge output" or "mask input", never both. Honest and cheap, but it means a
   gullies operator cannot simultaneously take an output mask and emit the
   ridge map the material reads. If adopted, state it as a rule up front rather
   than discovering it later.

Everything else in the platform rulebook holds unchanged: workgroups stay 8×8
(rule 7 — compat's *default* invocation limit is 128, not 256), no
`var<storage>` reachable from a vertex stage (rule 8 — the stack is compute-only
and the vertex stage still reads `hm_texture`), uniform blocks stay a single
vec4 and compute params stay storage buffers (B7/B8),
`maxTextureDimension2D` 4096 still caps heightmaps.

**The one-line check any stack proposal must pass:** *does every operator
kernel read at most `(params, src, dst, aux)`?* A design needing a fifth
storage buffer is a failed design.

### 1.4 Caching and incremental re-evaluation

Replace the tuple key with a **prefix hash chain**:

```
h₀ = hash(size, base_seed, height_space_version)
hᵢ = hash(hᵢ₋₁, canonical_bytes(entryᵢ))        // enabled entries only
```

`hᵢ` identifies the stack's state *after* entry i. Two properties must be
enforced:

- **Canonical, quantised bytes** — not `f32` bit patterns, which make
  `−0.0 ≠ 0.0` and make a slider returning to its start miss the cache.
  Quantise as the water level already is (`lib.rs:1066`: `(v * 4096.0) as i32`).
  This is also what makes the printer's 3-dp form *correct* rather than merely
  tolerable: document, cache key and transcript should agree on one
  quantisation (§0.8.3, §2.2).
- **A disabled entry contributes nothing to the hash**, so toggling it off and
  on returns to a cached state.

**Checkpoints.** Keep at most **three** full-map buffers tagged with the `hᵢ`
they hold. On an edit at entry k: find the newest valid checkpoint with j < k,
restore, re-run k…n; with none, re-run from 0. Policy is automatic and not
user-visible:

- one after the last **source** entry — the expensive, stable prefix, which is
  what makes tuning erosion cheap;
- one rolling checkpoint immediately below the most recently edited entry,
  because a user who just moved a slider is about to move it again;
- one reserved for the ping-pong working pair.

At 512² a checkpoint is 1 MiB; three plus the working pair, the ridge buffer
and the two textures is ~7 MiB against NFR-8's 1 GB. **The checkpoint scheme
exists to reduce dispatch time, not memory** — memory was never the problem
(§0.3).

**Ping-pong as the normal mode.** Today the code copies scratch→home after the
filter (`noise.rs:678–684`) and after an odd erode count (`noise.rs:543–552`)
because the rest of the renderer names `heights_buf` specifically. A stack
evaluator should hold a *handle* that flips per modifier and rebind consumers
once at the end. Two implementation notes: `heights_b` lacks `COPY_DST`
(`noise.rs:437`), which a checkpoint restore needs; and `sync_to_texture` is
called by **every** stage (`lib.rs:1395, 1422, 1430, 1438`) — up to five
whole-map buffer→texture copies per rebuild where one would do.

Both savings land **whether or not the stack is ever built**, which argues for
doing the evaluator refactor first and the feature second.

**Cost model to hold the design to.** Per rebuild:
`Σ dispatch(entryᵢ) + 2N reduction dispatches + 1 publish copy`. The `2N` term
is the one to attack, and §1.5 collapses it to ~2.

### 1.5 The prerequisite: define the height space

Do this **first**, as its own change, with no user-visible feature attached.

Take **one explicit, un-renormalised space, normalised exactly once at
publish**:

- the source's output is scaled to a documented nominal range once, at
  generation;
- the gullies kernel stops normalising internally
  (`erosion.wgsl:276–279`) and takes the range as a property of the *stack*,
  not of the pass;
- the beach kernel stops converting to and from a locally derived unit
  (`noise.wgsl:318–325`) and works in stack space;
- one reduction runs before publish, feeding `norm_buf` as it does now.

The alternative — every entry consumes and produces normalised [0,1] — is
simpler to state and worse: it needs a reduction per entry (the `2N` term), and
it makes `Add` non-linear because the normalisation moves underneath it
whenever anything upstream changes.

**Be honest about the cost.** `ErosionShape::strength` is documented in units
of *"gully-wavelength"* against a range the pass establishes for itself
(`erosion.rs:66–68`). Under a fixed space it means something absolute. Every
tuned value in `presets.rs` (which the working tree is *already* re-tuning),
every golden in `burysu-gpu/tests/erosion.rs`, and every saved scene has to be
re-expressed. **That is a re-tune, not a refactor, and it is the largest single
piece of work in this document.** It is also unavoidable: without it a stack
does not have the property the project cares most about — that a control means
one thing regardless of what is above or below it.

### 1.6 Document, migration and undo

Follow the `Wire` idiom exactly (§0.5.5):

```rust
ObjectKind::Terrain {
    source: TerrainSource,       // retained: an imported PNG is still a source
    size, height_scale, material, vegetation,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stack: Option<Vec<StackEntry>>,
    // legacy: read on the way in, not written once `stack` exists
    #[serde(default)] strata, erosion, thermal_passes, hydraulic_passes,
}
```

`stack: None` means "derive the fixed chain from the legacy fields". Put the
derivation in `burysu-core` as a pure
`legacy_stack(&ObjectKind) -> Vec<StackEntry>` and exercise it by routing
`io.rs`'s existing 50-scene randomised round-trip (`io.rs:229–277`) through it.
**`FORMAT_VERSION` does not move** — the contract is `version <= FORMAT_VERSION`
(`io.rs:14`, `io.rs:93–99`), and the `Wire` idiom is precisely the mechanism
for not moving it.

**Undo needs nothing new, and this is the strongest structural argument in the
proposal's favour.** The stack lives inside `ObjectKind::Terrain`, and
`Patch::SetKind` (`command.rs:143–147`) already swaps a whole kind and returns
its inverse. Add, remove, reorder, retune, mask, enable — each is "the kind is
now this other kind". Gesture coalescing already works
(`Document::set_kind`, `command.rs:308–330`), lock checks already apply
(`require_unlocked`, `command.rs:468`), and an assistant utterance is already
one undo group (`burysu-wasm/src/lib.rs:1027, 1042`).

**Therefore: add no `Command` variants.** `command.rs:4–5` freezes the schema —
*"extend by adding variants, never by changing existing ones"* — and each
variant is a permanent wire-format commitment. `SetKind` covers the whole
feature at the cost of cloning the stack per edit (≈40 B × 8 entries × 256 undo
entries ≈ 80 KB — irrelevant). The only thing coarse `SetKind` costs is that a
DSL line for one operator restates that operator, and the "unset means
unchanged" convention (`parse.rs:210–214`) already handles that at the language
level rather than the command level.

**Testing.** The convention is a CPU reference plus a GPU parity test for every
kernel (FSD §7; `burysu-gpu/tests/erosion.rs`, `tests/gpu_noise.rs`). A stack
does not opt out: it needs `stack::evaluate(&[StackEntry], size) -> Vec<f32>`
in `burysu-core` as the oracle, with `erosion::apply` as the template. That is
not incidental work and should be budgeted as such.

### 1.7 Should this be built at all?

**Against.**

- *The order has reasons* (§0.5). Making it free hands the user a way to build
  physically meaningless chains — erosion before a generator, a beach before
  the gullies that recut it — and then owning "why does it look wrong".
- *The best argument for masks just got answered.* The banded filter delivers
  altitude-varying erosion, which is the single most-wanted masked behaviour,
  without a general stack and without a new binding. The remaining masked cases
  (slope-gated bedding, noise-masked relief) are real but smaller.
- *Bryce did not have one.* FSD §8 lists "scope creep toward full Bryce parity"
  as a **High**-likelihood risk. A terrain operator stack is not Bryce parity;
  it is World Machine parity, a different and much larger product.
- *It is not in the FSD.* FR-TER-2 / FR-TER-3 / FR-TER-3a describe a fixed
  generator plus filters. This needs an FSD amendment and an ADR
  (IMPLEMENTATION.md §5), not a PR.
- *M5 is not done.* The progressive tracer is the last v1.0 feature and the FSD
  calls WebGPU compute for it load-bearing (§3.1). A stack is a detour taken
  instead of shipping.
- *It invalidates a lot of green tests*: golden utterances, echo round-trips,
  GPU/CPU parity, the 50-scene serialisation property test.
- *N operators means N× the most expensive kernel*, with none of the bound the
  band partition provides (§0.5).

**For.**

- **More than one instance of an operator is genuinely unreachable at any
  price.** Two noise sources at different scales combined with `Max`; two
  gullies operators at different wavelengths on the same band; a second
  bedding. The banded work does not reach these — bands vary parameters by
  altitude, they do not stack independent operators. **This is the entire value
  of the proposal**, and it needs neither reordering nor blend modes beyond
  `Add`/`Max`.
- *It unifies a mask vocabulary invented three times* (§0.7) — a
  simplification, not an addition.
- *It makes the echo problem structural instead of vigilant.* The terrain echo
  is a hand-written flattening of six heterogeneous fields that has already
  produced the worst defect the assistant audit found, *still* drops three
  fields (§0.8.1), and just grew four lines by hand for the bands. A uniform
  list has one echo rule instead of six.
- *The evaluator refactor pays for itself* (§1.4).

**Verdict — build a narrow version, in this order, and stop after step 3 unless
the hallway test asks for more.**

| Step | Content | User-visible | Why here |
|---|---|---|---|
| **0** | Fix §0.8.1–3; add `print(&Action)` and its property tests (Part 2 half A) | no | The harness that catches everything below. Small. Worth doing regardless. |
| **1** | Define the height space (§1.5); one reduction at publish; re-tune presets and goldens | no | The prerequisite, and the largest piece of work. **If this is not affordable, stop here and build nothing else** — a stack on an undefined space is worse than no stack. |
| **2** | Chain becomes data: `stack: Vec<StackEntry>`, `Wire` migration, CPU evaluator + GPU parity, ping-pong handle, single publish. **Fixed order, one instance of each operator, no masks, no blends.** Zero new features. | no | Proves the migration and the evaluator against scenes that already work; `echo` becomes total as a side effect. |
| **3** | Allow **duplicates** of `Noise` and `Gullies`; `Add`/`Max` on sources only; **analytic masks** on modifiers (§1.2, §1.3 option 1) | **yes — this is the feature** | The entire value, at the smallest reachable cost. Still no reordering. |
| 4 | Reordering; `Multiply`/`Min`; `Mask::Output` via §1.3 option 2 | yes | Only if 3 lands clean *and* the Pi checklist still passes. Each separately optional. |

Steps 0 and 1 are worth doing whether or not 2–4 happen. **Step 2 is worth
doing only as a path to step 3** — if step 3 is not wanted, do not do step 2.

---

## Part 2 — The assistant IR

### 2.1 The pipeline today

```
text ──parse_program()──► Vec<Action> ─┐
     └─(on failure)─interpret()────────┤
                                       ├─compile_with(scene, displayed)─► Compiled
JSON (LLM tier) ─plan_from_json()──────┘                                  { commands, erosions,
                                                                            flyby, notes }
Command ──echo()──► DSL line(s)         (the only text-producing direction)
```

- **`parse.rs`** — typed surface syntax. `parse_program` splits on `\n`/`;`
  (`parse.rs:28`); `parse_line` yields at most one `Action`; errors are
  positional byte offsets (`ParseError { at, message }`, `parse.rs:9–14`);
  leading filler is skipped (`parse.rs:22–24`). Every tunable verb follows one
  shape — optional `off`, then named numbers, and **unset means unchanged** —
  stated at `parse.rs:210–214` as the thing that makes the macro recorder work.
- **`interpret.rs`** — Tier 0, a keyword matcher, deliberately shallow,
  *"favouring recall over precision"* (`interpret.rs:6–9`). Flyby and scene
  presets are exclusive early returns (`interpret.rs:37–57`, `:69–79`).
- **`compile.rs`** — `Action` → `Command`, lowered against a **scratch
  `Document`** so later actions see earlier ones (`compile.rs:54`, dispatch at
  `:66–68`). Resolves the semantic vocabulary against the scene
  (`resolve_level` `:622`, `percentile` `:652`) and withdraws the GPU readback
  the moment a plan replaces the terrain it describes (`:59–63`) — a subtlety
  worth preserving in any extension.
- **`echo.rs`** — `Command` → text. Best-effort by its own header (`:5–7`).
- **`lib.rs`** — `plan`/`plan_with` (DSL first, NL on failure),
  `plan_from_json` for LLM tiers, `repl_parse`/`Repl` for control directives.
- **Tiers** — `app/src/muse-tiers.js`. A tier is only a source of `Action`s; it
  never sees the document and cannot emit a `Command` (`:1–11`). One repair
  retry then Tier 0 (`:118–136`).

**`Action`** (`dsl.rs:53–…`) is a flat `#[serde(tag = "op")]` enum, closed by
construction — *"a model that invents an op is caught by serde before anything
touches the document"* (`dsl.rs:12–19`) — and deliberately semantic and
relative (`Level::ValleyFloor`, `Scale::Large`) so the compiler, not the model,
does scene-relative judgement.

**Golden tests** (`tests/golden.rs`) pin **NL → Action** and nothing else: a
`corpus()` of ~110 `Case`s, each a phrase plus `Want` facts, `c()` = contains
and `only()` = exact (`golden.rs:47–60`).
`golden_utterances_interpret_as_promised` asserts the facts (`:337`);
`golden_utterances_all_compile` re-runs each through `plan()` and asserts only
`understood` (`:344`); `nonsense_is_not_understood` guards precision (`:359`).
The Action → Command mapping is pinned by scattered unit tests (`golden.rs:382,
436, 458`; `lib.rs:356–502`), not by the corpus.

### 2.2 The finding: the IR exists; the printer does not

> **Built** — `burysu-muse/src/print.rs`, with all three properties below plus
> a fourth the section did not ask for: **coverage**, checked against serde's
> own variant list rather than a second hand-written one, so the round-trip
> corpus and `VOCABULARY` cannot fall behind `Action`.
>
> One thing came out differently, and better. The section concludes that
> property 1 forces the §0.8.3 decision and proposes **quantising in the
> document** — storing what the transcript can print. That turned out to be
> unnecessary: the two printers have different readers, so they can have
> different precision. `print` writes floats through Rust's shortest
> round-tripping `Display`, which is exact *and* short (`0.42`, not
> `0.41999998`), so property 1 holds with no quantisation anywhere; `echo`
> keeps its three decimals for the person reading the transcript. The document
> was left alone, which means no preset, no golden and no saved scene moved.
>
> The `echo`-through-`print` half is **now built too**. `echo` lifts a
> `Command` to the `Action`s it would have come from and prints those, so there
> is one grammar in the crate and one printer for it. Where a command has no
> preimage — a ground plane, a light, a camera, an imported heightmap, a
> primitive's payload — that is a `Say::Note` variant rather than a `_ =>`, so
> the hole is in the type exactly as this section asked.
>
> It found three more defects on the way, all of the same shape (a second,
> silent statement of the language drifting downward because nothing
> round-trips it): a terrain with no palette chosen echoed `material ` with
> nothing after it, which does not parse and fell through to the keyword engine;
> removing the bedding was recorded by writing nothing, so a replay kept
> whatever beds the scene already had; and *adding* water echoed the verb that
> *moves* water, so a script that built a lake rebuilt a desert.
>
> The property that replaces "best-effort" is
> `every_transcript_line_is_a_line_of_the_language` — every line a transcript
> contains is a comment or a line of the language, and means the same after a
> trip through the parser, over every command shape and every object kind. It
> could not be stated before: `echo` wrote strings, so the only check available
> was "does it parse into *something*", which an unparseable line passed anyway
> by falling through to the keyword engine and matching a stray word.

`Action` **is** the IR — closed, versioned, serde-tagged, schema-validated at
the LLM boundary, lowered by one deterministic compiler. Building a second one
would be a mistake.

What is missing is `Action → String`. Everything that prints today prints
`Command`s, and it is:

- **not total** — the catch-all is wrong for `SetKind` (§0.8.2);
- **not lossless** — three terrain fields dropped (§0.8.1), three decimals
  (§0.8.3);
- **not the inverse of anything**, because there is no `Action → text` for it to
  invert.

`echo.rs:150`'s round-trip test asserts only that an echoed line parses into
*something*. `echo.rs:204`'s much better test asserts semantic round-trip on
seven of the terrain's ~twelve fields — and the three it does not assert are
exactly the three that are dropped. The banded-filter work extended that test
to cover all three bands, which shows the discipline is understood; it is just
not enforced by a property.

**So the first and highest-value piece of Part 2 has nothing to do with the
stack:**

```rust
// burysu-muse/src/print.rs
pub fn print(action: &Action) -> String;      // the canonical surface form
```

with three properties:

1. **Round-trip** — `parse_line(&print(a)) == Ok(Some(a))` for every `a`.
2. **Idempotence** — `print(&parse_line(&print(a))?.unwrap()) == print(a)`. The
   rustfmt property; catches formatting drift.
3. **Totality** — `print` and `echo` both `match` with no catch-all, so a new
   variant is a build error rather than a silently wrong line.

Then redefine `echo(&Command)` to go *through* `print` wherever a `Command` has
an `Action` preimage. Where it has none, the hole becomes visible in the type
instead of hidden in a `_ =>`.

Property 1 forces the §0.8.3 decision: exact round-trip of arbitrary `f32`
through a `{:.3}` printer is impossible. **Quantise in the document.** Make the
canonical form 3 dp *and* quantise the values `SetKind` stores, so document,
transcript and cache key (§1.4) agree. This is the move `lib.rs:1066` already
makes for the water level, and it converts a lossy encoding into an exact one.

### 2.3 Addressing operators

The project has already chosen once, for a closed set (§0.6): **by name**.
That is the right choice *there* and the wrong choice for an open one.

| Scheme | Verdict |
|---|---|
| **Index** (`operator 3`) | Unstable — a transcript line replays wrong if an earlier line inserted an entry. Acceptable as an interactive convenience; **the printer must never emit it.** |
| **Name** (`gullies`) | Works only while the set is closed, fixed and small, as `Zone` is. In an open stack names are neither unique nor stable, and `rename` exists. |
| **Stable id** (`#7`) | Matches `ObjectId` — *"never reused within a document, which keeps command replay deterministic"* (`scene.rs:11–14`), with the counter part of scene state so replay yields identical ids (`scene.rs:386–393`). Matches the `move #3` console convention (CONSOLE.md §2). **This is the project's convention for open sets and the IR must use it.** |

**Recommendation.** `OpId` is canonical. Names are an alias resolved at parse
time with a documented tie-break (first match in stack order), and **the
printer always emits the id** — the only way property 2 of §2.2 holds.

The address is two-level, because an operator belongs to an object: `#2/#7`.
The object half may be elided when typing, defaulting to the first visible
terrain — the same object `sync_scene` picks (`lib.rs:1028–1031`) — but the
**printer always emits both halves**, or a transcript replayed into a scene with
two terrains edits the wrong one.

### 2.4 Vocabulary

Keep the flat tagged-enum shape. The reason is `dsl.rs:12–19`: a weak model
picks from a menu. Nesting, expressions, variables, conditionals and loops turn
a menu into a language, and a language has states a model cannot see. **A
ceiling on expressiveness is the feature** and should be stated as one.

```
{"op":"op_add","target":<obj|null>,"kind":"noise"|"terrace"|"gullies"|"relax"|"beach",
                "at":<index|null>, ...params}
{"op":"op_set","id":<op-id>, ...params}            // unset = unchanged
{"op":"op_move","id":<op-id>,"to":<index>}
{"op":"op_remove","id":<op-id>}
{"op":"op_enable","id":<op-id>,"on":<bool>}
{"op":"op_mask","id":<op-id>,"mask":{"of":"height"|"slope"|"curvature"|"water",
                                     "lo":<f>,"hi":<f>,"soften":<f>}|null}
{"op":"op_blend","id":<op-id>,"mode":"replace"|"add"|"max"|"min"|"multiply",
                 "opacity":<0-1>}
```

Surface syntax in the style the tunable verbs already use:

```
op add gullies strength=0.9 gully=0.14
op #7 set strength=1.2
op #7 mask slope lo=0.30 hi=0.80 soften=0.06
op #7 move to 2
op #7 off
```

`op_move` takes an index because "put it third" is genuinely positional. That
is safe: `compile_with` lowers against an accumulating scratch document
(`compile.rs:54–68`), so a positional command's meaning is fully determined by
the transcript prefix.

Each lowers to exactly **one `Command::SetKind`** (§1.6). Undo, locking,
coalescing and grouping come free; no `Command` variant is added.

Two rules the banded work already demonstrates and this must inherit:

- **The creating line is emitted before the addressing lines** — echo emits the
  shared `filter …` line first *"because this line is also what creates the
  filter on replay, so the band lines below it always have something to land
  on"*. For a stack: `op add` lines precede `op … set` lines for the same id.
- **One line per entry, always, even where entries agree** — *"a transcript
  that only printed the bands that differ would replay differently depending on
  what the defaults happened to be when it was read back."* Canonical output is
  never diff-minimal.

### 2.5 Under-specification and ambiguity

The posture is already set and should be extended, not changed: Tier 0 favours
recall (`interpret.rs:6–9`); anything recognised but not executable becomes a
**note** rather than a guess (`Compiled::notes`, `compile.rs:31`; produced at
`:75`, `:284–286`). Four rules, to be written into ASSISTANT.md and pinned by
goldens:

1. **Under-specified targets resolve by a stated rule, never by inference.**
   `op set strength=1.2` with no id addresses the **last** operator in the
   stack that has a `strength`. If more than one *kind* would match, it is a
   note and nothing happens.
2. **No implicit creation.** `op #99 set …` on a missing id is a note, exactly
   as `remove 999` is today (`compile.rs:284`, asserted at `lib.rs:499–501`).
3. **The printer never emits an under-specified form.** Round-trip is claimed
   for canonical text only; elision is an input convenience.
4. **Natural language reaches the *shared* controls, not individual
   operators.** "Make the gullies deeper" maps to the existing `Filter` action
   and its `set_all` semantics — *"an unqualified 'deeper gullies' means deeper
   everywhere, which is how it read before bands"* (`compile.rs`). Addressing a
   specific operator requires an id, which requires the user to have looked at
   the list. **Tier 0 must not be able to address operators at all.**

Rule 4 is the determinism guarantee and a deliberate ceiling: an assistant that
can reorder a stack from a phrase is an assistant that can silently rebuild
someone's terrain. Free text retunes what exists; only typed DSL restructures.

### 2.6 Constrained decoding

ASSISTANT.md §2 and FR-AST-2 promise grammar-constrained output;
`muse-tiers.js` sends a hand-written prompt and unfences the reply (`:59`).
A larger vocabulary makes unconstrained generation strictly worse, so this gap
should close before the vocabulary grows again — or the docs should stop
claiming it (§0.8.5).

The correct move is to stop hand-maintaining `VOCABULARY` (`dsl.rs:20–47`) and
**derive** the model-facing schema from the `Action` enum: a JSON Schema for the
structured-output tiers, and the same schema as the source for a GBNF grammar
if a local llama.cpp tier ever lands. Minimum viable version today, no new
dependency: **a test asserting that every `"op":"…"` string appearing in
`VOCABULARY` deserialises as an `Action`.** That catches drift, which is the
failure that actually happens — and the banded change has just added four
fields the string must track by hand.

### 2.7 When, relative to the stack

The IR work splits cleanly and the halves go on opposite sides.

- **Half A — make the existing DSL total, canonical and round-trippable**
  (§2.2, §0.8.1–4). **Now, before any stack work.** Small; fixes three live
  defects; is the harness that would catch a migration silently dropping a
  field.
- **Half B — operator addressing** (§2.3–2.5). **After step 2 of §1.7.**
  Earlier means designing an address space for a thing with no addresses.

### 2.8 Extending the golden methodology

The corpus pins NL → Action. Add four properties, none needing a new dependency
— reuse the deterministic `Rng` in `io.rs:164–177`, the project's existing
convention for property tests:

1. **Print/parse round-trip over a generated `Action` corpus** — exhaustive
   over variants, with a small fixed set of numeric values per field. Catches
   every parser/printer divergence, including the four fields the banded change
   just added.
2. **Idempotence** — `print ∘ parse ∘ print == print`.
3. **Totality by construction** — no catch-all arms in `print` or `echo`.
4. **Transcript equivalence — the property CONSOLE.md:54 actually promises.**
   Build a scene through a randomised command sequence, save the transcript,
   replay it into a fresh document, assert the two `Scene`s are equal. This is
   the strict generalisation of
   `echo::tests::a_built_terrain_survives_being_saved_and_replayed`
   (`echo.rs:204`) from one hand-written terrain to the whole document, and it
   would have caught all three defects in §0.8. **It is the single test most
   worth writing in this entire document.**

For the stack itself, extend the existing kernel convention rather than
inventing one: a CPU `stack::evaluate` oracle plus a GPU parity case per
operator, at `burysu-gpu/tests/erosion.rs`'s tolerance discipline and under
`compat_limits()`, so a kernel that would fail to create its pipeline on the Pi
fails in CI on the desktop.

---

## Part 3 — Prior art

*Reference and technique only. Nothing in Parts 1–2 is taken from any of these
implementations; every convention above is derived from this repository's own
code, and the sources here are cited to mark where an idea is conventional and
where it is not.*

### 3.1 Layer stack versus node graph

The two paradigms are well established and the trade is not close to novel. A
layer stack is a vertical hierarchy that mirrors image compositing: intuitive,
linear, easy to read. A node graph is a directed graph in which one node's
output can feed several branches, which buys reuse and organised complexity a
linear stack cannot express. Gaea and Houdini are node-based for that reason;
World Creator is layer-based for the opposite one.
([Gaea docs](https://docs.gaea.app/using/index.html);
[Terrain modelling and simulation survey, 2025](https://aparis69.github.io/public_html/pdfs/2025%20-%20High%20Beam%20Seminar%20-%20Terrain%20Modeling%20And%20Simulation.pdf))

The relevant asymmetry for burysu: the thing a graph buys that a stack cannot
is **fan-out** — one operator's result used in two places, e.g. an erosion
result driving both a mask and a warp that feeds a second erosion. Our §1.2
design is a linear stack and therefore forgoes that deliberately. Given
§1.3's four-binding ceiling, fan-out is not affordable anyway: it is exactly
the case that needs a second live full-map buffer bound alongside src and dst.
**The platform picks the paradigm here**, which is a rare piece of good luck —
the cheap architecture is also the only feasible one.

Where erosion sits in the chain is conventional and matches ours: macro noise
first, erosion as a later stage over it. What node graphs add is the ability to
feed erosion output back into a generator; a linear stack cannot, and §1.7's
recommendation does not try to.

### 3.2 Blend modes on scalar data

Confirms §1.2's short list. Terrain tools operate on scalar height, not colour
channels, and the modes that survive that translation are the arithmetic ones —
add (stack relief), subtract/difference (cut valleys and canyons), and multiply
(which, on normalised data, is masking/scaling rather than a tonal operation).
Node-based tools expose these as explicit arithmetic/combine nodes rather than
as a "blend mode" dropdown, precisely because the operation is arithmetic.
([QuadSpinner Gaea, Combine](https://docs.quadspinner.com/Reference/Adjustments/Combine.html))

This is the reference that most directly supports refusing the Photoshop
family: the conventional set for heightfields is arithmetic, and `Max`/`Min`
(our addition, for union and intersection of landforms) are the natural
completion of it rather than a borrowing.

### 3.3 Masks from surface derivatives

The standard mask vocabulary is derived from the DEM's own geometry: slope
(first derivative), aspect (downhill compass direction), and curvature — with
curvature meaningfully split into **profile** curvature along the slope line
(positive accelerates flow and erosion; negative decelerates and deposits) and
**tangential/plan** curvature perpendicular to it (which separates diverging
from converging flow). Mean curvature separates denudation from accumulation;
Gaussian curvature separates convex from concave.
([Esri, Surface Parameters](https://doc.esri.com/en/arcgis-pro/latest/tool-reference/spatial-analyst/surface-parameters.html);
[Esri, Curvature](https://doc.esri.com/en/arcgis-pro/latest/tool-reference/spatial-analyst/curvature.html))

Two things to take from this and one not to:

- Our `Mask::Curvature` should say **which** curvature. The ridge/crease field
  the gullies operator already emits is closest to a profile/plan hybrid, and
  it is the one to expose, named honestly, rather than a generic "curvature".
- Esri's practice of fitting a quadratic surface over a local neighbourhood
  rather than a plane, to suppress noise at high resolution, is the same
  concern our stencil sizing already addresses
  (`erosion::stencil_radius` — the gradient is read over a stencil sized to the
  gully wavelength, `erosion.rs:755–761`). Worth noting that the convergence is
  independent.
- What **not** to take: aspect. It is a mask source in GIS because insolation
  and prevailing weather matter there. In burysu the sun moves and the
  atmosphere is physical, so an aspect mask baked into the *geometry* would
  contradict the lighting model. Leave it out.

Unity's Terrain Tools is the closest published analogue to what §1.2 proposes —
a **filter stack** in which procedural masks modulate a filter's influence, with
a `FilterContext` binding only the terrain data a given operation needs, so
neither CPU nor GPU touches irrelevant data.
([Unity Terrain Tools, Filter Stacks](https://docs.unity3d.com/Packages/com.unity.terrain-tools@5.3/manual/create-filterstacks-and-filters.html))
That scoping idea is the same instinct as §1.4's checkpoints, arrived at from
the other direction.

### 3.4 Dirty propagation and node caching

The conventional mechanism is the one §1.4 proposes in linearised form. In
Maya's dependency graph every node declares which inputs affect which outputs;
changing an attribute marks the affected plug **dirty** and the mark propagates
recursively downstream; the next evaluation recomputes only dirty plugs and
reuses cached results everywhere else, which is what makes an expensive node
(erosion, in our case) cheap to sit downstream of.
([Autodesk Maya SDK, Dirty Propagation](https://help.autodesk.com/cloudhelp/2024/ENU/Maya-SDK/files/Dependency-graph-plug-ins/Maya_SDK_Dependency_graph_plug_ins_DirtyPropagation_html.html))

A linear stack collapses this: "downstream" is "everything above", so a dirty
mark is a single index and the dependency declaration is implicit. The prefix
hash of §1.4 is the same idea with the graph bookkeeping deleted — which is the
strongest technical argument for keeping the stack linear rather than growing a
graph. **The graph's machinery is most of its cost, and on a linear chain none
of it is needed.**

### 3.5 Canonical printing and the round-trip invariant

The property §2.2 asks for is the standard one: parsing a serialised string and
re-printing the resulting AST must produce a string semantically identical to
the original. It is the discipline behind canonicalisation formats and behind
formatters, and both ends of that literature are worth reading before writing
`print`.

**RFC 8785, the JSON Canonicalization Scheme**, is the tightest statement of
what "canonical" has to mean when a hash depends on it: constrain to the I-JSON
subset, sort properties recursively by UTF-16 code unit, and pin primitive
serialisation so a given IEEE-754 double always maps to one string — with the
explicit recommendation to carry high-precision or non-standard values **as
strings** rather than risk platform-dependent number formatting.
([RFC 8785](https://www.rfc-editor.org/info/rfc8785/))

That last point is the direct argument for §2.2's recommendation to quantise in
the document rather than widen the print format. Our canonical form feeds a
cache key (§1.4); a cache key that depends on float formatting is a cache key
that depends on the platform. JCS solves it by refusing to serialise the
problematic case as a number; we solve it by making the *document* hold the
quantised value, which is stronger and cheaper.

**rustfmt** is the cautionary half. Its own repository is candid that
maintaining stability is hard exactly where the AST is not the whole story —
macros, comments, non-ASCII — and that formatting fragments is where output
diverges from what the parser sees.
([rustfmt](https://github.com/rust-lang/rustfmt))
Our equivalent risk surface is small and identifiable: `echo`'s comment line
for imported heightmaps (`echo.rs:87`, `# (imported heightmap — not re-derivable
from DSL)`) is precisely a fragment that does not round-trip, and the totality
test of §2.8.3 should treat it as a declared exception rather than let it hide
in a catch-all.

Dhall and Nickel are the reference points for "a configuration language that
takes determinism seriously" — Dhall via a static type system and explicit
safety guarantees, Nickel via a gradual type system and a merge system for
record composition.
([Dhall](https://docs.dhall-lang.org/index.html);
[Nickel](https://github.com/nickel-lang/nickel))
Neither is a model to copy: both are *languages*, with binding forms and
evaluation, and §2.4's whole argument is that our IR must not become one. They
are cited here to mark the boundary — the round-trip discipline is worth
borrowing, the expressiveness is not.

There is also formal work on printing/parsing round-trips as an invariant to be
proved rather than tested, and on invertible syntax descriptions that derive
parser and printer from one specification.
([Isabelle AFP, Printing/Parsing Round-trip](https://isa-afp.org/entries/Printing_Parsing_Roundtrip.html);
[Rendel & Ostermann, *Invertible Syntax Descriptions*](https://www.informatik.uni-marburg.de/~rendel/unparse/rendel10invertible.pdf))
The single-specification idea is tempting for `parse.rs`/`print.rs` and should
be **resisted for now**: our parser is deliberately forgiving (filler words,
aliases, `x3` and `count=3`) while the printer must be canonical, and the two
are not inverses by design. Deriving both from one grammar would force the
parser to become as strict as the printer, which would break the console's
forgiveness — a real, shipped property (CONSOLE.md §2). Test the round-trip;
do not unify the definitions.

### 3.6 Stable addressing versus positional indices

The convention §2.3 lands on is the conventional one: positional indexing is
insufficient for documents that are edited, because insertion and deletion
shift every subsequent index, and structural editors therefore address nodes by
**unique immutable identifiers that persist across rewrites**.
([AST-based structured editing](https://nameocean.net/article/why-ast-based-document-editors-are-the-future-of-structured-content-generation/);
[document modelling and stable ids](https://unrag.dev/docs/rag/02-data-and-ingestion/04-document-modeling-and-stable-ids))

This is worth citing only to record that `ObjectId`'s existing contract —
*"never reused within a document, which keeps command replay deterministic"*
(`scene.rs:11–14`) — is not an idiosyncrasy of this codebase. `OpId` should be
the same thing for the same reason, and the one refinement the outside
literature adds is that ids must survive a **rewrite of the file**, not merely a
session: `Scene::next_id` is already serialised (`scene.rs:383`) and the io.rs
round-trip test already asserts fresh ids never collide after load
(`io.rs:270–276`), so the guarantee is in place and a stack must extend it
rather than invent a parallel counter.

### 3.7 Grammar-constrained decoding

The gap between ASSISTANT.md's promise and `muse-tiers.js`'s behaviour (§0.8.5)
is bridgeable with off-the-shelf machinery. Constrained decoding enforces the
grammar at the token level during inference — masking logits so only tokens
that keep the output grammatical remain viable — rather than parsing and
repairing afterwards. **Outlines** exposes this via Python types, Pydantic
models, regexes or full CFGs; **XGrammar** is the performance-oriented engine,
used as a backend by vLLM, SGLang and TensorRT-LLM, with near-zero overhead
across CPU, NVIDIA, Apple Silicon and TPU.
([Outlines](https://github.com/dottxt-ai/outlines);
[XGrammar](https://github.com/mlc-ai/xgrammar);
[Grammar Prompting for Domain-Specific Language Generation, arXiv:2305.19234](https://arxiv.org/abs/2305.19234))

Two findings bear directly on our design and both support what is already
there:

1. **The recommended pattern is exactly ours.** Have the model emit a
   structured intermediate — JSON — and hand that to deterministic code that
   produces the final artefact, so the model maps intent to semantics and never
   manages syntax. That is `plan_from_json` → `compile_with` (`lib.rs:93`,
   `compile.rs:53`), and it is the reason ASSISTANT.md §2's "tiny target
   language" argument is sound rather than merely convenient.
2. **The constraint should be derived, not written.** Outlines takes a type or
   a schema; XGrammar takes a grammar. Both are generated artefacts in normal
   use. That is the argument for §2.6: stop maintaining `VOCABULARY`
   (`dsl.rs:20–47`) by hand and emit the schema from the `Action` enum, at which
   point the same artefact serves the structured-output tiers and any future
   local GBNF tier. The banded-filter change just added four fields the
   hand-written string has to track; the next change will add more.

Note what this does **not** buy. Constrained decoding guarantees *syntactic*
validity, not correct intent — it cannot stop a model choosing the wrong
operator id. That is why §2.5 rule 4 (Tier 0 and, by extension, any model
cannot address operators) is a separate guarantee that constrained decoding
does not provide and cannot replace.

### 3.8 How other tools expose procedural stacks to scripting

Houdini's HOM exposes the whole node network to Python — geometry, dynamics and
rendering nodes traversed, modified and extended programmatically, including
over RPC from a separate session.
([Houdini Object Model](https://www.sidefx.com/docs/houdini/hom/index.html))
The generalisable patterns are graph traversal, direct parameter access, RPC,
and plugin extension.

burysu already has three of the four, in a form better suited to its
constraints: the REPL is the parameter-access API, the WebSocket bridge
(`?repl=ws://…`, CONSOLE.md §3) is the RPC, and `burysu_repl(line) → JSON` is
the in-process equivalent. What it deliberately lacks is **arbitrary graph
traversal**, and §2.4 argues it should keep lacking it: a scripting surface
that can walk and rewrite a graph is a scripting surface an LLM can use to do
anything, which is the opposite of the determinism story in ASSISTANT.md §2.
The closed `Action` vocabulary is the feature, and the comparison to HOM is
useful mainly for showing what was consciously not adopted.

### 3.9 What was not established

The literature runs above cover the terrain-architecture and language-design
questions. Two things asked about are **not** substantiated here and should not
be treated as researched: a direct account of Gaea's *layer* semantics as
distinct from its node graph (its documentation is node-oriented and the
comparative sources found were low quality), and any published detail on
World Machine's or Terragen's caching internals. Where Parts 1–2 make claims in
that area they are reasoning from this repository's own code and constraints,
not from prior art.

---

## Summary

1. **Do Part 2 half A now** (§2.2): `print(&Action)`, round-trip + idempotence
   + totality, and the transcript-equivalence test (§2.8.4). Fixes three live
   defects (§0.8.1–3). Small, independent, valuable on its own.
2. **Do not start the stack until the height space is defined** (§1.5). It is a
   re-tune, not a refactor, and it is the honest price. If it is not
   affordable, build nothing else here.
3. **Call them operators, not layers** (§1.1).
4. **The mask type is `Window { lo, hi, soften }`, shared with materials and
   vegetation** (§0.7, §1.2). Analytic sources only. No `Mask::Output(OpId)` in
   v1 — there is no fifth storage binding for it (§1.3), and the banded filter
   has just demonstrated the alternative: grow the params struct, not the
   binding count.
5. **Ship duplicates-of-an-operator plus masks; hold reordering and the wider
   blend set** (§1.7 steps 3–4). Duplicate operators are the entire remaining
   value; ordering freedom discards reasoning the code has written down.
6. **Add no `Command` variants** — `SetKind` covers it and the schema stays
   frozen (§1.6).
7. **Migrate with `#[serde(from = "Wire")]`, not a version bump** — the idiom
   the banded-erosion work establishes (§0.5.5).
8. **Tier 0 must not address operators** (§2.5 rule 4).
9. **Reconcile ASSISTANT.md with `muse-tiers.js`**, and derive the model-facing
   vocabulary from `Action` rather than maintaining it by hand (§0.8.4–5, §2.6).
