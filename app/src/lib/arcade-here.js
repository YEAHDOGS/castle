// Play on this computer: a game of the castle's Arcade, played on the laptop in front of you.
//
// Nothing here knows a screen, so node --test runs it. `box` is the castle (box.js, the
// arcadeHere* calls; castled/src/arcade_here.rs) and `laptop` the desktop app
// (arcade-here.svelte.js; app/src-tauri/src/arcade_here.rs).
//
// What it fetches comes in sets: the emulator, the one core a game needs, the BIOS, the game.
// A set is one run of bytes, asked for in pieces, a few at once and written in order. The
// laptop checks each against the castle's SHA-256 and writes down how far it got, so one cut
// short carries on from there, however it was cut short.
//
// Saves go both ways by what is in them. The laptop knows which version of the castle's each
// of its saves came from. One that changed is sent before anything else is done, with that
// version named: when the castle's own save changed meanwhile, the castle keeps both and the
// person says which to play from. No version is ever lost, whatever they answer.

import { backoff } from './upload-pieces.js';

/** Small enough to ask for again, and well under what Cloudflare and the castle take at once. */
export const PIECE_BYTES = 4 * 1024 * 1024;
/** Pieces on their way at the same time: a far castle takes a while to begin each. */
export const AHEAD = 3;
/** Failed tries of one thing in a row before it stops: about five minutes without a castle. */
export const TRIES = 12;
/** A piece that takes longer than this is asked for again: the connection went quiet. */
export const PIECE_WITHIN_MS = 180_000;
/** Times a set is begun again because its files changed on the castle meanwhile. */
const BEGIN_AGAIN = 3;
const DAMAGED_TRIES = 3;
export const EMULATORS = { retroarch: 'RetroArch', pcsx2: 'PCSX2' };

// Answers that asking again will not change.
const FINAL = new Set([400, 401, 403, 404, 405, 409, 412, 413, 422]);

