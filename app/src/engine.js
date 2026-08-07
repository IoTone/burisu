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
  burysu_set_kind,
  burysu_scene_presets,
  burysu_land_shapes,
  burysu_apply_scene_preset,
  burysu_flyby,
  burysu_flyby_stop,
  burysu_effective_sky,
  burysu_set_sky,
  burysu_muse,
  burysu_repl,
  burysu_transcript,
  burysu_clear_transcript,
  burysu_set_brush,
  burysu_clear_paint,
  burysu_brush_limits,
  burysu_wait_idle,
} from '../pkg/burysu.js';

/** Latest engine snapshot: { scene, selected, undo_depth, can_redo, status_line, error } */
export const snapshot = writable(null);
/** Fatal boot error (no WebGPU, adapter failure) — renders the capability page. */
export const bootError = writable(null);
/** Adapter description for the status bar. */
export const adapterInfo = writable('detecting GPU…');

// Diagnostic-only (branch diag/webgpu-flicker-trace): true while a preset
// switch's GPU regeneration is still settling. Rapid clicks each fire an
// independent queue.submit() with no fence between them and reused GPU
// buffers -- see burysu_wait_idle's doc comment. The preset rail disables
// its buttons on this so a second click can't overlap the first's GPU work.
export const busy = writable(false);

// Diagnostic-only (branch diag/webgpu-flicker-trace): races the fence
// against a timeout so a slow/stuck GPU round-trip can never freeze the UI
// forever. On this hardware a single atmosphere-LUT recompute (the
// medium_stale path in sky_lut.rs, now forced into separate submissions for
// correctness) has been observed taking over a second; a caller with a
// backlog of several queued fences from a long drag session could otherwise
// read as fully unresponsive for many seconds. If the timeout fires we just
// proceed -- slightly weaker serialization in that rare case, but never a
// hang.
export async function waitIdle(ms = 2500) {
  await Promise.race([
    burysu_wait_idle(),
    new Promise((resolve) => setTimeout(resolve, ms)),
  ]);
}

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

    // External control: ?repl=ws://host:port connects the engine to a driving
    // process (docs/ASSISTANT.md §3). Each inbound text frame is one REPL line;
    // the structured result goes back as a JSON frame.
    const replUrl = new URLSearchParams(location.search).get('repl');
    if (replUrl) connectReplBridge(replUrl);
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

// Diagnostic-only (branch diag/webgpu-flicker-trace): same unfenced-submit
// hazard as editWater/toggleWater -- adding an object re-triggers sync_scene.
export async function addObject(name, kind, y = 0.8) {
  busy.set(true);
  try {
    dispatch({
      cmd: 'add_object',
      name,
      kind,
      transform: { translation: [0, y, 0], rotation: [0, 0, 0], scale: [1, 1, 1] },
    });
    await waitIdle();
  } finally {
    busy.set(false);
  }
}

/** First terrain object in the snapshot scene, or null. */
export function firstTerrain(snap) {
  return snap?.scene?.objects?.find((o) => typeof o.kind === 'object' && 'Terrain' in o.kind) ?? null;
}

/** The structural shapes the generator offers. */
export function landShapes() {
  return JSON.parse(burysu_land_shapes());
}

/** First water plane in the snapshot scene, or null. */
export function firstWater(snap) {
  return (
    snap?.scene?.objects?.find((o) => typeof o.kind === 'object' && 'WaterPlane' in o.kind) ?? null
  );
}

/**
 * Move the water. The level is in normalized terrain-height units, which is
 * what makes it scene-relative: 0 is the lowest ground on the map and 1 the
 * highest, so the same number means the same thing after the terrain is
 * regenerated at a different scale.
 */
/**
 * Edit the water plane. `patch` names only the fields that move; everything
 * else is carried over from the object that is already there.
 *
 * `set_kind` replaces the whole kind, so spelling one field means the others
 * take their serde defaults — moving the level would silently reset the shore
 * back to 1.
 */
