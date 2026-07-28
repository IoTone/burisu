<script>
  let { open = $bindable() } = $props();

  const GROUPS = [
    ['Camera', [
      ['drag', 'orbit'],
      ['wheel', 'zoom'],
    ]],
    ['Terrain', [
      ['1 – 4', 'noise style (fbm / ridged / billow / midpoint)'],
      ['r', 'reseed'],
      ['g', 'toggle 256² / 512²'],
      ['m', 'cycle material preset'],
      ['t / h', 'thermal / hydraulic erosion'],
      ['b', 'arm / stow the brush'],
      ['[ ]  (brush armed)', 'smaller / larger brush — otherwise they swing the sun'],
      ['drag (brush armed)', 'paint the ground or a band mask'],
      ['any other button', 'orbit, even while the brush is armed'],
    ]],
    ['Sky', [
      ['s', 'cycle sky preset'],
      ['[ / ]', 'sun azimuth'],
      ['- / =', 'sun elevation'],
    ]],
    ['Editing', [
      ['click', 'select'],
      ['arrows', 'move selection'],
      ['del', 'remove selection'],
      ['z / y', 'undo / redo'],
      ['w', 'wireframe'],
      ['?', 'this overlay'],
    ]],
    ['Assistant', [
      ['/', 'focus the Muse bar (describe a scene in words)'],
      ['`', 'toggle the console (typed DSL + control commands)'],
    ]],
  ];
</script>

{#if open}
  <button class="scrim" aria-label="Close shortcuts" onclick={() => (open = false)}></button>
  <div class="sheet" role="dialog" aria-label="Keyboard shortcuts">
    <h2>Keyboard &amp; mouse</h2>
    <div class="cols">
      {#each GROUPS as [title, rows]}
        <section>
          <h3>{title}</h3>
          {#each rows as [key, what]}
            <div class="row"><kbd>{key}</kbd><span>{what}</span></div>
          {/each}
        </section>
      {/each}
    </div>
  </div>
{/if}

<style>
  .scrim {
    position: fixed;
    inset: 0;
    background: rgb(0 0 0 / 0.45);
    border: none;
    z-index: 30;
  }
  .sheet {
    position: fixed;
    top: 50%;
    left: 50%;
    transform: translate(-50%, -50%);
    background: var(--bg-deep);
    border: 1px solid var(--line);
    border-radius: 10px;
    padding: 18px 22px;
    z-index: 31;
    max-width: min(680px, 92vw);
    max-height: 80vh;
    overflow-y: auto;
  }
  h2 { margin: 0 0 12px; font-size: 16px; }
  h3 {
    margin: 0 0 6px;
    font-size: 11px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
  }
  .cols {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
    gap: 18px;
  }
  .row {
    display: flex;
    gap: 10px;
    align-items: baseline;
    padding: 2px 0;
  }
  kbd {
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 4px;
    padding: 0 6px;
    font-family: ui-monospace, monospace;
    font-size: 11px;
    white-space: nowrap;
  }
  span { color: var(--muted); }
</style>
