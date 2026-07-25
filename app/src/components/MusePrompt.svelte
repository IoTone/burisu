<script>
  // The Muse prompt bar (UX §5.4): type a scene in words or typed DSL, the
  // engine interprets → compiles → applies it, and a plan card reports what
  // it did and how it understood you. Everything routes through the same
  // command API, so it's undoable like any edit.
  import { muse, undo } from '../engine.js';

  let input = $state('');
  let card = $state(null); // last plan card
  let inputEl;

  const EXAMPLES = ['mountains and a lake', 'a moonscape', 'towering snowy peaks', 'erode it heavily'];

  export function focus() {
    inputEl?.focus();
  }

  function submit() {
    // Strip a leading '/' (the focus shortcut can leak into the field).
    const text = input.trim().replace(/^\/+/, '').trim();
    if (!text) return;
    const c = muse(text);
    c.text = text;
    card = c;
    input = '';
  }

  function onKey(e) {
    if (e.key === 'Enter') submit();
    if (e.key === 'Escape') {
      card = null;
      inputEl?.blur();
    }
  }

  function undoLast() {
    // A plan may be several commands; unwind them all.
    const n = (card?.applied ?? 0) + 0;
    for (let i = 0; i < n; i++) undo();
    card = null;
  }
</script>

<div class="muse">
  {#if card}
    <div class="card {card.understood ? '' : 'miss'}" role="status">
      {#if card.understood}
        <div class="what">
          <span class="q">"{card.text}"</span>
          <ul>
            {#each card.actions as a}<li>{a}</li>{/each}
          </ul>
        </div>
        <div class="prov">
          <span class="badge">{card.source === 'dsl' ? 'typed DSL' : 'understood via keywords'}</span>
          {#if card.matched?.length}<span class="words">{card.matched.join(' · ')}</span>{/if}
          {#if card.applied > 0}<button class="undo" onclick={undoLast}>undo</button>{/if}
        </div>
        {#each card.notes ?? [] as note}<div class="note">{note}</div>{/each}
      {:else}
        <div class="what miss">
          <span>Didn't catch "{card.text}". Try naming terrain, water, sky, a material, or a shape.</span>
        </div>
      {/if}
    </div>
  {/if}
  <div class="bar">
    <span class="glyph">✦</span>
    <input
      bind:this={inputEl}
      bind:value={input}
      onkeydown={onKey}
      placeholder="Describe a scene — e.g. “{EXAMPLES[0]}”  (⏎ to apply)"
      aria-label="Muse assistant"
    />
    <button class="go" onclick={submit} disabled={!input.trim()}>apply</button>
  </div>
</div>

<style>
  .muse {
    position: absolute;
    left: 50%;
    bottom: 14px;
    transform: translateX(-50%);
    width: min(560px, 90%);
    display: flex;
    flex-direction: column;
    gap: 8px;
    z-index: 13;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    background: color-mix(in srgb, var(--bg-deep) 94%, transparent);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 6px 8px 6px 12px;
    box-shadow: 0 6px 20px rgb(0 0 0 / 0.35);
  }
  .glyph { color: var(--accent); }
  input {
    flex: 1;
    background: none;
    border: none;
    color: var(--ink);
    font: inherit;
    font-size: 14px;
    padding: 4px;
  }
  input:focus { outline: none; }
  .go {
    background: var(--accent);
    color: var(--accent-ink);
    border-color: var(--accent);
  }
  .go:disabled { opacity: 0.4; cursor: default; }
  .card {
    background: color-mix(in srgb, var(--bg-deep) 94%, transparent);
    border: 1px solid var(--line);
    border-left: 3px solid var(--accent);
    border-radius: 10px;
    padding: 10px 14px;
    box-shadow: 0 6px 20px rgb(0 0 0 / 0.35);
  }
  .card.miss { border-left-color: var(--danger); }
  .q { color: var(--muted); font-style: italic; }
  ul { margin: 6px 0 0; padding-left: 18px; }
  li { margin: 1px 0; }
  .prov {
    display: flex;
    align-items: center;
    gap: 10px;
    margin-top: 8px;
    font-size: 11.5px;
    color: var(--muted);
    flex-wrap: wrap;
  }
  .badge {
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 1px 6px;
    letter-spacing: 0.04em;
  }
  .words { font-family: ui-monospace, monospace; opacity: 0.8; }
  .undo {
    margin-left: auto;
    font-size: 11px;
    padding: 1px 8px;
  }
  .note {
    margin-top: 6px;
    font-size: 12px;
    color: var(--muted);
  }
</style>
