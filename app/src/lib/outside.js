// Opening an address outside the app, in the person's own browser.
//
// The desktop app asks its shell (src-tauri, open_castle_page: Castle's own sites only, the
// way the tunnel's sign-in page opens). The Android app asks its own shell
// (scripts/android-shell.mjs, CastleShell.open). A page in a browser opens a new tab.

import { isDesktopApp } from './box.js';

const CASTLE_SITES = ['https://c.dogs.red/', 'https://castle.dogs.red/'];

/** True for an address on Castle's own sites: the only ones the shell will open. */
export const isCastlePage = (url) => typeof url === 'string' && CASTLE_SITES.some((site) => url.startsWith(site));

/**
 * Opens `url` in the browser. Resolves to whether it opened, as far as the app can tell: a
 * caller that needs the page seen shows the address when it did not.
 */
export async function openOutside(url) {
  if (!isCastlePage(url) || typeof window === 'undefined') return false;
  if (window.CastleShell?.open) {
    try {
      window.CastleShell.open(url);
      return true;
    } catch {
      return false;
    }
  }
  if (isDesktopApp()) {
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('open_castle_page', { url });
      return true;
    } catch {
      return false;
    }
  }
  window.open(url, '_blank', 'noopener'); // answers null with noopener even when the tab opened
  return true;
}
