// Back: a phone's Back button, and a browser's, go up one level instead of leaving.
//
// The page keeps one history entry in front of itself. Back pops it, which arrives here
// (popstate) instead of leaving the page; the app goes up a level and puts the entry back.
// With nowhere left to go up to, the entry stays popped, so the next Back does leave. In
// the Android app that is what closes it.
//
// "Up a level" is tried in this order, and the first that applies is the whole step:
//   1. a shell menu that is open (the wheel, the people menu)
//   2. a folder that is still loading: it is abandoned
//   2b. whatever Escape closes: a dialog, a preview, a menu, a rename, a selection
//   3. a step a part of the interface registered (SectionFrame: back to a section's first view)
//   4. in Storage: a search, then the folder above, then back to My Drive
//   5. any other section: Home
//
// TV remote mode has its own Back (tv.svelte.js) and this stands aside while it is on.

import { store } from './store.svelte.js';
import { shell } from './shell.svelte.js';
import { tv } from './tv.svelte.js';
import { DEFAULT_SECTION } from './sections.js';
import { SHOWCASE } from './showcase.js';

const STORAGE = 'storage';
const TOP_VIEW = 'drive';
const LEAVING = 'Back again to leave Castle';

/** @type {(() => boolean)[]} */
const steps = [];

/**
 * Registers a way to go up a level: `step` returns true when it did. The most recently
 * registered is asked first. Returns the function that removes it.
 * @param {() => boolean} step
 */
export function backStep(step) {
  steps.push(step);
  return () => {
    const at = steps.indexOf(step);
    if (at >= 0) steps.splice(at, 1);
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
  for (let i = steps.length - 1; i >= 0; i--) {
    if (steps[i]()) return true;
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
 * Starts listening for Back. Returns the function that stops it.
 *
 * The entry in front of the page is added at the first tap or key, not at once: a link that
 * connects the app (#connect=<token>) is wiped from the address after the page starts, and
 * an entry added before that would keep a copy of it in the history.
 */
export function watchBack() {
  if (typeof window === 'undefined' || SHOWCASE) return () => {};
  let armed = false;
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
  const onBack = () => {
    if (tv.on) return;
    armed = false;
    if (goBack()) arm();
    else store.toast(LEAVING);
  };

  window.addEventListener('popstate', onBack);
  window.addEventListener('pointerdown', onUse, true);
  window.addEventListener('keydown', onUse, true);
  return () => {
    window.removeEventListener('popstate', onBack);
    window.removeEventListener('pointerdown', onUse, true);
    window.removeEventListener('keydown', onUse, true);
  };
}
