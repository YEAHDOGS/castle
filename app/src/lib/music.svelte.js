// Music: the one player for songs, wherever they were started from (Theater, Storage, a
// contact's page). It belongs to the whole app, not to a section, so a song keeps playing
// while you browse. MusicBar.svelte is its face: a bar along the bottom that opens upward
// into the full player.
//
// What it does: play and pause, seek, back and forward ten seconds, previous and next,
// shuffle, repeat (the whole list, or one song), speed, and a picture of the sound for the
// visualizer. The phone's lock screen and a headset's buttons work through the browser's
// Media Session, and in the Android app through its own media notification (phone-media.js).
//
// The sound is one <audio> element made here, never drawn on the page. Its picture of the
// sound (the analyser) needs the box to say the page may read the audio; when it does not,
// the song still plays and only the visualizer stays dark.

import { store } from './store.svelte.js';
import { prefs } from './prefs.svelte.js';
import { PhoneMedia } from './phone-media.js';

const SAVED_KEY = 'castle-music-v1';
export const SPEEDS = [0.5, 1, 2];
export const REPEAT_OFF = 'off';
export const REPEAT_ALL = 'all';
export const REPEAT_ONE = 'one';
const REPEATS = [REPEAT_OFF, REPEAT_ALL, REPEAT_ONE];
export const SKIP_S = 10;
// Previous goes to the start of the song first, once it is this far in.
const RESTART_AFTER_S = 3;
// A file this device cannot play is skipped, but only this many in a row: a whole album of
// them should stop, not flicker through.
const MAX_DEAD_IN_A_ROW = 3;
const FFT_SIZE = 1024;
const CANNOT_PLAY = 'This device cannot play that file as it is';

function readSaved() {
  try {
    return JSON.parse(localStorage.getItem(SAVED_KEY) || '{}') || {};
  } catch {
    return {};
  }
}

/** The numbers 0..n-1 in a random order, with `first` at the front. */
function shuffled(n, first) {
  const rest = Array.from({ length: n }, (_, i) => i).filter((i) => i !== first);
  for (let i = rest.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [rest[i], rest[j]] = [rest[j], rest[i]];
  }
  return [first, ...rest];
}

class Music {
  /** The songs, in the order they were given: { id, title, artist?, album? }. */
  queue = $state([]);
  /** Which of them is playing. */
  at = $state(0);
  link = $state(null);
  cover = $state(null);
  loading = $state(false);
  playing = $state(false);
  time = $state(0);
  duration = $state(0);
  rate = $state(1);
  repeat = $state(REPEAT_OFF);
  shuffle = $state(false);
  /** The full player is open over the app. */
  expanded = $state(false);
  /** The visualizer is wanted. */
  visual = $state(true);
  /** The sound can be read for the visualizer on this device. */
  analyser = $state(null);

  source = null; // where play links and covers come from
  audio = null;
  context = null;
  order = []; // the play order, as places in `queue`
  dead = 0;
  // The box did not let the page read the audio: play it plainly, with no visualizer.
  plain = false;
  phone = new PhoneMedia(this);

  constructor() {
    const saved = readSaved();
    if (SPEEDS.includes(saved.rate)) this.rate = saved.rate;
    if (REPEATS.includes(saved.repeat)) this.repeat = saved.repeat;
    this.shuffle = !!saved.shuffle;
    if (saved.visual === false) this.visual = false;
  }

  get current() {
    return this.queue[this.at] || null;
  }

  get active() {
    return this.queue.length > 0;
  }

  save() {
    try {
      localStorage.setItem(SAVED_KEY, JSON.stringify({ rate: this.rate, repeat: this.repeat, shuffle: this.shuffle, visual: this.visual }));
    } catch {
      /* private browsing: the choices last for the visit */
    }
  }

  /**
   * Plays `queue` starting at `at`. `source` gives play links and covers:
   * { theaterPlay(id), theaterArt(id, kind) }.
   */
  play(queue, at, source) {
    this.queue = queue;
    this.source = source;
    this.dead = 0;
    this.order = this.shuffle ? shuffled(queue.length, at) : queue.map((_, i) => i);
    this.load(at);
  }

