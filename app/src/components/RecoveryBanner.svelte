<script>
  import { recovery, restoreAutosave, discardAutosave } from '../persistence.js';

  let when = $derived(
    $recovery ? new Date($recovery.mtime).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : ''
  );
</script>

{#if $recovery}
  <div class="banner" role="alertdialog" aria-label="Session recovery">
    <span>The last session didn't close cleanly. Restore the scene autosaved at {when}?</span>
    <button class="primary" onclick={restoreAutosave}>Restore</button>
    <button onclick={discardAutosave}>Discard</button>
  </div>
{/if}

<style>
  .banner {
    position: fixed;
    top: 54px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    gap: 12px;
    align-items: center;
    background: var(--bg-deep);
    border: 1px solid var(--accent);
    border-radius: 8px;
    padding: 10px 16px;
    z-index: 20;
    box-shadow: 0 6px 20px rgb(0 0 0 / 0.4);
  }
  .primary {
    background: var(--accent);
    color: var(--accent-ink);
    border-color: var(--accent);
  }
</style>
