<script>
  import { onMount } from 'svelte';
  import { boot, bootError, snapshot } from './engine.js';
  import { startPersistence } from './persistence.js';
  import Header from './components/Header.svelte';
  import SettingsPanel from './components/SettingsPanel.svelte';
  import BottomBar from './components/BottomBar.svelte';
  import Toasts from './components/Toasts.svelte';
  import RecoveryBanner from './components/RecoveryBanner.svelte';
  import ShortcutOverlay from './components/ShortcutOverlay.svelte';
  import Gizmo from './components/Gizmo.svelte';
  import TransformHud from './components/TransformHud.svelte';
  import MusePrompt from './components/MusePrompt.svelte';
  import Console from './components/Console.svelte';
  import BrushCursor from './components/BrushCursor.svelte';

  // Three columns: the assistant, the picture, the controls. Header is
  // document state and file operations; the footer is scene information and
  // nothing you can press.
  let shortcutsOpen = $state(false);
  let consoleOpen = $state(false);
  // Element refs. `$state` matters for `canvasEl` in particular, because it is
  // the only one *read* by a child: BrushCursor takes the canvas as a prop and
  // attaches its pointer listeners to it. A plain `let` is assigned by
  // `bind:this` but is not reactive, so the child mounted with `undefined` and
  // never heard about the element — the brush ring simply never appeared.
  let museEl = $state(null);
  let consoleEl = $state(null);
  let canvasEl = $state(null);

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
    <Header onshortcuts={() => (shortcutsOpen = true)} />
    <div class="main">
      <div class="viewport-wrap">
        <canvas id="viewport" width="1280" height="720" bind:this={canvasEl}></canvas>
        {#if $snapshot}
          <Gizmo />
          <TransformHud />
          <BrushCursor canvas={canvasEl} />
          <!-- Over the viewport, not beside it. The console takes the same
               space, so only one of the two is ever up. -->
          {#if !consoleOpen}<MusePrompt bind:this={museEl} />{/if}
        {/if}
        {#if consoleOpen && $snapshot}
          <Console bind:this={consoleEl} onclose={() => (consoleOpen = false)} />
        {/if}
      </div>
      {#if $snapshot}<SettingsPanel />{/if}
    </div>
    <BottomBar />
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
  /* Three columns. The side panels are fixed-width and the viewport takes
     the rest, because the canvas has a fixed backing store that CSS
     letterboxes — nothing here reconfigures a swapchain, so a narrower
     viewport costs one layout and no GPU work at all. */
  /* Two columns: the landscape, and the settings that shape it. The prompt
     bar floats over the first rather than owning a third. */
  .main {
    display: grid;
    grid-template-columns: minmax(0, 1fr) 340px;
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
    /* Narrow: the picture keeps the room and the assistant folds away.
       The settings are what you came for; the console (`) still reaches
       everything the assistant does. */
    .main { grid-template-columns: minmax(0, 1fr) 320px; }
  }
</style>
