<script>
  import {
    snapshot,
    addObject,
    dispatch,
    editTerrain,
    setSky,
    applySkyPreset,
    flyby,
    undo,
    redo,
    saveScene,
    newScene,
    loadSceneFile,
    importHeightmapFile,
    exportHeightmap,
  } from '../engine.js';

  let { mode = $bindable(), ontoggledrawer, onopenlab } = $props();
  const LAB_FOR_MODE = { create: 'terrain', edit: 'material', sky: 'sky' };

  const MODES = [
    ['create', 'Create'],
    ['edit', 'Edit'],
    ['sky', 'Sky & Fog'],
  ];
  // Object pebbles (UX §4-A): kind payloads in command wire format.
  const PEBBLES = [
    ['water', { WaterPlane: { level: 0.35 } }, 0],
    ['ground', 'GroundPlane', 0],
    ['sphere', 'Sphere', 0.9],
    ['cube', 'Cube', 0.8],
    ['cylinder', 'Cylinder', 0.85],
    ['cone', 'Cone', 0.85],
    ['torus', 'Torus', 0.9],
    ['light', { PointLight: { color: [1, 0.9, 0.4], intensity: 1 } }, 1.2],
  ];

  function proceduralOf(k) {
    return (
      k.source?.Procedural ?? {
        kind: 'ridged', seed: 0, octaves: 8, frequency: 2, lacunarity: 2, gain: 0.5,
      }
    );
  }

  let selected = $derived(
    $snapshot?.selected != null
      ? $snapshot.scene.objects.find((o) => o.id === $snapshot.selected)
      : null
  );

  function onLoadFile(e) {
    const f = e.target.files?.[0];
    if (f) loadSceneFile(f);
    e.target.value = '';
  }
  function onImportFile(e) {
    const f = e.target.files?.[0];
    if (f) importHeightmapFile(f);
    e.target.value = '';
  }
</script>

<header>
  <span class="brand">◉ burysu</span>
  <nav class="modes" aria-label="Mode">
    {#each MODES as [id, label]}
      <button class={mode === id ? 'active' : ''} onclick={() => (mode = id)}>{label}</button>
    {/each}
  </nav>

  <div class="palette">
    {#if mode === 'create'}
      {#each PEBBLES as [name, kind, y]}
        <button title="Add {name}" onclick={() => addObject(name, kind, y)}>+ {name}</button>
      {/each}
    {:else if mode === 'edit'}
      <button
        disabled={!selected}
        onclick={() => dispatch({ cmd: 'duplicate_object', id: selected.id })}>duplicate</button>
      <button
        disabled={!selected}
        onclick={() =>
          dispatch({ cmd: 'set_hidden', id: selected.id, hidden: !selected.hidden })}>
        {selected?.hidden ? 'show' : 'hide'}
      </button>
      <button
        disabled={!selected}
        onclick={() =>
          dispatch({ cmd: 'set_locked', id: selected.id, locked: !selected.locked })}>
        {selected?.locked ? 'unlock' : 'lock'}
      </button>
      <button
        class="danger"
        disabled={!selected}
        onclick={() => dispatch({ cmd: 'remove_object', id: selected.id })}>delete</button>
      <span class="sep"></span>
      <button onclick={() => editTerrain($snapshot, (k) => {
        k.source = { Procedural: { ...proceduralOf(k), seed: (proceduralOf(k).seed + 1) >>> 0 } };
      })}>reseed</button>
      <button onclick={() => editTerrain($snapshot, (k) => (k.size = k.size === 256 ? 512 : 256))}>
        256²/512²
      </button>
    {:else}
      {#each ['clear-day', 'dusk', 'night', 'overcast'] as p}
        <button
          class={$snapshot?.scene.sky.preset === p ? 'active' : ''}
          onclick={() => applySkyPreset($snapshot, p)}>{p}</button>
      {/each}
      <span class="sep"></span>
      <button onclick={() => setSky($snapshot, (s) => (s.sun_azimuth = (s.sun_azimuth + 345) % 360))}>⟲ sun</button>
      <button onclick={() => setSky($snapshot, (s) => (s.sun_azimuth = (s.sun_azimuth + 15) % 360))}>sun ⟳</button>
      <button onclick={() => setSky($snapshot, (s) => (s.sun_elevation = Math.max(2, s.sun_elevation - 10)))}>sun ↓</button>
      <button onclick={() => setSky($snapshot, (s) => (s.sun_elevation = Math.min(88, s.sun_elevation + 10)))}>sun ↑</button>
    {/if}
  </div>

  <div class="palette fly">
    <span class="sep"></span>
    {#each [['orbit', '⟳ orbit'], ['flyover', '✈ over'], ['through_valley', '⇢ valley']] as [id, label]}
      <button title="Fly the camera — {id.replace('_', ' ')}" onclick={() => flyby(id)}>
        {label}
      </button>
    {/each}
  </div>

  <button class="lab-btn" onclick={() => onopenlab(LAB_FOR_MODE[mode])}>
    ⚗ {LAB_FOR_MODE[mode]} lab
  </button>

  <div class="doc">
    <button onclick={undo} title="Undo (z)">↶</button>
    <button onclick={redo} title="Redo (y)">↷</button>
    <button onclick={ontoggledrawer} title="Objects">☰</button>
    <button onclick={newScene}>new</button>
    <button onclick={saveScene}>save</button>
    <label class="filebtn">open<input type="file" accept=".burysu,.json" onchange={onLoadFile} /></label>
    <button onclick={exportHeightmap} title="Export heightmap PNG">hm ↓</button>
    <label class="filebtn" title="Import heightmap PNG">hm ↑<input type="file" accept="image/png" onchange={onImportFile} /></label>
  </div>
</header>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 12px;
    padding: 6px 12px;
    background: var(--bg-deep);
    border-bottom: 1px solid var(--line);
    flex-wrap: wrap;
  }
  .brand { font-weight: 600; letter-spacing: 0.02em; }
  .modes { display: flex; gap: 4px; }
  .palette {
    display: flex;
    gap: 4px;
    flex: 1;
    flex-wrap: wrap;
    align-items: center;
  }
  .doc { display: flex; gap: 4px; align-items: center; }
  .sep {
    width: 1px;
    height: 18px;
    background: var(--line);
    margin: 0 4px;
  }
  .danger { border-color: var(--danger); }
  .lab-btn { border-color: var(--accent); }
  .filebtn {
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 10px;
    cursor: pointer;
  }
  .filebtn:hover { background: var(--panel-2); }
  .filebtn input { display: none; }
  button:disabled { opacity: 0.4; cursor: default; }
</style>
