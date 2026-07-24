<script>
  // Sky Lab (UX §5.2): the sun dome — drag the sun around a hemisphere seen
  // from above (angle = azimuth, distance from rim = elevation) — plus the
  // preset shelf. Fog/cloud custom sliders arrive with their schema fields.
  import { snapshot, setSky } from '../engine.js';

  const R = 120;
  let sky = $derived($snapshot?.scene.sky);
  // Sun dot position from azimuth/elevation: center = zenith, rim = horizon.
  let dot = $derived.by(() => {
    if (!sky) return { x: R, y: R };
    const r = R * (1 - sky.sun_elevation / 90);
    const a = (sky.sun_azimuth * Math.PI) / 180;
    return { x: R + r * Math.sin(a), y: R - r * Math.cos(a) };
  });

  let dragging = false;
  let timer;
  function setFromPointer(e, svg) {
    const rect = svg.getBoundingClientRect();
    const x = e.clientX - rect.left - R;
    const y = e.clientY - rect.top - R;
    const dist = Math.min(Math.hypot(x, y), R);
    const azimuth = ((Math.atan2(x, -y) * 180) / Math.PI + 360) % 360;
    const elevation = Math.max(2, 90 * (1 - dist / R));
    clearTimeout(timer);
    timer = setTimeout(
      () =>
        setSky($snapshot, (s) => {
          s.sun_azimuth = Math.round(azimuth);
          s.sun_elevation = Math.round(elevation);
        }),
      80
    );
  }
</script>

{#if sky}
  <section>
    <h3>Sun position</h3>
    <svg
      width={R * 2}
      height={R * 2}
      role="slider"
      aria-label="Sun position"
      aria-valuetext="azimuth {sky.sun_azimuth}°, elevation {sky.sun_elevation}°"
      onpointerdown={(e) => { dragging = true; e.currentTarget.setPointerCapture(e.pointerId); setFromPointer(e, e.currentTarget); }}
      onpointermove={(e) => dragging && setFromPointer(e, e.currentTarget)}
      onpointerup={() => (dragging = false)}
    >
      <circle cx={R} cy={R} r={R - 1} class="dome" />
      <circle cx={R} cy={R} r={(R * 2) / 3} class="ring" />
      <circle cx={R} cy={R} r={R / 3} class="ring" />
      <line x1={R} y1="4" x2={R} y2={R * 2 - 4} class="ring" />
      <line x1="4" y1={R} x2={R * 2 - 4} y2={R} class="ring" />
      <text x={R} y="14" class="lbl">N</text>
      <circle cx={dot.x} cy={dot.y} r="10" class="sun" />
    </svg>
    <p class="muted small">azimuth {sky.sun_azimuth}° · elevation {sky.sun_elevation}° — drag the sun; center is straight up</p>
  </section>

  <section>
    <h3>Presets</h3>
    <div class="chips">
      {#each ['clear-day', 'dusk', 'night', 'overcast'] as p}
        <button class={sky.preset === p ? 'active' : ''}
          onclick={() => setSky($snapshot, (s) => (s.preset = p))}>{p}</button>
      {/each}
    </div>
    <p class="muted small">Haze, fog, and cloud coverage follow the preset; per-parameter overrides come with their document fields.</p>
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
  svg { display: block; margin: 0 auto; cursor: crosshair; touch-action: none; }
  .dome { fill: color-mix(in srgb, var(--accent) 12%, var(--bg)); stroke: var(--line); }
  .ring { fill: none; stroke: var(--line); stroke-dasharray: 3 4; }
  .sun { fill: #f7d67c; stroke: #b8860b; }
  .lbl { fill: var(--muted); font-size: 10px; text-anchor: middle; }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; }
  .muted { color: var(--muted); }
  .small { font-size: 11px; }
</style>
