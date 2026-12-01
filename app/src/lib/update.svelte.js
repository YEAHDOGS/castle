// Android updates are immutable, published public GitHub releases.

import { isDesktopApp } from './box.js';
import { releasedUpdate } from './release.js';

const RELEASE = 'https://api.github.com/repos/YEAHDOGS/castle/releases/latest';

// A build is uploaded some minutes after it is made, so its own upload looks newer than it.

const CHECK_EVERY_MS = 6 * 60 * 60 * 1000;
const DISMISSED_KEY = 'castle-update-dismissed';
const BUILT = typeof __CASTLE_BUILD_ID__ === 'number' ? __CASTLE_BUILD_ID__ : 0;

const isAndroidApp = () => isDesktopApp() && /Android/i.test(navigator.userAgent);

class Update {
  /** { url, published } when a newer build is out and has not been dismissed. */
  ready = $state(null);
  /**
   * How an install that was started is going: { state, got, total, why }. state is
   * downloading, installing, confirm (Android is asking) or failed. Null when none is.
   */
  progress = $state(null);

  async check() {
    this.ready = null;
    if (!BUILT || !isAndroidApp()) return;
    try {
      const res = await fetch(RELEASE, { headers: { Accept: 'application/vnd.github+json' } });
      if (!res.ok) return;
      const candidate = releasedUpdate(await res.json(), BUILT);
      if (!candidate) return;
      try {
        if (localStorage.getItem(DISMISSED_KEY) === String(candidate.published)) return;
      } catch { /* blocked storage must not block updates */ }
      this.ready = candidate;
    } catch {
      /* offline, or GitHub not reachable from here: ask again later */
    }
  }

  /**
   * Installs the newer build without leaving the app: the app's shell downloads it and
   * hands it to Android's installer (scripts/android-shell.mjs). A shell too old to do
   * that sends the download to the phone's browser instead.
   */
  async install() {
    await this.check();
    if (!this.ready) return;
    if (!window.CastleShell?.update) return this.installOutside();
    this.progress = { state: 'downloading', got: 0, total: 0, why: '' };
    window.__castleUpdate = (said) => (this.progress = said);
    window.CastleShell.update(this.ready.url);
  }

  /** The old way, kept for when the in-app install fails: the browser downloads the file. */
  installOutside() {
    if (!this.ready) return;
    this.progress = null;
    if (window.CastleShell?.open) window.CastleShell.open(this.ready.url);
    else window.open(this.ready.url, '_blank', 'noopener');
  }

  /** Not now: stays quiet until a build newer than this one is published. */
  dismiss() {
    if (!this.ready) return;
    try {
      localStorage.setItem(DISMISSED_KEY, String(this.ready.published));
    } catch {
      /* storage blocked: it will ask again next start */
    }
    this.ready = null;
    this.progress = null;
  }

  /** Checks now and every few hours. Returns the function that stops it. */
  watch() {
    this.check();
    const timer = setInterval(() => this.check(), CHECK_EVERY_MS);
    return () => clearInterval(timer);
  }
}

export const update = new Update();