  makeAudio() {
    if (this.audio) {
      this.audio.pause();
      this.audio.removeAttribute('src');
      this.audio.load();
    }
    const audio = new Audio();
    audio.preload = 'auto';
    if (!this.plain) audio.crossOrigin = 'anonymous';
    audio.addEventListener('play', () => {
      this.playing = true;
      this.phone.tell();
    });
    audio.addEventListener('pause', () => {
      this.playing = false;
      this.phone.tell();
    });
    audio.addEventListener('timeupdate', () => (this.time = audio.currentTime));
    audio.addEventListener('durationchange', () => {
      this.duration = Number.isFinite(audio.duration) ? audio.duration : 0;
      this.phone.tell();
    });
    // The phone's notification counts the time on by itself: it hears only of a jump.
    audio.addEventListener('seeked', () => {
      this.time = audio.currentTime;
      this.phone.tell();
    });
    audio.addEventListener('ratechange', () => this.phone.tell());
    audio.addEventListener('ended', () => this.ended());
    audio.addEventListener('error', () => this.failed());
    audio.addEventListener('playing', () => {
      this.dead = 0;
      this.listen();
    });
    this.audio = audio;
    this.context = null;
    this.analyser = null;
  }

  /** Opens the sound for the visualizer, once it is known to play. */
  listen() {
    if (this.analyser || this.plain || !this.visual) return;
    const Context = window.AudioContext || window.webkitAudioContext;
    if (!Context) return;
    try {
      const context = new Context();
      const analyser = context.createAnalyser();
      analyser.fftSize = FFT_SIZE;
      analyser.smoothingTimeConstant = 0.8;
      context.createMediaElementSource(this.audio).connect(analyser);
      analyser.connect(context.destination);
      this.context = context;
      this.analyser = analyser;
    } catch {
      /* no picture of the sound here: the song plays all the same */
    }
  }

  async load(at) {
    const song = this.queue[at];
    if (!song) return;
    this.at = at;
    this.link = null;
    this.cover = null;
    this.time = 0;
    this.duration = 0;
    this.loading = true;
    if (!this.audio) this.makeAudio();
    this.audio.pause();
    const from = this.source;
    from
      ?.theaterArt?.(song.id, 'poster')
      .then(async (url) => url || (await from.theaterArt(song.id, 'thumb')))
      .then((art) => {
        if (this.current === song) {
          this.cover = art || null;
          this.describe();
        }
      })
      .catch(() => {});
    try {
      const link = await from.theaterPlay(song.id);
      if (this.current !== song) return;
      this.link = link;
      this.start();
    } catch (err) {
      if (this.current !== song) return;
      store.toast(err?.message || 'That could not be played');
    } finally {
      if (this.current === song) this.loading = false;
    }
  }

  start() {
    this.audio.src = this.link.url;
    this.audio.playbackRate = this.rate;
    this.describe();
    this.context?.resume?.().catch(() => {});
    this.audio.play().catch(() => {
      /* the browser wants a tap first: the bar's play button is that tap */
    });
  }

  /** The audio element gave up on the file. */
  failed() {
    if (!this.link) return;
    // The first failure may be the box not letting the page read the audio: try once plainly.
    if (!this.plain && !this.analyser && this.audio.crossOrigin) {
      this.plain = true;
      this.makeAudio();
      this.start();
      return;
    }
    store.toast(CANNOT_PLAY);
    this.dead += 1;
    if (this.dead <= MAX_DEAD_IN_A_ROW && this.following() !== null) this.next();
    else this.playing = false;
  }

  /** The place in the queue that plays after this one, or null at the end. */
  following(dir = 1) {
    const where = this.order.indexOf(this.at);
    const step = where + dir;
    if (step >= 0 && step < this.order.length) return this.order[step];
    if (this.repeat !== REPEAT_ALL || !this.order.length) return null;
    return this.order[(step + this.order.length) % this.order.length];
  }

  ended() {
    if (this.repeat === REPEAT_ONE) {
      this.audio.currentTime = 0;
      this.audio.play().catch(() => {});
      return;
    }
    // "Play the next one" in Settings; a repeat that was asked for is its own answer.
    if (this.repeat === REPEAT_OFF && !prefs.get('theater.autoplay')) return;
    const next = this.following();
    if (next !== null) this.load(next);
  }

  toggle() {
    if (!this.audio || !this.link) return;
    if (this.audio.paused) {
      this.context?.resume?.().catch(() => {});
      this.audio.play().catch(() => store.toast(CANNOT_PLAY));
    } else this.audio.pause();
  }

