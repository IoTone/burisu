<script>
  // Screen-space translate gizmo (FR-SCN-2). Reprojects every frame — the
  // camera lives in the engine and moves without snapshot changes — so this
  // component runs its own rAF while a movable object is selected. Handles
  // are drawn over the canvas; empty space stays pointer-transparent so
  // orbit/pick still reach the viewport.
  import { onMount } from 'svelte';
  import { snapshot, project, setTransform, selectedObject, isTerrain } from '../engine.js';

  // World-space axis length of each handle.
  const L = 0.4;
  const AXES = [
    { key: 'x', unit: [1, 0, 0], color: '#e06c75' },
    { key: 'y', unit: [0, 1, 0], color: '#98c379' },
    { key: 'z', unit: [0, 0, 1], color: '#61afef' },
  ];

  let svgEl;
  let handles = $state([]); // { key, color, ox, oy, tx, ty }
  let origin = $state(null); // { x, y } in svg pixels, or null when hidden

  let target = $derived.by(() => {
    const o = selectedObject($snapshot);
    return o && !isTerrain(o) ? o : null;
  });

  let drag = null; // { id, axisUnit, startPtr, startT, r, s, dirx, diry, worldPerPx, moved }

  function canvasAspect() {
    const c = document.getElementById('viewport');
    return c ? c.width / c.height : 16 / 9;
  }

  // NDC (y up) -> svg-local pixels, aligned to the canvas's displayed rect.
  function ndcToSvg(ndc, canvasRect, svgRect) {
    return {
      x: canvasRect.left + (ndc[0] * 0.5 + 0.5) * canvasRect.width - svgRect.left,
      y: canvasRect.top + (1 - (ndc[1] * 0.5 + 0.5)) * canvasRect.height - svgRect.top,
    };
  }

  function reproject() {
    const t = target;
    const canvas = document.getElementById('viewport');
    if (!t || !canvas || !svgEl) {
      origin = null;
      handles = [];
      return;
    }
    const aspect = canvasAspect();
    const cr = canvas.getBoundingClientRect();
    const sr = svgEl.getBoundingClientRect();
    const o = t.transform.translation;
    const oNdc = project(o[0], o[1], o[2], aspect);
    if (oNdc[2] === 1) {
      origin = null;
      handles = [];
      return;
    }
    const op = ndcToSvg(oNdc, cr, sr);
    origin = op;
    handles = AXES.map((a) => {
      const tip = project(o[0] + a.unit[0] * L, o[1] + a.unit[1] * L, o[2] + a.unit[2] * L, aspect);
      const tp = tip[2] === 1 ? op : ndcToSvg(tip, cr, sr);
      return { key: a.key, color: a.color, unit: a.unit, ox: op.x, oy: op.y, tx: tp.x, ty: tp.y };
    });
  }

  function grab(e, h) {
    e.stopPropagation();
    e.currentTarget.setPointerCapture(e.pointerId);
    const dx = h.tx - h.ox;
    const dy = h.ty - h.oy;
    const len = Math.hypot(dx, dy) || 1;
    drag = {
      id: target.id,
      axisUnit: h.unit,
      startPtr: { x: e.clientX, y: e.clientY },
      startT: [...target.transform.translation],
      r: [...target.transform.rotation],
      s: [...target.transform.scale],
      dirx: dx / len,
      diry: dy / len,
      worldPerPx: L / len,
      moved: false,
    };
  }

  function move(e) {
    if (!drag) return;
    const px = e.clientX - drag.startPtr.x;
    const py = e.clientY - drag.startPtr.y;
    const along = px * drag.dirx + py * drag.diry;
    let world = along * drag.worldPerPx;
    if (e.shiftKey) world = Math.round(world / 0.05) * 0.05; // grid snap
    const t = [
      drag.startT[0] + drag.axisUnit[0] * world,
      drag.startT[1] + drag.axisUnit[1] * world,
      drag.startT[2] + drag.axisUnit[2] * world,
    ];
    setTransform(drag.id, t, drag.r, drag.s, drag.moved);
    drag.moved = true;
  }

  function drop(e) {
    if (!drag) return;
    e.currentTarget.releasePointerCapture?.(e.pointerId);
    drag = null;
  }

  onMount(() => {
    let raf;
    const tick = () => {
      reproject();
      raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  });
</script>

<!-- Drag handles, and only that: the same three numbers are typeable in the
     transform HUD, which is what a keyboard reaches. An overlay of pointer
     targets has no ARIA role that could be operated without a pointer, so it
     is hidden from assistive technology rather than mislabelled as a control. -->
<svg bind:this={svgEl} class="gizmo" aria-hidden="true">
  {#if origin}
    {#each handles as h (h.key)}
      <line x1={h.ox} y1={h.oy} x2={h.tx} y2={h.ty} stroke={h.color} stroke-width="2.5" />
      <line
        class="hit" role="presentation"
        x1={h.ox} y1={h.oy} x2={h.tx} y2={h.ty}
        onpointerdown={(e) => grab(e, h)}
        onpointermove={move}
        onpointerup={drop}
      />
      <circle cx={h.tx} cy={h.ty} r="5" fill={h.color} class="knob" role="presentation"
        onpointerdown={(e) => grab(e, h)} onpointermove={move} onpointerup={drop} />
    {/each}
    <circle cx={origin.x} cy={origin.y} r="3.5" fill="var(--ink)" stroke="#fff" stroke-width="1" />
  {/if}
</svg>

<style>
  .gizmo {
    position: absolute;
    inset: 0;
    width: 100%;
    height: 100%;
    pointer-events: none; /* empty space falls through to the canvas */
    overflow: visible;
  }
  .hit {
    stroke: transparent;
    stroke-width: 14;
    pointer-events: stroke;
    cursor: grab;
  }
  .knob {
    pointer-events: all;
    cursor: grab;
  }
</style>
