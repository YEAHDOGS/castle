// The tour: a short tutorial on each section, as a stepper, plus one full Tour that walks
// every section a person may open (steps.js overviewSteps). One pop-up at a time, Back and
// Next at the left and right edges of the window (Steps.svelte draws it; the words are steps.js).
//
// A section's tutorial shows once, on a first visit, to an account that never had it: which
// ones were had is kept with the Castle account (lib/tutorials.js), and skipping one ends them
// all for good. Where no account says so, none start by themselves. The public demo has no
// accounts, so there alone it is kept in the browser. The full Tour is started by hand, from
// the person menu (UserMenu) or Settings > Look and feel, and only ever names sections the
// person may open, so owner-only sections never appear for a member.

import { SHOWCASE } from '../../lib/showcase.js';
import { Tutorials, tutorialCalls } from '../../lib/tutorials.js';
import { TOURS, overviewSteps } from './steps.js';

const KEY = 'castle-tour-v2';
export const MAX_STEPS = 4;

/** @returns {{ seen?: Record<string, boolean> }} what this browser remembers of the public demo's tutorials */
function readSaved() {
  try {
    return JSON.parse(localStorage.getItem(KEY)) || {};
  } catch {
    return {};
  }
}

class Tour {
  /** The tutorials the account in use has had, and whose that is. */
  #had = new Tutorials(null);
  #adapter = null;

  /** A tutorial is showing. Off, it costs nothing: Tour.svelte renders nothing. */
  on = $state(false);
  /** The step showing, from zero. */
  at = $state(0);
  /** Which way the last step went: 1 on, -1 back. The words come in from that side. */
  dir = $state(1);
  /** The section showing, whose tutorial this is. */
  section = $state('');
  /** 'section': one section's tutorial. 'overview': the full Tour across sections. */
  mode = $state('section');
  /** The full Tour's steps, built for the person who started it. */
  overview = $state([]);

  /** The steps now showing: the full Tour's, or this section's (never more than MAX_STEPS). */
  steps(section = this.section) {
    if (this.mode === 'overview') return this.overview;
    return (TOURS[section] || []).slice(0, MAX_STEPS);
  }

  /**
   * Tour.svelte calls this with every section shown and the sections this person may open.
   * Leaving a section in the middle of its tutorial ends that one; a first visit to the new
   * one starts its own. During the full Tour this only tracks where we are.
   * @param {string} section
   * @param {string[]} [allowed] ids this person may open; a section outside them never starts
   * @param {object} [adapter] the box in use: whose account to ask
   */
  async arrive(section, allowed = null, adapter = null) {
    if (adapter !== this.#adapter) {
      this.#adapter = adapter;
      this.#had = new Tutorials(SHOWCASE ? null : tutorialCalls(adapter));
    }
    if (this.mode === 'overview') {
      this.section = section;
      return;
    }
    if (section === this.section) return;
    if (this.on) this.finish();
    this.section = section;
    if (allowed && !allowed.includes(section)) return;
    if (SHOWCASE) {
      if (!readSaved().seen?.[section]) this.start();
      return;
    }
    if (!TOURS[section]) return;
    const had = this.#had;
    const mayShow = await had.claim(section);
    // Only if they are still there, as the same person, and nothing else began meanwhile.
    if (mayShow && had === this.#had && section === this.section && !this.on) this.start();
  }

  /** This section's tutorial, from its first step. A section without one shows nothing. */
  start() {
    if (!this.steps().length) return;
    this.mode = 'section';
    this.at = 0;
    this.dir = 1;
    this.on = true;
  }

  /**
   * The full Tour, from the person menu: welcome, one step per section this person may
   * open, what self-hosting means, goodbye. Steps.svelte opens each step's section (`go`).
   * @param {{ id: string }[]} sections shell.sections for this person
   */
  startOverview(sections) {
    const steps = overviewSteps(sections);
    if (steps.length < 2) return;
    this.#had.endAll(); // it goes through every section: none of theirs is news after it
    this.mode = 'overview';
    this.overview = steps;
    this.at = 0;
    this.dir = 1;
    this.on = true;
  }

  /** Skip tutorial, or Escape: this one ends, and no other ever starts by itself again. */
  skip() {
    this.#had.endAll();
    if (SHOWCASE) this.save({ seen: Object.fromEntries(Object.keys(TOURS).map((id) => [id, true])) });
    this.finish();
  }

  /** Jump to a step (the progress dots). */
  goTo(i) {
    const n = this.steps().length;
    if (!n) return;
    const next = Math.min(Math.max(i, 0), n - 1);
    if (next === this.at) return;
    this.dir = next > this.at ? 1 : -1;
    this.at = next;
  }

  /** One step on. Past the last one, the tutorial is over. */
  next() {
    if (this.at >= this.steps().length - 1) {
      this.finish();
      return;
    }
    this.dir = 1;
    this.at += 1;
  }

  back() {
    if (this.at === 0) return;
    this.dir = -1;
    this.at -= 1;
  }

  /** Ends the tutorial. That this section had it is noted already (arrive), except in the public demo. */
  finish() {
    this.on = false;
    if (this.mode === 'overview') {
      this.mode = 'section';
      this.overview = [];
      return;
    }
    if (SHOWCASE) this.save({ seen: { ...readSaved().seen, [this.section]: true } });
  }

  save(changes) {
    try {
      localStorage.setItem(KEY, JSON.stringify({ ...readSaved(), ...changes }));
    } catch {
      /* storage blocked: the tutorial will show again next visit */
    }
  }
}

export const tour = new Tour();
