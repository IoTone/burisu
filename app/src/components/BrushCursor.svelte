<script>
  // The brush ring, over the canvas.
  //
  // A size slider with no visible size is not a size control — you would be
  // reading a number and guessing. So the ring is drawn where the ray meets the
  // ground, at the reach the brush actually has there, which means the engine
  // computes it: the ray, the terrain it hits and the projection all live on
  // that side, and a radius the shell guessed from the slider would be right
  // only when looking straight down.
  //
  // It disappears when the ray misses the ground, which is also the truth: there
  // is nowhere to paint.
  import { onMount } from 'svelte';
  import { snapshot } from '../engine.js';
  import { burysu_brush_cursor } from '../../pkg/burysu.js';

  let { canvas } = $props();
  let ring = $state(null);

  let armed = $derived($snapshot?.paint?.armed ?? false);
  let subtracting = $derived(($snapshot?.paint?.flow ?? 0) < 0);

  onMount(() => {
    // Read on move, not on a frame timer: the ring only has to be right where
    // the pointer is, and asking sixty times a second when nothing has moved
    // would be a wasm call per frame for no new information.
    const move = (e) => {
      if (!armed || !canvas) {
        ring = null;
        return;
      }
      const rect = canvas.getBoundingClientRect();
      const nx = ((e.clientX - rect.left) / rect.width) * 2 - 1;
      const ny = 1 - ((e.clientY - rect.top) / rect.height) * 2;
      const c = JSON.parse(
        burysu_brush_cursor(nx, ny, canvas.width / canvas.height) || 'null'
      );
      // NDC → the canvas box as laid out. The canvas is letterboxed by CSS, so
      // the rect is what to measure against, not the backing store.
      ring = c && {
        left: rect.left - (canvas.parentElement?.getBoundingClientRect().left ?? 0)
          + ((c.x + 1) / 2) * rect.width,
        top: rect.top - (canvas.parentElement?.getBoundingClientRect().top ?? 0)
          + ((1 - c.y) / 2) * rect.height,
        // The engine returns the radius with the aspect already taken out, so
        // one number covers both axes; it is in half-heights, hence the halving.
        size: Math.max(4, c.r * rect.height),
      };
    };
    window.addEventListener('pointermove', move);
    return () => window.removeEventListener('pointermove', move);
  });

  // The canvas arrives after this component mounts — `bind:this` in the parent
  // runs later — so binding to it in `onMount` bound to nothing. An effect
  // re-runs when the element appears, and tears down if it is ever replaced.
  $effect(() => {
    if (!canvas) return;
    const leave = () => (ring = null);
    canvas.addEventListener('pointerleave', leave);
    return () => canvas.removeEventListener('pointerleave', leave);
  });
</script>

{#if armed && ring}
  <div
    class="ring"
    class:minus={subtracting}
    style="left:{ring.left}px; top:{ring.top}px; width:{ring.size * 2}px; height:{ring.size * 2}px">
  </div>
{/if}

<style>
  .ring {
    position: absolute;
    transform: translate(-50%, -50%);
    border: 1.5px solid var(--accent);
    border-radius: 50%;
    pointer-events: none;
    /* A faint fill as well as the rim: on a busy hillside a hairline circle
       reads as part of the terrain, and the brush has to be findable at a
       glance rather than looked for. */
    background: color-mix(in srgb, var(--accent) 12%, transparent);
    box-shadow: 0 0 0 1px rgba(0, 0, 0, 0.5);
  }
  /* Subtracting is the destructive half, so it says so in the one place you are
     already looking. */
  .minus {
    border-color: var(--danger);
    background: color-mix(in srgb, var(--danger) 12%, transparent);
  }
</style>
