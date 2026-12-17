// Signing the app in with a Castle account: the steps, as one small machine.
//
// The app never shows a password, an email or a token. A button on the Welcome screen:
//   1. asks castle.dogs.red for a pair of codes for this device (cloud.deviceStart),
//   2. opens the person's own browser at the page for it (with &provider=… for Google, Apple
//      or Facebook; without, the page shows the whole sign-in, email or username included),
//   3. asks every few seconds whether they have finished there (cloud.devicePoll),
//   4. keeps the app token it is handed, in the app's own storage,
//   5. asks which castles they are in (cloud.me) and shows the list (straight in when one),
//   6. trades a ticket from castle.dogs.red (cloud.enter) and this device's own proof for a
//      session at that castle's own door (enterDoor), and hands that to the app (`entered`).
//      A device the castle has not allowed yet is told what to do, and the list stays.
//
// Everything it needs from outside is passed in, so the whole of it runs in a test with a
// pretend castle.dogs.red (signin.test.js). The Welcome screen reads `state` (lib/account.svelte.js).
//
// state.phase:
//   'welcome'   the buttons                     'waiting'   "Finish signing in in your browser"
//   'starting'  asking for the codes            'loading'   asking who this is
//   'picking'   the list of castles             'entering'  going through a castle's door
//   'entered'   done: the app runs against the castle

import { CloudError, WORDS, linkAddress } from './cloud.js';

const DEFAULT_INTERVAL_S = 3;
const DEFAULT_EXPIRES_S = 600;
const MIN_INTERVAL_S = 1;
/** Polls in a row with no answer before the sign-in gives up and says so. */
const MISSES_ALLOWED = 4;

export const SIGNIN_WORDS = {
  expired: 'That sign-in ran out of time. Try again.',
  denied: 'The sign-in was cancelled in the browser.',
  noBrowser: 'The browser did not open. Open this address on any device to finish signing in:',
  none: 'Joining someone’s? Ask them for an invite link.',
};

const STATUS_WORDS = { pending: 'Waiting for the owner to approve', denied: 'The owner said no' };

/** What a castle in the list says under its name, or '' when it can be opened. */
export const castleNote = (castle) => (castle.status === 'approved' ? '' : STATUS_WORDS[castle.status] || 'Not open to you');

const fresh = () => ({ phase: 'welcome', provider: '', url: '', code: '', person: null, castles: [], castle: '', error: '', note: '' });

export class SignIn {
  /**
   * @param {object} deps
   * @param {ReturnType<import('./cloud.js').createCloud>} deps.cloud
   * @param {(door: string, ticket: string, options: object) => Promise<object>} deps.enterDoor
   * @param {(url: string) => Promise<boolean> | boolean} deps.open opens the person's browser; false when it could not
   * @param {(ms: number) => Promise<void>} deps.sleep
   * @param {() => number} deps.now
   * @param {{ read: () => ({ token: string, person?: object } | null), write: (v: object) => void, clear: () => void }} deps.tokens
   * @param {() => string} deps.deviceName
   * @param {(entered: object) => Promise<void> | void} deps.entered the app takes the door session from here
   * @param {(state: object) => void} [deps.onChange]
   */
  constructor(deps) {
    this.deps = deps;
    this.state = fresh();
    this.run = 0; // each start, cancel or sign-out ends whatever was waiting before it
  }

  set(change) {
    this.state = { ...this.state, ...change };
    this.deps.onChange?.(this.state);
  }

  get signedIn() {
    return !!this.deps.tokens.read()?.token;
  }

  /** Back to the buttons, saying why when there is something to say. */
  toWelcome(error = '') {
    this.run++;
    this.set({ ...fresh(), error });
  }

  /**
   * A button on the Welcome screen. `provider` is 'google', 'apple', 'facebook', or '' for
   * the page's own sign-in (email or username, and password).
   */
  async start(provider = '') {
    const run = ++this.run;
    const live = () => run === this.run;
    this.set({ ...fresh(), phase: 'starting', provider });
    let begun;
    try {
      begun = await this.deps.cloud.deviceStart(this.deps.deviceName());
    } catch (err) {
      if (live()) this.toWelcome(wordsOf(err));
      return;
    }
    if (!live()) return;
    if (!begun?.device_code || !begun?.url) return this.toWelcome(WORDS.failed);
    const url = linkAddress(begun.url, provider);
    this.set({ phase: 'waiting', url, code: begun.user_code || '' });
    let opened = false;
    try {
      opened = (await this.deps.open(url)) !== false;
    } catch {
      opened = false;
    }
    if (!live()) return;
    if (!opened) this.set({ note: SIGNIN_WORDS.noBrowser });

    const every = Math.max(MIN_INTERVAL_S, Number(begun.interval) || DEFAULT_INTERVAL_S) * 1000;
    const until = this.deps.now() + (Number(begun.expires_in) || DEFAULT_EXPIRES_S) * 1000;
    let misses = 0;
    while (live()) {
      await this.deps.sleep(every);
      if (!live()) return;
      if (this.deps.now() >= until) return this.toWelcome(SIGNIN_WORDS.expired);
      let answer;
      try {
        answer = await this.deps.cloud.devicePoll(begun.device_code);
      } catch (err) {
        if (!live()) return;
        // A code castle.dogs.red no longer knows has run out or been used.
        if (err.kind === 'missing') return this.toWelcome(SIGNIN_WORDS.expired);
        if (err.kind === 'refused') return this.toWelcome(SIGNIN_WORDS.denied);
        if (++misses >= MISSES_ALLOWED) return this.toWelcome(wordsOf(err));
        continue; // a dropped connection for a moment: ask again
      }
      if (!live()) return;
      misses = 0;
      if (answer.status === 'approved' && answer.token) {
        this.deps.tokens.write({ token: answer.token, person: answer.person || null });
        this.set({ person: answer.person || null, url: '', code: '', note: '' });
        return this.loadCastles({ auto: true });
      }
      if (answer.status === 'expired') return this.toWelcome(SIGNIN_WORDS.expired);
      if (answer.status === 'denied' || answer.status === 'cancelled') return this.toWelcome(SIGNIN_WORDS.denied);
      // 'pending', or anything this version does not know: keep asking until it runs out.
    }
  }

