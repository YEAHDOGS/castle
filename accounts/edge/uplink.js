// BoxUplink: how castle.dogs.red reaches a box that has no tunnel of its own (notes/self-host.md).
//
// The box dials out: it keeps one WebSocket open to this Durable Object (one object per castle,
// `idFromName(<castle>)`), through castle.dogs.red/api/door/uplink, signed with its secret. A
// request for castle.dogs.red/<castle>/... comes here from castle-edge (already signed with
// X-Castle-Edge, exactly as the Workers VPC path signs it) and goes down that socket; the
// answer comes back up it. Nothing on the box listens to the internet, there is no tunnel
// program, no DNS record, and no Cloudflare setting per box.
//
// What it carries is the apps' sealed channel (notes/zero-trust.md): castle.dogs.red/<castle>/
// api/v1/seal requests whose bodies, both ways, are ciphertext this object cannot read. It sees
// the castle, sizes and timing, nothing more.
//
// Free plan: the socket uses the WebSocket Hibernation API, so an idle box costs nothing
// (`ping` is answered by the runtime without waking the object). Each proxied request is one
// Durable Object request; messages from the box are billed 20 to 1.
//
// Wire format, both ways: binary messages, [type: u8][stream: u32 big-endian][payload].
//   OPEN   1  edge -> box  JSON { m: method, p: path and query, h: [[name, value], ...] }
//   BODY   2  both         bytes (at most CHUNK)
//   END    3  both         the body is complete
//   HEAD   4  box -> edge  JSON { s: status, h: [[name, value], ...] }
//   RESET  5  both         UTF-8 reason: the stream is over, unfinished
//   CREDIT 6  both         u32 big-endian: that many body bytes were taken; send more
// Each side may have at most WINDOW body bytes in flight per stream until the other gives
// CREDIT, so a fast box and a slow phone never pile a film up in this object's memory.
// Text messages: 'ping' / 'pong' (keep-alive), 'nudge' (edge -> box: look for join requests).
//
// Limits, so one castle can never use up the account's free Durable Object time (and with it
// everyone's sign-in; notes/self-host.md has the arithmetic):
// - a box that stops answering is cut off after HEAD_WAIT_MS with no progress at all (an upload
//   that keeps moving may take as long as it takes);
// - at most MAX_QUEUED bytes wait in this object for slow readers, all streams together;
// - each castle has a daily share (DAILY): time this object is kept busy, bytes, and calls.
//   Past any of them it answers 429 until the next day (UTC). The count rides on the box's
//   socket (serializeAttachment, kept through hibernation for free) and is written to storage
//   now and then.

export const T = Object.freeze({ OPEN: 1, BODY: 2, END: 3, HEAD: 4, RESET: 5, CREDIT: 6 });
export const WINDOW = 2 * 1024 * 1024;
export const CHUNK = 256 * 1024;
export const MAX_STREAMS = 64;
export const HEAD_WAIT_MS = 60_000;
export const MAX_QUEUED = 32 * 1024 * 1024;
// frames: every WebSocket message from the box wakes this object (20 messages bill as one request).
export const DAILY = Object.freeze({ seconds: 2 * 3600, bytes: 10 * 1024 ** 3, requests: 10_000, frames: 200_000 });
/** Frames naming no live stream, or malformed, that a box may send in one connection before it is cut off. */
const MAX_STRAY_FRAMES = 64;
/** About the hibernation grace: the most one idle frame is charged as awake time. */
const STRAY_WAKE_SECONDS = 10;
/** Streams just let go whose late frames (an END after a 204, chunks after a cancel) are expected. */
const RECENT_DROPS = 256;
const STORE_EVERY_MS = 10 * 60_000;
const MAX_HEAD_BYTES = 64 * 1024;
const NULL_BODY = new Set([101, 204, 205, 304]);
const HOP = new Set(['connection', 'keep-alive', 'proxy-connection', 'transfer-encoding', 'upgrade', 'te', 'trailer', 'content-length']);
const encoder = new TextEncoder();
const decoder = new TextDecoder();

export function frame(type, stream, payload = new Uint8Array(0)) {
  const body = typeof payload === 'string' ? encoder.encode(payload) : payload;
  const out = new Uint8Array(5 + body.length);
  out[0] = type;
  new DataView(out.buffer).setUint32(1, stream >>> 0);
  out.set(body, 5);
  return out;
}

