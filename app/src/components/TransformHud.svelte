<script>
  // Numeric transform entry (FR-SCN-2), the companion to the drag gizmo.
  // Shown for a movable selection; typed edits are discrete undo steps.
  import { snapshot, setTransform, selectedObject, isTerrain } from '../engine.js';

  let o = $derived.by(() => {
    const s = selectedObject($snapshot);
    return s && !isTerrain(s) ? s : null;
  });

  const ROWS = [
    { label: 'pos', field: 'translation', step: 0.05 },
    { label: 'rot', field: 'rotation', step: 0.05, deg: true },
    { label: 'scale', field: 'scale', step: 0.05 },
  ];

  function commit(field, axis, value) {
    if (!o) return;
    const t = [...o.transform.translation];
    const r = [...o.transform.rotation];
    const s = [...o.transform.scale];
    const target = field === 'translation' ? t : field === 'rotation' ? r : s;
    target[axis] = value;
    setTransform(o.id, t, r, s, false);
  }

  const rad2deg = (v) => (v * 180) / Math.PI;
  const deg2rad = (v) => (v * Math.PI) / 180;
</script>

{#if o}
  <div class="hud" role="group" aria-label="Transform">
    <div class="title">#{o.id} {o.name}</div>
    {#each ROWS as row}
      <div class="row">
        <span class="lbl">{row.label}</span>
        {#each [0, 1, 2] as axis}
          <input
            type="number"
            step={row.step}
            value={row.deg
              ? Math.round(rad2deg(o.transform[row.field][axis]))
              : +o.transform[row.field][axis].toFixed(3)}
            onchange={(e) =>
              commit(row.field, axis, row.deg ? deg2rad(+e.target.value) : +e.target.value)}
          />
        {/each}
      </div>
    {/each}
    <div class="hint">drag axis handles · shift snaps</div>
  </div>
{/if}

<style>
  .hud {
    position: absolute;
    right: 16px;
    bottom: 16px;
    background: color-mix(in srgb, var(--bg-deep) 92%, transparent);
    border: 1px solid var(--line);
    border-radius: 8px;
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 5px;
    z-index: 12;
    width: 210px;
  }
  .title {
    font-size: 12px;
    color: var(--muted);
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .row { display: flex; align-items: center; gap: 5px; }
  .lbl {
    width: 34px;
    font-size: 11px;
    color: var(--muted);
    text-transform: uppercase;
    letter-spacing: 0.06em;
  }
  input {
    width: 46px;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: 4px;
    color: var(--ink);
    font: inherit;
    font-size: 12px;
    padding: 2px 4px;
    font-variant-numeric: tabular-nums;
  }
  input:focus-visible { outline: 1px solid var(--accent); }
  .hint { font-size: 10px; color: var(--muted); margin-top: 2px; }
</style>
