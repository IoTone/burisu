<script>
  // Sky Lab (UX §5.2): sun dome + full sky/fog/cloud design. Editing any
  // parameter "detaches" the sky from its preset (copies the effective
  // params into an override); a preset click re-links. Slider drags coalesce
  // to one undo step; the Lab's Cancel unwinds the whole session.
  import { snapshot, applySky, effectiveSkyParams, busy, waitIdle } from '../engine.js';

  // Diagnostic-only (branch diag/webgpu-flicker-trace): applySky was called
  // directly on every pointer-move while dragging the sun dome or a slider,
  // with no rate-limiting and no fence between consecutive calls -- each one
  // resubmits GPU work through write_environment's sky-LUT chain (the same
  // pipeline fixed in sky_lut.rs) with nothing awaiting the previous call's
  // completion first. Debounced like TerrainLab, and collapsing rather than
  // queueing: at most one fence is ever in flight, so a long drag session
  // with several pauses can't stack up multiple ~1s+ waits into something
  // that reads as a frozen UI -- a flush that arrives mid-fence just replaces
  // whatever was deferred and runs once the current one finishes.
  let skyTimer;
  let pendingSky = null;
  let inFlight = false;
  function runSky() {
    const next = pendingSky;
    pendingSky = null;
    busy.set(true);
    inFlight = true;
    applySky(next.s, next.coalesce);
    waitIdle().finally(() => {
      inFlight = false;
      busy.set(false);
      if (pendingSky) runSky();
    });
  }
  function queueSky(s, coalesce) {
    pendingSky = { s, coalesce };
    clearTimeout(skyTimer);
    skyTimer = setTimeout(() => {
      if (!inFlight) runSky();
      // else: a fence is already running; it will pick up pendingSky itself
      // when it finishes.
    }, 150);
  }

  const R = 110;
  let sky = $derived($snapshot?.scene.sky);
  let params = $derived($snapshot ? effectiveSkyParams() : null);
  let linked = $derived(sky ? sky.params == null : true);

  let firstMove = true; // gesture tracking for undo coalescing

  let dot = $derived.by(() => {
    if (!sky) return { x: R, y: R };
    // The rim *is* the horizon, so a sun below it has nowhere further to go:
    // clamp to the rim and let the colour say which side of it the sun is on.
    const r = Math.min(R, R * (1 - sky.sun_elevation / 90));
    const a = (sky.sun_azimuth * Math.PI) / 180;
    return { x: R + r * Math.sin(a), y: R - r * Math.cos(a) };
  });

  const toHex = (c) =>
    '#' + c.map((v) => Math.round(Math.max(0, Math.min(1, v)) * 255).toString(16).padStart(2, '0')).join('');
  const fromHex = (h) => [1, 3, 5].map((i) => parseInt(h.slice(i, i + 2), 16) / 255);

  function editParam(mutate) {
    const s = structuredClone(sky);
    if (!s.params) s.params = effectiveSkyParams();
    mutate(s.params);
    queueSky(s, !firstMove);
    firstMove = false;
  }

  function applyPreset(p) {
    const s = structuredClone(sky);
    s.preset = p;
    s.params = null;
    queueSky(s, false);
  }

  function setSun(azimuth, elevation) {
    const s = structuredClone(sky);
    s.sun_azimuth = Math.round(azimuth);
    s.sun_elevation = Math.round(elevation);
    queueSky(s, !firstMove);
    firstMove = false;
  }

  let dragging = false;
  function domePointer(e, svg) {
    const rect = svg.getBoundingClientRect();
    const x = e.clientX - rect.left - R;
    const y = e.clientY - rect.top - R;
    const dist = Math.min(Math.hypot(x, y), R);
    setSun(((Math.atan2(x, -y) * 180) / Math.PI + 360) % 360, Math.max(2, 90 * (1 - dist / R)));
  }
</script>

