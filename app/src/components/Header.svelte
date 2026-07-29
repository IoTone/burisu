<script>
  // The header is document state and document verbs — the things that are
  // true of the whole session rather than of the scene. Nothing that shapes
  // the landscape lives here; that is the settings column's job, and a
  // control in two places is a control you have to look for twice.
  import {
    snapshot, adapterInfo, undo, redo, saveScene, newScene, loadSceneFile,
    importHeightmapFile, exportHeightmap, saveTranscript,
  } from '../engine.js';

  let { onshortcuts } = $props();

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

  <div class="group">
    <button onclick={undo} disabled={!$snapshot?.undo_depth} title="Undo (z)">↶</button>
    <button onclick={redo} disabled={!$snapshot?.can_redo} title="Redo (y)">↷</button>
  </div>

  <div class="group">
    <button onclick={newScene}>new</button>
    <button onclick={saveScene} title="Save a .burysu scene">save</button>
    <label class="filebtn">open<input type="file" accept=".burysu,.json" onchange={onLoadFile} /></label>
    <button onclick={saveTranscript} title="Save this session as a replayable .muse script">
      script
    </button>
  </div>

  <div class="group">
    <button onclick={exportHeightmap} title="Export the heightmap as a 16-bit PNG">hm ↓</button>
    <label class="filebtn" title="Import a heightmap PNG">
      hm ↑<input type="file" accept="image/png" onchange={onImportFile} />
    </label>
  </div>

  <span class="spacer"></span>

  <span class="state" title={$adapterInfo}>{$adapterInfo}</span>
  <button onclick={onshortcuts} title="Keyboard shortcuts (?)">? keys</button>
  <button class="render" disabled title="The progressive final renderer arrives at M5">
    ▶ Render <span class="soon">M5</span>
  </button>
</header>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 12px;
    background: var(--bg-deep);
    border-bottom: 1px solid var(--line);
  }
  .brand { font-weight: 600; letter-spacing: 0.02em; margin-right: 4px; }
  .group { display: flex; gap: 4px; }
  .group + .group { padding-left: 10px; border-left: 1px solid var(--line); }
  .spacer { flex: 1; }
  .state {
    color: var(--muted);
    font-size: 11px;
    max-width: 30ch;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .render { border-color: var(--accent); }
  .soon {
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 0 5px;
    font-size: 10px;
    letter-spacing: 0.06em;
  }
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
