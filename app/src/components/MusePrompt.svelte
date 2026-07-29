<script>
  // The Muse prompt bar (UX §5.4): type a scene in words or typed DSL, the
  // engine interprets → compiles → applies it, and a plan card reports what
  // it did and how it understood you. Everything routes through the same
  // command API, so it's undoable like any edit.
  import { muse, undo } from '../engine.js';
  import { askTier, tierEnabled, loadSettings, saveSettings, TIERS } from '../muse-tiers.js';

  let input = $state('');
  let card = $state(null); // last plan card
  let busy = $state(false);
  let settingsOpen = $state(false);
  let settings = $state(loadSettings());
  let inputEl;

  const EXAMPLES = ['mountains and a lake', 'a moonscape', 'towering snowy peaks', 'erode it heavily'];

  export function focus() {
    inputEl?.focus();
  }

  async function submit() {
    // Strip a leading '/' (the focus shortcut can leak into the field).
    const text = input.trim().replace(/^\/+/, '').trim();
    if (!text || busy) return;
    input = '';

    // An optional tier gets first refusal; Tier 0 is always the floor, so a
    // model that is slow, wrong or offline costs the user a moment and never
    // the request (FR-AST-3, FR-AST-5).
    if (tierEnabled()) {
      busy = true;
      try {
        const c = await askTier(text);
        if (c && c.understood) {
          c.text = text;
          card = c;
          return;
        }
        if (c?.error) tierError = c.error;
      } finally {
        busy = false;
      }
    }
    const c = muse(text);
    c.text = text;
    card = c;
  }

  let tierError = $state(null);

  function applySettings(patch) {
    settings = { ...settings, ...patch };
    saveSettings(settings);
    tierError = null;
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
          <span class="badge">
            {card.source === 'dsl'
              ? 'typed DSL'
              : card.source === 'llm'
                ? `${settings.tier === 'anthropic' ? 'Tier 3' : 'Tier 2'} · ${settings.model}`
                : 'understood via keywords'}
          </span>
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
    <button class="go" onclick={submit} disabled={!input.trim() || busy}>
      {busy ? '…' : 'apply'}
    </button>
    <button
      class="cog {settings.tier !== 'off' ? 'on' : ''}"
      title="Assistant tiers"
      onclick={() => (settingsOpen = !settingsOpen)}>⚙</button>
  </div>

  {#if settingsOpen}
    <div class="card settings">
      <h4>Assistant</h4>
      <p class="hint">
        The offline engine always answers. A tier only supplies <em>actions</em>
        in the same closed vocabulary, validated before anything touches the
        scene — so it can be unhelpful, never wrong about your document. Your
        sentence and a two-line scene summary are all that leave this machine.
      </p>
      <label>tier
        <select value={settings.tier} onchange={(e) => applySettings({ tier: e.target.value })}>
          {#each TIERS as t}<option value={t.id}>{t.label}</option>{/each}
        </select>
      </label>
      {#if settings.tier !== 'off'}
        {#if settings.tier === 'openai'}
          <label>endpoint
            <input value={settings.endpoint}
              onchange={(e) => applySettings({ endpoint: e.target.value })} />
          </label>
        {/if}
        <label>model
          <input value={settings.model}
            onchange={(e) => applySettings({ model: e.target.value })} />
        </label>
        <label>API key {settings.tier === 'openai' ? '(optional)' : ''}
          <input type="password" value={settings.apiKey}
            onchange={(e) => applySettings({ apiKey: e.target.value })} />
        </label>
      {/if}
      {#if tierError}<div class="note miss">tier failed: {tierError} — used the offline engine</div>{/if}
    </div>
  {/if}
</div>

<style>
  /* Docked, not floating: the assistant is a place you work, not a thing
     that appears over the picture. Column-reverse so the newest card sits
     against the input and the history grows upward, which is what every
     conversation surface does and what makes the scrollback readable. */
  /* Floating over the viewport, centred, near the bottom — where it was
     before it spent a while as a left-hand column. A prompt bar belongs over
     the thing it is about: you type at the landscape, watch the landscape
     change, and the bar goes away. Given a column of its own it became a
     panel, which is a place you go rather than a thing you summon, and it took
     a fifth of the width from the viewport permanently to hold a control used
     in bursts. */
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
    flex-wrap: wrap;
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
    min-width: 0;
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
  .cog { padding: 2px 7px; }
  .cog.on { color: var(--accent); border-color: var(--accent); }
  .settings h4 { margin: 0 0 4px; font-size: 12px; }
  .settings .hint { margin: 0 0 8px; font-size: 11.5px; color: var(--muted); }
  .settings label {
    display: block;
    font-size: 11.5px;
    color: var(--muted);
    margin-bottom: 6px;
  }
  .settings input, .settings select {
    display: block;
    width: 100%;
    margin-top: 2px;
    background: var(--bg);
    color: var(--ink);
    border: 1px solid var(--line);
    border-radius: 5px;
    padding: 3px 6px;
    font: inherit;
    font-size: 12px;
  }
  .note.miss { color: var(--danger); }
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
