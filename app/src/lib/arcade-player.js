// Play on the castle: shows a game the castle is playing. Reads the one long answer it comes
// in (castled/src/arcade_stream.rs), turns the pictures and the sound back into a canvas and
// the speakers with the browser's own decoders (WebCodecs), and sends what the player holds.
//
// Everything here is for little delay: a picture is drawn the moment it is ready, sound is kept
// only a few hundredths of a second ahead, and nothing is waited for that came late.

import { Frames, KIND, videoCodec, Sender, NOTHING, Beat } from './arcade-stream.js';

/** The least time between two posts: straight to the castle, and through castle.dogs.red, where
 *  every post counts towards what its host allows in a day. */
const GAP_NEAR_MS = 16;
const GAP_DOOR_MS = 60;
const TICK_MS = 250;
/** Pictures waiting for the decoder: more than this means it cannot keep up. */
const MOST_UNDECODED = 70;
const RETRY_MS = [300, 1000, 2000, 4000, 8000];
/** Nothing at all for this long while playing: the line is dead, whatever it says. */
const SILENT_MS = 6000;
/** No new picture for this long while playing (even while sound keeps coming): video stalled. */
const VIDEO_STALL_MS = 6000;
/** Reconnect tries to recover a stalled picture before ending cleanly. */
const MAX_VIDEO_STALLS = 2;

/** Why this app cannot show a game, in words; '' when it can. */
export function cannotPlay() {
  if (typeof VideoDecoder !== 'undefined') return '';
  return typeof isSecureContext !== 'undefined' && !isSecureContext
    ? 'A browser shows games only over a secure address (https). Open your castle by its Tailscale or castle.dogs.red address, or use the Castle app.'
    : 'This browser is too old to show games played on the castle. Update it, or use the Castle app.';
}

const json = (data) => {
  try {
    return JSON.parse(new TextDecoder().decode(data));
  } catch {
    return {};
  }
};

/**
 * @typedef {{
 *   state?: (state: 'connecting' | 'starting' | 'playing' | 'paused' | 'lost' | 'stalled') => void,
 *   said?: (words: string) => void,
 *   size?: (size: { width: number, height: number }) => void,
 *   sound?: (has: boolean) => void,
 *   over: (words: string) => void,
 * }} Hears
 */
export class Player {
  /** Pictures shown and the delay of the buttons (a post there and the castle's word back), for the player's own line. */
  stats = { shown: 0, delay: null, kbps: 0 };

  #source;
  #id;
  #canvas;
  #on;
  #stop = new AbortController();
  #closed = false;
  #tries = 0;
  #heard = 0;
  #lastPicture = 0;
  #lastPictureStamp = -1;
  #videoStalls = 0;
  #stalled = false;
  #now;
  #tickMs;
  #silentMs;
  #videoStallMs;
  #retryMs;
  #video = null;
  #config = null;
  #waitKey = true;
  #draw;
  #audio = null; // { context, gain }
  #opus = null;
  #beat = new Beat();
  #hasSound = false;
  #playingSince = 0;
  #bytes = 0;
  #ticks = null;
  #sender;
  #reading = null;