/** The public door's share of the day is used: nothing gets through until tomorrow. */
export const isSpent = (err) => err?.status === 429 && (err.body?.spent === true || /today's share/i.test(`${err.body?.error || ''} ${err.message || ''}`));
export const isUnreachable = (err) => !!err?.unreachable || isSpent(err) || [502, 503, 504, 530].includes(err?.status);
/** The files on the castle are not the ones the plan was made from. */
const isChanged = (err) => err?.status === 412;
const isFinal = (err) => FINAL.has(err?.status) || isSpent(err) || !!err?.signedOut || !!err?.sealed;

const stopped = () => Object.assign(new Error('Stopped'), { stopped: true });
export const isStopped = (err) => !!err?.stopped;

/** Waits, or less when `signal` says stop. */
function pause(ms, signal) {
  return new Promise((resolve) => {
    const timer = setTimeout(done, ms);
    function done() {
      clearTimeout(timer);
      signal?.removeEventListener('abort', done);
      resolve();
    }
    signal?.addEventListener('abort', done, { once: true });
  });
}

/** One try of `ask(signal)`, given up on after `ms`. */
async function within(ask, signal, ms) {
  const one = new AbortController();
  const stop = () => one.abort();
  signal?.addEventListener('abort', stop, { once: true });
  const timer = setTimeout(stop, ms);
  try {
    return await ask(one.signal);
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener('abort', stop);
  }
}

/** Asks until it is answered: waits longer after each failure, and stops where asking again is no use. */
export async function patiently(ask, { signal, tries = TRIES, wait = pause, ms = PIECE_WITHIN_MS } = {}) {
  for (let failures = 0; ; ) {
    if (signal?.aborted) throw stopped();
    try {
      return await within(ask, signal, ms);
    } catch (err) {
      if (signal?.aborted) throw stopped();
      failures += 1;
      if (isFinal(err) || failures > tries) throw err;
      await wait(backoff(failures), signal);
    }
  }
}

/** The runs still to come, cut into pieces: [{ at, size }]. */
export function piecesOf(runs, piece = PIECE_BYTES) {
  const out = [];
  for (const [from, to] of runs) {
    for (let at = from; at < to; at += piece) out.push({ at, size: Math.min(piece, to - at) });
  }
  return out;
}

/** What of `plan` a set on this computer is, in the words the laptop keeps it by. */
export function aboutSet(plan, set) {
  const { emulator, core, key, system, title, label, rom } = plan;
  const about = { kind: set.kind, emulator, id: set.id, stamp: set.stamp, bytes: set.bytes, title: set.name };
  if (set.kind === 'core') return { ...about, core };
  if (set.kind === 'game') return { ...about, core, key, system, title, label, rom };
  return about;
}

/** The kept copy of a set, if this computer has any of it. */
export function keptOf(kept, plan, set) {
  return kept.find((k) => {
    if (k.kind !== set.kind) return false;
    if (k.kind === 'game') return k.key === plan.key;
    return k.emulator === plan.emulator && (k.kind !== 'core' || k.core === plan.core);
  });
}

/**
 * Whether a set need not be fetched. An emulator is fetched once: its copy here has settings
 * of its own by then. A game is fetched again when its files change.
 */
export function isHere(kept, plan, set) {
  const own = keptOf(kept, plan, set);
  return !!own?.whole && (set.kind !== 'game' || (own.bytes === set.bytes && own.stamp === set.stamp));
}

/** Fetches one set, or the rest of it. `onHave(bytes)` hears how much of it is here. */
export async function fetchSet({ box, laptop, castle, about, signal, onHave = () => {}, piece = PIECE_BYTES, ahead = AHEAD, ...patience }) {
  const { id, stamp } = about;
  const list = await patiently((s) => box.arcadeHereFiles(id, stamp, s), { signal, ...patience });
  if (signal?.aborted) throw stopped();
  if (list.stamp !== stamp) throw Object.assign(new Error('The files changed on your castle.'), { status: 412 });
  const need = await laptop.begin(castle, { ...about, hash: list.hash || '' }, list.files);
  onHave(need.have);
  const pieces = piecesOf(need.runs, piece);
  // Leaving early, for whatever reason, lets go of the pieces still on their way.
  const own = new AbortController();
  const stop = () => own.abort();
  signal?.addEventListener('abort', stop, { once: true });
  const ask = (p) =>
    patiently(
      async (s) => {
        const got = await box.arcadeHerePiece(id, stamp, p.at, p.size, s);
        if (got.bytes.length !== p.size) throw new Error('A piece broke off on the way');
        return got;
      },
      { signal: own.signal, ...patience }
    );
  try {
    const coming = [];
    let next = 0;
    while (next < pieces.length || coming.length) {
      while (next < pieces.length && coming.length < ahead) {
        const p = pieces[next++];
        const got = ask(p);
        got.catch(() => {}); // heard when its turn comes
        coming.push({ p, got });
      }
      const { p, got } = coming.shift();
      let bytes = await got;
      for (let bad = 0; ; bad++) {
        if (signal?.aborted) throw stopped();
        try {
          onHave(await laptop.piece(castle, need.slot, p.at, bytes.hash, bytes.bytes));
          break;
        } catch (err) {
          if (bad >= DAMAGED_TRIES || !/did not arrive/.test(wordsOf(err))) throw err;
          bytes = await ask(p);
        }
      }
    }
  } finally {
    signal?.removeEventListener('abort', stop);
    own.abort();
  }
  await laptop.finish(castle, need.slot);
}

/** The laptop answers with plain words; the castle with errors. */
export const wordsOf = (err) => (typeof err === 'string' ? err : err?.message || '');

/**
 * Sends every save on this computer the castle does not have. `choose(save)` is asked when the
 * castle's own copy changed too: true keeps this computer's as the one to play from, false the
 * castle's. Resolves to { sent, aside, refused: [{ save, why }] }; a castle that cannot be reached throws.
 */
export async function sendSaves({ box, laptop, castle, choose = async () => false, signal, ...patience }) {
  const done = { sent: 0, aside: 0, refused: [] };
  for (const emulator of Object.keys(EMULATORS)) {
    for (const save of await laptop.saves(castle, emulator)) {
      if (!save.changed) continue;
      const { place, hash, base } = save;
      const bytes = await laptop.saveRead(castle, emulator, place);
      const put = (replace) => patiently((s) => box.arcadeHereSavePut({ emulator, place, hash, base, replace }, bytes, s), { signal, ...patience });
      let aside = false;
      try {
        let answer = await put(false);
        if (answer.kept === 'aside' && !answer.playing) {
          if (await choose(save)) answer = await put(true);
          else aside = true;
        }
        if (!aside && answer.kept !== 'current' && answer.kept !== 'same') {
          const why = answer.kept === 'aside'
            ? 'Your castle kept this save as a version. It could not make it current. Try again when the game is closed.'
            : 'Your castle did not confirm the save. Try again.';
          done.refused.push({ save, why, playing: answer.playing });
          continue;
        }
      } catch (err) {
        if (err?.status !== 409) throw err;
        done.refused.push({ save, why: wordsOf(err) }); // one save it will not take does not hold up the rest
        continue;
      }
      await laptop.saveSent(castle, emulator, place, hash);
      if (aside) done.aside += 1;
      else done.sent += 1;
    }
  }
  return done;
}

/** Puts the castle's newest saves of a game in place, where this computer has another. */
export async function fetchSaves({ box, laptop, plan, signal, ...patience }) {
  const { castle, emulator } = plan;
  const here = new Map((await laptop.saves(castle, emulator)).map((s) => [s.place.toLowerCase(), s]));
  let fetched = 0;
  for (const { place, hash } of plan.saves) {
    const own = here.get(place.toLowerCase());
    if (own?.hash === hash) {
      if (own.changed) await laptop.saveSent(castle, emulator, own.place, hash);
      continue;
    }
    // One the castle would not take stays as it is: it is the only copy.
    if (own?.changed) continue;
    const { bytes } = await patiently((s) => box.arcadeHereSave(hash, s), { signal, ...patience });
    await laptop.savePut(castle, emulator, own?.place || place, hash, bytes);
    fetched += 1;
  }
  return fetched;
}

/** "game:Sony - PlayStation 2:14:0" -> { system, game, disc } */
export function gameOf(id) {
  const parts = String(id).split(':');
  const [disc, game] = [Number(parts.pop()), Number(parts.pop())];
  return { system: parts.slice(1).join(':'), game, disc };
}

/**
 * The plan for a game kept here, found by its file: a game's number in the list moves when
 * others are added. Null when the castle has it no more.
 */
export async function planFor({ box, kept, signal, ...patience }) {
  const { system, game, disc } = gameOf(kept.id);
  const plan = (n) =>
    patiently((s) => box.arcadeHerePlan(system, n, disc, s), { signal, ...patience }).catch((err) => {
      if (err?.status === 409 || err?.status === 404) return null;
      throw err;
    });
  const first = await plan(game);
  if (first?.key === kept.key) return first;
  for (const other of (await box.arcadeGames(system)).filter((g) => g.title === kept.title)) {
    const found = await plan(Number(other.id));
    if (found?.key === kept.key) return found;
  }
  return null;
}

/**
 * Everything between pressing Play here and the game on the screen. `plan(signal)` asks the
 * castle what the game needs. `on({ step, name, have, bytes })` hears each step:
 * looking, sending, fetching, saves, starting.
 */
export async function playHere({ box, laptop, plan: ask, choose, on = () => {}, signal, ...patience }) {
  on({ step: 'looking' });
  let plan = await ask(signal);
  const { castle, key } = plan;
  const refresh = async () => {
    const next = await ask(signal);
    if (next.castle !== castle || next.key !== key) throw new Error('The game changed on your castle. Choose it again.');
    return next;
  };
  on({ step: 'sending' });
  const { refused } = await sendSaves({ box, laptop, castle, choose, signal, ...patience });
  if (refused.length) throw new Error(`${saveName(refused[0].save.place)}: ${refused[0].why}`);
  for (let again = 0; ; again++) {
    try {
      const { kept } = await laptop.state(plan.castle);
      const missing = plan.sets.filter((set) => !isHere(kept, plan, set));
      const bytes = missing.reduce((n, set) => n + set.bytes, 0);
      let before = 0;
      for (const set of missing) {
        const name = set.name;
        on({ step: 'fetching', name, have: before, bytes });
        await fetchSet({ box, laptop, castle: plan.castle, about: aboutSet(plan, set), signal, onHave: (have) => on({ step: 'fetching', name, have: before + have, bytes }), ...patience });
        before += set.bytes;
      }
    } catch (err) {
      if (!isChanged(err) || again >= BEGIN_AGAIN) throw err;
      plan = await refresh();
      continue;
    }
    // A large game may have taken hours. Check its files and take the saves from now.
    plan = await refresh();
    const { kept } = await laptop.state(castle);
    if (plan.sets.every((set) => isHere(kept, plan, set))) break;
    if (again >= BEGIN_AGAIN) throw new Error('The game keeps changing on your castle. Try again later.');
  }
  on({ step: 'saves' });
  await fetchSaves({ box, laptop, plan, signal, ...patience });
  if (signal?.aborted) throw stopped();
  on({ step: 'starting' });
  await laptop.play(plan.castle, plan.emulator, plan.core, plan.key);
  return plan;
}

/** The game's kept copy when all of it and what plays it is here: it plays without the castle. */
export function playableAlone(kept, match) {
  const game = kept.find((k) => k.kind === 'game' && k.whole && match(k));
  if (!game) return null;
  const has = (kind, also = () => true) => kept.some((k) => k.kind === kind && k.whole && k.emulator === game.emulator && also(k));
  return has('emulator') && (game.emulator !== 'retroarch' || has('core', (k) => k.core === game.core)) ? game : null;
}

/** A save's place in words: "saves/mGBA/Small Game.srm" -> "Small Game". */
export function saveName(place) {
  const name = String(place).split('/').pop();
  return name.replace(/\.(srm|sav|mcr|mcd|ps2|gci|dsv|sra|eep|fla|mpk|nv|p2s|ppst|state[^.]*)(\.auto)?$/i, '');
}
