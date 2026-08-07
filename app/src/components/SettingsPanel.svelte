<script>
  // The right column: everything that shapes the scene, in the order the
  // engine applies it: scene → land → paint → material → sky → camera.
  //
  // This replaces both the header's mode palettes and the three Lab
  // takeovers. The Labs had an Apply/Cancel pair; a panel that is always open
  // cannot, and does not need to — every control here dispatches a normal
  // undoable command, and Escape-to-unwind is what undo is.
  //
  // The panel owns the gesture bracket the Lab frame used to: a pointer held
  // down anywhere in here is one gesture, so a slider drag is one undo step
  // rather than one per debounce tick. Release is caught on the window,
  // because a drag routinely ends with the cursor outside the column.
  import { onMount } from 'svelte';
  import {
    snapshot, addObject, editTerrain, setSky, applySkyPreset, flyby,
    beginGesture, endGesture, busy,
  } from '../engine.js';
  import Section from './Section.svelte';
  import PresetRail from './PresetRail.svelte';
  import TerrainLab from './TerrainLab.svelte';
  import PaintLab from './PaintLab.svelte';
  import MaterialLab from './MaterialLab.svelte';
  import SkyLab from './SkyLab.svelte';

  // Object pebbles: kind payloads in command wire format, with the height each
  // one wants to sit at.
  const PEBBLES = [
    ['water', { WaterPlane: { level: 0.35, shore: 1 } }, 0],
    ['ground', 'GroundPlane', 0],
    ['sphere', 'Sphere', 0.9],
    ['cube', 'Cube', 0.8],
    ['cylinder', 'Cylinder', 0.85],
    ['cone', 'Cone', 0.85],
    ['torus', 'Torus', 0.9],
    ['light', { PointLight: { color: [1, 0.9, 0.4], intensity: 1 } }, 1.2],
  ];
  const FLIGHTS = [
    ['orbit', '⟳ orbit'],
    ['flyover', '✈ over'],
    ['through_valley', '⇢ valley'],
  ];

  // Three open at boot: a starting point, the ground, and what it is made of.
  // Everything else is one click away and stays shut until asked for.
  let open = $state({
    scene: true, land: true, paint: false, material: true,
    sky: false, camera: false,
  });

  onMount(() => {
    const up = () => endGesture();
    window.addEventListener('pointerup', up);
    window.addEventListener('pointercancel', up);
    return () => {
      window.removeEventListener('pointerup', up);
      window.removeEventListener('pointercancel', up);
      endGesture();
    };
  });
</script>

<aside class="settings" aria-label="Settings" onpointerdown={beginGesture}>
  <Section title="Scene" bind:open={open.scene}>
    {#snippet children()}
      <PresetRail />
      <div class="chips">
        {#each PEBBLES as [name, kind, y]}
          <button title="Add {name}" disabled={$busy} onclick={() => addObject(name, kind, y)}>+ {name}</button>
        {/each}
      </div>
    {/snippet}
  </Section>

  <Section title="Land" bind:open={open.land}>
    {#snippet children()}<TerrainLab />{/snippet}
  </Section>

  <!-- Its own section rather than a corner of Land: it is a tool you pick up
       and put down, and Land is a stack of settings that are always on.

       Both brushes act *early* — right after the generator, before the beds
       are laid and the gullies cut — so what you paint gets weathered and
       coloured by everything below it rather than sitting on top. That is why
       a raised ridge grows its own gullies and its own snowline. -->
  <Section title="Paint" bind:open={open.paint}>
    {#snippet children()}<PaintLab />{/snippet}
  </Section>

  <Section title="Material" bind:open={open.material}>
    {#snippet children()}<MaterialLab />{/snippet}
  </Section>

  <Section title="Sky &amp; light" bind:open={open.sky}>
    {#snippet children()}
      <div class="chips">
        {#each ['clear-day', 'dusk', 'night', 'overcast'] as p}
          <button
            class={$snapshot?.scene.sky.preset === p ? 'active' : ''} disabled={$busy}
            onclick={() => applySkyPreset($snapshot, p)}>{p}</button>
        {/each}
      </div>
      <SkyLab />
    {/snippet}
  </Section>

  <Section title="Camera" bind:open={open.camera}>
    {#snippet children()}
      <div class="chips">
        {#each FLIGHTS as [id, label]}
          <button title="Fly the camera — {id.replace('_', ' ')}" onclick={() => flyby(id)}>
            {label}
          </button>
        {/each}
      </div>
      <p class="muted small">
        Drag to orbit, wheel to zoom, click to select. With the brush armed the
        first button paints and any other one still orbits.
      </p>
    {/snippet}
  </Section>
</aside>

<style>
  .settings {
    display: flex;
    flex-direction: column;
    overflow-y: auto;
    background: var(--bg-deep);
    border-left: 1px solid var(--line);
    min-height: 0;
  }
  .chips { display: flex; flex-wrap: wrap; gap: 6px; margin-bottom: 10px; }
  .danger { border-color: var(--danger); }
  button:disabled { opacity: 0.4; cursor: default; }
  .muted { color: var(--muted); }
  .small { font-size: 11px; }
</style>