{#if sky && params}
  <section>
    <div class="h-row">
      <h3>Sun position</h3>
      {#if !linked}
        <button class="tiny" onclick={() => applyPreset(sky.preset)} title="Drop overrides">↺ preset</button>
      {/if}
    </div>
    <!-- The dome is the fast way to place the sun, not the only way: the two
         sliders below hold the same numbers and are what a keyboard reaches.
         So it is hidden from assistive technology rather than described to it
         — a 2D drag surface has no honest ARIA role, and inventing one that
         cannot be operated is worse than pointing at the controls that can. -->
    <svg
      width={R * 2} height={R * 2} class="dome-svg" aria-hidden="true"
      onpointerdown={(e) => { firstMove = true; dragging = true; e.currentTarget.setPointerCapture(e.pointerId); domePointer(e, e.currentTarget); }}
      onpointermove={(e) => dragging && domePointer(e, e.currentTarget)}
      onpointerup={() => (dragging = false)}
    >
      <circle cx={R} cy={R} r={R - 1} class="dome" />
      <circle cx={R} cy={R} r={(R * 2) / 3} class="ring" />
      <circle cx={R} cy={R} r={R / 3} class="ring" />
      <line x1={R} y1="4" x2={R} y2={R * 2 - 4} class="ring" />
      <line x1="4" y1={R} x2={R * 2 - 4} y2={R} class="ring" />
      <text x={R} y="13" class="lbl">N</text>
      <circle cx={dot.x} cy={dot.y} r="9"
        fill={sky.sun_elevation < 0 ? '#3a3f4b' : '#f7d67c'}
        stroke={sky.sun_elevation < 0 ? '#6b7180' : '#b8860b'} />
    </svg>
    <!-- These replace a read-only line that printed the same two numbers.
         Same row count, and the sun can now be set to a figure rather than
         only dragged to one — "due west at ten degrees" was unreachable. -->
    <label>azimuth <b>{sky.sun_azimuth}°</b>
      <input type="range" min="0" max="359" step="1" value={sky.sun_azimuth}
        onpointerdown={() => (firstMove = true)}
        oninput={(e) => setSun(+e.target.value, sky.sun_elevation)} />
    </label>
    <label>elevation <b>{sky.sun_elevation}°</b>
      <input type="range" min="-10" max="90" step="1" value={sky.sun_elevation}
        onpointerdown={() => (firstMove = true)}
        oninput={(e) => setSun(sky.sun_azimuth, +e.target.value)} />
    </label>
    <label>sun brightness <b>{params.sun_intensity.toFixed(2)}</b>
      <input type="range" min="0" max="1.5" step="0.01" value={params.sun_intensity}
        onpointerdown={() => (firstMove = true)}
        oninput={(e) => editParam((p) => (p.sun_intensity = +e.target.value))} />
    </label>
    <label class="color">sun color
      <input type="color" value={toHex(params.sun_color)}
        oninput={(e) => editParam((p) => (p.sun_color = fromHex(e.target.value)))} /></label>
  </section>

  <section>
    <h3>Sky gradient</h3>
    <label class="color">horizon
      <input type="color" value={toHex(params.horizon)}
        oninput={(e) => editParam((p) => (p.horizon = fromHex(e.target.value)))} /></label>
    <label class="color">zenith
      <input type="color" value={toHex(params.zenith)}
        oninput={(e) => editParam((p) => (p.zenith = fromHex(e.target.value)))} /></label>
  </section>

  <section>
    <h3>Fog</h3>
    <label class="color">color
      <input type="color" value={toHex(params.fog_color)}
        oninput={(e) => editParam((p) => (p.fog_color = fromHex(e.target.value)))} /></label>
    <label>density <b>{params.fog_density.toFixed(2)}</b>
      <input type="range" min="0" max="0.8" step="0.01" value={params.fog_density}
        onpointerdown={() => (firstMove = true)}
        oninput={(e) => editParam((p) => (p.fog_density = +e.target.value))} />
    </label>
  </section>

  <section>
    <h3>Clouds</h3>
    <label>coverage <b>{params.cloud_coverage.toFixed(2)}</b>
      <input type="range" min="0" max="1" step="0.01" value={params.cloud_coverage}
        onpointerdown={() => (firstMove = true)}
        oninput={(e) => editParam((p) => (p.cloud_coverage = +e.target.value))} />
    </label>
    <label>scale <b>{params.cloud_scale.toFixed(2)}</b>
      <input type="range" min="0.3" max="2.5" step="0.05" value={params.cloud_scale}
        onpointerdown={() => (firstMove = true)}
        oninput={(e) => editParam((p) => (p.cloud_scale = +e.target.value))} />
    </label>
    <label>softness <b>{params.cloud_softness.toFixed(2)}</b>
      <input type="range" min="0.02" max="0.5" step="0.01" value={params.cloud_softness}
        onpointerdown={() => (firstMove = true)}
        oninput={(e) => editParam((p) => (p.cloud_softness = +e.target.value))} />
    </label>
  </section>

  <section>
    <h3>Presets</h3>
    <div class="chips">
      {#each ['clear-day', 'dusk', 'night', 'overcast'] as p}
        <button class={sky.preset === p && linked ? 'active' : ''} onclick={() => applyPreset(p)}>{p}</button>
      {/each}
    </div>
    <p class="muted small">{linked ? 'Following the preset.' : 'Custom sky (overrides the preset).'}</p>
  </section>
{/if}

<style>
  section { margin-bottom: 16px; }
  .h-row { display: flex; align-items: center; justify-content: space-between; }
  h3 {
    margin: 0 0 8px;
    font-size: 11px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .dome-svg { display: block; margin: 0 auto 4px; cursor: crosshair; touch-action: none; }
  .dome { fill: color-mix(in srgb, var(--accent) 12%, var(--bg)); stroke: var(--line); }
  .ring { fill: none; stroke: var(--line); stroke-dasharray: 3 4; }
  .lbl { fill: var(--muted); font-size: 10px; text-anchor: middle; }
  label { display: block; margin-bottom: 8px; color: var(--muted); font-size: 12px; }
  label b { color: var(--ink); font-variant-numeric: tabular-nums; }
  label.color { display: flex; align-items: center; justify-content: space-between; }
  input[type='range'] { width: 100%; accent-color: var(--accent); }
  input[type='color'] {
    width: 40px;
    height: 22px;
    padding: 0;
    border: 1px solid var(--line);
    border-radius: 4px;
    background: none;
    cursor: pointer;
  }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; }
  .tiny { font-size: 11px; padding: 2px 8px; }
  .muted { color: var(--muted); }
  .small { font-size: 11px; }
</style>
