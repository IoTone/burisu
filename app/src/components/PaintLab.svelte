<script>
  // The brush.
  //
  // Five targets, three numbers, one polarity. That is the whole panel, and it
  // is the whole brush: size, edge and amount are all a radial brush has, and
  // the target list is closed because the engine defines it.
  //
  // The ± toggle is the piece worth explaining. The document stores one signed
  // number, because a signed number is what the mask multiplies by — but a
  // slider that ran from −1 to 1 would put the useless value in the middle,
  // give the same magnitude two positions, and make "a bit stronger" mean two
  // different drag directions depending on which half you were in. So the panel
  // shows a magnitude and which way it points, and joins them on the way down.
  //
  // Nothing here repeats the section heading, and nothing labels a control with
  // a word already on the control.
  import { snapshot, setBrush, clearPaint, brushLimits } from '../engine.js';

  const LIMITS = brushLimits();

  // What each target actually does, in the fewest words that distinguish it
  // from its neighbours. These are titles, not captions: the button says the
  // word, and hovering says why you would press it.
  const WHY = {
    ground: 'Raise or carve the land itself',
    smooth: 'Soften what is already there',
    lowland: "Apply the lowland band's erosion here",
    montane: "Apply the montane band's erosion here",
    alpine: "Apply the alpine band's erosion here",
  };

  // What ± means, per target. Not the same verb twice: raising ground and
  // claiming it for a band are different acts, and a panel that called both
  // "add" would be naming the arithmetic rather than the result.
  const VERB = {
    ground: ['raise', 'carve'],
    smooth: ['soften', 'soften'],
    lowland: ['apply here', 'keep out'],
    montane: ['apply here', 'keep out'],
    alpine: ['apply here', 'keep out'],
  };

  let paint = $derived($snapshot?.paint);
  let target = $derived(paint?.target ?? 'ground');
  let signed = $derived(
    LIMITS.targets.find((t) => t.word === target)?.signed ?? true
  );
  // The magnitude and the direction, split out of the one number below.
  let strength = $derived(Math.abs(paint?.flow ?? 0.7));
  let subtracting = $derived((paint?.flow ?? 0.7) < 0);
  let counts = $derived(
    Object.fromEntries((paint?.targets ?? []).map((t) => [t.target, t.strokes]))
  );

  // A polarity that survives changing the magnitude and vice versa: both send
  // the product, so neither can be lost by touching the other.
  const send = (patch) => setBrush(patch);
  const setStrength = (v) => send({ flow: subtracting ? -v : v });
  const setPolarity = (minus) => send({ flow: minus ? -strength : strength });

  // Switching target keeps the magnitude. It does not keep the sign, because
  // `smooth` has no negative half and the engine would strip it anyway — so the
  // panel shows what the engine will hold rather than a toggle that snaps back.
  function pick(word) {
    send({ target: word, armed: true });
  }
</script>

<div class="chips">
  <button
    class:active={paint?.armed}
    title="b — while armed, dragging in the viewport paints and [ ] resize the brush. Any other mouse button still orbits."
    onclick={() => send({ armed: !paint?.armed })}>
    {paint?.armed ? '● painting' : '○ paint'}
  </button>
  {#if paint?.strokes}
    <button class="danger" title="Remove every stroke — one undo step"
      onclick={() => clearPaint()}>clear all</button>
  {/if}
</div>

<div class="chips targets">
  {#each LIMITS.targets as t}
    <button class:active={target === t.word} title={WHY[t.word]} onclick={() => pick(t.word)}>
      {t.word}{#if counts[t.word]}<span class="n">{counts[t.word]}</span>{/if}
    </button>
  {/each}
</div>

{#if signed}
  <div class="chips">
    <button class:active={!subtracting} title={VERB[target][0]}
      onclick={() => setPolarity(false)}>＋</button>
    <button class:active={subtracting} title={VERB[target][1]}
      onclick={() => setPolarity(true)}>−</button>
    <!-- The verb, not the number. The slider below already says the number, and
         ± means something different on ground than on a band — so the one thing
         worth putting here is the thing the symbol alone does not tell you. -->
    <span class="reads">{VERB[target][subtracting ? 1 : 0]}</span>
  </div>
{/if}

<label>
  Strength <b>{strength.toFixed(2)}</b>
  <input type="range" min="0.05" max="1" step="0.01" value={strength}
    oninput={(e) => setStrength(+e.target.value)} />
</label>

<label>
  Size <b>{(paint?.radius ?? 0.08).toFixed(3)}</b>
  <input type="range" min={LIMITS.min_radius} max={LIMITS.max_radius} step="0.001"
    value={paint?.radius ?? 0.08} oninput={(e) => send({ radius: +e.target.value })} />
</label>

<label>
  Edge <b>{(paint?.hardness ?? 0.4).toFixed(2)}</b>
  <input type="range" min="0" max="1" step="0.01"
    value={paint?.hardness ?? 0.4} oninput={(e) => send({ hardness: +e.target.value })} />
</label>

{#if counts[target]}
  <div class="chips">
    <button class="danger" onclick={() => clearPaint(target)}>
      clear {target}
    </button>
  </div>
{/if}

<p class="muted small">
  {#if paint?.armed}
    Drag on the ground to paint. Any other mouse button orbits; a whole drag is
    one undo step.
  {:else}
    Strokes are kept in the scene, not baked in — the generator, the beds, the
    gullies and the plants all stay live underneath.
  {/if}
</p>

<style>
  .chips { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 10px; align-items: center; }
  /* The target list is the panel's spine, so it gets to be its own row and to
     wrap on its own terms rather than mixing with the verbs above it. */
  .targets button { text-transform: lowercase; }
  .n {
    margin-left: 5px;
    padding: 0 4px;
    border-radius: 4px;
    background: var(--panel-2);
    font-size: 10px;
    font-variant-numeric: tabular-nums;
  }
  .reads {
    margin-left: auto;
    color: var(--muted);
    font-size: 11px;
    font-variant-numeric: tabular-nums;
  }
  .danger { border-color: var(--danger); }
  label { display: block; margin-bottom: 10px; color: var(--muted); font-size: 12px; }
  label b { color: var(--ink); font-variant-numeric: tabular-nums; }
  input[type='range'] { width: 100%; accent-color: var(--accent); }
  .muted { color: var(--muted); }
  .small { font-size: 11px; }
</style>