  next() {
    const next = this.following();
    if (next !== null) this.load(next);
  }

  /** Back to the start of the song, or to the song before when already near the start. */
  previous() {
    if (this.audio && this.audio.currentTime > RESTART_AFTER_S) {
      this.seek(0);
      return;
    }
    const before = this.following(-1);
    if (before !== null) this.load(before);
    else this.seek(0);
  }

  jumpTo(at) {
    if (at === this.at) this.toggle();
    else this.load(at);
  }

  seek(seconds) {
    if (!this.audio || !this.duration) return;
    this.audio.currentTime = Math.max(0, Math.min(this.duration, seconds));
    this.time = this.audio.currentTime;
  }

  skip(seconds) {
    this.seek((this.audio?.currentTime || 0) + seconds);
  }

  setRate(rate) {
    this.rate = rate;
    if (this.audio) this.audio.playbackRate = rate;
    this.save();
    this.position();
  }

  cycleRate() {
    this.setRate(SPEEDS[(SPEEDS.indexOf(this.rate) + 1) % SPEEDS.length]);
  }

  cycleRepeat() {
    this.repeat = REPEATS[(REPEATS.indexOf(this.repeat) + 1) % REPEATS.length];
    this.save();
  }

  toggleShuffle() {
    this.shuffle = !this.shuffle;
    this.order = this.shuffle ? shuffled(this.queue.length, this.at) : this.queue.map((_, i) => i);
    this.save();
  }

  toggleVisual() {
    this.visual = !this.visual;
    this.save();
    if (this.visual && this.playing) this.listen();
  }

  /** Stops the music and puts the bar away. */
  stop() {
    this.audio?.pause();
    this.audio?.removeAttribute('src');
    this.audio?.load();
    this.queue = [];
    this.at = 0;
    this.order = [];
    this.source = null;
    this.dead = 0;
    this.loading = false;
    this.link = null;
    this.cover = null;
    this.playing = false;
    this.expanded = false;
    this.time = 0;
    this.duration = 0;
    if (typeof navigator !== 'undefined' && 'mediaSession' in navigator) {
      navigator.mediaSession.metadata = null;
      try {
        navigator.mediaSession.playbackState = 'none';
      } catch {
        /* ignore browsers that reject playbackState */
      }
    }
    this.phone.stop();
  }

  /** Tells the phone's lock screen and a headset what is playing and what their buttons do. */
  describe() {
    this.phone.tell();
    if (!('mediaSession' in navigator) || !this.current || typeof MediaMetadata === 'undefined') return;
    const song = this.current;
    navigator.mediaSession.metadata = new MediaMetadata({
      title: song.title || '',
      artist: song.artist || '',
      album: song.album || '',
      artwork: this.cover ? [{ src: this.cover }] : [],
    });
    const handlers = {
      play: () => this.toggle(),
      pause: () => this.toggle(),
      previoustrack: () => this.previous(),
      nexttrack: () => this.next(),
      seekbackward: (d) => this.skip(-(d?.seekOffset || SKIP_S)),
      seekforward: (d) => this.skip(d?.seekOffset || SKIP_S),
      seekto: (d) => this.seek(d.seekTime),
      stop: () => this.stop(),
    };
    for (const [action, handler] of Object.entries(handlers)) {
      try {
        navigator.mediaSession.setActionHandler(action, handler);
      } catch {
        /* this browser does not know that button */
      }
    }
  }

  position() {
    if (!('mediaSession' in navigator) || !this.duration || !navigator.mediaSession.setPositionState) return;
    try {
      navigator.mediaSession.setPositionState({ duration: this.duration, playbackRate: this.rate, position: Math.min(this.time, this.duration) });
    } catch {
      /* a position the browser will not take is not worth a message */
    }
  }
}

export const music = new Music();

/** 75 -> "1:15"; 3675 -> "1:01:15". */
export function clock(seconds) {
  const s = Math.max(0, Math.floor(seconds || 0));
  const [h, m, sec] = [Math.floor(s / 3600), Math.floor((s % 3600) / 60), s % 60];
  const two = (n) => String(n).padStart(2, '0');
  return h ? `${h}:${two(m)}:${two(sec)}` : `${m}:${two(sec)}`;
}