export function parseFrame(data) {
  const bytes = data instanceof Uint8Array ? data : new Uint8Array(data);
  if (bytes.length < 5) return null;
  const type = bytes[0];
  if (type < T.OPEN || type > T.CREDIT) return null;
  return { type, stream: new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(1), payload: bytes.subarray(5) };
}

export const creditFrame = (stream, n) => {
  const n4 = new Uint8Array(4);
  new DataView(n4.buffer).setUint32(0, n >>> 0);
  return frame(T.CREDIT, stream, n4);
};

const readU32 = (payload) => (payload.length >= 4 ? new DataView(payload.buffer, payload.byteOffset, 4).getUint32(0) : 0);

function json(body, status) {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json; charset=utf-8', 'Cache-Control': 'no-store' } });
}

const unreachable = () => json({ error: 'This castle could not be reached right now. Check that its box is online.' }, 502);
const spent = () => json({ error: "This castle has used today's share. It opens again tomorrow.", spent: true }, 429);
const dayOf = (ms) => Math.floor(ms / 86_400_000);
const freshUsage = (now) => ({ day: dayOf(now), seconds: 0, bytes: 0, requests: 0, frames: 0, strays: 0 });

/** The day's usage that was kept, if it is today's and well formed. */
function usageFrom(saved, now) {
  if (!saved || typeof saved !== 'object' || saved.day !== dayOf(now)) return null;
  const n = (v) => (Number.isFinite(v) && v >= 0 ? v : 0);
  return { day: saved.day, seconds: n(saved.seconds), bytes: n(saved.bytes), requests: n(saved.requests), frames: n(saved.frames), strays: n(saved.strays) };
}

