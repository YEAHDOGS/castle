// Play on this computer, as the screens show it (components/arcade/PlayHere.svelte and
// HereKept.svelte). One of these for the whole app, so a game goes on being fetched, and its
// saves go back, whatever section is open. What it does is in arcade-here.js; what touches
// this computer is in the desktop app (app/src-tauri/src/arcade_here.rs).

import { ask } from './ask.svelte.js';
import { nextRate, timeLeft, rateWords } from './download-progress.js';
import { fmtSize } from './format.js';
import { playHere, playableAlone, planFor, patiently, sendSaves, saveName, gameOf, wordsOf, isStopped, isUnreachable, isSpent } from './arcade-here.js';

const isDesktop = () => typeof window !== 'undefined' && !!window.__TAURI_INTERNALS__;
/** Saves that could not be sent are tried again this often while the app is open. */
const SEND_AGAIN_MS = 60_000;
/** An emulator that closes sooner than this never showed the game. */
const TOO_SOON_S = 4;
/** Which castle a box is, so its games and saves here are found with the castle out of reach. */
const CASTLE_KEY = 'castle.arcade-here:';

async function invoke(cmd, args, options) {
  const { invoke: call } = await import('@tauri-apps/api/core');
  return call(cmd, args, options);
}

/** Words in a header: only what a header can hold. */
const headers = (named) => ({ headers: Object.fromEntries(Object.entries(named).map(([k, v]) => [`x-${k}`, encodeURIComponent(v)])) });

/** This computer, as arcade-here.js asks for it. */
const laptop = {
  state: (castle) => invoke('here_state', { castle }),
  begin: (castle, about, files) => invoke('here_begin', { castle, about, files }),
  piece: (castle, slot, at, hash, bytes) => invoke('here_piece', bytes, headers({ castle, slot, at, hash })),
  finish: (castle, slot) => invoke('here_finish', { castle, slot }),
  remove: (castle, slot) => invoke('here_remove', { castle, slot }),
  saves: (castle, emulator) => invoke('here_saves', { castle, emulator }),
  saveRead: async (castle, emulator, place) => new Uint8Array(await invoke('here_save_read', { castle, emulator, place })),
  savePut: (castle, emulator, place, hash, bytes) => invoke('here_save_put', bytes, headers({ castle, emulator, place, hash, over: '0' })),
  saveSent: (castle, emulator, place, hash) => invoke('here_save_sent', { castle, emulator, place, hash }),
  play: (castle, emulator, core, key) => invoke('here_play', { castle, emulator, core, key }),
};

const choose = (save) =>
  ask(
    `${saveName(save.place)} was saved on this computer and on your castle since they last matched. Your castle keeps both. Which one do you want to play from? The other stays under Saves.`,
    { yes: "This computer's", no: "The castle's" }
  );

class ArcadeHere {
  /** This computer can play games of the castle that is open. */
  can = $state(false);
  castle = $state('');
  /** What each system plays in here: { [system id]: { emulator, statesOnly } } */
  systems = $state({});
  /** Sets on this computer, the last used first. */
  kept = $state([]);
  /** Saves the castle does not have yet. */
  unsent = $state([]);
  free = $state(null);
  /** What is being played, or null: { key, title, emulator, since } */
  playing = $state(null);
  /** The game on its way: { id, title, step, name, have, bytes, rate, at }, or null. */
  job = $state(null);
  /** Why the last one stopped: { id, words }. */
  trouble = $state(null);
  sending = $state(false);
  /** Goes up each time saves reached the castle, for a list of them to be read again. */
  sentRun = $state(0);

  #box = null;
  #toast = () => {};
  #stop = null;
  #listening = false;
  #timer = 0;

  games = $derived(this.kept.filter((k) => k.kind === 'game'));
  /** Each emulator with its cores and BIOS as one: { slot, emulator, bytes } */
  emulators = $derived(
    this.kept
      .filter((k) => k.kind === 'emulator')
      .map((k) => ({ slot: k.slot, emulator: k.emulator, title: k.title, bytes: this.kept.filter((o) => o.kind !== 'game' && o.emulator === k.emulator).reduce((n, o) => n + o.have, 0) }))
  );

