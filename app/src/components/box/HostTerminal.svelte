<!-- HostTerminal: the box's own sign-in prompt, as if sitting at its keyboard. The box asks
     for an account and its password (the system checks them, not Castle); what follows is
     that account's shell. The keys typed are never recorded; closing this hangs up the line.
     On a phone, a row of keys a phone keyboard lacks sits under the screen. -->
<script>
  import { onMount, onDestroy, tick } from 'svelte';
  import { TerminalSquare, Power, RotateCcw, ClipboardPaste } from '@lucide/svelte';
  import { openRelay } from '../../lib/relay.js';
  import { Terminal, rowHtml, keyBytes } from '../../lib/vt.js';

  let { source } = $props();

  const KIND_DATA = 0;
  const KIND_SIZE = 1;
  const KIND_ENDED = 2;
  const MAX_FRAME = 65535;
  const encoder = new TextEncoder();

  let state = $state('idle'); // idle | connecting | open | ended
  let problem = $state('');
  let title = $state('');
  let ctrlHeld = $state(false);
  let altHeld = $state(false);
  let line = null; // the relay
  let term = null;
  let viewport; // the scrolling element
  let scrollbackEl; // rows that have scrolled off
  let screenEl; // the live rows
  let input; // the hidden textarea that takes the keyboard
  let measure; // a cell, measured for the size
  let rowEls = [];
  let shownScrolledOff = 0;
  let pending = new Uint8Array(0); // part of a frame from the box
  let drawQueued = false;
  let observer;
  let lastCursor = -1;

  function frame(kind, data) {
    const out = new Uint8Array(3 + data.length);
    out[0] = kind;
    out[1] = data.length >> 8;
    out[2] = data.length & 255;
    out.set(data, 3);
    return out;
  }

  function sendText(text) {
    if (!line || state !== 'open') return;
    const bytes = encoder.encode(text);
    for (let at = 0; at < bytes.length; at += MAX_FRAME) line.send(frame(KIND_DATA, bytes.subarray(at, at + MAX_FRAME)));
  }

  function sendSize() {
    if (!line || !term) return;
    line.send(frame(KIND_SIZE, new Uint8Array([term.cols >> 8, term.cols & 255, term.rows >> 8, term.rows & 255])));
  }

  function received(chunk) {
    const joined = new Uint8Array(pending.length + chunk.length);
    joined.set(pending);
    joined.set(chunk, pending.length);
    let at = 0;
    while (joined.length - at >= 3) {
      const len = (joined[at + 1] << 8) | joined[at + 2];
      if (joined.length - at < 3 + len) break;
      const kind = joined[at];
      const body = joined.subarray(at + 3, at + 3 + len);
      at += 3 + len;
      if (kind === KIND_DATA) term.write(body);
      else if (kind === KIND_ENDED) {
        state = 'ended';
        problem = 'Signed out. The line to the box is closed.';
      }
    }
    pending = joined.slice(at);
    queueDraw();
  }

  function queueDraw() {
    if (drawQueued) return;
    drawQueued = true;
    requestAnimationFrame(draw);
  }

  function draw() {
    drawQueued = false;
    if (!term || !screenEl) return;
    const nearBottom = viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight < 40;
    // Rows that scrolled off since the last draw join the scrollback.
    const fresh = Math.min(term.scrolledOff - shownScrolledOff, term.scrollback.length);
    if (fresh > 0) {
      const html = term.scrollback.slice(-fresh).map((row) => `<div>${rowHtml(row) || ' '}</div>`).join('');
      scrollbackEl.insertAdjacentHTML('beforeend', html);
      while (scrollbackEl.childElementCount > term.scrollback.length) scrollbackEl.firstElementChild.remove();
    }
    if (term.scrollback.length === 0 && scrollbackEl.childElementCount) scrollbackEl.replaceChildren();
    shownScrolledOff = term.scrolledOff;
    while (rowEls.length < term.rows) {
      const el = document.createElement('div');
      screenEl.append(el);
      rowEls.push(el);
    }
    while (rowEls.length > term.rows) rowEls.pop().remove();
    const cursorRow = term.modes.cursorVisible && state === 'open' ? term.y : -1;
    if (lastCursor !== cursorRow) {
      term.dirty.add(lastCursor);
      term.dirty.add(cursorRow);
    }
    term.dirty.add(term.y);
    for (const y of term.dirty) {
      if (y < 0 || y >= term.rows) continue;
      rowEls[y].innerHTML = rowHtml(term.screen[y], y === cursorRow ? term.x : -1) || ' ';
    }
    term.dirty.clear();
    lastCursor = cursorRow;
    if (nearBottom) viewport.scrollTop = viewport.scrollHeight;
  }

  function fit() {
    if (!term || !viewport || !measure) return;
    const cell = measure.getBoundingClientRect();
    if (!cell.width || !cell.height) return;
    const cols = Math.floor((viewport.clientWidth - 16) / cell.width);
    const rows = Math.floor((viewport.clientHeight - 16) / cell.height);
    if (term.resize(cols, rows)) {
      rowEls.forEach((el) => el.remove());
      rowEls = [];
      sendSize();
      queueDraw();
    }
  }

  async function connect() {
    line?.close();
    state = 'connecting';
    problem = '';
    title = '';
    pending = new Uint8Array(0);
    shownScrolledOff = 0;
    scrollbackEl?.replaceChildren();
    rowEls.forEach((el) => el.remove());
    rowEls = [];
    term = new Terminal(80, 24, { reply: sendText, ontitle: (t) => (title = t) });
    await tick();
    fit();
    try {
      line = await openRelay(source, 'terminal', {
        ondata: received,
        onclose: (reason) => {
          if (state !== 'ended') problem = reason || 'The line to the box is closed.';
          state = 'ended';
          queueDraw();
        },
      });
      state = 'open';
      sendSize();
      input?.focus();
      queueDraw();
    } catch (err) {
      state = 'ended';
      problem = err?.message || 'The terminal could not be opened.';
    }
  }

  function keydown(e) {
    if (state !== 'open' || e.isComposing || e.keyCode === 229) return;
    // Copy what is selected instead of sending Ctrl+C, when something is.
    if ((e.ctrlKey || e.metaKey) && e.key === 'c' && String(window.getSelection())) return;
    if (e.ctrlKey && e.shiftKey && (e.key === 'V' || e.key === 'C')) return;
    const bytes = keyBytes({ key: e.key, ctrlKey: e.ctrlKey || ctrlHeld, altKey: e.altKey || altHeld, shiftKey: e.shiftKey, metaKey: e.metaKey }, term.modes);
    if (bytes === null) return;
    e.preventDefault();
    ctrlHeld = altHeld = false;
    sendText(bytes);
    viewport.scrollTop = viewport.scrollHeight;
  }

  // Phones type through the text box (their keyboards send no usable key codes): send what
  // was added, and keep one character in it so Backspace always has something to delete.
  const KEEP = ' ';
  function typed(e) {
    if (state !== 'open') return;
    if (e.inputType === 'deleteContentBackward') sendText('\x7f');
    else if (e.inputType === 'insertLineBreak') sendText('\r');
    else {
      const text = input.value.startsWith(KEEP) ? input.value.slice(KEEP.length) : input.value;
      if (text) {
        if (ctrlHeld || altHeld) {
          for (const ch of text) sendText(keyBytes({ key: ch, ctrlKey: ctrlHeld, altKey: altHeld }, term.modes) ?? ch);
          ctrlHeld = altHeld = false;
        } else sendText(text.replace(/\n/g, '\r'));
      }
    }
    input.value = KEEP;
  }

  function paste(text) {
    if (!text) return;
    sendText(term.modes.bracketedPaste ? `\x1b[200~${text}\x1b[201~` : text);
  }

  async function pasteFromClipboard() {
    try {
      paste(await navigator.clipboard.readText());
    } catch {
      problem = 'This device would not share its clipboard; paste with the keyboard instead.';
    }
    input?.focus();
  }

  function key(name) {
    sendText(keyBytes({ key: name, ctrlKey: ctrlHeld, altKey: altHeld }, term.modes) ?? '');
    ctrlHeld = altHeld = false;
    input?.focus();
  }

  onMount(() => {
    observer = new ResizeObserver(() => fit());
    observer.observe(viewport);
    connect();
  });

  onDestroy(() => {
    observer?.disconnect();
    line?.close();
  });