  /** Cancel, on the waiting screen: stops asking. The code runs out by itself at castle.dogs.red. */
  cancel() {
    this.toWelcome();
  }

  /**
   * Asks castle.dogs.red who this is and which castles they are in, with the token this device
   * keeps. `auto`: go straight in when there is exactly one castle and it is open to them.
   * With no token it is the Welcome screen.
   */
  async loadCastles({ auto = false } = {}) {
    const kept = this.deps.tokens.read();
    if (!kept?.token) return this.toWelcome();
    const run = ++this.run;
    const live = () => run === this.run;
    this.set({ phase: 'loading', error: '', note: '', person: this.state.person || kept.person || null });
    let answer;
    try {
      answer = await this.deps.cloud.me(kept.token);
    } catch (err) {
      if (!live()) return;
      if (err.kind === 'signed-out') {
        this.deps.tokens.clear();
        return this.toWelcome(WORDS.signedOut);
      }
      // No answer: still signed in. The list shows what went wrong, with Try again.
      return this.set({ phase: 'picking', castles: [], error: wordsOf(err) });
    }
    if (!live()) return;
    const person = answer.person || kept.person || null;
    const castles = Array.isArray(answer.castles) ? answer.castles.filter((c) => c && typeof c.name === 'string') : [];
    this.deps.tokens.write({ token: kept.token, person });
    this.set({ phase: 'picking', person, castles, error: '' });
    const open = castles.filter((c) => c.status === 'approved');
    if (auto && castles.length === 1 && open.length === 1) return this.enter(open[0].name);
  }

  /** The list of castles, asked for quietly: what is on screen stays, with its error. */
  async fillCastles(run, error) {
    const kept = this.deps.tokens.read();
    if (!kept?.token) return;
    try {
      const answer = await this.deps.cloud.me(kept.token);
      const castles = Array.isArray(answer?.castles) ? answer.castles.filter((c) => c && typeof c.name === 'string') : [];
      if (run === this.run && this.state.phase === 'picking' && castles.length) this.set({ castles, person: answer.person || this.state.person, error });
    } catch {
      // The list stays as it is; AGAIN asks once more.
    }
  }

  /** Goes into one castle: a ticket from castle.dogs.red, then a session at the castle's own door. */
  async enter(name) {
    const kept = this.deps.tokens.read();
    if (!kept?.token) return this.toWelcome();
    const castle = this.state.castles.find((c) => c.name === name) || { name, title: name };
    const title = castle.title || castle.name;
    const run = ++this.run;
    const live = () => run === this.run;
    this.set({ phase: 'entering', castle: name, error: '' });
    const back = (error) => {
      if (!live()) return;
      this.set({ phase: 'picking', castle: '', error });
      // Gone straight back into a castle that was open before, the list was never asked for:
      // without it the screen would say there are no castles at all.
      if (!this.state.castles.length) this.fillCastles(run, error);
    };
    // 1. castle.dogs.red vouches for who this is, for one minute.
    let pass;
    try {
      pass = await this.deps.cloud.enter(kept.token, name);
    } catch (err) {
      if (!live()) return;
      if (err.kind === 'signed-out') {
        this.deps.tokens.clear();
        return this.toWelcome(WORDS.signedOut);
      }
      if (err.kind === 'refused') return back(`${title}'s owner has not let you in yet.`);
      if (err.kind === 'missing') return back(`${title} is no longer there.`);
      return back(wordsOf(err));
    }
    if (!live()) return;
    // The app token is replaced on every entry: the new one is kept, the old one is over.
    if (typeof pass?.token === 'string' && pass.token) this.deps.tokens.write({ token: pass.token, person: this.state.person || kept.person || null });
    // 2. The castle's own box decides, and gives this device a session.
    try {
      const inside = await this.deps.enterDoor(pass.door, pass.ticket, { title, device: this.deps.deviceName(), owner: castle.role === 'owner', castle: name });
      if (!live()) return;
      await this.deps.entered({ ...inside, castle: name, title, person: inside.person || this.state.person });
      if (!live()) return;
      this.set({ phase: 'entered' });
    } catch (err) {
      back(wordsOf(err));
    }
  }

  /**
   * Signs the account out on this device: the token is ended at castle.dogs.red and forgotten
   * here. Resolves to whether castle.dogs.red heard it (the token is forgotten either way).
   */
  async signOut() {
    const kept = this.deps.tokens.read();
    this.deps.tokens.clear();
    this.toWelcome();
    if (!kept?.token) return true;
    try {
      await this.deps.cloud.signOut(kept.token);
      return true;
    } catch (err) {
      return err.kind === 'signed-out'; // it had already ended
    }
  }
}

function wordsOf(err) {
  return err instanceof CloudError ? err.message : err?.message || WORDS.failed;
}
