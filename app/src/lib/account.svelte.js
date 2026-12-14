// The Welcome screen's state: lib/signin.js (the steps) wired to the real castle.dogs.red, the
// person's browser, this device's storage and the app's store.

import { createCloud, enterDoor, cleanDoor, ACCOUNT_URL, personPage } from './cloud.js';
import { SignIn } from './signin.js';
import { tokens, takeReenter } from './account-store.js';
import { openOutside } from './outside.js';
import { isDesktopApp, deviceName, boxFetch } from './box.js';
import { store } from './store.svelte.js';

// Going straight into the only castle happens by itself once. If the app is back on the
// Welcome screen this soon after, something is turning it away, and it shows the list instead
// of trying again and again.
const AUTO_KEY = 'castle-auto-enter';
const AUTO_AGAIN_MS = 60_000;

function autoAllowed() {
  try {
    return Date.now() - Number(sessionStorage.getItem(AUTO_KEY) || 0) > AUTO_AGAIN_MS;
  } catch {
    return true;
  }
}

/** Marks that the app has just gone in (or been told to stay at the list) by itself. */
export function holdAuto() {
  try {
    sessionStorage.setItem(AUTO_KEY, String(Date.now()));
  } catch {
    /* storage blocked */
  }
}

class Account {
  /** What lib/signin.js says: { phase, provider, url, code, person, castles, castle, error, note }. */
  state = $state({ phase: 'welcome', provider: '', url: '', code: '', person: tokens.read()?.person || null, castles: [], castle: '', error: '', note: '' });
  /**
   * Inside the installed app the buttons sign this device in. A page in a browser has
   * castle.dogs.red for that, and the buttons are links to it.
   */
  inApp = isDesktopApp();
  site = ACCOUNT_URL;

  #signIn = new SignIn({
    cloud: createCloud(),
    // The ticket, and the session it is traded for, travel inside the sealed channel (seal.js).
    enterDoor: (door, ticket, options) => enterDoor(door, ticket, { ...options, fetch: (url, init) => boxFetch({ url: cleanDoor(door), door: true }, url, init) }),
    open: openOutside,
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    now: () => Date.now(),
    tokens,
    deviceName,
    entered: (inside) => store.enterCastle(inside),
    onChange: (state) => (this.state = state),
  });

  get signedIn() {
    return this.#signIn.signedIn;
  }

  /** Who this device is signed in as at castle.dogs.red ({ id, name, handle }), if known. */
  get person() {
    return this.state.person || tokens.read()?.person || null;
  }

  /** The person's chosen handle for castle.dogs.red/u/<handle>, or ''. */
  get handle() {
    return this.person?.handle ? String(this.person.handle) : '';
  }

  /** Opens castle.dogs.red/u/<handle> (or a section of it) in the system browser. */
  openPage(part = '', handle = this.handle) {
    return openOutside(personPage(handle, part));
  }

  /** When the Welcome screen appears: a device already signed in goes to its castles. */
  resume() {
    if (!this.inApp || !this.signedIn || this.state.phase !== 'welcome') return;
    const again = takeReenter();
    if (again) return this.#signIn.enter(again);
    const auto = autoAllowed();
    if (auto) holdAuto();
    return this.#signIn.loadCastles({ auto });
  }

  start(provider = '') {
    return this.#signIn.start(provider);
  }

  cancel() {
    this.#signIn.cancel();
  }

  again() {
    return this.#signIn.loadCastles();
  }

  enter(name) {
    holdAuto();
    return this.#signIn.enter(name);
  }

  /** Opens the sign-in page again, for someone who closed the tab. */
  openAgain() {
    return openOutside(this.state.url);
  }

  async signOut() {
    const heard = await this.#signIn.signOut();
    store.toast(heard ? 'Signed out of your Castle account on this device.' : 'Signed out here. castle.dogs.red did not answer, so it may still list this device for a while.');
  }
}

export const account = new Account();
