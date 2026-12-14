// Finding the person's Castle box on their Tailscale network, with nothing typed.
//
// The installed apps (desktop and Android) ask Tailscale's own name server for "castle"
// (app/src-tauri/src/tailnet.rs): it answers the box's full tailnet name, which its HTTPS
// certificate is for. Each one found must say at /api/v1/hello that it is Castle. An older
// Android app without that asks the phone (window.CastleFind, app/scripts/android-watch.mjs).
// In a plain browser there is nothing to ask, and this answers null.

import { isDesktopApp, probeBox } from './box.js';

const WAIT_MS = 15_000;

/** Resolves to [{ url, name, answers }] of the Castle boxes Tailscale names, or null where the device cannot look. */
export async function findOnTailnet() {
  let named = null;
  if (isDesktopApp()) {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      named = await invoke('tailnet_find');
    } catch {
      named = await askThePhone();
    }
  } else {
    named = await askThePhone();
  }
  if (!Array.isArray(named)) return null;
  // Found by name but not answering is still listed: it says what is in the way.
  return Promise.all(named.map(async (box) => ({ ...box, answers: !!(await probeBox(box.url)) })));
}

function askThePhone() {
  const finder = typeof window !== 'undefined' ? window.CastleFind : null;
  if (!finder?.find) return Promise.resolve(null);
  return new Promise((resolve) => {
    const done = (list) => {
      clearTimeout(timer);
      window.__castleFound = null;
      resolve(Array.isArray(list) ? list : []);
    };
    const timer = setTimeout(() => done([]), WAIT_MS);
    window.__castleFound = done;
    try {
      finder.find();
    } catch {
      done([]);
    }
  });
}

/**
 * Opens Tailscale so the person can switch it on or sign in: the Tailscale app, or where to get
 * it. Resolves true when the app itself opened, false when its download or store page did, and
 * null where nothing can be opened (a plain browser).
 */
export async function openTailscale() {
  const finder = typeof window !== 'undefined' ? window.CastleFind : null;
  if (finder?.openTailscale) {
    try {
      return !!finder.openTailscale();
    } catch {
      return null;
    }
  }
  if (!isDesktopApp()) return null;
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    return await invoke('tailscale_open');
  } catch {
    return null;
  }
}
