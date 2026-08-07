<script>
  // Terrain Lab (UX §5.1): generator stack + filters. The main viewport is
  // the live preview; sliders dispatch debounced set_kind commands.
  import {
    snapshot, editTerrain, exportHeightmap, importHeightmapFile,
    beginGesture, endGesture, captureCoalesce,
    firstWater, editWater, toggleWater, landShapes, busy, waitIdle,
  } from '../engine.js';
  import {
    burysu_erosion_defaults, burysu_strata_defaults, burysu_vegetation_defaults,
    burysu_max_erosion_passes, burysu_noise_controls, burysu_effective_octaves,
  } from '../../pkg/burysu.js';

  // The engine owns both, so the shell can't drift from what it enforces.
  const MAX_PASSES = burysu_max_erosion_passes();

  // The engine owns the defaults so the two can't drift (see
  // burysu_erosion_defaults / ErosionFilter::default).
  const EROSION_DEFAULTS = JSON.parse(burysu_erosion_defaults());
  const STRATA_DEFAULTS = JSON.parse(burysu_strata_defaults());
  const VEGETATION_DEFAULTS = JSON.parse(burysu_vegetation_defaults());

  const STYLES = [
    ['ridged', 'Ridged'],
    ['fbm', 'fBm'],
    ['billow', 'Billow'],
    ['diamond_square', 'Midpoint'],
  ];

  let terrain = $derived(
    $snapshot?.scene.objects.find((o) => typeof o.kind === 'object' && 'Terrain' in o.kind)?.kind
      ?.Terrain
  );
  let p = $derived(
    terrain?.source?.Procedural ?? {
      kind: 'ridged', seed: 0, octaves: 8, frequency: 2, lacunarity: 2, gain: 0.5,
    }
  );
  let imported = $derived(terrain && !terrain.source?.Procedural);

  // Which generator controls the selected kind actually reads, straight from
  // the engine — see `NoiseKind::controls`. A slider that cannot do anything
  // is worse than a missing one, and which ones those are depends on the kind.
  const NOISE_CONTROLS = JSON.parse(burysu_noise_controls());
  let controls = $derived(
    NOISE_CONTROLS.find((c) => c.kind === p.kind) ?? NOISE_CONTROLS[0]
  );

  // The octave slider stops where the octaves stop mattering. Past this they
  // either fall under one 8-bit level or land finer than four texels, and
  // either way the travel did nothing — the same defect ADR 0002 took out of
  // the erosion filter, still in the generator. The ceiling moves when the map
  // size, frequency, lacunarity or gain move, because it is derived from all
  // four; a slider whose end moves under your hand is stranger than one that
  // ends where it works, but only one of the two is honest.
  let octaveCeiling = $derived(
    terrain ? burysu_effective_octaves(terrain.size, p.frequency, p.lacunarity, p.gain) : 10
  );
  // Never below what the document already holds, so an existing scene is shown
  // its own value rather than a clamped one.
  let octaveMax = $derived(Math.max(octaveCeiling, p.octaves));

  // Coverage runs 0.05 to 2.0 — forty-fold — and what it sets is the slope at
  // which erosion reaches full strength, which the kernel uses as a divisor.
  // A linear slider therefore spent three quarters of its travel on the half of
  // the range nothing happens in. These map the slider's 0..1 onto the value
  // geometrically and back.
  const COVERAGE_LO = 0.05;
  const COVERAGE_HI = 2.0;
  const COVERAGE_SPAN = Math.log(COVERAGE_HI / COVERAGE_LO);
  const fromCoverage = (t) => COVERAGE_LO * Math.exp(COVERAGE_SPAN * t);
  const toCoverage = (v) =>
    Math.log(Math.min(Math.max(v, COVERAGE_LO), COVERAGE_HI) / COVERAGE_LO) / COVERAGE_SPAN;

  // Every edit below debounces, so `captureCoalesce` is asked here — while
  // the pointer is still down — rather than inside the timeout, which fires
  // after the drag has ended and would open a fresh undo step for it.
  //
  // **Debouncing queues; it does not discard.** Every control in this panel
  // shares one timer, and the timer used to be restarted by `clearTimeout`
  // with the pending change simply dropped. So any two edits inside 150 ms
  // lost the first one: reseed and then reach for the octaves slider and the
  // seed never changed, move frequency and then lacunarity and the frequency
  // never moved. Silent, because the slider that lost snapped back to the
  // document value it had failed to write and there was nothing to see.
  //
  // Now the mutations accumulate and the flush applies all of them to one
  // cloned kind. Same one dispatch per burst — which is the point of
  // debouncing — but a burst that touched the generator, the bedding and the
  // filter lands as one command carrying all three, instead of as whichever
  // one happened to be last.
  let timer;
  let pending = [];
  // Diagnostic-only (branch diag/webgpu-flicker-trace): editTerrain fires an
  // unfenced queue.submit() -- same hazard fixed in MaterialLab/PresetRail.
  // Every control in this panel (generator style incl. the DiamondSquare/
  // Midpoint button, size, land shape, strata, erosion, vegetation, reseed)
  // funnels through queue()/now(), so fixing the flush here covers all of
  // them. `chain` serializes flushes: a second edit's dispatch+fence can
  // only start after the previous one's fence has resolved, so two fast
  // edits can never have overlapping in-flight GPU submissions.
  // Collapsing, not queueing: chaining every debounced flush behind the last
  // one meant a long drag session with several pauses could stack up many
  // ~1s+ fences (the sky-LUT recompute in particular) into a UI that reads
  // as frozen for many seconds. At most one fence is ever in flight; a flush
  // that arrives while one is already running gets folded into a single
  // deferred follow-up instead of its own queued segment.
  let inFlight = false;
  let deferredRun = null;
  let deferredCoalesce = false;
  function runFlush(run, coalesce) {
    busy.set(true);
    inFlight = true;
    editTerrain($snapshot, (k) => run.forEach((f) => f(k)), coalesce);
    waitIdle().finally(() => {
      inFlight = false;
      busy.set(false);
      if (deferredRun) {
        const r = deferredRun, c = deferredCoalesce;
        deferredRun = null;
        deferredCoalesce = false;
        runFlush(r, c);
      }
    });
  }
  function flush(run, coalesce) {
    if (inFlight) {
      deferredRun = deferredRun ? [...deferredRun, ...run] : run;
      deferredCoalesce = deferredCoalesce || coalesce;
      return;
    }
    runFlush(run, coalesce);
  }
  function queue(apply) {
    pending.push(apply);
    clearTimeout(timer);
    const coalesce = captureCoalesce();
    timer = setTimeout(() => {
      const run = pending;
      pending = [];
      flush(run, coalesce);
    }, 150);
  }
  // A toggle should feel immediate, so it does not wait for the timer — but it
  // must still carry whatever the timer was holding, or flipping a switch
  // during a slider drag would drop the drag.
  function now(apply) {
    const run = [...pending, apply];
    pending = [];
    clearTimeout(timer);
    flush(run, false);
  }
  function edit(mutate) {
    queue((k) => {
      const params = k.source?.Procedural ?? { ...p };
      mutate(params, k);
      k.source = { Procedural: params };
    });
  }
  function editMeta(mutate) {
    // size / height_scale changes that must keep an imported source intact.
    queue(mutate);
  }

  function dice() {
    edit((params) => (params.seed = (Math.random() * 0xffffffff) >>> 0));
  }

  // --- Erosion filter. Non-destructive: it lives in the terrain's document
  // fields and is re-applied after every regenerate, so every slider is a
  // normal undoable edit and nothing compounds.
  let erosion = $derived(terrain?.erosion ?? null);
  function editErosion(mutate) {
    queue((k) => {
      // Deep enough to clear the regions: a shallow spread would leave
      // `zones` aliasing EROSION_DEFAULTS, and the first region edit would
      // rewrite the module constant the engine handed us.
      const src = k.erosion ?? EROSION_DEFAULTS;
      const e = { ...src, zones: src.zones.map((z) => ({ ...z, shape: { ...z.shape } })) };
      mutate(e);
      k.erosion = e;
    });
  }

  // Which band the seven shape sliders are pointed at. A view state, not a
  // document field — reload and you are back on the middle band, which is the
  // one that behaves like the filter always did.
  // Where a grain of rock is removed, carried, and dropped. Named for the
  // sediment budget rather than for climate: an arctic palette has no green
  // lowland and a desert has no treeline, and neither changes where debris
  // ends up.
  const BANDS = ['valley', 'hillside', 'summit'];
  // A palette with only one visible colour change gets that line twice, which
  // the filter reads as *two* regions — the middle weight is identically zero
  // everywhere and the other two still sum to one. Three of the four palettes
  // are like that: four colours each, but only two of them gated on altitude.
  // So the panel shows two chips and one boundary, because that is what is
  // there. See `material_bands`.
  let collapsed = $derived(
    !!erosion && Math.abs(erosion.snowline - erosion.treeline) < 1e-4
  );
  let liveBands = $derived(collapsed ? [0, 2] : [0, 1, 2]);
  // Switching to a two-region palette while the middle tab is open would leave
  // you editing a region that is not there.
  $effect(() => {
    if (!liveBands.includes(band)) band = liveBands[liveBands.length - 1];
  });
  let band = $state(1);
  let shape = $derived(erosion?.zones?.[band]?.shape ?? null);
  const editShape = (mutate) => editErosion((e) => mutate(e.zones[band].shape));
  const toggleBand = (i) => editErosion((e) => (e.zones[i].on = !e.zones[i].on));
  // --- Bedding. Flat-lying rock beds: what makes a mesa a mesa. Applied
  // before the erosion filter, so gullies cut down through the benches.
  let strata = $derived(terrain?.strata ?? null);
  function editStrata(mutate) {
    queue((k) => {
      const st = { ...(k.strata ?? STRATA_DEFAULTS) };
      mutate(st);
      k.strata = st;
    });
  }
  function toggleStrata() {
    now((k) => {
      k.strata = k.strata ? null : { ...STRATA_DEFAULTS };
    });
  }

  // Both plant-slope sliders are abstract numbers that mean an *angle* — the
  // tilt of the ground away from horizontal — so they say the angle. The
  // kernel works in 1 − normal.y, which is 1 − cos of that tilt; TREE_CEILING
  // is the 0.275 both ends are measured against.
  const TREE_CEILING = 0.275;
  const degrees = (s) => Math.acos(Math.max(1 - s, -1)) * 57.3;
  function bareFlatsWord(v, steep) {
    if (v <= 0) return 'none';
    return `below ${degrees(v * TREE_CEILING * steep).toFixed(0)}°`;
  }
  function steepWord(v) {
    return `above ${degrees(TREE_CEILING * v).toFixed(0)}°`;
  }

  // --- Plant scatter. Placement lives on the GPU, so the document carries
  // only how much, how big, and how flat is too flat — where each plant stands
  // is a function of the heights and the material, not a list anyone has to
  // keep.
  let vegetation = $derived(terrain?.vegetation ?? null);
  function editVegetation(mutate) {
    queue((k) => {
      const v = { ...(k.vegetation ?? VEGETATION_DEFAULTS) };
      mutate(v);
      k.vegetation = v;
    });
  }
  function toggleVegetation() {
    now((k) => {
      k.vegetation = k.vegetation ? null : { ...VEGETATION_DEFAULTS };
    });
  }

  // --- Structure. The generator picks the *texture* of the relief; this picks
  // whether the map is an island, a rift or a crater — which no amount of
  // octave tuning will produce by accident.
  let SHAPES = $state([]);
  $effect(() => {
    if ($snapshot && SHAPES.length === 0) SHAPES = landShapes();
  });
  let land = $derived(p.landform ?? { shape: 'plain', amount: 0.8, radius: 0.7, warp: 0.25 });
  function editLand(mutate) {
    edit((params) => {
      const lf = { ...(params.landform ?? land) };
      mutate(lf);
      params.landform = lf;
    });
  }

  // --- Water. It is a separate object in the scene, but its level is a fact
  // about *this terrain* — the number is a percentile of these heights — so
  // the control belongs next to the ground it floods rather than three
  // palettes away under "add object".
  let water = $derived(firstWater($snapshot));
  // The water level is a different object, so it cannot ride in the terrain
  // queue — but it must not cancel it either. Its own timer.
  let waterTimer;
  function queueWater(patch) {
    clearTimeout(waterTimer);
    const coalesce = captureCoalesce();
    waterTimer = setTimeout(() => editWater($snapshot, patch, coalesce), 150);
  }

  function toggleErosion() {
    now((k) => {
      k.erosion = k.erosion ? null : { ...EROSION_DEFAULTS };
    });
  }
  // --- Simulated erosion. Also non-destructive: the passes live in the
  // document and the renderer re-runs them over a freshly generated base, so
  // these are amounts you can take back down, not a count of button presses.
  function editPasses(field, value) {
    const n = Math.max(0, Math.min(MAX_PASSES, Math.round(+value) || 0));
    editMeta((k) => (k[field] = n));
  }

  function onImportFile(e) {
    const f = e.target.files?.[0];
    if (f) importHeightmapFile(f);
    e.target.value = '';
  }
