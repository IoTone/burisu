<script>
  import { snapshot, select, dispatch } from '../engine.js';

  function kindLabel(kind) {
    if (typeof kind === 'string') return kind.toLowerCase();
    return Object.keys(kind)[0].replace('Plane', ' plane').toLowerCase();
  }
</script>

<div class="drawer">
  <h3>Objects</h3>
  {#each $snapshot.scene.objects as o (o.id)}
    <div class="row {o.id === $snapshot.selected ? 'sel' : ''}">
      <button class="name" onclick={() => select(o.id)}>
        #{o.id} {o.name} <i>({kindLabel(o.kind)})</i>
        {#if o.locked}🔒{/if}
      </button>
      <span class="ops">
        <button onclick={() => dispatch({ cmd: 'set_hidden', id: o.id, hidden: !o.hidden })}>
          {o.hidden ? 'show' : 'hide'}
        </button>
        <button onclick={() => dispatch({ cmd: 'remove_object', id: o.id })}>✕</button>
      </span>
    </div>
  {/each}
</div>

<style>
  /* In the settings column now, not floating over the picture — so no
     chrome of its own: the section heading above it already says what it is. */
  .drawer {
    max-height: 40vh;
    overflow-y: auto;
    display: flex;
    flex-direction: column;
    gap: 4px;
  }
  h3 { display: none; }
  .row {
    display: flex;
    justify-content: space-between;
    gap: 8px;
    background: var(--panel);
    border-radius: 5px;
    padding: 2px 6px;
    align-items: center;
  }
  .row.sel { outline: 1px solid var(--accent); background: color-mix(in srgb, var(--accent) 18%, var(--panel)); }
  .name {
    background: none;
    border: none;
    padding: 2px 0;
    text-align: left;
    flex: 1;
    min-width: 0;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .name i { color: var(--muted); }
  .ops { display: flex; gap: 3px; }
  .ops button { font-size: 11px; padding: 1px 6px; }
</style>