  /**
   * @param {object} source the castle (box.js)
   * @param {string} id the game, as arcadeStreamStart answered it
   * @param {HTMLCanvasElement} canvas
   * @param {Hears} on
   * @param {{ now?: () => number, tickMs?: number, silentMs?: number, videoStallMs?: number, retryMs?: number[] }} [timing]
   */
  constructor(source, id, canvas, on, { now = () => performance.now(), tickMs = TICK_MS, silentMs = SILENT_MS, videoStallMs = VIDEO_STALL_MS, retryMs = RETRY_MS } = {}) {
    this.#source = source;
    this.#id = id;
    this.#canvas = canvas;
    this.#on = on;
    this.#now = now;
    this.#tickMs = tickMs;
    this.#silentMs = silentMs;
    this.#videoStallMs = videoStallMs;
    this.#retryMs = retryMs;
    this.#draw = canvas.getContext('2d', { alpha: false, desynchronized: true });
    this.#sender = new Sender({
      gap: source.door ? GAP_DOOR_MS : GAP_NEAR_MS,
      send: (body) => source.arcadeStreamIn(id, body),
      lost: (err) => err?.status === 409 && this.#over(err.message),
      now,
    });
  }

  start() {
    this.#read();
    let since = this.#now();
    this.#ticks = setInterval(() => {
      this.#sender.tick();
      const now = this.#now();
      if (now - since > 1000) {
        this.stats.kbps = Math.round((this.#bytes * 8) / (now - since));
        this.#bytes = 0;
        since = now;
      }
      if (!this.#reading || !this.playing) return;
      if (now - this.#heard > this.#silentMs) {
        this.#stalled = false;
        this.#reading.abort();
      } else if (now - this.#lastPicture > this.#videoStallMs) {
        this.#videoStalls++;
        if (this.#videoStalls > MAX_VIDEO_STALLS) {
          this.#over('The game’s picture stopped, though sound was still coming. Close this and stop or restart the game; what you saved is kept.');
          return;
        }
        this.#stalled = true;
        this.#on.state?.('stalled');
        this.#on.said?.('The picture stopped. Trying to bring it back.');
        this.#reading.abort();
      }
    }, this.#tickMs);
  }

  /** The game is running (not starting, not paused). */
  playing = false;

  /** @param {import('./arcade-stream.js').Pad} pad */
  hold(pad) {
    this.#sender.hold(pad);
  }

  /** Browsers let a page make sound only after a touch or a key: call this from one. */
  wake() {
    this.#audio?.context.resume().catch(() => {});
  }

  set volume(level) {
    this.#level = level;
    if (this.#audio) this.#audio.gain.gain.value = level;
  }
  #level = 1;

  /** Stops showing it. The castle pauses the game, and ends it a minute later unless someone is back. */
  close() {
    if (this.#closed) return;
    this.#closed = true;
    this.#sender.hold(NOTHING);
    this.#sender.close();
    clearInterval(this.#ticks);
    this.#stop.abort();
    this.#reading?.abort();
    this.#closeVideo();
    if (this.#opus?.state !== 'closed') this.#opus?.close();
    this.#audio?.context.close().catch(() => {});
  }

  #over(words) {
    if (this.#closed) return;
    this.close();
    this.#on.over(words);
  }

  // ---- the line ----

  async #read() {
    while (!this.#closed) {
      this.#on.state?.(this.#stalled ? 'stalled' : this.#tries ? 'lost' : 'connecting');
      this.#reading = new AbortController();
      try {
        const res = await this.#source.arcadeStreamOut(this.#id, AbortSignal.any([this.#stop.signal, this.#reading.signal]));
        const reader = res.body.getReader();
        const frames = new Frames();
        this.#waitKey = true;
        this.#config = null;
        this.#heard = this.#now();
        this.#lastPicture = this.#now();
        if (this.#tries) this.#sender.again();
        for (;;) {
          const { value, done } = await reader.read();
          if (done) break;
          this.#tries = 0;
          this.#heard = this.#now();
          this.#bytes += value.length;
          for (const frame of frames.push(value)) this.#take(frame);
          if (this.#closed) return;
        }
      } catch (err) {
        if (this.#closed) return;
        // The castle answered: the game is over, or is not this device's.
        if (err?.status && err.status < 500) return this.#over(err.message);
        if (this.#tries >= this.#retryMs.length) return this.#over('The castle cannot be reached. The game ends by itself in a minute; what you saved is kept.');
      } finally {
        this.#reading = null;
      }
      this.playing = false;
      if (this.#stalled) this.#on.state?.('stalled');
      else if (this.#tries) this.#on.state?.('lost');
      await new Promise((resolve) => setTimeout(resolve, this.#retryMs[Math.min(this.#tries, this.#retryMs.length - 1)]));
      this.#tries++;
    }
  }

  #take({ kind, key, stamp, data }) {
    if (kind === KIND.PICTURE) this.#picture(key, stamp, data);
    else if (kind === KIND.SOUND) this.#sound(data);
    else if (kind === KIND.CONFIG) this.#config = data.slice();
    else if (kind === KIND.ECHO) {
      const took = this.#sender.echo(new DataView(data.buffer, data.byteOffset).getUint32(0));
      // A button pressed before a pause is answered after it: that wait says nothing.
      if (took !== null && this.playing && this.#now() - took > this.#playingSince) this.stats.delay = this.stats.delay === null ? took : this.stats.delay * 0.8 + took * 0.2;
    } else if (kind === KIND.HELLO) {
      const { width, height, sound } = json(data);
      this.#on.size?.({ width, height });
      this.#hasSound = !!sound && this.#openSound();
      this.#on.sound?.(this.#hasSound);
      if (!this.#stalled) this.#on.state?.('starting');
    } else if (kind === KIND.STATE) {
      const { state, words } = json(data);
      if (state === 'said') this.#on.said?.(words);
      else {
        if (state === 'playing' && !this.playing) {
          const now = this.#now();
          this.#playingSince = now;
          this.#lastPicture = now;
        }
        this.playing = state === 'playing';
        this.#on.state?.(state === 'playing' && this.#stalled ? 'stalled' : state);
      }
    } else if (kind === KIND.END) this.#over(json(data).words || '');
  }

  // ---- the picture ----

  #closeVideo() {
    if (this.#video && this.#video.state !== 'closed') this.#video.close();
    this.#video = null;
  }

  #openVideo() {
    this.#closeVideo();
    const decoder = new VideoDecoder({
      output: (picture) => {
        if (this.#canvas.width !== picture.displayWidth || this.#canvas.height !== picture.displayHeight) {
          this.#canvas.width = picture.displayWidth;
          this.#canvas.height = picture.displayHeight;
        }
        this.#draw.drawImage(picture, 0, 0);
        picture.close();
        this.stats.shown++;
      },
      // A picture it could not read: begin again at the next that stands alone.
      error: () => {
        if (this.#video === decoder) this.#video = null;
        this.#waitKey = true;
      },
    });
    decoder.configure({ codec: videoCodec(this.#config), description: this.#config, optimizeForLatency: true });
    this.#video = decoder;
  }

  #picture(key, stamp, data) {
    // Only a newer picture resets the stall timer; replayed frames after a reconnect do not.
    if (this.#lastPictureStamp < 0 || stamp > this.#lastPictureStamp) {
      this.#lastPictureStamp = stamp;
      this.#lastPicture = this.#now();
      this.#videoStalls = 0;
      if (this.#stalled) {
        this.#stalled = false;
        if (this.playing) this.#on.state?.('playing');
      }
    }
    this.#sender.stamp = stamp;
    if (!key && (this.#waitKey || !this.#video || this.#video.decodeQueueSize > MOST_UNDECODED)) {
      this.#waitKey = true;
      return;
    }
    if (key && this.#config && (!this.#video || this.#video.config !== this.#config)) {
      try {
        this.#openVideo();
      } catch {
        return this.#over('This device cannot show the castle’s video.');
      }
      this.#video.config = this.#config;
    }
    if (!this.#video) return;
    this.#waitKey = false;
    try {
      this.#video.decode(new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp: stamp * 1000, data }));
    } catch {
      this.#waitKey = true;
      this.#video = null;
    }
  }

  // ---- the sound ----

  #openSound() {
    if (typeof AudioDecoder === 'undefined' || typeof AudioContext === 'undefined') return false;
    if (this.#opus && this.#opus.state !== 'closed') return true;
    if (!this.#audio) {
      const context = new AudioContext({ latencyHint: 'interactive', sampleRate: 48000 });
      const gain = context.createGain();
      gain.gain.value = this.#level;
      gain.connect(context.destination);
      this.#audio = { context, gain };
      this.wake();
    }
    this.#opus = new AudioDecoder({ output: (piece) => this.#play(piece), error: () => (this.#opus = null) });
    this.#opus.configure({ codec: 'opus', sampleRate: 48000, numberOfChannels: 2 });
    return true;
  }

  #sound(data) {
    if (!this.#hasSound || this.#audio.context.state !== 'running') return;
    if (!this.#opus) this.#openSound();
    this.#opus?.decode(new EncodedAudioChunk({ type: 'key', timestamp: 0, data }));
  }

  #play(piece) {
    const { context, gain } = this.#audio;
    const frames = piece.numberOfFrames;
    const when = this.#beat.at(context.currentTime, frames / piece.sampleRate);
    if (when !== null && !this.#closed) {
      const buffer = context.createBuffer(piece.numberOfChannels, frames, piece.sampleRate);
      for (let channel = 0; channel < piece.numberOfChannels; channel++) {
        piece.copyTo(buffer.getChannelData(channel), { planeIndex: channel, format: 'f32-planar' });
      }
      const node = context.createBufferSource();
      node.buffer = buffer;
      node.connect(gain);
      node.start(when);
    }
    piece.close();
  }
}