</script>

{#if !terrain}
  <p class="muted">No terrain in the scene.</p>
{:else}
  <section>
    <h3>Generator</h3>
    {#if imported}
      <p class="muted small">Heightmap is imported/edited; picking a style below regenerates procedurally.</p>
    {/if}
    <div class="chips">
      {#each STYLES as [id, label]}
        <button class={p.kind === id ? 'active' : ''} disabled={$busy}
          onclick={() => edit((q) => (q.kind = id))}>{label}</button>
      {/each}
      <button disabled={$busy} onclick={dice} title="New random seed">🎲 seed {p.seed}</button>
    </div>

    <!-- Only the controls this generator reads. Midpoint displacement has no
         octave loop to count, no base frequency to start it at and no ratio to
         step it by — the grid's own size decides all three — so offering them
         invited you to move a slider, watch nothing happen, and conclude the
         tool was broken. The engine declares which are live; the shell only
         asks. -->
    {#if controls.octaves}
      <label>
        octaves <b>{p.octaves}</b>
        {#if p.octaves > octaveCeiling}<span class="cap">{octaveCeiling} reach this map</span>{/if}
        <input type="range" min="1" max={octaveMax} step="1" value={p.octaves}
          oninput={(e) => edit((q) => (q.octaves = +e.target.value))} />
      </label>
    {/if}
    {#if controls.frequency}
      <label>frequency <b>{p.frequency.toFixed(1)}</b>
        <input type="range" min="0.5" max="8" step="0.1" value={p.frequency}
          oninput={(e) => edit((q) => (q.frequency = +e.target.value))} />
      </label>
    {/if}
    {#if controls.lacunarity}
      <label>lacunarity <b>{p.lacunarity.toFixed(2)}</b>
        <input type="range" min="1.5" max="3" step="0.05" value={p.lacunarity}
          oninput={(e) => edit((q) => (q.lacunarity = +e.target.value))} />
      </label>
    {/if}
    <label>{controls.gain_label} <b>{p.gain.toFixed(2)}</b>
      <input type="range" min="0.2" max="0.8" step="0.01" value={p.gain}
        oninput={(e) => edit((q) => (q.gain = +e.target.value))} />
    </label>
  </section>

  <section>
    <h3>Shape</h3>
    <label>height scale <b>{terrain.height_scale.toFixed(2)}</b>
      <input type="range" min="0.1" max="1.2" step="0.01" value={terrain.height_scale}
        oninput={(e) => editMeta((k) => (k.height_scale = +e.target.value))} />
    </label>
    <div class="chips">
      {#each [256, 512] as sz}
        <button class={terrain.size === sz ? 'active' : ''} disabled={$busy}
          onclick={() => editMeta((k) => (k.size = sz))}>{sz}²</button>
      {/each}
    </div>
  </section>

  <section>
    <h3>Structure</h3>
    <div class="chips">
      {#each SHAPES as sh}
        <button class={land.shape === sh ? 'active' : ''} disabled={$busy}
          onclick={() => editLand((l) => (l.shape = sh))}>{sh}</button>
      {/each}
    </div>
    {#if land.shape !== 'plain'}
      <label>strength <b>{land.amount.toFixed(2)}</b>
        <input type="range" min="0" max="1" step="0.01" value={land.amount}
          oninput={(e) => editLand((l) => (l.amount = +e.target.value))} />
      </label>
      <label>size <b>{land.radius.toFixed(2)}</b>
        <input type="range" min="0.15" max="1.4" step="0.01" value={land.radius}
          oninput={(e) => editLand((l) => (l.radius = +e.target.value))} />
      </label>
    {/if}
    <label>warp <b>{land.warp.toFixed(2)}</b>
      <input type="range" min="0" max="1" step="0.01" value={land.warp}
        oninput={(e) => editLand((l) => (l.warp = +e.target.value))} />
    </label>
    <p class="muted small">
      Fractal noise is the same everywhere, which is why it only ever makes one
      kind of place. These impose a structure on it: land with an edge, a
      boundary, a line, a centre. <em>Warp</em> bends everything the generator
      draws and costs almost nothing — it is the difference between
      "procedural" and "somewhere".
    </p>
  </section>

  <section>
    <h3>Water</h3>
    <div class="chips">
      <button class={water ? 'active' : ''} disabled={$busy} onclick={() => toggleWater($snapshot)}>
        {water ? 'on' : 'off'}
      </button>
    </div>
    {#if water}
      <label>level <b>{water.kind.WaterPlane.level.toFixed(2)}</b>
        <input type="range" min="0" max="1" step="0.005"
          value={water.kind.WaterPlane.level}
          oninput={(e) => queueWater({ level: +e.target.value })} />
      </label>
      <label>beach <b>{(water.kind.WaterPlane.shore ?? 1).toFixed(2)}×</b>
        <input type="range" min="0" max="3" step="0.05"
          value={water.kind.WaterPlane.shore ?? 1}
          oninput={(e) => queueWater({ shore: +e.target.value })} />
      </label>
      <p class="muted small">
        A fraction of the terrain's own height range, so 0 is the lowest ground
        on the map and 1 the highest — the same number means the same thing
        after a regenerate. The material follows it: sand and wet rock on
        gentle shores, and altitude measured from the waterline up.
      </p>
      <p class="muted small">
        Beach multiplies how far the shore reaches — the sand, the flat apron
        under it, and the bands where nothing erodes and nothing grows, which
        move together or the sand ends up painted across a hillside. A
        multiplier, not a width: steepness still decides how much of it any
        stretch of coast gets, so a cliff stays bare at every setting and 0
        takes the sand away entirely.
      </p>
    {:else}
      <p class="muted small">
        No water in this scene. Adding some also gives the terrain a shoreline
        to paint against.
      </p>
    {/if}
  </section>

  <section>
    <h3>Bedding</h3>
    <div class="chips">
      <button class={strata ? 'active' : ''} onclick={toggleStrata}>
        {strata ? 'on' : 'off'}
      </button>
      {#if strata}
        <button onclick={() => editStrata((s) => Object.assign(s, STRATA_DEFAULTS))}>reset</button>
      {/if}
    </div>
    {#if strata}
      <label>amount <b>{strata.amount.toFixed(2)}</b>
        <input type="range" min="0" max="1" step="0.01" value={strata.amount}
          oninput={(e) => editStrata((s) => (s.amount = +e.target.value))} />
      </label>
      <label>beds <b>{strata.steps.toFixed(0)}</b>
        <input type="range" min="2" max="40" step="1" value={strata.steps}
          oninput={(e) => editStrata((s) => (s.steps = +e.target.value))} />
      </label>
      <label>dip <b>{strata.tilt.toFixed(2)}</b>
        <input type="range" min="-1.2" max="1.2" step="0.01" value={strata.tilt}
          oninput={(e) => editStrata((s) => (s.tilt = +e.target.value))} />
      </label>
      <p class="muted small">
        Flat-lying rock beds — the thing a mountain is missing to be a mesa.
        Level beds trace the terrain's own contours and read as a map; give
        them a few degrees of dip and they read as rock. Fewer beds means
        taller cliffs. Works over a smooth base, like the gullies do.
      </p>
    {:else}
      <p class="muted small">
        Terraces the heights into rock beds, before the erosion filter cuts
        into them. Mesas, buttes, canyon walls.
      </p>
    {/if}
  </section>

  <section>
    <h3>Erosion filter</h3>
    <div class="chips">
      <button class={erosion ? 'active' : ''} onclick={toggleErosion}>
        {erosion ? 'on' : 'off'}
      </button>
      {#if erosion}
        <button onclick={() => editErosion((e) => Object.assign(e, EROSION_DEFAULTS))}>reset</button>
      {/if}
    </div>
    {#if erosion && shape}
      <div class="chips bands">
        {#each liveBands as i}
          {@const name = BANDS[i]}
          <button
            class:active={band === i}
            class:disabled={!erosion.zones[i].on}
            title={erosion.zones[i].on ? `edit the ${name} region` : `the ${name} region is off`}
            onclick={() => (band = i)}>{name}</button>
        {/each}
        <button class="toggle" onclick={() => toggleBand(band)}>
          {erosion.zones[band].on ? 'on' : 'off'}
        </button>
      </div>
      <label>strength <b>{shape.strength.toFixed(2)}</b>
        <input type="range" min="0" max="1.6" step="0.01" value={shape.strength}
          oninput={(e) => editShape((q) => (q.strength = +e.target.value))} />
      </label>
      <!-- Geometric, not linear. Coverage is a slope *threshold* spanning
           forty-fold, and erosion responds to the ratio between the ground's
           steepness and it — so on a linear slider the first quarter of the
           travel did nearly all the work and the last half did almost none.
           Equal travel now means equal ratio, which is what the control
           actually controls. The stored value is unchanged, so documents and
           presets are untouched: this is the mapping, not the number. -->
      <label>coverage <b>{shape.slope_onset.toFixed(2)}</b>
        <input type="range" min="0" max="1" step="0.005" value={toCoverage(shape.slope_onset)}
          oninput={(e) => editShape((q) => (q.slope_onset = fromCoverage(+e.target.value)))} />
      </label>
      <label>protect flats <b>{(Math.atan(shape.flat_guard * (terrain?.height_scale ?? 0.55) / 2) * 57.3).toFixed(0)}°</b>
        <input type="range" min="0" max="2" step="0.01" value={shape.flat_guard}
          oninput={(e) => editShape((q) => (q.flat_guard = +e.target.value))} />
      </label>
      <label>gully weight <b>{shape.gully_weight.toFixed(2)}</b>
        <input type="range" min="0" max="1" step="0.01" value={shape.gully_weight}
          oninput={(e) => editShape((q) => (q.gully_weight = +e.target.value))} />
      </label>
      <label>sediment <b>{shape.sediment.toFixed(2)}</b>
        <input type="range" min="0" max="1" step="0.01" value={shape.sediment}
          oninput={(e) => editShape((q) => (q.sediment = +e.target.value))} />
      </label>
      <p class="muted small">
        The five above belong to the <em>{BANDS[band]}</em> band alone. The
        rest are shared by all three.
      </p>
      <label>gully size <b>{erosion.scale.toFixed(3)}</b>
        <input type="range" min="0.03" max="0.5" step="0.005" value={erosion.scale}
          oninput={(e) => editErosion((q) => (q.scale = +e.target.value))} />
      </label>
      <label>detail spread <b>{erosion.detail.toFixed(2)}</b>
        <input type="range" min="0.2" max="4" step="0.05" value={erosion.detail}
          oninput={(e) => editErosion((q) => (q.detail = +e.target.value))} />
      </label>
      <label>rounding <b>{erosion.rounding.toFixed(2)}</b>
        <input type="range" min="0" max="0.6" step="0.01" value={erosion.rounding}
          oninput={(e) => editErosion((q) => (q.rounding = +e.target.value))} />
      </label>
      {#if collapsed}
        <label>valley · summit <b>{(erosion.treeline * 100).toFixed(0)}%</b>
          <input type="range" min="0" max="1" step="0.01" value={erosion.treeline}
            oninput={(e) => editErosion((q) => {
              q.treeline = +e.target.value;
              q.snowline = +e.target.value;
            })} />
        </label>
      {:else}
        <label>valley · hillside <b>{(erosion.treeline * 100).toFixed(0)}%</b>
          <input type="range" min="0" max="1" step="0.01" value={erosion.treeline}
            oninput={(e) => editErosion((q) => (q.treeline = +e.target.value))} />
        </label>
        <label>hillside · summit <b>{(erosion.snowline * 100).toFixed(0)}%</b>
          <input type="range" min="0" max="1" step="0.01" value={erosion.snowline}
            oninput={(e) => editErosion((q) => (q.snowline = +e.target.value))} />
        </label>
      {/if}
      <p class="muted small">
        Rock is stripped from the <em>summit</em>, carried down the
        <em>hillside</em>, and dropped in the <em>valley</em> — which is why
        the three want different settings. The two lines sit where the material
        changes colour, so the region you are tuning is the one you can see.
        Settings interpolate across them: one gully system, three characters,
        never a contour to end on.
      </p>
      <p class="muted small">
        <em>Sediment</em> is per band because deposition does not follow the
        carving: debris leaves the summits and arrives in the valleys. Its
        <em>tone</em> is regional too and comes from the palette — frost debris
        in a couloir, washed grit mid-slope, fine silt on a valley floor.
      </p>
      <p class="muted small">
        <em>Protect flats</em> is the slope below which nothing is carved at
        all — the gullies stop, and so does the sediment. Coverage sets where
        erosion reaches full strength; this sets where it starts, which is not
        the same control and cannot be reached from the other.
      </p>
      <p class="muted small">
        Concentration decides which end of the hill the water works on: toward
      </p>
      <p class="muted small">
        Gullies read best over a smooth base — try 3–4 generator octaves.
        Gully octaves follow the map size, and so does the mesh they are drawn
        on, so 512² really does carry finer branches. Sediment paints the
        material's own alluvium down the floors.
      </p>
      <p class="muted small">
        Technique: <a
          href="https://blog.runevision.com/2026/03/fast-and-gorgeous-erosion-filter.html"
          target="_blank" rel="noreferrer">Fast and Gorgeous Erosion Filter</a>
        — Rune Skovbo Johansen, after Clay John and Felix Westin.
      </p>
    {:else}
      <p class="muted small">Branching gullies and ridges, laid over the generator. Non-destructive.</p>
    {/if}
  </section>

  <section>
    <h3>Plants</h3>
    <div class="chips">
      <button class={vegetation ? 'active' : ''} onclick={toggleVegetation}>
        {vegetation ? 'on' : 'off'}
      </button>
      {#if vegetation}
        <button onclick={() => editVegetation((v) => Object.assign(v, VEGETATION_DEFAULTS))}>
          reset
        </button>
      {/if}
    </div>
    {#if vegetation}
      <label>density <b>{vegetation.density.toFixed(2)}</b>
        <input type="range" min="0" max="5" step="0.01" value={vegetation.density}
          oninput={(e) => editVegetation((v) => (v.density = +e.target.value))} />
      </label>
      <label>size <b>{vegetation.scale.toFixed(2)}×</b>
        <input type="range" min="0.2" max="3" step="0.02" value={vegetation.scale}
          oninput={(e) => editVegetation((v) => (v.scale = +e.target.value))} />
      </label>
      <label>bare flats <b>{bareFlatsWord(vegetation.bare_flats, vegetation.steep_limit)}</b>
        <input type="range" min="0" max="1" step="0.01" value={vegetation.bare_flats}
          oninput={(e) => editVegetation((v) => (v.bare_flats = +e.target.value))} />
      </label>
      <label>too steep <b>{steepWord(vegetation.steep_limit)}</b>
        <input type="range" min="0.3" max="1.6" step="0.01" value={vegetation.steep_limit}
          oninput={(e) => editVegetation((v) => (v.steep_limit = +e.target.value))} />
      </label>
      <p class="muted small">
        Grass, shrubs and trees, scattered on the GPU from the finished
        heights. Which species grow comes from the material preset and the
        ground itself — nothing takes root on rock, on a slope, or under water.
      </p>
      <p class="muted small">
        The two slope controls are the ends of one window, both measured as the
        ground's tilt away from horizontal. <em>Too steep</em> moves every
        species' own limit together, so scrub still holds a bank a conifer
        slides off. <em>Bare flats</em> is measured against it, so all the way
        over the two meet and what is left is a band of growth on the one grade
        that drains without sliding.
      </p>
    {:else}
      <p class="muted small">
        Instanced plant scatter, placed and drawn entirely on the GPU.
      </p>
    {/if}
  </section>

  <section>
    <h3>Simulated erosion</h3>
    <label>thermal <b>{terrain.thermal_passes}</b>
      <input type="range" min="0" max={MAX_PASSES} step="5" value={terrain.thermal_passes}
        oninput={(e) => editPasses('thermal_passes', e.target.value)} />
    </label>
    <label>hydraulic <b>{terrain.hydraulic_passes}</b>
      <input type="range" min="0" max={MAX_PASSES} step="5" value={terrain.hydraulic_passes}
        oninput={(e) => editPasses('hydraulic_passes', e.target.value)} />
    </label>
    <p class="muted small">
      Talus relaxation then transport, in passes — an amount, not a tally: both
      re-run over a fresh base, so dialling back down restores the terrain.
    </p>
    <p class="muted small">Sculpting is in Paint, above.</p>
  </section>

  <section>
    <h3>Heightmap</h3>
    <div class="chips">
      <button onclick={exportHeightmap}>export PNG</button>
      <label class="filebtn">import PNG<input type="file" accept="image/png" onchange={onImportFile} /></label>
    </div>
  </section>
{/if}

<style>
  section { margin-bottom: 18px; }
  h3 {
    margin: 0 0 8px;
    font-size: 11px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 10px; }
  /* The band a switch is off shows it while still being selectable — you have
     to be able to open a band to turn it back on. */
  .bands button.disabled { opacity: 0.45; text-decoration: line-through; }
  .bands .toggle { margin-left: auto; }
  label { display: block; margin-bottom: 10px; color: var(--muted); font-size: 12px; }
  label b { color: var(--ink); font-variant-numeric: tabular-nums; }
  input[type='range'] { width: 100%; accent-color: var(--accent); }
  .cap { color: var(--muted); font-size: 10px; margin-left: 6px; }
  .muted { color: var(--muted); }
  .small { font-size: 11px; }
  .filebtn {
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 10px;
    cursor: pointer;
    display: inline-block;
  }
  .filebtn input { display: none; }
  a { color: var(--accent); }
</style>
