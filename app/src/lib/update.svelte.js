// Updates: whether a newer build of the installed app has been published, and how to get it.
//
// Only the installed apps ask. Castle in a browser is served by the box, so it is always
// the build the box has. The Android app is a rolling build: every change that passes its
// build replaces one file on the `latest` release, so "newer" means that file was uploaded
// after this build was made. The answer comes from GitHub's public release list; nothing
// about this device or its box is sent.

import { isDesktopApp } from './box.js';

const RELEASE = 'https://api.github.com/repos/YEAHDOGS/castle/releases/tags/latest';
const ANDROID_FILE = 'castle-android-latest.apk';
// A build is uploaded some minutes after it is made, so its own upload looks newer than it.
const OWN_UPLOAD_MS = 2 * 60 * 60 * 1000;
const CHECK_EVERY_MS = 6 * 60 * 60 * 1000;
const DISMISSED_KEY = 'castle-update-dismissed';
const BUILT = typeof __CASTLE_BUILT__ === 'number' ? __CASTLE_BUILT__ : 0;

const isAndroidApp = () => isDesktopApp() && /Android/i.test(navigator.userAgent);

class Update {
  /** { url, published } when a newer build is out and has not been dismissed. */
  ready = $state(null);

  async check() {
    if (!BUILT || !isAndroidApp()) return;
    try {
      const res = await fetch(RELEASE, { headers: { Accept: 'application/vnd.github+json' } });
      if (!res.ok) return;
      const file = (await res.json()).assets?.find((a) => a.name === ANDROID_FILE);
      const published = Date.parse(file?.updated_at || '');
      if (!file || !published || published <= BUILT + OWN_UPLOAD_MS) return;
      if (localStorage.getItem(DISMISSED_KEY) === String(published)) return;
      this.ready = { url: file.browser_download_url, published };
    } catch {
      /* offline, or GitHub not reachable from here: ask again later */
    }
  }

  /** Starts the download. Android's own installer takes over once it is on the phone. */
  install() {
    if (!this.ready) return;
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
  }

  /** Checks now and every few hours. Returns the function that stops it. */
  watch() {
    this.check();
    const timer = setInterval(() => this.check(), CHECK_EVERY_MS);
    return () => clearInterval(timer);
  }
}

export const update = new Update();
