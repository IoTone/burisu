<script>
  // Material Lab (UX §5.3): preset shelf + the four layers with their
  // altitude/slope windows visualized. Per-layer custom editing arrives
  // when layer data moves into the document schema.
  import { snapshot, editTerrain, busy, waitIdle } from '../engine.js';
  import { burysu_material_layers } from '../../pkg/burysu.js';

  const PRESETS = ['verdant', 'desert', 'volcanic', 'arctic'];

  // Diagnostic-only (branch diag/webgpu-flicker-trace): a material click
  // triggers the same unfenced GPU regeneration as a scene preset click
  // (editTerrain -> sync_scene -> regenerate) -- same busy-guard as
  // PresetRail, reusing the shared `busy` store so the two can't race each
  // other either.
  async function pickMaterial(m) {
    busy.set(true);
    try {
      editTerrain($snapshot, (k) => (k.material = m));
      await waitIdle();
    } finally {
      busy.set(false);
    }
  }

  let terrain = $derived(
    $snapshot?.scene.objects.find((o) => typeof o.kind === 'object' && 'Terrain' in o.kind)?.kind
      ?.Terrain
  );
  let current = $derived(terrain?.material || 'verdant');
  let layers = $derived(JSON.parse(burysu_material_layers(current)));

  const css = (c) => `rgb(${c.map((v) => Math.round(v * 255)).join(',')})`;
</script>

{#if !terrain}
  <p class="muted">No terrain in the scene.</p>
{:else}
  <section>
    <h3>Preset</h3>
    <div class="chips">
      {#each PRESETS as m}
        <button class={current === m ? 'active' : ''} disabled={$busy}
          onclick={() => pickMaterial(m)}>{m}</button>
      {/each}
    </div>
  </section>

  <section>
    <h3>Layers</h3>
    <p class="muted small">Blended by altitude and slope windows (bars show each layer's active range).</p>
    {#each layers as l, i}
      <div class="layer">
        <span class="swatch" style="background:{css(l.color)}"></span>
        <div class="bars">
          <div class="bar" title="altitude {Math.round(l.alt[0] * 100)}–{Math.round(l.alt[1] * 100)}%">
            <span class="lbl">alt</span>
            <div class="track"><div class="fill" style="left:{l.alt[0] * 100}%; width:{(l.alt[1] - l.alt[0]) * 100}%"></div></div>
          </div>
          <div class="bar" title="slope {Math.round(l.slope[0] * 100)}–{Math.round(l.slope[1] * 100)}%">
            <span class="lbl">slope</span>
            <div class="track"><div class="fill" style="left:{l.slope[0] * 100}%; width:{(l.slope[1] - l.slope[0]) * 100}%"></div></div>
          </div>
        </div>
      </div>
    {/each}
    <p class="muted small">Custom layer colors and curves are on the roadmap once layers live in the document.</p>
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
  .chips { display: flex; flex-wrap: wrap; gap: 6px; }
  .layer {
    display: flex;
    gap: 10px;
    align-items: center;
    background: var(--panel);
    border-radius: 6px;
    padding: 8px;
    margin-bottom: 6px;
  }
  .swatch {
    width: 34px;
    height: 34px;
    border-radius: 6px;
    border: 1px solid var(--line);
    flex: none;
  }
  .bars { flex: 1; display: flex; flex-direction: column; gap: 4px; }
  .bar { display: flex; align-items: center; gap: 6px; }
  .lbl { color: var(--muted); font-size: 10px; width: 32px; text-align: right; }
  .track {
    position: relative;
    flex: 1;
    height: 8px;
    background: var(--bg);
    border-radius: 4px;
    overflow: hidden;
  }
  .fill {
    position: absolute;
    top: 0;
    bottom: 0;
    background: var(--accent);
    opacity: 0.75;
    border-radius: 4px;
  }
  .muted { color: var(--muted); }
  .small { font-size: 11px; }
</style>
