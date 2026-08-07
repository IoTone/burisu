<script>
  // Whole landscapes, not generator names. "Ridged multifractal" is an
  // implementation detail; the settings that make a canyon a canyon are spread
  // across four sections, and this is the one click that finds them.
  //
  // Scene presets only. The material and sky palettes used to share this rail,
  // switched by the old mode bar — each now sits in the section it belongs to,
  // beside the controls it interacts with.
  //
  // Fetched after the first snapshot, not at module scope: this component is
  // mounted before `init()` has run, and calling into the engine that early
  // throws inside wasm-bindgen before any of our code sees it.
  import { snapshot, scenePresets, applyScenePreset, busy } from '../engine.js';

  let scenes = $state([]);
  $effect(() => {
    if ($snapshot && scenes.length === 0) scenes = scenePresets();
  });
</script>

<div class="rail">
  {#each scenes as s}
    <button class="preset" title={s.note} disabled={$busy} onclick={() => applyScenePreset(s.id)}>
      <span class="swatch scene-{s.id}"></span>{s.label}
    </button>
  {/each}
</div>

<style>
  .rail {
    display: grid;
    grid-template-columns: 1fr 1fr;
    gap: 6px;
    margin-bottom: 12px;
  }
  .preset {
    display: flex;
    align-items: center;
    gap: 8px;
    text-align: left;
    padding: 5px 7px;
    font-size: 12px;
  }
  .swatch {
    width: 22px;
    height: 22px;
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
</style>
