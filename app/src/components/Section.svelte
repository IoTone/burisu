<script>
  // One collapsible group in the settings column.
  //
  // Sections, not tabs. The settings are consecutive stages of one filter
  // chain — bedding runs before the erosion filter, plants read the material,
  // the water level is a percentile of the terrain's own heights — and tabs
  // would sever those adjacencies or force the same control into two places.
  // Several can be open at once because tuning one stage almost always means
  // watching another.
  //
  // The heading is the only label: a section says what it is once, and
  // nothing inside repeats it.
  let { title, open = $bindable(false), children } = $props();
</script>

<section class:open>
  <button class="head" aria-expanded={open} onclick={() => (open = !open)}>
    <span class="caret" aria-hidden="true">{open ? '▾' : '▸'}</span>
    {title}
  </button>
  {#if open}
    <div class="body">{@render children()}</div>
  {/if}
</section>

<style>
  section { border-bottom: 1px solid var(--line); }
  .head {
    display: flex;
    align-items: center;
    gap: 8px;
    width: 100%;
    background: none;
    border: none;
    border-radius: 0;
    padding: 9px 14px;
    font-size: 11px;
    letter-spacing: 0.12em;
    text-transform: uppercase;
    color: var(--muted);
    text-align: left;
  }
  .head:hover { background: var(--panel); color: var(--ink); }
  section.open > .head { color: var(--ink); }
  .caret { width: 1ch; color: var(--muted); }
  .body { padding: 4px 14px 14px; }
</style>
