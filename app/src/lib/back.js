// Back: a phone's Back button, and a browser's, go up one level instead of leaving.
//
// Where Back comes from:
//   - The Android app: straight from the phone (Tauri's back-button event). No history
//     entry is involved, so nothing the WebView decides about its history can swallow it.
//     With nowhere left to go up to, Back says so once, and a second Back within a moment
//     leaves Castle (the app goes to the background, as Android apps do).
//   - A browser, the desktop app and the website's demo: the page keeps one history entry in
//     front of itself. Back pops it, which arrives here (popstate) instead of leaving; the
//     app goes up a level and puts the entry back. With nowhere to go up to, the entry stays
//     popped, so the next Back does leave. The entry is added from a tap, click or key,
//     because Chrome skips over entries a page adds before the person has touched it.
//     The demo shown inside another page's frame leaves that page's Back alone.
//
// Back is also a way someone could try to get back to what was on screen after signing out,
// or after wiping the session from the browser's storage. So before Back shows anything,
// this device must still hold the session the page was opened with, and the box is asked
// whether it still takes it (store.svelte.js: checkSession, verifySession). A page brought
// back from the browser's Back-Forward cache is checked the same way.
//
// "Up a level" is tried in this order, and the first that applies is the whole step:
//   1. a shell menu that is open (the wheel, the people menu)
//   2. a folder that is still loading: it is abandoned
//   2b. whatever Escape closes: a dialog, a preview, a menu, a rename, a selection
//   3. a step a part of the interface registered (backStep), the most recent first: an open
//      conversation, a link's drawer, a search, then a section's first view (SectionFrame)
//   4. in Storage: a search, then the folder above, then back to My Drive
//   5. any other section: Home
//
// TV remote mode has its own Back (tv.svelte.js); in a browser this stands aside while it
// is on, and in the Android app it hands Back to it.

import { store } from './store.svelte.js';
import { shell } from './shell.svelte.js';
import { tv, tvBack } from './tv.svelte.js';
import { DEFAULT_SECTION } from './sections.js';
import { SHOWCASE } from './showcase.js';
import { isDesktopApp } from './box.js';

const STORAGE = 'storage';
const TOP_VIEW = 'drive';
const LEAVING = 'Back again to leave Castle';
const LEAVE_WITHIN_MS = 2500; // the Android app: a second Back this soon after LEAVING leaves
const BOX_KEY = 'castle-box-v1'; // box.js keeps the signed-in box under this name
// Events that count as the person using the page, so an entry added from them is one Chrome keeps.
const USES = ['click', 'keydown', 'pointerup'];

/** @type {(() => boolean)[]} */
const steps = [];
/** Asked after every other step: a section's way back to its first view (SectionFrame). */
/** @type {(() => boolean)[]} */
const lastSteps = [];

/**
 * Registers a way to go up a level: `step` returns true when it did. The most recently
 * registered is asked first; steps registered with `last` are asked after all the others,
 * whatever order the parts of the interface started in. Returns the function that removes it.
 * @param {() => boolean} step
 * @param {{ last?: boolean }} [options]
 */
export function backStep(step, { last = false } = {}) {
  const list = last ? lastSteps : steps;
  list.push(step);
  return () => {
    const at = list.indexOf(step);
    if (at >= 0) list.splice(at, 1);
  };
}

/**
 * Sends the Escape the keyboard would, and says whether anything took it. It is sent as a
 * typed key, not a controller's B: B in Storage also means "up a folder" (keys.js), and it
 * takes the key even at the top, which would leave Back with nowhere to go from there.
 */
function escapeTook() {
  if (typeof document === 'undefined') return false;
  const target = document.activeElement || document.body;
  const event = new KeyboardEvent('keydown', { key: 'Escape', bubbles: true, cancelable: true, composed: true });
  return !target.dispatchEvent(event);
}

/** Goes up one level. False when there is nowhere to go up to. */
export function goBack() {
  if (shell.wheelOpen || shell.userMenuOpen) {
    shell.wheelOpen = false;
    shell.userMenuOpen = false;
    return true;
  }
  if (store.cancelLoad()) return true;
  if (escapeTook()) return true;
  for (const list of [steps, lastSteps]) {
    for (let i = list.length - 1; i >= 0; i--) {
      if (list[i]()) return true;
    }
  }
  if (shell.section === STORAGE) {
    if (store.query) {
      store.setQuery('');
      return true;
    }
    if (store.browsing && store.path.length > 1) {
      store.goUp();
      return true;
    }
    if (store.view !== TOP_VIEW) {
      store.setView(TOP_VIEW);
      return true;
    }
  }
  if (shell.section !== DEFAULT_SECTION) {
    shell.goHome();
    return true;
  }
  return false;
}

