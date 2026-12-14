// BoxUplink: how castle.dogs.red reaches a box that has no tunnel of its own (notes/self-host.md).
//
// The box dials out: it keeps one WebSocket open to this Durable Object (one object per castle,
// `idFromName(<castle>)`), through castle.dogs.red/api/door/uplink, signed with its secret. A
// request for castle.dogs.red/<castle>/... comes here from castle-edge (already signed with
// X-Castle-Edge, exactly as the Workers VPC path signs it) and goes down that socket; the
// answer comes back up it. Nothing on the box listens to the internet, there is no tunnel
// program, no DNS record, and no Cloudflare setting per box.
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

export const T = Object.freeze({ OPEN: 1, BODY: 2, END: 3, HEAD: 4, RESET: 5, CREDIT: 6 });
export const WINDOW = 2 * 1024 * 1024;
export const CHUNK = 256 * 1024;
export const MAX_STREAMS = 64;
export const HEAD_WAIT_MS = 60_000;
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

export class BoxUplink {
  constructor(ctx, env) {
    this.ctx = ctx;
    this.env = env;
    /** @type {Map<number, object>} streams in flight, by id */
    this.streams = new Map();
    this.next = 1;
    // Keep-alive without waking the object (or billing it).
    if (typeof ctx.setWebSocketAutoResponse === 'function' && typeof WebSocketRequestResponsePair === 'function') {
      ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair('ping', 'pong'));
    }
  }

  socket() {
    return this.ctx.getWebSockets('box')[0] || null;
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

  accept(request) {
    if ((request.headers.get('Upgrade') || '').toLowerCase() !== 'websocket') return json({ error: 'websocket only' }, 426);
    // The newest connection wins: a box that restarted must not wait for its old socket to time out.
    for (const old of this.ctx.getWebSockets('box')) {
      try {
        old.close(1012, 'replaced');
      } catch {
        /* already closed */
      }
    }
    this.failAll('the box reconnected');
    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    this.ctx.acceptWebSocket(server, ['box']);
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
    for (const st of this.streams.values()) this.fail(st, why);
    this.streams.clear();
  }

  fail(st, why) {
    if (st.done) return;
    st.done = true;
    st.error = why || 'reset';
    st.rejectHead?.(new Error(st.error));
    for (const wake of st.creditWaiters.splice(0)) wake();
    st.wake?.();
    this.streams.delete(st.id);
  }

  reset(st, why) {
    if (!st.done) this.send(st.ws, frame(T.RESET, st.id, why));
    this.fail(st, why);
  }

  async proxy(request, url) {
    const ws = this.socket();
    if (!ws) return unreachable();
    if (this.streams.size >= MAX_STREAMS) return json({ error: 'This castle is busy. Try again in a moment.' }, 503);
    const id = this.next;
    this.next = this.next >= 0x7fffffff ? 1 : this.next + 1;
    const st = { id, ws, sendCredit: WINDOW, creditWaiters: [], queue: [], ended: false, done: false, error: '', wake: null, resolveHead: null, rejectHead: null };
    const head = new Promise((resolve, reject) => {
      st.resolveHead = resolve;
      st.rejectHead = reject;
    });
    this.streams.set(id, st);
    const headers = [];
    for (const [name, value] of request.headers) headers.push([name, value]);
    if (!this.send(ws, frame(T.OPEN, id, JSON.stringify({ m: request.method, p: `${url.pathname}${url.search}`, h: headers })))) {
      this.fail(st, 'send failed');
      return unreachable();
    }
    // The request's body goes down while the answer is awaited (an upload's answer comes after it).
    this.pump(st, request.method === 'GET' || request.method === 'HEAD' ? null : request.body);
    let timer;
    const timeout = new Promise((_, reject) => {
      timer = setTimeout(() => reject(new Error('timeout')), HEAD_WAIT_MS);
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
    while (!st.queue.length && !st.ended && !st.done) {
      await new Promise((resolve) => {
        st.wake = resolve;
      });
      st.wake = null;
    }
    if (st.queue.length) {
      const chunk = st.queue.shift();
      controller.enqueue(chunk);
      if (!st.done) this.send(st.ws, creditFrame(st.id, chunk.length));
      return;
    }
    if (st.ended) {
      controller.close();
      this.streams.delete(st.id);
      st.done = true;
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
          st.sendCredit -= piece.length;
          if (!this.send(st.ws, frame(T.BODY, st.id, piece))) return this.fail(st, 'send failed');
        }
      }
      if (!st.done) this.send(st.ws, frame(T.END, st.id));
    } catch {
      this.reset(st, 'the request body broke off');
    }
  }

  // ---- WebSocket Hibernation handlers ----

  webSocketMessage(ws, message) {
    if (typeof message === 'string') {
      if (message === 'ping') this.send(ws, 'pong');
      return;
    }
    const got = parseFrame(message);
    if (!got) return;
    const st = this.streams.get(got.stream);
    if (!st || st.ws !== ws) {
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
      case T.BODY:
        if (got.payload.length > CHUNK) return this.reset(st, 'chunk too large');
        st.queue.push(got.payload.slice());
        st.wake?.();
        return;
      case T.END:
        st.ended = true;
        st.wake?.();
        return;
      case T.CREDIT:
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

  webSocketClose(ws) {
    for (const st of [...this.streams.values()]) if (st.ws === ws) this.fail(st, 'the box went offline');
  }

  webSocketError(ws) {
    this.webSocketClose(ws);
  }
}
