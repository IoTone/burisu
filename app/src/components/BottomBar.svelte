<script>
  // Information only. Nothing in this bar is pressable — the verbs moved to
  // the header and the settings column, and a status line you can click is a
  // status line you have to read twice to know whether you can.
  import { snapshot } from '../engine.js';

  let scene = $derived($snapshot?.scene);
  let objects = $derived(scene?.objects ?? []);
  let selected = $derived(
    $snapshot?.selected != null ? objects.find((o) => o.id === $snapshot.selected) : null
  );
</script>

<footer>
  <!-- `status_line` is the engine's own summary — object count, generator,
       seed, resolution, undo depth. Restating any of it here would be two
       places to read the same fact and two places for it to go stale. -->
  <span>{$snapshot?.status_line ?? ''}</span>
  {#if scene?.sky?.preset}<span class="muted">{scene.sky.preset}</span>{/if}
  {#if selected}<span class="sel">▸ {selected.name}</span>{/if}
  <span class="status"><span id="fps">— fps</span></span>
</footer>

<style>
  footer {
    display: flex;
    align-items: center;
    gap: 20px;
    padding: 5px 12px;
    background: var(--bg-deep);
    border-top: 1px solid var(--line);
    font-size: 12px;
  }
  .muted { color: var(--muted); }
  .status {
    margin-left: auto;
    display: flex;
    gap: 14px;
    align-items: baseline;
    min-width: 0;
  }
  #fps { color: var(--accent); font-variant-numeric: tabular-nums; }
  .sel { color: var(--accent); }
</style>