  /**
   * Follows the castle the app has open. With `remembered`, only when this computer already
   * keeps something of it: opening the app asks a castle nothing it was not asked before.
   */
  async follow(box, toast, { remembered = false } = {}) {
    if (!isDesktop() || typeof box?.arcadeHere !== 'function') return this.#leave();
    if (toast) this.#toast = toast;
    const key = CASTLE_KEY + box.url;
    const known = localStorage.getItem(key) || '';
    if (remembered && !known) return;
    if (box !== this.#box) this.#leave();
    this.#box = box;
    this.#listen();
    if (known) await this.#look(known);
    if (remembered && !this.unsent.length) return;
    try {
      const { castle, systems } = await box.arcadeHere();
      if (box !== this.#box) return;
      localStorage.setItem(key, castle);
      this.systems = systems;
      await this.#look(castle);
    } catch {
      // A castle too old for this, one with no games folder, or one out of reach: what is
      // kept here still shows, and nothing new is offered.
    }
    if (this.unsent.length && !this.playing) this.send();
  }

  #leave() {
    if (this.job) this.stop();
    clearTimeout(this.#timer);
    this.#box = null;
    Object.assign(this, { can: false, castle: '', systems: {}, kept: [], unsent: [], playing: null, trouble: null });
  }

  /** What is on this computer, read again. */
  async #look(castle = this.castle) {
    const box = this.#box;
    try {
      const now = await laptop.state(castle);
      if (box !== this.#box) return;
      Object.assign(this, { castle, can: now.can, kept: now.kept, unsent: now.unsent, free: now.free, playing: now.playing });
      // An emulator left open when Castle was closed: nobody says when it ends, so look again.
      if (now.open.length && !now.playing) this.#later();
    } catch {
      this.can = false;
    }
  }

  async #listen() {
    if (this.#listening) return;
    this.#listening = true;
    const { listen } = await import('@tauri-apps/api/event');
    listen('castle-here', async ({ payload }) => {
      if (payload.castle !== this.castle) return;
      await this.#look();
      if (payload.seconds < TOO_SOON_S && payload.code) this.#toast(`The emulator closed right away (it answered ${payload.code}). Try the game again, or remove the emulator under On this computer and fetch it again.`, 12000);
      this.send();
    });
  }

  #later() {
    clearTimeout(this.#timer);
    this.#timer = setTimeout(async () => {
      await this.#look();
      if (this.unsent.length && !this.playing) this.send();
    }, SEND_AGAIN_MS);
  }

