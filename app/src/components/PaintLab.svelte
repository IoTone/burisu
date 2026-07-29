<script>
  // The brush.
  //
  // Two brushes, three numbers, one polarity. That is the whole panel, and it
  // is the whole brush: size, edge and amount are all a radial brush has, and
  // both brushes are signed, so two buttons carry four verbs.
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
    ground: 'Move the ground up or down',
    smooth: 'Soften or sharpen what is already there',
  };

  // What the panel calls each target. The stored words are `ground` and
  // `smooth`, unchanged, because renaming them in the document would cost every
  // saved scene its painting to buy nothing.
  const NAME = { ground: 'height', smooth: 'relief' };

  // What ± means, per brush. Named for the result rather than the arithmetic:
  // "carve" and "sharpen" are both the minus half and they are not the same
  // act, so the panel says which one you are about to do.
  const VERB = {
    ground: ['raise', 'carve'],
    smooth: ['soften', 'sharpen'],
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

  // Switching brush keeps both the magnitude and the sign: both brushes are
  // signed and ± means the same *direction* on each — more of the thing, or
  // less of it — so there is nothing to reset and nothing that snaps back.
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
      {NAME[t.word]}{#if counts[t.word]}<span class="n">{counts[t.word]}</span>{/if}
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
         − means "carve" on one brush and "sharpen" on the other — so the one
         thing worth putting here is what the symbol alone cannot tell you. -->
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
      clear {NAME[target]}
    </button>
  </div>
{/if}

<p class="muted small">
  {#if paint?.armed}
    Drag to paint · [ ] resize · any other button orbits
  {:else}
    Strokes stay live: the generator, beds, gullies and plants all run under
    them. A preset clears them.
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
