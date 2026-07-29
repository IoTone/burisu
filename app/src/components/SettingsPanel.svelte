<script>
  // The right column: everything that shapes the scene, in the order the
  // engine applies it. Scene → land → material → sky → objects → camera.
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
    snapshot, addObject, dispatch, editTerrain, setSky, applySkyPreset, flyby,
    beginGesture, endGesture,
  } from '../engine.js';
  import Section from './Section.svelte';
  import PresetRail from './PresetRail.svelte';
  import TerrainLab from './TerrainLab.svelte';
  import PaintLab from './PaintLab.svelte';
  import MaterialLab from './MaterialLab.svelte';
  import SkyLab from './SkyLab.svelte';
  import ObjectsDrawer from './ObjectsDrawer.svelte';

  // Object pebbles: kind payloads in command wire format, with the height each
  // one wants to sit at.
  const PEBBLES = [
    ['water', { WaterPlane: { level: 0.35 } }, 0],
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

  let selected = $derived(
    $snapshot?.selected != null
      ? $snapshot.scene.objects.find((o) => o.id === $snapshot.selected)
      : null
  );

  // Three open at boot: a starting point, the ground, and what it is made of.
  // Everything else is one click away and stays shut until asked for.
  let open = $state({
    scene: true, land: true, paint: false, material: true,
    sky: false, objects: false, camera: false,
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
          <button title="Add {name}" onclick={() => addObject(name, kind, y)}>+ {name}</button>
        {/each}
      </div>
    {/snippet}
  </Section>

  <Section title="Land" bind:open={open.land}>
    {#snippet children()}<TerrainLab />{/snippet}
  </Section>

  <!-- After Land and before Material, which is where it acts: two of the five
       channels move the ground before the beds are laid, and the other three
       tell the erosion bands where they apply. Its own section rather than a
       corner of Land, because it is a tool you pick up and put down, and Land
       is a stack of settings that are always on. -->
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
            class={$snapshot?.scene.sky.preset === p ? 'active' : ''}
            onclick={() => applySkyPreset($snapshot, p)}>{p}</button>
        {/each}
      </div>
      <SkyLab />
    {/snippet}
  </Section>

  <Section title="Objects" bind:open={open.objects}>
    {#snippet children()}
      <div class="chips">
        <button disabled={!selected}
          onclick={() => dispatch({ cmd: 'duplicate_object', id: selected.id })}>duplicate</button>
        <button disabled={!selected}
          onclick={() => dispatch({ cmd: 'set_hidden', id: selected.id, hidden: !selected.hidden })}>
          {selected?.hidden ? 'show' : 'hide'}
        </button>
        <button disabled={!selected}
          onclick={() => dispatch({ cmd: 'set_locked', id: selected.id, locked: !selected.locked })}>
          {selected?.locked ? 'unlock' : 'lock'}
        </button>
        <button class="danger" disabled={!selected}
          onclick={() => dispatch({ cmd: 'remove_object', id: selected.id })}>delete</button>
      </div>
      <ObjectsDrawer />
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
