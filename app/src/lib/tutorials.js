// Which tutorials this person has had, kept with their Castle account at castle.dogs.red
// (accounts/lib/tutorials.js), so one shows once ever: not once per browser, per device, or
// per way in. It used to be kept in each browser's own storage, so every new one started them
// all again.
//
// When castle.dogs.red does not say (nobody is signed in to an account here, no internet, an
// older site), the answer is "had": no tutorial is better than one again.

import { createCloud } from './cloud.js';
import { tokens } from './account-store.js';

const CALL_MS = 8000;

/** The site's own page, signed in by its cookie: castle.dogs.red/<castle>. */
function siteCalls(origin, fetcher) {
  const ask = async (init) => {
    const res = await fetcher(`${origin}/api/door/tutorials`, { credentials: 'same-origin', cache: 'no-store', signal: AbortSignal.timeout(CALL_MS), ...init });
    if (!res.ok) throw new Error(`castle.dogs.red said ${res.status}`);
    return res.json();
  };
  return {
    read: () => ask({}),
    note: (body) => ask({ method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) }),
  };
}

/** How to ask about the person using `adapter`, or null when no Castle account is known here. */
export function tutorialCalls(adapter, { fetch: fetcher = (...a) => globalThis.fetch(...a), cloud = createCloud(), origin = globalThis.location?.origin } = {}) {
  if (!adapter?.isBox) return null;
  if (adapter.cookie) return adapter.door ? siteCalls(origin, fetcher) : null;
  const token = () => tokens.read()?.token || '';
  if (!token()) return null;
  return { read: () => cloud.tutorials(token()), note: (body) => cloud.noteTutorial(token(), body) };
}

/** One account's tutorials. Asked once, and only when a tutorial could show. */
export class Tutorials {
  #calls;
  #kept = null;

  constructor(calls) {
    this.#calls = calls;
  }

  /**
   * Whether `section`'s tutorial may show now. It is noted as had before this says yes, so
   * closing the page in the middle of it, or a note that could not be kept, never brings it back.
   */
  async claim(section) {
    if (!this.#calls) return false;
    try {
      this.#kept ??= this.#calls.read();
      const { all, seen } = await this.#kept;
      if (all !== false || !Array.isArray(seen) || seen.includes(section)) return false;
      const after = await this.#calls.note({ section });
      this.#kept = Promise.resolve(after);
      return after?.all === false && Array.isArray(after.seen) && after.seen.includes(section);
    } catch {
      this.#calls = null; // it does not say: none, until the app starts again
      return false;
    }
  }

  /** None ever again, for this account: they skipped one, or took the full Tour. */
  async endAll() {
    this.#kept = Promise.resolve({ all: true, seen: [] });
    try {
      await this.#calls?.note({ all: true });
    } catch {
      /* this one is noted already, and the next one they skip says it again */
    }
  }
}
