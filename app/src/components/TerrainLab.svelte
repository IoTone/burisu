<script>
  // Terrain Lab (UX §5.1): generator stack + filters. The main viewport is
  // the live preview; sliders dispatch debounced set_kind commands.
  import { snapshot, editTerrain, exportHeightmap, importHeightmapFile } from '../engine.js';
  import { burysu_erode } from '../../pkg/burysu.js';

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

  let timer;
  function edit(mutate) {
    clearTimeout(timer);
    timer = setTimeout(() => {
      editTerrain($snapshot, (k) => {
        const params = k.source?.Procedural ?? { ...p };
        mutate(params, k);
        k.source = { Procedural: params };
      });
    }, 150);
  }
  function editMeta(mutate) {
    // size / height_scale changes that must keep an imported source intact.
    clearTimeout(timer);
    timer = setTimeout(() => editTerrain($snapshot, mutate), 150);
  }

  function dice() {
    edit((params) => (params.seed = (Math.random() * 0xffffffff) >>> 0));
  }
  function onImportFile(e) {
    const f = e.target.files?.[0];
    if (f) importHeightmapFile(f);
    e.target.value = '';
  }
</script>

{#if !terrain}
  <p class="muted">No terrain in the scene — add one from Create.</p>
{:else}
  <section>
    <h3>Generator</h3>
    {#if imported}
      <p class="muted small">Heightmap is imported/edited; picking a style below regenerates procedurally.</p>
    {/if}
    <div class="chips">
      {#each STYLES as [id, label]}
        <button class={p.kind === id ? 'active' : ''} onclick={() => edit((q) => (q.kind = id))}>{label}</button>
      {/each}
      <button onclick={dice} title="New random seed">🎲 seed {p.seed}</button>
    </div>

    <label>octaves <b>{p.octaves}</b>
      <input type="range" min="1" max="10" step="1" value={p.octaves}
        oninput={(e) => edit((q) => (q.octaves = +e.target.value))} />
    </label>
    <label>frequency <b>{p.frequency.toFixed(1)}</b>
      <input type="range" min="0.5" max="8" step="0.1" value={p.frequency}
        oninput={(e) => edit((q) => (q.frequency = +e.target.value))} />
    </label>
    <label>lacunarity <b>{p.lacunarity.toFixed(2)}</b>
      <input type="range" min="1.5" max="3" step="0.05" value={p.lacunarity}
        oninput={(e) => edit((q) => (q.lacunarity = +e.target.value))} />
    </label>
    <label>gain <b>{p.gain.toFixed(2)}</b>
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
        <button class={terrain.size === sz ? 'active' : ''}
          onclick={() => editMeta((k) => (k.size = sz))}>{sz}²</button>
      {/each}
    </div>
  </section>

  <section>
    <h3>Filters</h3>
    <div class="chips">
      <button onclick={() => burysu_erode('thermal')}>thermal erode</button>
      <button onclick={() => burysu_erode('hydraulic')}>hydraulic erode</button>
    </div>
    <p class="muted small">Brush directly in the viewport: shift+click raises, ctrl+click carves.</p>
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
  label { display: block; margin-bottom: 10px; color: var(--muted); font-size: 12px; }
  label b { color: var(--ink); font-variant-numeric: tabular-nums; }
  input[type='range'] { width: 100%; accent-color: var(--accent); }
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
</style>
