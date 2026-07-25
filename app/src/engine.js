// Engine bridge: loads the WASM module and wraps the burysu_* API surface
// (FSD §6.3). All UI state flows one way: commands in via dispatch(),
// snapshots out via the subscription store.

import { writable } from 'svelte/store';
import init, {
  run,
  burysu_dispatch,
  burysu_query,
  burysu_subscribe,
  burysu_undo,
  burysu_redo,
  burysu_select,
  burysu_save,
  burysu_load,
  burysu_import_heightmap,
  burysu_export_heightmap,
  burysu_new,
  burysu_project,
  burysu_set_transform,
  burysu_effective_sky,
  burysu_set_sky,
  burysu_muse,
} from '../pkg/burysu.js';

/** Latest engine snapshot: { scene, selected, undo_depth, can_redo, status_line, error } */
export const snapshot = writable(null);
/** Fatal boot error (no WebGPU, adapter failure) — renders the capability page. */
export const bootError = writable(null);
/** Adapter description for the status bar. */
export const adapterInfo = writable('detecting GPU…');

export const toasts = writable([]);
let toastSeq = 0;
export function toast(message, kind = 'info') {
  const id = ++toastSeq;
  toasts.update((t) => [...t, { id, message, kind }]);
  setTimeout(() => toasts.update((t) => t.filter((x) => x.id !== id)), 4200);
}

export async function boot(canvasId) {
  if (!navigator.gpu) {
    bootError.set(
      'This browser has no WebGPU (navigator.gpu missing). ' +
        'Chromium: chrome://flags → "Unsafe WebGPU" + Vulkan; see bench/PI5-SPIKE.md.'
    );
    return;
  }
  try {
    // ?compat=1 forces every requestAdapter (incl. wgpu's inside WASM) to
    // compatibility mode — the only hardware level on Pi 5 V3D
    // (docs/pi5-findings.md).
    if (new URLSearchParams(location.search).has('compat')) {
      const orig = navigator.gpu.requestAdapter.bind(navigator.gpu);
      navigator.gpu.requestAdapter = (o = {}) => orig({ ...o, featureLevel: 'compatibility' });
      console.log('bench-mode: forcing featureLevel=compatibility');
    }
    const adapter =
      (await navigator.gpu.requestAdapter().catch(() => null)) ??
      (await navigator.gpu.requestAdapter({ featureLevel: 'compatibility' }).catch(() => null));
    if (!adapter) throw new Error('requestAdapter() returned null (core and compatibility)');
    const info = adapter.info ?? {};
    const desc = [info.vendor, info.architecture ?? info.device, info.description]
      .filter(Boolean)
      .join(' · ');
    adapterInfo.set(desc || 'GPU adapter');
    console.log(`bench-adapter: vendor=${info.vendor} arch=${info.architecture}`);

    await init();
    burysu_subscribe((json) => {
      const snap = JSON.parse(json);
      snapshot.set(snap);
      if (snap.error) toast(snap.error, 'error');
    });
    await run(canvasId);

    // Console echo for headless/SSH runs (bench/PI5-SPIKE.md greps this).
    setInterval(() => {
      const fps = document.getElementById('fps')?.textContent ?? '—';
      console.log(`bench: ${fps} | ${desc}`);
    }, 5000);
  } catch (e) {
    bootError.set(`Failed to start: ${e.message ?? e}`);
  }
}

/** Dispatch a command object; returns the events array or null on error. */
export function dispatch(cmd) {
  const result = burysu_dispatch(JSON.stringify(cmd));
  const parsed = JSON.parse(result);
  if (typeof parsed === 'string') {
    toast(parsed, 'error');
    return null;
  }
  return parsed;
}

export function query(q) {
  return JSON.parse(burysu_query(JSON.stringify(q)));
}

export const undo = () => burysu_undo();
export const redo = () => burysu_redo();
export const select = (id) => burysu_select(id ?? -1);
export const exportHeightmap = () => burysu_export_heightmap();

/** Project a world point to NDC ([x, y, behind], y up) via the live camera. */
export function project(x, y, z, aspect) {
  return JSON.parse(burysu_project(x, y, z, aspect));
}

/** Set a transform; `coalesce=false` opens a fresh undo step, true continues it. */
export function setTransform(id, t, r, s, coalesce) {
  burysu_set_transform(id, new Float32Array(t), new Float32Array(r), new Float32Array(s), coalesce);
}

/** The selected object in a snapshot, or null. */
export function selectedObject(snap) {
  if (!snap || snap.selected == null) return null;
  return snap.scene.objects.find((o) => o.id === snap.selected) ?? null;
}

export function isTerrain(o) {
  return o && typeof o.kind === 'object' && 'Terrain' in o.kind;
}

export function newScene() {
  burysu_new();
  toast('New scene');
}

export function saveScene() {
  const json = burysu_save();
  const blob = new Blob([json], { type: 'application/json' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = 'scene.burysu';
  a.click();
  URL.revokeObjectURL(url);
  toast('Saved scene.burysu');
}

export async function loadSceneFile(file) {
  try {
    burysu_load(await file.text());
    toast(`Loaded ${file.name}`);
  } catch (e) {
    toast(`Load failed: ${e}`, 'error');
  }
}

export async function importHeightmapFile(file) {
  try {
    burysu_import_heightmap(new Uint8Array(await file.arrayBuffer()));
    toast(`Imported ${file.name}`);
  } catch (e) {
    toast(`Import failed: ${e}`, 'error');
  }
}

// ---- command helpers the palettes use ----

export function addObject(name, kind, y = 0.8) {
  dispatch({
    cmd: 'add_object',
    name,
    kind,
    transform: { translation: [0, y, 0], rotation: [0, 0, 0], scale: [1, 1, 1] },
  });
}

/** First terrain object in the snapshot scene, or null. */
export function firstTerrain(snap) {
  return snap?.scene?.objects?.find((o) => typeof o.kind === 'object' && 'Terrain' in o.kind) ?? null;
}

/** Rewrite the first terrain's kind through a mutator (procedural edits). */
export function editTerrain(snap, mutate) {
  const t = firstTerrain(snap);
  if (!t) return;
  const k = structuredClone(t.kind.Terrain);
  mutate(k);
  dispatch({ cmd: 'set_kind', id: t.id, kind: { Terrain: k } });
}

export function setSky(snap, mutate) {
  const sky = structuredClone(snap.scene.sky);
  mutate(sky);
  dispatch({ cmd: 'set_sky', sky });
}

/** The current effective sky params (preset defaults or custom overrides). */
export function effectiveSkyParams() {
  return JSON.parse(burysu_effective_sky());
}

/** Push a sky object; `coalesce` continues the current undo step. */
export function applySky(sky, coalesce) {
  burysu_set_sky(JSON.stringify(sky), coalesce);
}

/** Muse assistant: interpret a phrase or typed DSL, apply it, return the plan card. */
export function muse(text) {
  return JSON.parse(burysu_muse(text));
}
