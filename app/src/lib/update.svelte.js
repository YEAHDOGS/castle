// Updates are immutable, published public GitHub releases: android-N for the Android app,
// windows-N for the Windows app (the Windows shell downloads, checks and runs the installer).

import { isDesktopApp } from './box.js';
import { releasedUpdate, newestUpdate, entryScriptSrc } from './release.js';
import { SHOWCASE } from './showcase.js';

const RELEASE = 'https://api.github.com/repos/YEAHDOGS/castle/releases/latest';
/** Windows builds are never marked latest (Android's are), so Windows reads the newest few. */
const RELEASES = 'https://api.github.com/repos/YEAHDOGS/castle/releases?per_page=30';

const CHECK_EVERY_MS = 6 * 60 * 60 * 1000;
/** How long Android's install question may be gone before the page offers Install again. */
const CONFIRM_GONE_MS = 2000;
const DISMISSED_KEY = 'castle-update-dismissed';
const BUILT = typeof __CASTLE_BUILD_ID__ === 'number' ? __CASTLE_BUILD_ID__ : 0;

export const isAndroidApp = () => isDesktopApp() && /Android/i.test(navigator.userAgent);
export const isWindowsApp = () => isDesktopApp() && /Windows/i.test(navigator.userAgent);
const isDemoPage = () => typeof location !== 'undefined' && (location.pathname === '/demo' || location.pathname.startsWith('/demo/'));
/** The installed or web app that checks for updates: 'android', 'windows', 'desktop', 'web', or '' in demo/showcase. */
export const updateKind = () => {
  if (isAndroidApp()) return BUILT ? 'android' : '';
  if (isWindowsApp()) return 'windows';
  if (isDesktopApp()) return 'desktop';
  return SHOWCASE || isDemoPage() ? '' : 'web';
};

class Update {
  /** This build's number (android-N or windows-N), 0 for a build made by hand. */
  built = BUILT;
  /** { url, published, page } when a newer build is out, dismissed or not (Home shows it). */
  latest = $state(null);
  /** The same, for the notice at the top: null once dismissed. */
  ready = $state(null);
  /** When GitHub last answered, and whether it is being asked now. */
  checkedAt = $state(0);
  checking = $state(false);
  /** Why the last check did not get an answer, for Home. Empty when it did. */
  problem = $state('');
  /**
   * How an install that was started is going: { state, got, total, why }. state is
   * downloading, permission (Android's "install unknown apps" switch is open), blocked (it
   * was left off), installing, confirm (Android is asking) or failed. Null when none is.
   */
  progress = $state(null);
  /** Stops listening to the Windows shell's castle-update events. */
  unlisten = null;

