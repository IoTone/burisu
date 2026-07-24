<script>
  import { toasts } from '../engine.js';
</script>

<div class="toasts" role="status" aria-live="polite">
  {#each $toasts as t (t.id)}
    <div class="toast {t.kind}">{t.message}</div>
  {/each}
</div>

<style>
  .toasts {
    position: fixed;
    bottom: 46px;
    left: 50%;
    transform: translateX(-50%);
    display: flex;
    flex-direction: column;
    gap: 6px;
    z-index: 10;
  }
  .toast {
    background: var(--bg-deep);
    border: 1px solid var(--line);
    border-left: 3px solid var(--accent);
    border-radius: 6px;
    padding: 7px 14px;
    box-shadow: 0 4px 14px rgb(0 0 0 / 0.35);
  }
  .toast.error { border-left-color: var(--danger); }
</style>
