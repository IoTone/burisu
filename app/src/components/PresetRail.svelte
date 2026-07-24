<script>
  import { snapshot, editTerrain, setSky } from '../engine.js';

  let { mode } = $props();

  const TERRAIN_STYLES = [
    ['ridged', 'Ridged peaks'],
    ['fbm', 'Rolling hills'],
    ['billow', 'Billow mounds'],
    ['diamond_square', 'Midpoint relief'],
  ];
  const MATERIALS = ['verdant', 'desert', 'volcanic', 'arctic'];
  const SKIES = ['clear-day', 'dusk', 'night', 'overcast'];

  let terrain = $derived(
    $snapshot?.scene.objects.find((o) => typeof o.kind === 'object' && 'Terrain' in o.kind)?.kind
      ?.Terrain
  );
  let currentStyle = $derived(terrain?.source?.Procedural?.kind ?? null);
  let currentMaterial = $derived(terrain?.material || 'verdant');
</script>

<aside>
  <h3>Presets</h3>
  {#if mode === 'sky'}
    {#each SKIES as p}
      <button
        class="preset {$snapshot?.scene.sky.preset === p ? 'active' : ''}"
        onclick={() => setSky($snapshot, (s) => (s.preset = p))}>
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
    {#each TERRAIN_STYLES as [id, label]}
      <button
        class="preset {currentStyle === id ? 'active' : ''}"
        onclick={() =>
          editTerrain($snapshot, (k) => {
            const p = k.source?.Procedural ?? {
              kind: id, seed: 0, octaves: 8, frequency: 2, lacunarity: 2, gain: 0.5,
            };
            p.kind = id;
            k.source = { Procedural: p };
          })}>
        <span class="swatch terr-{id}"></span>{label}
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
  .terr-ridged { background: linear-gradient(160deg, #eef1f4 15%, #6f6a62 50%, #3a4632 90%); }
  .terr-fbm { background: linear-gradient(160deg, #9fb37e 20%, #55693f 80%); }
  .terr-billow { background: linear-gradient(160deg, #c9c2b4 25%, #7c7466 80%); }
  .terr-diamond_square { background: linear-gradient(160deg, #b8b2a6 10%, #5d6652 60%, #47523c 95%); }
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