  async check() {
    const kind = updateKind();
    if (!kind) return;
    this.checking = true;
    try {
      if (kind === 'web' && typeof document !== 'undefined' && typeof location !== 'undefined') {
        const runningSrc = document.querySelector('script[type="module"][src]')?.getAttribute('src') || '';
        if (runningSrc) {
          try {
            const pageRes = await fetch(new URL('./', location.href).href, { cache: 'no-store', signal: AbortSignal.timeout(10000) });
            if (pageRes.ok) {
              const servedSrc = entryScriptSrc(await pageRes.text());
              if (servedSrc && servedSrc !== runningSrc) {
                const candidate = { kind: 'reload', url: location.href, page: location.href, published: 'latest', size: 0, sha256: '', sums: '', sig: '' };
                this.problem = '';
                this.checkedAt = Date.now();
                this.latest = candidate;
                this.ready = !dismissed(candidate) ? candidate : null;
                return;
              }
            }
          } catch {
            /* fall through to release check */
          }
        }
      }
      const res = await fetch(kind === 'android' ? RELEASE : RELEASES, { cache: 'no-store', signal: AbortSignal.timeout(15000), headers: { Accept: 'application/vnd.github+json' } });
      if (!res.ok) {
        this.problem = `GitHub answered ${res.status}`;
        return;
      }
      const answer = await res.json();
      let candidate = null;
      if (kind === 'windows') {
        // A computer that hosts a castle takes only promoted, signed builds (release.js).
        const hosting = await hostsCastle();
        candidate = newestUpdate(answer, BUILT, kind, { hosting });
      } else if (kind === 'web') {
        const found = newestUpdate(answer, BUILT, 'box');
        if (found) candidate = { ...found, kind: 'box' };
      } else if (kind === 'desktop') {
        const found = newestUpdate(answer, BUILT, 'box');
        if (found) {
          candidate = { ...found, kind: 'desktop' };
        } else {
          const tagged = (Array.isArray(answer) ? answer : []).find((r) => r && r.draft === false && typeof r.tag_name === 'string' && r.tag_name.startsWith('v') && r.html_url);
          if (tagged) {
            candidate = { kind: 'desktop', url: tagged.html_url, page: tagged.html_url, published: tagged.tag_name.slice(1), size: 0, sha256: '', sums: '', sig: '' };
          }
        }
      } else {
        candidate = releasedUpdate(answer, BUILT, kind);
      }
      this.problem = '';
      this.checkedAt = Date.now();
      this.latest = candidate;
      this.ready = candidate && !dismissed(candidate) ? candidate : null;
      // Nothing newer is out: a download kept from an earlier update is not needed any more.
      if (!candidate && !this.progress) window.CastleShell?.forget?.();
    } catch {
      /* offline, or GitHub not reachable from here: ask again later */
      this.problem = 'GitHub could not be reached';
    } finally {
      this.checking = false;
    }
  }

  reload() {
    if (typeof window !== 'undefined') window.location.reload();
  }

  /**
   * Installs the newer build without leaving the app: the app's shell downloads it, keeps
   * it, and hands it to Android's installer (scripts/android-shell.mjs). A file it already
   * kept is not downloaded again. A shell too old to do that sends the download to the
   * phone's browser instead. Web and non-Windows desktop open the release or reload.
   */
  async install() {
    await this.check();
    if (!this.latest) return;
    if (this.latest.kind === 'reload') {
      this.reload();
      return;
    }
    if (this.latest.kind === 'box') {
      window.open(this.latest.page, '_blank', 'noopener');
      return;
    }
    if (this.latest.kind === 'desktop') return this.installOutside();
    if (updateKind() === 'windows') return this.installOnWindows(this.latest);
    if (!window.CastleShell?.update) return this.installOutside();
    this.progress = { state: 'downloading', got: 0, total: 0, why: '' };
    window.__castleUpdate = (said) => (this.progress = said);
    window.CastleShell.update(this.latest.url);
  }

  /**
   * Windows: the shell downloads the installer, checks its SHA-256 against GitHub's, stops
   * the box, runs the installer and closes; the installer opens Castle again when it is done
   * (src-tauri/src/update.rs). It says how far it is through castle-update events.
   */
  async installOnWindows(build) {
    if (this.progress && this.progress.state !== 'failed') return;
    this.progress = { state: 'downloading', got: 0, total: build.size, why: '' };
    try {
      const { listen } = await import('@tauri-apps/api/event');
      const { invoke } = await import('@tauri-apps/api/core');
      this.unlisten?.();
      this.unlisten = await listen('castle-update', (e) => (this.progress = e.payload));
      await invoke('install_update', { url: build.url, size: build.size, sha256: build.sha256, sums: build.sums || null, sig: build.sig || null });
    } catch (e) {
      this.progress = { state: 'failed', got: 0, total: 0, why: String(e?.message || e) };
    }
  }

