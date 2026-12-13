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

/** True for an address another site lives at: https, and nothing but address characters. */
export const isWebPage = (url) => typeof url === 'string' && url.length <= 2048 && /^https:\/\/[^\s"'<>\\]+$/.test(url);

/**
 * Opens any https page (a court's case page, a store's product) in the person's own browser:
 * the phone's (Chrome, or whatever it uses for links), the computer's default one, or a new
 * tab. Never inside the app, where another site would take the app's own window over.
 */
export async function openLink(url) {
  if (!isWebPage(url) || typeof window === 'undefined') return false;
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
      await invoke('open_web_page', { url });
      return true;
    } catch {
      return false;
    }
  }
  window.open(url, '_blank', 'noopener');
  return true;
}

/**
 * In the apps, a link to another site opens in the browser, wherever in Castle it is: the
 * Android app's web view would otherwise load it in place of Castle, with no way back. In a
 * browser a link with target=_blank already opens a tab, so nothing changes there.
 */
export function keepLinksOutside() {
  if (typeof window === 'undefined' || !(window.CastleShell?.open || isDesktopApp())) return;
  document.addEventListener(
    'click',
    (e) => {
      if (e.defaultPrevented || e.button !== 0) return;
      const a = e.target instanceof Element ? e.target.closest('a[href]') : null;
      if (!a || a.hasAttribute('download')) return;
      const url = a.href;
      if (!/^https?:/i.test(url) || new URL(url).origin === location.origin) return;
      e.preventDefault();
      openLink(url);
    },
    true,
  );
}
