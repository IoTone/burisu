<script>
  import {
    snapshot, editTerrain, setSky, applySkyPreset, scenePresets, applyScenePreset,
  } from '../engine.js';

  let { mode } = $props();

  // Whole landscapes, not generator names. "Ridged multifractal" is an
  // implementation detail; the settings that make a canyon a canyon are spread
  // across four panels, and this is the one click that finds them.
  //
  // Fetched after the first snapshot, not at module scope: this component is
  // mounted before `init()` has run, and calling into the engine that early
  // throws inside wasm-bindgen before any of our code sees it.
  let scenes = $state([]);
  $effect(() => {
    if ($snapshot && scenes.length === 0) scenes = scenePresets();
  });
  const MATERIALS = ['verdant', 'desert', 'volcanic', 'arctic'];
  const SKIES = ['clear-day', 'dusk', 'night', 'overcast'];

  let terrain = $derived(
    $snapshot?.scene.objects.find((o) => typeof o.kind === 'object' && 'Terrain' in o.kind)?.kind
      ?.Terrain
  );
  let currentMaterial = $derived(terrain?.material || 'verdant');
</script>

<aside>
  <h3>Presets</h3>
  {#if mode === 'sky'}
    {#each SKIES as p}
      <button
        class="preset {$snapshot?.scene.sky.preset === p ? 'active' : ''}"
        onclick={() => applySkyPreset($snapshot, p)}>
        <span class="swatch sky-{p}"></span>{p}
      </button>
    {/each}
  {:else if mode === 'edit'}
    {#each MATERIALS as m}
      <button
        class="preset {currentMaterial === m ? 'active' : ''}"
        onclick={() => editTerrain($snapshot, (k) => (k.material = m))}>
        <span class="swatch mat-{m}"></span>{m}
      </button>
    {/each}
  {:else}
    {#each scenes as s}
      <button class="preset" title={s.note} onclick={() => applyScenePreset(s.id)}>
        <span class="swatch scene-{s.id}"></span>{s.label}
      </button>
    {/each}
  {/if}

  <h3 class="nano-h">Nano</h3>
  <div class="nano" title="Progressive final-look preview arrives with the M5 renderer">
    <span>final-look preview<br />(M5)</span>
  </div>
</aside>

<style>
  aside {
    background: var(--bg-deep);
    border-right: 1px solid var(--line);
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
    overflow-y: auto;
  }
  h3 {
    margin: 0 0 2px;
    font-size: 11px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
    font-weight: 600;
  }
  .nano-h { margin-top: 14px; }
  .preset {
    display: flex;
    align-items: center;
    gap: 8px;
    text-align: left;
    padding: 6px 8px;
  }
  .swatch {
    width: 26px;
    height: 26px;
    border-radius: 5px;
    border: 1px solid var(--line);
    flex: none;
  }
  .scene-alpine { background: linear-gradient(160deg, #eef1f4 18%, #6f6a62 52%, #3a4632 92%); }
  .scene-foothills { background: linear-gradient(160deg, #9fb37e 20%, #45602f 82%); }
  .scene-canyon { background: linear-gradient(160deg, #e8a76a 12%, #a4472a 52%, #4d2a23 95%); }
  .scene-monument { background: linear-gradient(160deg, #d9b483 18%, #ab6238 62%, #6b4632 95%); }
  .scene-island { background: linear-gradient(160deg, #6f8f52 22%, #2f7f86 62%, #0d2b45 95%); }
  .scene-fjord { background: linear-gradient(160deg, #dfe6ee 15%, #6f8496 50%, #16344c 95%); }
  .scene-ashfields { background: linear-gradient(160deg, #7d7a76 15%, #4a4340 55%, #241f1e 95%); }
  .scene-moonscape { background: linear-gradient(160deg, #7d7d80 12%, #3a3a3e 58%, #101014 95%); }
  .mat-verdant { background: linear-gradient(160deg, #eceff2 10%, #6b6157 45%, #3b5228 90%); }
  .mat-desert { background: linear-gradient(160deg, #c2a36b 15%, #9e6140 60%, #614637 95%); }
  .mat-volcanic { background: linear-gradient(160deg, #6b6b6b 15%, #8c2e14 55%, #292424 95%); }
  .mat-arctic { background: linear-gradient(160deg, #f4f6fa 20%, #b2cbe0 60%, #737b87 95%); }
  .sky-clear-day { background: linear-gradient(#4073b8, #bdd2e4); }
  .sky-dusk { background: linear-gradient(#2e2957, #eb7a40); }
  .sky-night { background: linear-gradient(#03050d, #141a29); }
  .sky-overcast { background: linear-gradient(#858a93, #b8bcc2); }
  .nano {
    aspect-ratio: 1;
    border: 1px dashed var(--line);
    border-radius: 6px;
    display: flex;
    align-items: center;
    justify-content: center;
    text-align: center;
    color: var(--muted);
    font-size: 11px;
    background: var(--bg);
  }
</style>
