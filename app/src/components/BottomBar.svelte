<script>
  import { snapshot, adapterInfo } from '../engine.js';
  let { onshortcuts } = $props();
</script>

<footer>
  <span class="cam muted">drag orbit · wheel zoom · click select · shift/ctrl-click brush</span>
  <button class="keys" onclick={onshortcuts} title="Keyboard shortcuts (?)">? keys</button>
  <span class="render muted" title="The progressive final renderer arrives at M5">
    ▶ Render <span class="soon">M5</span>
  </span>
  <span class="status">
    <span>{$snapshot?.status_line ?? ''}</span>
    <span id="fps">— fps</span>
    <span class="muted adapter" title={$adapterInfo}>{$adapterInfo}</span>
  </span>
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
  .render { flex: none; }
  .soon {
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 0 5px;
    font-size: 10px;
    letter-spacing: 0.06em;
  }
  .status {
    margin-left: auto;
    display: flex;
    gap: 14px;
    align-items: baseline;
    min-width: 0;
  }
  #fps { color: var(--accent); font-variant-numeric: tabular-nums; }
  .adapter {
    max-width: 26ch;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .cam { flex: none; }
  @media (max-width: 1100px) { .cam { display: none; } }
</style>
