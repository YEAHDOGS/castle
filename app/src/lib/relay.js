// The line between the app and the box's terminal or screen (castled/src/relay.rs): one
// long answer that keeps bringing what the box sends, and short posts carrying what the
// app sends, in order, one at a time, gathered while the previous one is on its way.

const GATHER_MS = 12; // waits this long for more input before sending, so typing goes in few posts

/**
 * Opens the box's terminal or screen.
 * @param {object} source the box adapter (box.js)
 * @param {'terminal' | 'screen' | 'torrents'} kind
 * @param {{ ondata: (bytes: Uint8Array) => void, onclose: (reason: string) => void }} handlers
 * @returns {Promise<{ send: (bytes: Uint8Array) => void, close: () => void }>}
 */
export async function openRelay(source, kind, { ondata, onclose }) {
  const id = await source.relayOpen(kind);
  const stop = new AbortController();
  let closed = false;
  const finish = (reason) => {
    if (closed) return;
    closed = true;
    stop.abort();
    source.relayClose(id).catch(() => {});
    onclose(reason);
  };

  // What the box sends.
  (async () => {
    try {
      const res = await source.relayOut(id, stop.signal);
      const reader = res.body.getReader();
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        if (value?.length) ondata(value);
      }
      finish('');
    } catch (err) {
      finish(stop.signal.aborted ? '' : err?.message || 'The connection to the box ended.');
    }
  })();

  // What the app sends.
  let queue = [];
  let queued = 0;
  let sending = false;
  let timer = null;
  async function flush() {
    timer = null;
    if (sending || !queued || closed) return;
    const body = new Uint8Array(queued);
    let at = 0;
    for (const part of queue) {
      body.set(part, at);
      at += part.length;
    }
    queue = [];
    queued = 0;
    sending = true;
    try {
      await source.relayIn(id, body);
    } catch (err) {
      finish(err?.message || 'The box stopped taking input.');
    } finally {
      sending = false;
    }
    if (queued) flush();
  }

  return {
    send(bytes) {
      if (closed || !bytes.length) return;
      queue.push(bytes);
      queued += bytes.length;
      if (!sending && !timer) timer = setTimeout(flush, GATHER_MS);
    },
    close() {
      finish('');
    },
  };
}
