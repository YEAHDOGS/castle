// The tour: a short tutorial on each section, as a stepper, plus one full Tour that walks
// every section a person may open (steps.js overviewSteps). One pop-up at a time, Back and
// Next at the left and right edges of the window (Steps.svelte draws it; the words are steps.js).
//
// Which sections have been toured is kept in localStorage, so each section's tutorial shows
// once, on a first visit. The full Tour is started from the person menu (UserMenu) and only
// ever names sections the person may open, so owner-only sections never appear for a member.
// Settings > Look and feel > Show the tutorial again replays the per-section ones.

import { TOURS, overviewSteps } from './steps.js';

const KEY = 'castle-tour-v2';
export const MAX_STEPS = 4;

/** @returns {{ seen?: Record<string, boolean>, asked?: boolean }} what this device remembers of the tour */
function readSaved() {
  try {
    return JSON.parse(localStorage.getItem(KEY)) || {};
  } catch {
    return {};
  }
}

class Tour {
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
   * Leaving a section in the middle of its tutorial counts as skipping it; a first visit to
   * the new one starts its own. During the full Tour this only tracks where we are.
   * @param {string} section
   * @param {string[]} [allowed] ids this person may open; a section outside them never starts
   */
  arrive(section, allowed = null) {
    if (this.mode === 'overview') {
      this.section = section;
      return;
    }
    if (section === this.section) return;
    if (this.on) this.finish();
    this.section = section;
    if (allowed && !allowed.includes(section)) return;
    const saved = readSaved();
    if (!saved.seen?.[section]) this.start();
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
    this.mode = 'overview';
    this.overview = steps;
    this.at = 0;
    this.dir = 1;
    this.on = true;
  }

  /** Settings > Show the tutorial again: every section is new again, and this one's replays now. */
  restart() {
    this.save({ asked: true, seen: {} });
    this.mode = 'section';
    this.start();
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

  /** Ends the tutorial (read to the end, or skipped) and remembers this section had it. */
  finish() {
    this.on = false;
    if (this.mode === 'overview') {
      this.mode = 'section';
      this.overview = [];
      return;
    }
    this.save({ seen: { ...readSaved().seen, [this.section]: true } });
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
