import { test } from 'node:test';
import assert from 'node:assert/strict';
import { Player } from './arcade-player.js';
import { KIND } from './arcade-stream.js';

const enc = new TextEncoder();
const frame = (kind, flags, stamp, data) => {
  const bytes = typeof data === 'string' ? enc.encode(data) : new Uint8Array(data);
  const out = new Uint8Array(10 + bytes.length);
  const view = new DataView(out.buffer);
  view.setUint8(0, kind);
  view.setUint8(1, flags);
  view.setUint32(2, bytes.length);
  view.setUint32(6, stamp);
  out.set(bytes, 10);
  return out;
};
const jsonFrame = (kind, stamp, obj) => frame(kind, 0, stamp, JSON.stringify(obj));

function withWebCodecs(run) {
  const prevDecoder = globalThis.VideoDecoder;
  const prevChunk = globalThis.EncodedVideoChunk;
  globalThis.EncodedVideoChunk = class {
    constructor(init) {
      Object.assign(this, init);
    }
  };
  globalThis.VideoDecoder = class {
    state = 'configured';
    decodeQueueSize = 0;
    constructor({ output }) {
      this.#output = output;
    }
    #output;
    configure() {}
    decode() {
      this.#output({ displayWidth: 320, displayHeight: 240, close() {} });
    }
    close() {
      this.state = 'closed';
    }
  };
  return Promise.resolve()
    .then(run)
    .finally(() => {
      if (prevDecoder === undefined) delete globalThis.VideoDecoder;
      else globalThis.VideoDecoder = prevDecoder;
      if (prevChunk === undefined) delete globalThis.EncodedVideoChunk;
      else globalThis.EncodedVideoChunk = prevChunk;
    });
}

const fakeCanvas = () => ({
  width: 0,
  height: 0,
  getContext: () => ({ drawImage() {} }),
});

/** Opens a ReadableStream whose AbortSignal closes it, returning `{ response, push, close }`. */
function streamOf(signal) {
  let ctrl;
  const body = new ReadableStream({
    start(c) {
      ctrl = c;
      signal.addEventListener(
        'abort',
        () => {
          try {
            c.error(new DOMException('aborted', 'AbortError'));
          } catch {}
        },
        { once: true },
      );
    },
  });
  return {
    response: { body },
    push: (bytes) => {
      if (!signal.aborted) {
        try {
          ctrl.enqueue(bytes);
        } catch {}
      }
    },
    close: () => {
      try {
        ctrl.close();
      } catch {}
    },
  };
}

const AVCC = [1, 0x4d, 0x40, 0x0a, 0xff];

test('a stalled picture is caught even while sound keeps arriving, and ends if video never returns', () =>
  withWebCodecs(async () => {
    const states = [];
    const said = [];
    let ended = null;
    let connects = 0;
    const timers = [];

    const source = {
      arcadeStreamIn: async () => {},
      arcadeStreamOut: async (_id, signal) => {
        connects++;
        const s = streamOf(signal);
        s.push(jsonFrame(KIND.HELLO, 0, { width: 320, height: 240, sound: true }));
        s.push(jsonFrame(KIND.STATE, 1, { state: 'playing', words: '' }));
        s.push(frame(KIND.CONFIG, 0, 2, AVCC));
        // Replaying the same cached picture stamp (10) on reconnect must not reset the stall counter.
        s.push(frame(KIND.PICTURE, 1, 10, [1, 2, 3]));
        const sound = setInterval(() => {
          if (signal.aborted) return clearInterval(sound);
          s.push(frame(KIND.SOUND, 0, 20, [0, 1]));
        }, 12);
        timers.push(sound);
        return s.response;
      },
    };

    let resolveOver;
    const overDone = new Promise((r) => (resolveOver = r));
    const player = new Player(
      source,
      'g1',
      fakeCanvas(),
      {
        state: (st) => states.push(st),
        said: (words) => said.push(words),
        over: (words) => {
          ended = words;
          resolveOver();
        },
      },
      { tickMs: 10, silentMs: 120, videoStallMs: 65, retryMs: [10, 10] },
    );

    try {
      player.start();
      await Promise.race([
        overDone,
        new Promise((_, reject) => setTimeout(() => reject(new Error('timed out waiting for video stall end')), 3000)),
      ]);
      assert.ok(connects >= 3, `expected reconnect attempts before giving up, got ${connects}`);
      assert.ok(states.includes('stalled'), `expected stalled state, saw ${states.join(',')}`);
      assert.ok(!states.includes('lost'), `sound kept the line alive, so state should not be lost: ${states.join(',')}`);
      assert.ok(said.some((w) => /picture stopped/i.test(w)), `expected recovery notice, saw ${JSON.stringify(said)}`);
      assert.match(ended, /picture stopped/i);
    } finally {
      player.close();
      timers.forEach(clearInterval);
    }
  }));