  /** The old way, kept for when the in-app install fails: the browser downloads the file. */
  async installOutside() {
    await this.check();
    if (!this.latest) return;
    this.progress = null;
    if (updateKind() === 'windows' || updateKind() === 'desktop') {
      const { invoke } = await import('@tauri-apps/api/core');
      return invoke('open_update_page', { url: this.latest.url }).catch(() => window.open(this.latest.url, '_blank', 'noopener'));
    }
    if (window.CastleShell?.open) window.CastleShell.open(this.latest.url);
    else window.open(this.latest.url, '_blank', 'noopener');
  }

  /** Not now: the notice stays quiet until a build newer than this one is published. */
  dismiss() {
    if (!this.ready) return;
    try {
      localStorage.setItem(DISMISSED_KEY, String(this.ready.published));
    } catch {
      /* storage blocked: it will ask again next start */
    }
    this.ready = null;
    if (this.progress?.state !== 'downloading') this.progress = null;
  }

  /**
   * Castle is in front again. Coming back from Android's "install unknown apps" switch, the
   * install goes on with the file already downloaded. Coming back from Android's install
   * question without an answer reaching the page, Install is offered again.
   */
  resumed() {
    const state = this.progress?.state;
    if (state === 'permission') {
      // Still not allowed: say so and wait for a tap, rather than open the switch again.
      if (window.CastleShell?.canInstall?.() === false) this.progress = { state: 'blocked', got: 0, total: 0, why: '' };
      else this.install();
    } else if (state === 'confirm') {
      setTimeout(() => {
        if (this.progress?.state === 'confirm' && document.visibilityState === 'visible') this.progress = null;
      }, CONFIRM_GONE_MS);
    }
  }

  /** Checks now and every few hours. Returns the function that stops it. */
  watch() {
    this.check();
    const timer = setInterval(() => this.check(), CHECK_EVERY_MS);
    const onShow = () => document.visibilityState === 'visible' && this.resumed();
    document.addEventListener('visibilitychange', onShow);
    return () => {
      clearInterval(timer);
      document.removeEventListener('visibilitychange', onShow);
    };
  }
}

/**
 * Whether the Castle service runs a castle on this Windows computer (src-tauri host_here.rs).
 * When that cannot be told it is taken as yes: only promoted, signed builds are offered.
 */
async function hostsCastle() {
  try {
    const { invoke } = await import('@tauri-apps/api/core');
    const state = await invoke('host_state');
    return state && typeof state === 'object' ? state.service !== false : true;
  } catch {
    return true;
  }
}

function dismissed(candidate) {
  try {
    return localStorage.getItem(DISMISSED_KEY) === String(candidate.published);
  } catch {
    return false; /* blocked storage must not block updates */
  }
}

export const update = new Update();

const MB = 1024 * 1024;

/** How far an install is, in words for the notice and Home. Empty when there is nothing to say. */
export function progressWords(going) {
  if (!going) return '';
  if (going.state === 'downloading') {
    if (!(going.total > 0)) return 'DOWNLOADING';
    const percent = Math.min(100, Math.round((going.got / going.total) * 100));
    return `DOWNLOADING ${percent}% · ${(going.got / MB).toFixed(0)} OF ${(going.total / MB).toFixed(0)} MB`;
  }
  if (going.state === 'permission') return 'TURN ON ALLOW FROM THIS SOURCE, THEN COME BACK';
  if (going.state === 'blocked') return 'CASTLE MAY NOT INSTALL APPS YET';
  if (going.state === 'checking') return 'CHECKING THE DOWNLOAD';
  if (going.state === 'restarting') return 'INSTALLING. CASTLE CLOSES AND OPENS AGAIN';
  if (going.state === 'installing') return 'INSTALLING. CASTLE WILL CLOSE: OPEN IT AGAIN';
  if (going.state === 'confirm') return 'ANDROID IS ASKING: TAP UPDATE';
  return '';
}

/** 0 to 100, for the bar under the words. */
export function progressPercent(going) {
  if (!going) return 0;
  if (going.state !== 'downloading') return 100;
  return going.total > 0 ? Math.min(100, Math.round((going.got / going.total) * 100)) : 0;
}