/**
 * Whether Back may show anything at all: this device still holds its session. When it
 * does not, the page has already started dropping everything (store.lostSession).
 */
function mayGoBack() {
  if (!store.checkSession()) return false;
  store.verifySession();
  return true;
}

const inAndroidApp = () => isDesktopApp() && typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent);

/**
 * The Android app: Back comes from the phone. Returns the function that stops listening.
 */
function watchPhoneBack() {
  let listener = null;
  let stopped = false;
  let leaveAsked = 0;

  const leave = async () => {
    if (window.CastleShell?.leave) return window.CastleShell.leave(); // to the background (android-shell.mjs)
    try {
      const { exit } = await import('@tauri-apps/api/app');
      await exit(0);
    } catch {
      /* nothing to leave with: Back stays in Castle */
    }
  };

  const onPhoneBack = () => {
    if (!mayGoBack()) return;
    if (tv.on) {
      tvBack();
      return;
    }
    if (goBack()) {
      leaveAsked = 0;
      return;
    }
    if (Date.now() - leaveAsked < LEAVE_WITHIN_MS) {
      leaveAsked = 0;
      leave();
      return;
    }
    leaveAsked = Date.now();
    store.toast(LEAVING);
  };

  import('@tauri-apps/api/app')
    .then(({ onBackButtonPress }) => onBackButtonPress(onPhoneBack))
    .then((handle) => {
      if (stopped) handle.unregister();
      else listener = handle;
    })
    .catch(() => {
      /* an app built before the back-button event: the WebView's own Back stays */
    });

  return () => {
    stopped = true;
    listener?.unregister();
  };
}

/**
 * A browser, the desktop app and the website's demo: Back pops the entry kept in front of
 * the page. Returns the function that stops listening.
 *
 * The entry is added at the first tap or key, not at once: a link that connects the app
 * (#connect=<token>) is wiped from the address after the page starts, and an entry added
 * before that would keep a copy of it in the history.
 */
function watchHistoryBack() {
  // After a reload the page may already stand on its own entry.
  let armed = history.state?.castleBack === true;
  let address = '';

  const arm = () => {
    if (armed || tv.on) return;
    armed = true;
    history.pushState({ castleBack: true }, '', address || location.href);
  };
  const onUse = (event) => {
    if (!event.isTrusted) return; // not the Escape this module sends itself
    if (armed) address = location.href; // the app may have changed it since (/demo)
    else arm();
  };
  const onBack = (event) => {
    if (tv.on) return;
    // Forward, back onto the entry: nothing to undo.
    if (event.state?.castleBack) {
      armed = true;
      return;
    }
    armed = false;
    if (!mayGoBack()) return;
    if (goBack()) arm();
    else store.toast(LEAVING);
  };

  window.addEventListener('popstate', onBack);
  for (const type of USES) window.addEventListener(type, onUse, true);
  return () => {
    window.removeEventListener('popstate', onBack);
    for (const type of USES) window.removeEventListener(type, onUse, true);
  };
}

/**
 * Checks the session whenever the page is shown again without starting over: brought back
 * from the Back-Forward cache, the app or tab brought to the front, or the stored session
 * changed in another tab (or wiped). Returns the function that stops listening.
 */
function watchPageShown() {
  const onShow = (event) => {
    if (!event.persisted) return;
    // A page that was emptied to sign out, kept by the browser anyway: start it again.
    if (store.wiping) {
      location.reload();
      return;
    }
    store.verifySession({ now: true });
  };
  const onVisible = () => {
    if (document.visibilityState === 'visible') store.verifySession();
  };
  const onStorage = (event) => {
    if (event.key === null || event.key === BOX_KEY) store.checkSession();
  };
  window.addEventListener('pageshow', onShow);
  document.addEventListener('visibilitychange', onVisible);
  window.addEventListener('storage', onStorage);
  return () => {
    window.removeEventListener('pageshow', onShow);
    document.removeEventListener('visibilitychange', onVisible);
    window.removeEventListener('storage', onStorage);
  };
}

/** Starts listening for Back, and for the page being shown again. Returns the function that stops it. */
export function watchBack() {
  if (typeof window === 'undefined') return () => {};
  const stopShown = watchPageShown();
  let stopBack = () => {};
  if (inAndroidApp()) stopBack = watchPhoneBack();
  else if (!(SHOWCASE && window.top !== window)) stopBack = watchHistoryBack();
  return () => {
    stopShown();
    stopBack();
  };
}
