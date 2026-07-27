<script>
  // Lab takeover frame (UX §5): live preview stays visible on the left, the
  // lab panel slides in on the right. Changes apply live; Cancel unwinds the
  // undo stack to the depth recorded when the lab opened; Apply just keeps.
  import { onMount } from 'svelte';
  import { snapshot, undo, beginGesture, endGesture } from '../engine.js';

  let { title, onclose, children } = $props();

  let openDepth = $state(0);
  onMount(() => {
    openDepth = $snapshot?.undo_depth ?? 0;
    const onKey = (e) => {
      if (e.key === 'Escape') cancel();
    };
    document.addEventListener('keydown', onKey);
    // A pointer held down anywhere in a lab is one gesture, so the whole drag
    // is one undo step (engine.js). Release is caught on the window because a
    // slider drag routinely ends with the cursor outside the panel.
    const up = () => endGesture();
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', up);
    return () => {
      document.removeEventListener('keydown', onKey);
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', up);
      endGesture();
    };
  });

  function cancel() {
    let guard = 512;
    while (($snapshot?.undo_depth ?? 0) > openDepth && guard-- > 0) {
      if (!undo()) break;
    }
    onclose();
  }
</script>

<div class="lab" role="dialog" aria-label={title} onpointerdown={beginGesture}>
  <header>
    <h2>{title}</h2>
    <span class="hint">changes preview live · Esc cancels</span>
  </header>
  <div class="body">
    {@render children()}
  </div>
  <footer>
    <button class="primary" onclick={onclose}>Apply</button>
    <button onclick={cancel}>Cancel</button>
  </footer>
</div>

<style>
  .lab {
    position: absolute;
    top: 0;
    right: 0;
    bottom: 0;
    width: min(400px, 92vw);
    background: color-mix(in srgb, var(--bg-deep) 96%, transparent);
    border-left: 1px solid var(--line);
    display: flex;
    flex-direction: column;
    z-index: 15;
    box-shadow: -12px 0 30px rgb(0 0 0 / 0.35);
  }
  header {
    display: flex;
    align-items: baseline;
    gap: 10px;
    padding: 12px 16px 8px;
    border-bottom: 1px solid var(--line);
  }
  h2 { margin: 0; font-size: 15px; }
  .hint { color: var(--muted); font-size: 11px; margin-left: auto; }
  .body { flex: 1; overflow-y: auto; padding: 14px 16px; }
  footer {
    display: flex;
    gap: 8px;
    padding: 10px 16px;
    border-top: 1px solid var(--line);
  }
  .primary {
    background: var(--accent);
    color: var(--accent-ink);
    border-color: var(--accent);
  }
</style>
