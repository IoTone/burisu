<script>
  // The REPL console (docs/ASSISTANT.md §3): a line-in / structured-result-out
  // control surface. It's the same seam an external process drives the engine
  // through — the console just puts a human at the keyboard. Everything typed
  // here routes through repl(), so it's undoable like any edit, and every
  // discrete edit (from here or the palettes) lands in the macro transcript,
  // which Save writes out as a replayable `.muse` script.
  import { repl, transcript, clearTranscript, saveTranscript } from '../engine.js';

  let { onclose } = $props();

  let input = $state('');
  let entries = $state([]); // { line, result } — this session's scrollback
  let history = []; // submitted lines, for ArrowUp/Down recall
  let histIx = -1;
  let inputEl;
  let scrollEl;
  let fileEl;

  export function focus() {
    inputEl?.focus();
  }

  function scrollToEnd() {
    // After the DOM updates, pin the scrollback to the newest entry.
    requestAnimationFrame(() => {
      if (scrollEl) scrollEl.scrollTop = scrollEl.scrollHeight;
    });
  }

  function run(line) {
    const result = repl(line);
    entries = [...entries, { line, result }];
    scrollToEnd();
    return result;
  }

  function submit() {
    const line = input.trim();
    if (!line) return;
    // Terminal words mean terminal things here. `reset` in particular used to
    // fall through to the parser, which aliased it to a scene wipe — the
    // safe-sounding word was the destructive one, and the button labelled
    // reset did the harmless thing. All three clear the scrollback here;
    // the scene-clearing verb reaches the engine from the Muse bar and the
    // `?repl=` bridge, where nobody types it out of terminal reflex.
    if (line === 'clear' || line === 'cls' || line === 'reset') {
      entries = [];
      input = '';
      return;
    }
    run(line);
    history.push(line);
    histIx = history.length;
    input = '';
  }

  function onKey(e) {
    if (e.key === 'Enter') {
      submit();
    } else if (e.key === 'ArrowUp') {
      if (histIx > 0) {
        histIx--;
        input = history[histIx];
        e.preventDefault();
      }
    } else if (e.key === 'ArrowDown') {
      if (histIx < history.length - 1) {
        histIx++;
        input = history[histIx];
      } else {
        histIx = history.length;
        input = '';
      }
    } else if (e.key === 'Escape') {
      onclose?.();
    }
  }

  // One-line human summary of a structured result, for the scrollback.
  function summarize(r) {
    if (!r) return '';
    if (r.error) return r.error;
    switch (r.kind) {
      case 'undo':
        return r.ok ? 'undone' : 'nothing to undo';
      case 'redo':
        return r.ok ? 'redone' : 'nothing to redo';
      case 'select':
        return r.selected == null ? 'selection cleared' : `selected #${r.selected}`;
      case 'plan': {
        if (!r.understood) return "didn't understand — try naming terrain, water, sky, a material, or a shape";
        // Two ways to say the same thing, and each surface gets the one the
        // other cannot give it. A typed DSL line is already the language, so
        // answering it in the language would just be a spellcheck — answer in
        // prose, which confirms the *meaning*. A phrase was not the language,
        // so answer with the line that was: it says exactly what was
        // understood, it is shorter than the prose, and it is the only way
        // anyone finds out this console has a syntax without reading help.
        const body = r.source === 'dsl' ? (r.echo ?? []).join('; ') : (r.dsl ?? '');
        return body + (r.applied ? ` (${r.applied} applied)` : '');
      }
      default:
        return '';
    }
  }

  const download = saveTranscript;

  async function loadFile(e) {
    const file = e.target.files?.[0];
    if (!file) return;
    const text = await file.text();
    for (const raw of text.split('\n')) {
      const line = raw.trim();
      if (!line || line.startsWith('#')) continue; // skip comments/blanks
      run(line);
    }
    e.target.value = '';
  }
</script>