export class BoxUplink {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
    /** @type {Map<number, object>} streams in flight, by id */
    this.streams = new Map();
    /** ids of streams just let go, oldest first (RECENT_DROPS) */
    this.recent = [];
    this.next = 1;
    /** bytes from the box waiting for readers, all streams together */
    this.queued = 0;
    /** today's share used: { day, seconds, bytes, requests } (see `usage`) */
    this.usageNow = null;
    this.storedAt = 0;
    this.busySince = null;
    this.now = () => Date.now();
    this.waitMs = HEAD_WAIT_MS;
    // Keep-alive without waking the object (or billing it).
    if (typeof ctx.setWebSocketAutoResponse === 'function' && typeof WebSocketRequestResponsePair === 'function') {
      ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
    }
  }

  /** The newest open box socket: a replaced one may linger, closing, until its far end answers. */
  socket() {
    const open = this.ctx.getWebSockets('box').filter((ws) => ws.readyState === undefined || ws.readyState === 1);
    return open[open.length - 1] || null;
  }

  async fetch(request) {
    const url = new URL(request.url);
    if (url.pathname === '/_uplink/connect') return this.accept(request);
    if (url.pathname === '/_uplink/nudge') {
      const ws = this.socket();
      if (ws) this.send(ws, 'nudge');
      return json({ ok: true, connected: !!ws }, 200);
    }
    if (url.pathname === '/_uplink/state') return json({ connected: !!this.socket() }, 200);
    return this.proxy(request, url);
  }

  async accept(request) {
    if ((request.headers.get('Upgrade') || '').toLowerCase() !== 'websocket') return json({ error: 'websocket only' }, 426);
    // Read the day's count off the old socket and storage before the old socket goes, so a
    // reconnect never starts the day over.
    this.usage();
    await this.loadUsage();
    // A box past today's share waits for tomorrow (castled sleeps on `spent`).
    if (this.overShare()) return spent();
    // An accepted connection is a call: a box that keeps reconnecting spends its day.
    this.usage().requests += 1;
    // The newest connection wins: a box that restarted must not wait for its old socket to time out.
    for (const old of this.ctx.getWebSockets('box')) {
      try {
        old.close(1012, 'replaced');
      } catch {
        /* already closed */
      }
    }
    this.failAll('the box reconnected');
    this.usage().strays = 0;
    this.recent.length = 0;
    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    this.ctx.acceptWebSocket(server, ['box']);
    // The day's count goes on with the new socket, and is stored now.
    this.keepUsage(true);
    return new Response(null, { status: 101, webSocket: client });
  }

  send(ws, data) {
    try {
      ws.send(data);
      return true;
    } catch {
      return false;
    }
  }

  failAll(why) {
    for (const st of [...this.streams.values()]) this.fail(st, why);
  }

  fail(st, why) {
    if (st.done) return;
    st.done = true;
    st.error = why || 'reset';
    st.rejectHead?.(new Error(st.error));
    for (const wake of st.creditWaiters.splice(0)) wake();
    st.wake?.();
    this.drop(st);
  }

  /** A stream is over: its waiting bytes are let go, and an idle object stops counting time. */
  drop(st) {
    if (st.watch) clearInterval(st.watch);
    // Time while streams were live is counted by busySince: idle time is charged from here.
    if (this.streams.size === 1 && this.streams.has(st.id)) this.lastFrameAt = this.now();
    st.watch = null;
    if (this.streams.has(st.id)) {
      this.recent.push(st.id);
      if (this.recent.length > RECENT_DROPS) this.recent.shift();
    }
    this.queued -= st.queued;
    st.queued = 0;
    st.queue.length = 0;
    this.streams.delete(st.id);
    if (this.streams.size === 0 && this.busySince !== null) {
      const u = this.usage();
      u.seconds += Math.max(0, this.now() - this.busySince) / 1000;
      this.busySince = null;
      this.keepUsage(false);
    }
  }

  // ---- Today's share ----

  /** Today's usage, from memory, else from the box's socket where it rides through hibernation. */
  usage() {
    const now = this.now();
    if (!this.usageNow) {
      let saved = null;
      try {
        saved = this.socket()?.deserializeAttachment?.();
      } catch {
        /* nothing kept */
      }
      // Stream ids are never reused: where they had got to rides on the socket too.
      if (Number.isInteger(saved?.next) && saved.next > this.next) this.next = saved.next;
      this.usageNow = usageFrom(saved, now) || freshUsage(now);
    }
    if (this.usageNow.day !== dayOf(now)) {
      this.usageNow = freshUsage(now);
      if (this.busySince !== null) this.busySince = now;
    }
    return this.usageNow;
  }

  /** Once per wake: storage may know more than the socket (a new socket, a restarted object). */
  async loadUsage() {
    if (this.usageLoaded) return;
    this.usageLoaded = true;
    try {
      const stored = usageFrom(await this.ctx.storage?.get?.('usage'), this.now());
      if (!stored) return;
      const u = this.usage();
      for (const key of ['seconds', 'bytes', 'requests', 'frames']) u[key] = Math.max(u[key], stored[key]);
    } catch {
      /* the count goes on from memory */
    }
  }

  keepUsage(force) {
    const u = this.usageNow;
    if (!u) return;
    try {
      this.socket()?.serializeAttachment?.({ ...u, next: this.next });
    } catch {
      /* the socket went */
    }
    if (force || this.now() - this.storedAt >= STORE_EVERY_MS) {
      this.storedAt = this.now();
      try {
        this.ctx.storage?.put?.('usage', { ...u })?.catch?.(() => {});
      } catch {
        /* kept on the socket at least */
      }
    }
  }

  /** Whether today's share is used up, counting the time this object has been busy so far. */
  overShare() {
    const u = this.usage();
    const busy = this.busySince === null ? 0 : (this.now() - this.busySince) / 1000;
    return u.seconds + busy >= DAILY.seconds || u.bytes >= DAILY.bytes || u.requests >= DAILY.requests || u.frames >= DAILY.frames;
  }

  /** Waits for `st.wake` or `ms`: true if the time ran out first. */
  waitOn(st, ms) {
    return new Promise((resolve) => {
      const timer = setTimeout(() => {
        st.wake = null;
        resolve(true);
      }, ms);
      st.wake = () => {
        clearTimeout(timer);
        st.wake = null;
        resolve(false);
      };
    });
  }

  reset(st, why) {
    if (!st.done) this.send(st.ws, frame(T.RESET, st.id, why));
    this.fail(st, why);
  }

  async proxy(request, url) {
    const ws = this.socket();
    if (!ws) return unreachable();
    if (this.streams.size >= MAX_STREAMS) return json({ error: 'This castle is busy. Try again in a moment.' }, 503);
    await this.loadUsage();
    if (this.overShare()) return spent();
    this.usage().requests += 1;
    const id = this.next;
    this.next = this.next >= 0x7fffffff ? 1 : this.next + 1;
    const st = { id, ws, sendCredit: WINDOW, creditWaiters: [], queue: [], queued: 0, ended: false, done: false, error: '', wake: null, resolveHead: null, rejectHead: null, progressAt: this.now() };
    const head = new Promise((resolve, reject) => {
      st.resolveHead = resolve;
      st.rejectHead = reject;
    });
    this.streams.set(id, st);
    if (this.busySince === null) this.busySince = this.now();
    const headers = [];
    for (const [name, value] of request.headers) headers.push([name, value]);
    if (!this.send(ws, frame(T.OPEN, id, JSON.stringify({ m: request.method, p: `${url.pathname}${url.search}`, h: headers })))) {
      this.fail(st, 'send failed');
      return unreachable();
    }
    // The request's body goes down while the answer is awaited (an upload's answer comes after it).
    this.pump(st, request.method === 'GET' || request.method === 'HEAD' ? null : request.body);
    // Timed from the last sign of life, not from the start: an upload's answer comes only
    // after its last byte, and a big one may take far longer than HEAD_WAIT_MS to send.
    let timer;
    const timeout = new Promise((_, reject) => {
      const watch = () => {
        const idle = this.now() - st.progressAt;
        if (idle >= this.waitMs) reject(new Error('timeout'));
        else timer = setTimeout(watch, this.waitMs - idle);
      };
      timer = setTimeout(watch, this.waitMs);
    });
    let said;
    try {
      said = await Promise.race([head, timeout]);
    } catch (err) {
      this.reset(st, err?.message === 'timeout' ? 'timeout' : 'failed');
      return err?.message === 'timeout' ? json({ error: 'This castle took too long to answer.' }, 504) : unreachable();
    } finally {
      clearTimeout(timer);
    }
    const out = new Headers();
    for (const pair of Array.isArray(said.h) ? said.h : []) {
      if (!Array.isArray(pair) || pair.length !== 2) continue;
      const [name, value] = pair.map(String);
      if (HOP.has(name.toLowerCase())) continue;
      try {
        out.append(name, value);
      } catch {
        /* a header Workers will not carry */
      }
    }
    const status = Number.isInteger(said.s) && said.s >= 200 && said.s <= 599 ? said.s : 502;
    if (NULL_BODY.has(status) || request.method === 'HEAD') {
      // No body may go with these: the box's END is not waited for.
      this.reset(st, 'no body');
      return new Response(null, { status, headers: out });
    }
    // The reader may stop reading while its connection stays open: that would keep this
    // object awake past the day's share. Cut a stream whose waiting bytes nobody takes.
    st.pulledAt = this.now();
    st.watch = setInterval(() => {
      if (st.done) return this.drop(st);
      if (this.overShare()) return this.reset(st, "today's share is used");
      if (st.queue.length && this.now() - st.pulledAt >= this.waitMs) this.reset(st, 'nobody is reading');
    }, Math.max(50, Math.min(this.waitMs, 15_000)));
    // Node (tests) would otherwise wait on it; Workers' timers have no unref.
    st.watch?.unref?.();
    const body = new ReadableStream(
      {
        pull: (controller) => this.pull(st, controller),
        cancel: () => this.reset(st, 'cancelled'),
      },
      { highWaterMark: 0 },
    );
    return new Response(body, { status, headers: out });
  }

  async pull(st, controller) {
    st.pulledAt = this.now();
    while (!st.queue.length && !st.ended && !st.done) {
      // A box that goes quiet mid-answer is let go, not waited on forever.
      if (await this.waitOn(st, this.waitMs)) this.reset(st, 'stalled');
    }
    if (st.queue.length && !st.done && this.overShare()) this.reset(st, "today's share is used");
    if (st.queue.length && !st.done) {
      const chunk = st.queue.shift();
      st.queued -= chunk.length;
      this.queued -= chunk.length;
      controller.enqueue(chunk);
      this.send(st.ws, creditFrame(st.id, chunk.length));
      return;
    }
    if (st.ended && !st.done) {
      controller.close();
      st.done = true;
      this.drop(st);
      return;
    }
    controller.error(new Error(st.error || 'the box stopped answering'));
  }

  async pump(st, body) {
    if (!body) {
      this.send(st.ws, frame(T.END, st.id));
      return;
    }
    const reader = body.getReader();
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        if (st.done) {
          await reader.cancel().catch(() => {});
          return;
        }
        for (let at = 0; at < value.length; at += CHUNK) {
          const piece = value.subarray(at, Math.min(at + CHUNK, value.length));
          while (st.sendCredit < piece.length && !st.done) {
            await new Promise((resolve) => st.creditWaiters.push(resolve));
          }
          if (st.done) {
            await reader.cancel().catch(() => {});
            return;
          }
          if (this.overShare()) return this.reset(st, "today's share is used");
          st.sendCredit -= piece.length;
          if (!this.send(st.ws, frame(T.BODY, st.id, piece))) return this.fail(st, 'send failed');
          st.progressAt = this.now();
          this.usage().bytes += piece.length;
        }
      }
      if (!st.done) this.send(st.ws, frame(T.END, st.id));
      st.progressAt = this.now();
    } catch {
      this.reset(st, 'the request body broke off');
    }
  }

  // ---- WebSocket Hibernation handlers ----

  webSocketMessage(ws, message) {
    // Every message counts against the day, whatever it says. With no stream live nothing else
    // counts this object's time, so the time since the last frame (up to the hibernation grace,
    // when it had gone to sleep) is charged: frames every few seconds keep it awake, and pay.
    const u = this.usage();
    u.frames += 1;
    const now = this.now();
    if (this.streams.size === 0) {
      const since = this.lastFrameAt === undefined ? STRAY_WAKE_SECONDS : (now - this.lastFrameAt) / 1000;
      u.seconds += Math.max(0, Math.min(STRAY_WAKE_SECONDS, since));
      this.keepUsage(false);
    }
    this.lastFrameAt = now;
    if (this.overShare() && this.streams.size === 0) {
      this.keepUsage(true);
      try {
        ws.close(1008, "today's share is used");
      } catch {
        /* already closed */
      }
      return;
    }
    if (typeof message === 'string') {
      if (message === 'ping') return void this.send(ws, 'pong');
      return void this.stray(ws);
    }
    const got = parseFrame(message);
    if (!got) return this.stray(ws);
    const st = this.streams.get(got.stream);
    if (!st || st.ws !== ws) {
      // Late frames of a stream just let go are expected, and cost nothing more.
      if (this.recent.includes(got.stream)) return;
      // An id this object did hand out, but no longer remembers letting go (it slept since):
      // most likely late, so it does not count toward cutting the box off (its wake is charged
      // above, like every frame while idle).
      if (got.stream > 0 && got.stream < this.next) return;
      if (this.stray(ws)) return;
      // A stream this object no longer knows (cancelled, or from before a restart): tell the box.
      if (got.type !== T.RESET && got.type !== T.CREDIT) this.send(ws, frame(T.RESET, got.stream, 'unknown stream'));
      return;
    }
    switch (got.type) {
      case T.HEAD: {
        if (got.payload.length > MAX_HEAD_BYTES) return this.reset(st, 'head too large');
        let said;
        try {
          said = JSON.parse(decoder.decode(got.payload));
        } catch {
          return this.reset(st, 'bad head');
        }
        st.resolveHead?.(said);
        st.resolveHead = null;
        st.rejectHead = null;
        return;
      }
      case T.BODY: {
        const n = got.payload.length;
        if (n > CHUNK) return this.reset(st, 'chunk too large');
        // The box sent past the credit it was given.
        if (st.queued + n > WINDOW) return this.reset(st, 'past the window');
        // Every stream's waiting bytes together stay small, whatever the box does.
        if (this.queued + n > MAX_QUEUED) return this.reset(st, 'too much waiting');
        st.queue.push(got.payload.slice());
        st.queued += n;
        this.queued += n;
        st.progressAt = this.now();
        this.usage().bytes += n;
        st.wake?.();
        return;
      }
      case T.END:
        st.ended = true;
        st.wake?.();
        return;
      case T.CREDIT:
        st.progressAt = this.now();
        st.sendCredit = Math.min(WINDOW, st.sendCredit + readU32(got.payload));
        for (const wake of st.creditWaiters.splice(0)) wake();
        return;
      case T.RESET:
        this.fail(st, decoder.decode(got.payload) || 'reset');
        return;
      default:
        return;
    }
  }

  /** A frame for nothing: a box that keeps sending them is cut off. True if it was. */
  stray(ws) {
    // Kept on the socket, so hibernating does not forget them.
    const u = this.usage();
    u.strays += 1;
    this.keepUsage(false);
    if (u.strays <= MAX_STRAY_FRAMES) return false;
    try {
      ws.close(1008, 'too many stray frames');
    } catch {
      /* already closed */
    }
    return true;
  }

  webSocketClose(ws) {
    for (const st of [...this.streams.values()]) if (st.ws === ws) this.fail(st, 'the box went offline');
  }

  webSocketError(ws) {
    this.webSocketClose(ws);
  }
}
