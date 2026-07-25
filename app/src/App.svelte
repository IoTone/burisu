<script>
  import { onMount } from 'svelte';
  import { boot, bootError, snapshot } from './engine.js';
  import { startPersistence } from './persistence.js';
  import TopBar from './components/TopBar.svelte';
  import PresetRail from './components/PresetRail.svelte';
  import BottomBar from './components/BottomBar.svelte';
  import ObjectsDrawer from './components/ObjectsDrawer.svelte';
  import Toasts from './components/Toasts.svelte';
  import RecoveryBanner from './components/RecoveryBanner.svelte';
  import ShortcutOverlay from './components/ShortcutOverlay.svelte';
  import Lab from './components/Lab.svelte';
  import TerrainLab from './components/TerrainLab.svelte';
  import SkyLab from './components/SkyLab.svelte';
  import MaterialLab from './components/MaterialLab.svelte';
  import Gizmo from './components/Gizmo.svelte';
  import TransformHud from './components/TransformHud.svelte';
  import MusePrompt from './components/MusePrompt.svelte';
  import Console from './components/Console.svelte';

  // Bryce-style mode palette: create | edit | sky (UX §4-A).
  let mode = $state('create');
  let drawerOpen = $state(false);
  let shortcutsOpen = $state(false);
  let consoleOpen = $state(false);
  /// null | 'terrain' | 'sky' | 'material'
  let lab = $state(null);
  const LAB_TITLES = { terrain: 'Terrain Lab', sky: 'Sky Lab', material: 'Material Lab' };
  let museEl;
  let consoleEl;

  function typingInField() {
    const t = document.activeElement?.tagName;
    return t === 'INPUT' || t === 'TEXTAREA' || document.activeElement?.isContentEditable;
  }

  onMount(async () => {
    await boot('viewport');
    await startPersistence();
    document.addEventListener('keydown', (e) => {
      if (typingInField()) return;
      if (e.key === '?') shortcutsOpen = !shortcutsOpen;
      if (e.key === 'Escape') shortcutsOpen = false;
      if (e.key === '/') {
        e.preventDefault();
        museEl?.focus();
      }
      // Backtick toggles the REPL console (the control-surface seam).
      if (e.key === '`') {
        e.preventDefault();
        consoleOpen = !consoleOpen;
        if (consoleOpen) requestAnimationFrame(() => consoleEl?.focus());
      }
    });
  });
</script>

{#if $bootError}
  <div class="capability">
    <h1>◉ burysu</h1>
    <p>{$bootError}</p>
    <p class="hint">
      burysu needs WebGPU. On a Raspberry Pi 5, launch an upstream Chromium with
      <code>--use-angle=gles --enable-unsafe-webgpu --use-webgpu-adapter=opengles
      --enable-features=WebGPUCompatibilityMode</code> and open
      <code>?compat=1&amp;present=readback</code>.
    </p>
  </div>
{:else}
  <div class="workspace">
    <TopBar bind:mode ontoggledrawer={() => (drawerOpen = !drawerOpen)} onopenlab={(which) => (lab = which)} />
    <div class="main">
      <PresetRail {mode} />
      <div class="viewport-wrap">
        <canvas id="viewport" width="1280" height="720"></canvas>
        {#if $snapshot && !lab}
          <Gizmo />
          <TransformHud />
          {#if !consoleOpen}<MusePrompt bind:this={museEl} />{/if}
        {/if}
        {#if consoleOpen && $snapshot}
          <Console bind:this={consoleEl} onclose={() => (consoleOpen = false)} />
        {/if}
        {#if drawerOpen && $snapshot}
          <ObjectsDrawer />
        {/if}
        {#if lab && $snapshot}
          <Lab title={LAB_TITLES[lab]} onclose={() => (lab = null)}>
            {#snippet children()}
              {#if lab === 'terrain'}<TerrainLab />{:else if lab === 'sky'}<SkyLab />{:else}<MaterialLab />{/if}
            {/snippet}
          </Lab>
        {/if}
      </div>
    </div>
    <BottomBar onshortcuts={() => (shortcutsOpen = true)} />
  </div>
  <RecoveryBanner />
  <ShortcutOverlay bind:open={shortcutsOpen} />
  <Toasts />
{/if}

<style>
  :global(:root) {
    --bg: #2e3440;
    --bg-deep: #262b36;
    --panel: #333b4d;
    --panel-2: #3b4252;
    --ink: #e5e9f0;
    --muted: #9aa5b8;
    --accent: #88c0d0;
    --accent-ink: #16323a;
    --line: #202531;
    --danger: #bf616a;
    color-scheme: dark;
  }
  :global(body) {
    margin: 0;
    background: linear-gradient(var(--bg), var(--panel-2));
    color: var(--ink);
    font: 13px/1.5 system-ui, sans-serif;
    height: 100vh;
    overflow: hidden;
  }
  :global(button) {
    font: inherit;
    color: var(--ink);
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 6px;
    padding: 4px 10px;
    cursor: pointer;
  }
  :global(button:hover) { background: var(--panel-2); }
  :global(button.active) {
    background: var(--accent);
    color: var(--accent-ink);
    border-color: var(--accent);
  }
  :global(button:focus-visible) { outline: 2px solid var(--accent); outline-offset: 1px; }

  .workspace {
    display: grid;
    grid-template-rows: auto 1fr auto;
    height: 100vh;
  }
  .main {
    display: grid;
    grid-template-columns: 180px 1fr;
    min-height: 0;
  }
  .viewport-wrap {
    position: relative;
    display: flex;
    align-items: center;
    justify-content: center;
    min-width: 0;
    padding: 10px;
  }
  canvas {
    max-width: 100%;
    max-height: 100%;
    border: 1px solid var(--line);
    border-radius: 6px;
  }
  .capability {
    max-width: 60ch;
    margin: 18vh auto;
    padding: 0 20px;
  }
  .capability code {
    background: var(--bg-deep);
    padding: 1px 5px;
    border-radius: 4px;
    font-size: 0.9em;
  }
  .hint { color: var(--muted); }
  @media (max-width: 900px) {
    .main { grid-template-columns: 1fr; }
  }
</style>
