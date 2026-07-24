// Autosave + crash recovery (FR-DOC-2): the scene is written to OPFS every
// 60 s, on tab-hide, and on page-hide; a launch after an unclean exit offers
// to restore. OPFS is origin-private, so nothing leaves the machine.

import { writable } from 'svelte/store';
import { burysu_save, burysu_load } from '../pkg/burysu.js';
import { toast } from './engine.js';

const AUTOSAVE_FILE = 'autosave.burysu';
const CLEAN_EXIT_KEY = 'burysu-clean-exit';
const AUTOSAVE_INTERVAL_MS = 60_000;

/** { mtime: number } when a recoverable autosave exists, else null. */
export const recovery = writable(null);

let lastSaved = '';
let recoveredJson = null;

async function opfsRoot() {
  if (!navigator.storage?.getDirectory) return null;
  try {
    return await navigator.storage.getDirectory();
  } catch {
    return null;
  }
}

export async function autosaveNow() {
  const json = burysu_save();
  if (!json || json === lastSaved) return;
  const root = await opfsRoot();
  if (!root) return;
  try {
    const handle = await root.getFileHandle(AUTOSAVE_FILE, { create: true });
    const writable = await handle.createWritable();
    await writable.write(json);
    await writable.close();
    lastSaved = json;
  } catch (e) {
    console.warn('autosave failed:', e);
  }
}

/** Call once after the engine boots. */
export async function startPersistence() {
  // Unclean previous exit + an autosave on disk ⇒ offer recovery.
  const cleanExit = localStorage.getItem(CLEAN_EXIT_KEY) === '1';
  localStorage.removeItem(CLEAN_EXIT_KEY);
  const root = await opfsRoot();
  if (root) {
    try {
      const handle = await root.getFileHandle(AUTOSAVE_FILE);
      const file = await handle.getFile();
      if (!cleanExit && file.size > 0) {
        recoveredJson = await file.text();
        recovery.set({ mtime: file.lastModified });
      }
    } catch {
      /* no autosave yet */
    }
  }

  setInterval(autosaveNow, AUTOSAVE_INTERVAL_MS);
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'hidden') autosaveNow();
  });
  window.addEventListener('pagehide', () => {
    localStorage.setItem(CLEAN_EXIT_KEY, '1');
    autosaveNow(); // best effort — OPFS writes usually complete on pagehide
  });
}

export function restoreAutosave() {
  if (!recoveredJson) return;
  try {
    burysu_load(recoveredJson);
    toast('Session restored');
  } catch (e) {
    toast(`Restore failed: ${e}`, 'error');
  }
  recovery.set(null);
  recoveredJson = null;
}

export async function discardAutosave() {
  recovery.set(null);
  recoveredJson = null;
  const root = await opfsRoot();
  try {
    await root?.removeEntry(AUTOSAVE_FILE);
  } catch {
    /* already gone */
  }
}