  /** Sends the saves the castle does not have. Told to by a person, it says when it cannot. */
  async send({ asked = false } = {}) {
    if (this.sending || this.job || !this.#box) return;
    this.sending = true;
    const castle = this.castle;
    try {
      const { sent, aside, refused } = await sendSaves({ box: this.#box, laptop, castle, choose, tries: 4 });
      if (sent || aside) this.sentRun += 1;
      if (sent) this.#toast(sent === 1 ? 'Your save is on your castle' : `${sent} saves are on your castle`);
      if (aside) this.#toast('Your castle kept this computer’s progress as a version. The castle’s save is current.');
      if (refused.length) {
        this.#toast(`${saveName(refused[0].save.place)}: ${refused[0].why} It stays on this computer.`, 12000);
        if (refused.some(({ playing }) => playing)) this.#later();
      }
    } catch (err) {
      if (asked || !isUnreachable(err)) this.#toast(isSpent(err) ? wordsOf(err) : `Your saves could not be sent: ${wordsOf(err)} They stay on this computer until they are.`, 9000);
      if (isUnreachable(err) && !isSpent(err)) this.#later();
    } finally {
      this.sending = false;
      if (castle === this.castle) await this.#look();
    }
  }

  /** Plays one disc of a game of the list here, fetching what is missing first. */
  play(system, game, disc, title) {
    const id = `game:${system}:${game}:${disc}`;
    const box = this.#box;
    return this.#run(id, title, (signal) => patiently((s) => box.arcadeHerePlan(system, game, disc, s), { signal, tries: 2 }), (k) => k.id === id);
  }

  /** Plays a game that is kept here. */
  playKept(kept) {
    const box = this.#box;
    const plan = async (signal) => {
      const found = await planFor({ box, kept, signal, tries: 2 });
      if (!found) throw new Error('This game is not on your castle any more, or its file moved.');
      return found;
    };
    return this.#run(kept.id, kept.title, plan, (k) => k.key === kept.key);
  }

  async #run(id, title, plan, match) {
    if (this.job || this.playing || !this.#box) return;
    // Saves on their way already: they go with this instead.
    while (this.sending) await new Promise((done) => setTimeout(done, 200));
    this.trouble = null;
    const stop = new AbortController();
    this.#stop = stop;
    const castle = this.castle;
    this.job = { id, title, step: 'looking', name: '', have: 0, bytes: 0, rate: 0, at: 0 };
    try {
      await playHere({ box: this.#box, laptop, plan, choose, signal: stop.signal, on: (said) => this.#said(said) });
      this.#toast(`Starting ${title} on this computer`);
    } catch (err) {
      if (!isStopped(err)) {
        await this.#look(castle);
        const alone = isUnreachable(err) && playableAlone(this.kept, match);
        if (alone && (await ask(`Your castle cannot be reached. Play ${title} with the saves on this computer? What you save goes to your castle when it is back.`, { yes: 'Play' }))) {
          await laptop.play(castle, alone.emulator, alone.core, alone.key).catch((why) => (this.trouble = { id, words: wordsOf(why) }));
        } else if (!alone) {
          const words = wordsOf(err);
          this.trouble = { id, words: this.job?.step === 'fetching' ? `${words} What was fetched is kept: press it again to carry on.` : words };
        }
      }
    } finally {
      this.job = null;
      this.#stop = null;
      await this.#look(castle);
    }
  }

  #said({ step, name = '', have = 0, bytes = 0 }) {
    const at = Date.now();
    const before = this.job;
    if (!before) return;
    // The speed is of what arrives: what was here already does not count as arriving.
    const same = before.step === 'fetching' && step === 'fetching' && before.name === name;
    const rate = step !== 'fetching' ? 0 : same && before.at ? nextRate({ sent: before.have, at: before.at, rate: before.rate }, have, at) : before.rate;
    this.job = { ...before, step, name, have, bytes, rate, at };
  }

  /** Whether games of a system can be played on this computer. */
  offers(system) {
    return this.can && !!this.systems[system];
  }

  stop() {
    this.#stop?.abort();
  }

  async remove(slot) {
    try {
      await laptop.remove(this.castle, slot);
    } catch (err) {
      this.#toast(wordsOf(err), 8000);
    }
    await this.#look();
  }

  /** The kept copy of a game of the list. */
  keptGame(system, game, disc, title) {
    return this.games.find((k) => {
      const own = gameOf(k.id);
      return own.system === system && own.game === Number(game) && own.disc === disc && k.title === title;
    });
  }
}

export const arcadeHere = new ArcadeHere();

/** The line under a job's bar. */
export function jobLine(job) {
  if (job.step === 'looking') return 'Asking your castle what it needs';
  if (job.step === 'sending') return 'Sending saves from this computer first';
  if (job.step === 'saves') return 'Getting your newest saves';
  if (job.step === 'starting') return 'Starting';
  const left = timeLeft({ state: 'sending', size: job.bytes, sent: job.have, rate: job.rate });
  return [`${fmtSize(job.have)} of ${fmtSize(job.bytes)}`, job.rate ? rateWords(job.rate) : '', left].filter(Boolean).join(' · ');
}