<div class="console" role="region" aria-label="REPL console">
  <div class="head">
    <span class="title">console</span>
    <span class="hint">typed DSL · a phrase · or list / undo / select 3 / help</span>
    <div class="tools">
      <button onclick={download} title="Save the macro transcript as a .muse script">save .muse</button>
      <button onclick={() => fileEl.click()} title="Replay a .muse script line by line">load</button>
      <button onclick={() => { clearTranscript(); entries = []; }} title="Clear scrollback + transcript">reset</button>
      <button class="x" onclick={() => onclose?.()} aria-label="Close console">✕</button>
    </div>
    <input bind:this={fileEl} type="file" accept=".muse,.txt" onchange={loadFile} hidden />
  </div>

  <div class="scroll" bind:this={scrollEl}>
    {#each entries as e}
      <div class="entry">
        <div class="line"><span class="prompt">›</span> {e.line}</div>
        {#if e.result?.kind === 'help'}
          <pre class="out help">{e.result.text}</pre>
        {:else if e.result?.kind === 'list'}
          <div class="out">
            {#each e.result.objects ?? [] as o}
              <div class="obj">
                <span class="id">#{o.id}</span>
                <span class="name">{o.name}</span>
                <span class="k">{o.kind}</span>
                {#if o.hidden}<span class="flag">hidden</span>{/if}
                {#if o.locked}<span class="flag">locked</span>{/if}
              </div>
            {/each}
          </div>
        {:else}
          <div class="out {e.result?.ok === false || e.result?.understood === false ? 'miss' : ''}">
            {summarize(e.result)}
            {#each e.result?.created ?? [] as c}<span class="chip">#{c.id} {c.name}</span>{/each}
            {#each e.result?.notes ?? [] as n}<div class="note">{n}</div>{/each}
          </div>
        {/if}
      </div>
    {/each}
  </div>

  <div class="bar">
    <span class="prompt">›</span>
    <input
      bind:this={inputEl}
      bind:value={input}
      onkeydown={onKey}
      placeholder="Enter a command…  (↑ history · Esc to close)"
      aria-label="Console input"
      autocomplete="off"
      spellcheck="false"
    />
  </div>
</div>

<style>
  .console {
    position: absolute;
    left: 12px;
    right: 12px;
    bottom: 12px;
    height: min(340px, 55%);
    display: flex;
    flex-direction: column;
    background: color-mix(in srgb, var(--bg-deep) 96%, transparent);
    border: 1px solid var(--line);
    border-radius: 10px;
    box-shadow: 0 10px 30px rgb(0 0 0 / 0.45);
    z-index: 14;
    font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
    font-size: 12.5px;
  }
  .head {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 6px 10px;
    border-bottom: 1px solid var(--line);
  }
  .title {
    color: var(--accent);
    letter-spacing: 0.08em;
    text-transform: uppercase;
    font-size: 11px;
  }
  .hint {
    color: var(--muted);
    font-size: 11px;
    font-family: system-ui, sans-serif;
  }
  .tools {
    margin-left: auto;
    display: flex;
    gap: 6px;
  }
  .tools button {
    font-size: 11px;
    padding: 2px 8px;
  }
  .tools .x {
    padding: 2px 7px;
  }
  .scroll {
    flex: 1;
    overflow-y: auto;
    padding: 8px 10px;
    display: flex;
    flex-direction: column;
    gap: 8px;
  }
  .entry {
    display: flex;
    flex-direction: column;
    gap: 2px;
  }
  .prompt {
    color: var(--accent);
    user-select: none;
  }
  .line {
    color: var(--ink);
    white-space: pre-wrap;
    word-break: break-word;
  }
  .out {
    color: var(--muted);
    padding-left: 14px;
    white-space: pre-wrap;
    word-break: break-word;
  }
  .out.miss {
    color: var(--danger);
  }
  .out.help {
    margin: 0;
    color: var(--muted);
    font-size: 12px;
  }
  .obj {
    display: flex;
    gap: 8px;
    align-items: baseline;
  }
  .obj .id {
    color: var(--accent);
  }
  .obj .name {
    color: var(--ink);
  }
  .obj .k {
    color: var(--muted);
  }
  .flag {
    font-size: 10px;
    color: var(--danger);
    border: 1px solid var(--line);
    border-radius: 3px;
    padding: 0 4px;
  }
  .chip {
    display: inline-block;
    margin-left: 6px;
    color: var(--accent);
    border: 1px solid var(--line);
    border-radius: 3px;
    padding: 0 5px;
  }
  .note {
    color: var(--muted);
    font-size: 11.5px;
  }
  .bar {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 8px 10px;
    border-top: 1px solid var(--line);
  }
  .bar input {
    flex: 1;
    background: none;
    border: none;
    color: var(--ink);
    font: inherit;
  }
  .bar input:focus {
    outline: none;
  }
</style>