</script>

<div class="flex h-full min-h-[24rem] flex-col">
  <div class="mb-2 flex flex-wrap items-center gap-2">
    <TerminalSquare class="h-4 w-4 text-chiral" />
    <p class="micro min-w-0 flex-1 truncate text-text-dim">
      {state === 'open' ? (title ? title.toUpperCase() : 'THE BOX’S OWN SIGN-IN · KEYS TYPED HERE ARE NEVER RECORDED') : state === 'connecting' ? 'CONNECTING…' : 'CLOSED'}
    </p>
    <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={pasteFromClipboard} disabled={state !== 'open'}>
      <ClipboardPaste class="h-3.5 w-3.5" /> PASTE
    </button>
    {#if state === 'open'}
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={() => line?.close()}>
        <Power class="h-3.5 w-3.5" /> HANG UP
      </button>
    {:else if state === 'ended'}
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-chiral/60 px-3 font-bold text-white" onclick={connect}>
        <RotateCcw class="h-3.5 w-3.5" /> OPEN AGAIN
      </button>
    {/if}
  </div>

  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
  <div
    bind:this={viewport}
    class="terminal relative min-h-0 flex-1 overflow-y-auto overflow-x-hidden border border-hairline p-2 font-mono text-[13px] leading-[1.25] {state === 'ended' ? 'opacity-70' : ''}"
    onclick={() => {
      if (!String(window.getSelection())) input?.focus();
    }}
  >
    <span bind:this={measure} class="pointer-events-none invisible absolute left-0 top-0 whitespace-pre" aria-hidden="true">W</span>
    <div bind:this={scrollbackEl} class="whitespace-pre"></div>
    <div bind:this={screenEl} class="whitespace-pre"></div>
    <textarea
      bind:this={input}
      class="absolute bottom-0 left-0 h-px w-px resize-none opacity-0"
      aria-label="Type into the box's terminal"
      autocapitalize="off"
      autocomplete="off"
      autocorrect="off"
      spellcheck="false"
      value={KEEP}
      onkeydown={keydown}
      oninput={typed}
      onpaste={(e) => {
        e.preventDefault();
        paste(e.clipboardData?.getData('text') || '');
      }}
    ></textarea>
  </div>

  {#if problem}
    <p class="mt-2 text-[13px] {state === 'ended' ? 'text-text-dim' : 'text-chiral'}">{problem}</p>
  {/if}

  <div class="mt-2 flex gap-1 overflow-x-auto md:hidden" aria-label="Keys a phone keyboard lacks">
    {#each ['Escape', 'Tab', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', '|', '/', '-', '~', 'Home', 'End'] as name (name)}
      <button class="micro h-10 min-w-10 shrink-0 border border-hairline px-2 font-bold text-white" onclick={() => key(name)}>
        {{ Escape: 'ESC', Tab: 'TAB', ArrowUp: '↑', ArrowDown: '↓', ArrowLeft: '←', ArrowRight: '→', Home: 'HOME', End: 'END' }[name] || name}
      </button>
    {/each}
    <button class="micro h-10 shrink-0 border px-2 font-bold {ctrlHeld ? 'border-chiral bg-chiral-dim text-white' : 'border-hairline text-white'}" onclick={() => ((ctrlHeld = !ctrlHeld), input?.focus())}>CTRL</button>
    <button class="micro h-10 shrink-0 border px-2 font-bold {altHeld ? 'border-chiral bg-chiral-dim text-white' : 'border-hairline text-white'}" onclick={() => ((altHeld = !altHeld), input?.focus())}>ALT</button>
  </div>
</div>

<style>
  .terminal {
    --term-fg: #d7dae0;
    --term-bg: #0b0c0f;
    background: var(--term-bg);
    color: var(--term-fg);
  }
  .terminal :global(.term-cursor) {
    outline: 1px solid var(--color-chiral);
  }
</style>