test('a stalled picture recovers cleanly when a fresh picture arrives', () =>
  withWebCodecs(async () => {
    const states = [];
    let ended = null;
    let connects = 0;
    const timers = [];

    const source = {
      arcadeStreamIn: async () => {},
      arcadeStreamOut: async (_id, signal) => {
        connects++;
        const s = streamOf(signal);
        s.push(jsonFrame(KIND.HELLO, 0, { width: 320, height: 240, sound: true }));
        s.push(jsonFrame(KIND.STATE, 1, { state: 'playing', words: '' }));
        s.push(frame(KIND.CONFIG, 0, 2, AVCC));
        if (connects === 1) {
          s.push(frame(KIND.PICTURE, 1, 10, [1, 2, 3]));
          const sound = setInterval(() => {
            if (signal.aborted) return clearInterval(sound);
            s.push(frame(KIND.SOUND, 0, 20, [0, 1]));
          }, 12);
          timers.push(sound);
        } else {
          // Video resumes with a strictly newer timestamp!
          let stamp = 100;
          const both = setInterval(() => {
            if (signal.aborted) return clearInterval(both);
            stamp += 16;
            s.push(frame(KIND.PICTURE, 1, stamp, [4, 5, 6]));
            s.push(frame(KIND.SOUND, 0, stamp, [0, 1]));
          }, 15);
          timers.push(both);
        }
        return s.response;
      },
    };

    const player = new Player(
      source,
      'g1',
      fakeCanvas(),
      {
        state: (st) => states.push(st),
        over: (words) => (ended = words),
      },
      { tickMs: 10, silentMs: 150, videoStallMs: 65, retryMs: [10, 10] },
    );

    try {
      player.start();
      await new Promise((r) => setTimeout(r, 240));
      assert.equal(ended, null, 'game should keep running after video resumes');
      assert.equal(connects, 2, 'should recover on the first reconnect');
      assert.ok(states.includes('stalled'));
      assert.equal(states.at(-1), 'playing', `expected playing after recovery, saw ${states.join(',')}`);
    } finally {
      player.close();
      timers.forEach(clearInterval);
    }
  }));

test('a paused game or one still starting never triggers a picture stall', () =>
  withWebCodecs(async () => {
    for (const mode of ['starting', 'paused']) {
      const states = [];
      let ended = null;
      let connects = 0;

      const source = {
        arcadeStreamIn: async () => {},
        arcadeStreamOut: async (_id, signal) => {
          connects++;
          const s = streamOf(signal);
          s.push(jsonFrame(KIND.HELLO, 0, { width: 320, height: 240, sound: false }));
          if (mode === 'paused') {
            s.push(jsonFrame(KIND.STATE, 1, { state: 'playing', words: '' }));
            s.push(frame(KIND.CONFIG, 0, 2, AVCC));
            s.push(frame(KIND.PICTURE, 1, 10, [1, 2, 3]));
            s.push(jsonFrame(KIND.STATE, 15, { state: 'paused', words: '' }));
          }
          return s.response;
        },
      };

      const player = new Player(
        source,
        'g1',
        fakeCanvas(),
        {
          state: (st) => states.push(st),
          over: (words) => (ended = words),
        },
        { tickMs: 10, silentMs: 60, videoStallMs: 50, retryMs: [10] },
      );

      try {
        player.start();
        await new Promise((r) => setTimeout(r, 140));
        assert.equal(connects, 1, `${mode}: should not reconnect`);
        assert.ok(!states.includes('stalled'), `${mode}: should not stall`);
        assert.equal(ended, null, `${mode}: should not end`);
      } finally {
        player.close();
      }
    }
  }));