// Diagnostic-only (branch diag/webgpu-flicker-trace): same unfenced-submit
// hazard as applyScenePreset/MaterialLab/TerrainLab -- this was the one
// remaining editing path with no busy-guard, and a water-level edit racing a
// terrain regeneration is a very plausible mechanism for water silently
// ending up covering all the land ("no land, dark sea").
export async function editWater(snap, patch, coalesce = false) {
  const w = firstWater(snap);
  if (!w) return;
  busy.set(true);
  try {
    const kind = { WaterPlane: { ...w.kind.WaterPlane, ...patch } };
    burysu_set_kind(w.id, JSON.stringify(kind), coalesce);
    await waitIdle();
  } finally {
    busy.set(false);
  }
}

export function setWaterLevel(snap, level, coalesce = false) {
  editWater(snap, { level }, coalesce);
}

/** Flood or drain the scene. */
export async function toggleWater(snap) {
  busy.set(true);
  try {
    const w = firstWater(snap);
    if (w) dispatch({ cmd: 'remove_object', id: w.id });
    else addObject('water', { WaterPlane: { level: 0.35, shore: 1 } }, 0);
    await waitIdle();
  } finally {
    busy.set(false);
  }
}

// A pointer held down inside a Lab is one gesture, and one gesture is one
// undo step. The Labs debounce their sliders, so a slow drag is a stream of
// kind edits; without this, undoing a drag meant pressing undo an unknowable
// number of times. Arrow-key and typed edits never open a gesture, so they
// stay discrete — which is what a user means by them.
let gesture = false;
let gestureEdited = false;

export function beginGesture() {
  gesture = true;
  gestureEdited = false;
}

export function endGesture() {
  gesture = false;
}

/**
 * Whether an edit *scheduled now* continues the open undo step.
 *
 * Labs debounce, so this has to be asked when the slider moves, not when the
 * dispatch fires: the last edit of a drag lands after the pointer is already
 * up, and asking then would open a new step for it.
 */
export function captureCoalesce() {
  const coalescing = gesture && gestureEdited;
  if (gesture) gestureEdited = true;
  return coalescing;
}

/**
 * Fly the camera. `kind` is 'orbit', 'flyover' or 'through_valley'.
 *
 * Not an edit: it changes no document state, so there is nothing for undo to
 * take back and nothing lands in the macro transcript. Grabbing the camera
 * stops it.
 */
export function flyby(kind, seconds = 12) {
  burysu_flyby(kind, seconds);
}

export function stopFlyby() {
  burysu_flyby_stop();
}

// ---- the brush -----------------------------------------------------------
//
// The brush lives in the engine, not in the panel, because the strokes are
// captured in the viewport by the Rust side: it is the thing holding the
// pointer, so it has to be the thing that knows what the brush is loaded with.
// The panel sends settings down and reads the brush back off the snapshot, the
// same one-way flow as everything else here.

/** Radius bounds and the closed list of paint targets, from the rasterizer. */
export function brushLimits() {
  return JSON.parse(burysu_brush_limits());
}

/**
 * Set any part of the brush. Fields left out are left alone.
 *
 * The panel presents a strength and a ± toggle; the document holds one signed
 * number, because a signed number is what the mask multiplies by. Splitting it
 * for display and joining it here keeps the toggle from being a second piece of
 * state that could disagree with the slider.
 */
export function setBrush(patch) {
  const error = burysu_set_brush(JSON.stringify(patch));
  if (error) toast(error, 'error');
}

/** Erase one channel's strokes, or the whole painting. One undo step. */
export function clearPaint(target) {
  burysu_clear_paint(target ?? undefined);
}

/** The starter scenes the Create rail offers. */
export function scenePresets() {
  return JSON.parse(burysu_scene_presets());
}

/** Apply a starter scene — several commands, one undo step. */
export async function applyScenePreset(id) {
  busy.set(true);
  try {
    burysu_apply_scene_preset(id);
    await waitIdle();
  } finally {
    busy.set(false);
  }
}

/** Rewrite the first terrain's kind through a mutator (procedural edits). */
export function editTerrain(snap, mutate, coalesce = false) {
  const t = firstTerrain(snap);
  if (!t) return;
  const k = structuredClone(t.kind.Terrain);
  mutate(k);
  burysu_set_kind(t.id, JSON.stringify({ Terrain: k }), coalesce);
}

/**
 * Adopt a sky preset — its parameters *and* its sun elevation.
 *
 * With a physical atmosphere the sun's angle is what a time of day *is*: the
 * colours are not chosen, they fall out of how much air the light has come
 * through. Setting only the name gave four identical skies.
 */
export function applySkyPreset(snap, name) {
  return setSky(snap, (s) => {
    s.preset = name;
    s.params = null;
    s.sun_elevation = SKY_SUN_ELEVATION[name] ?? 52.0;
  });
}

// Mirrors `Sky::preset_sun_elevation`.
const SKY_SUN_ELEVATION = {
  'clear-day': 52.0,
  dusk: 2.5,
  night: -7.0,
  overcast: 34.0,
};

// Diagnostic-only (branch diag/webgpu-flicker-trace): same unfenced-submit
// hazard -- set_sky re-triggers write_environment()/the sky-LUT chain, same
// as applySky in SkyLab.svelte (which has its own debounce+chain since it's
// pointer-drag-driven; this one is discrete-click-only so a plain fence is
// enough).
export async function setSky(snap, mutate) {
  busy.set(true);
  try {
    const sky = structuredClone(snap.scene.sky);
    mutate(sky);
    dispatch({ cmd: 'set_sky', sky });
    await waitIdle();
  } finally {
    busy.set(false);
  }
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

/**
 * The REPL / control surface (docs/ASSISTANT.md §3): one line in — typed DSL,
 * a natural-language phrase, or a directive (undo/redo/list/help/select) —
 * one structured result out. This is the same seam an external process drives
 * the engine through (see the WebSocket bridge below).
 */
export function repl(line) {
  return JSON.parse(burysu_repl(line));
}

/** The full macro-recorder transcript as `.muse` source (newline-joined). */
export const transcript = () => burysu_transcript();
/** Start a fresh recording. */
export const clearTranscript = () => burysu_clear_transcript();

/** Download the transcript as `scene.muse`. Shared by the header and the
 * console's `save .muse`, so the two cannot drift on the file name. */
export function saveTranscript() {
  const body = transcript();
  if (!body.trim()) return;
  const blob = new Blob([body + '\n'], { type: 'text/plain' });
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = 'scene.muse';
  a.click();
  URL.revokeObjectURL(url);
}

/** Live external-control connection status, for a UI indicator. */
export const replBridge = writable({ url: null, state: 'closed' });

/**
 * Connect the engine to an external driver over WebSocket. The protocol is
 * deliberately trivial (docs/ASSISTANT.md §3):
 *   • server → engine: one REPL line per text frame (typed DSL, a phrase, or
 *     a directive like `list` / `undo` / `select 3`). A frame may hold several
 *     lines separated by newlines — each is run in order.
 *   • engine → server: one JSON frame per line — the same object `repl()`
 *     returns, plus `{ "line": <the input> }` so replies correlate to requests.
 * Reconnects with backoff so the driver can come and go.
 */
export function connectReplBridge(url, { retry = 1000 } = {}) {
  let socket;
  let closed = false;
  const open = () => {
    replBridge.set({ url, state: 'connecting' });
    socket = new WebSocket(url);
    socket.onopen = () => {
      replBridge.set({ url, state: 'open' });
      toast(`REPL bridge connected: ${url}`, 'info');
    };
    socket.onmessage = (ev) => {
      for (const line of String(ev.data).split('\n')) {
        if (!line.trim()) continue;
        let result;
        try {
          result = repl(line);
        } catch (e) {
          result = { ok: false, error: String(e?.message ?? e) };
        }
        socket.send(JSON.stringify({ line, ...result }));
      }
    };
    socket.onclose = () => {
      replBridge.set({ url, state: 'closed' });
      if (!closed) setTimeout(open, retry);
    };
    socket.onerror = () => socket.close();
  };
  open();
  return () => {
    closed = true;
    socket?.close();
  };
}
