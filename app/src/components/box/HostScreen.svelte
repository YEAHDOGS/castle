<!-- HostScreen: the box's screen, live, with the mouse and keyboard going to it. The box
     starts a desktop when someone connects and stops it a minute after the last viewer
     leaves, so nothing runs while no one is looking. It starts locked: the account's
     password, typed on the screen, opens it. On a touch screen: tap to click, hold for the
     right button, drag with one finger to drag, with two to scroll. -->
<script>
  import { onMount, onDestroy } from 'svelte';
  import { Monitor, Power, RotateCcw, Maximize2, Minimize2, Keyboard, ClipboardPaste, ClipboardCopy, Scaling } from '@lucide/svelte';
  import { openRelay } from '../../lib/relay.js';
  import { Rfb } from '../../lib/rfb.js';

  // kind: 'screen' (the box account's desktop) or 'torrents' (qBittorrent's window).
  let { source, kind = 'screen' } = $props();

  const KEYSYMS = {
    Backspace: 0xff08, Tab: 0xff09, Enter: 0xff0d, Escape: 0xff1b, Delete: 0xffff, Home: 0xff50, End: 0xff57,
    ArrowLeft: 0xff51, ArrowUp: 0xff52, ArrowRight: 0xff53, ArrowDown: 0xff54, PageUp: 0xff55, PageDown: 0xff56,
    Insert: 0xff63, ContextMenu: 0xff67, Pause: 0xff13, ScrollLock: 0xff14, PrintScreen: 0xff61, NumLock: 0xff7f,
    CapsLock: 0xffe5, Shift: 0xffe1, Control: 0xffe3, Alt: 0xffe9, AltGraph: 0xfe03, Meta: 0xffeb, OS: 0xffeb,
  };
  const RIGHT_HAND = { ShiftRight: 0xffe2, ControlRight: 0xffe4, AltRight: 0xffea, MetaRight: 0xffec };
  const HOLD_MS = 550; // a touch held this long is the right button
  const TAP_MOVE = 10; // a touch that moved further is a drag, not a tap
  const WHEEL_STEP = 60; // pixels of scrolling per click of the wheel

  let state = $state('idle'); // idle | connecting | open | ended
  let problem = $state('');
  let name = $state('');
  let size = $state({ width: 0, height: 0 });
  let actual = $state(false); // one screen pixel per pixel, scrolling, instead of fitted
  let full = $state(false);
  let boxClipboard = $state('');
  let canResize = $state(false);
  let canvas;
  let frame; // the element that holds the canvas
  let input; // the hidden text box a phone keyboard types into
  let line = null;
  let rfb = null;
  const held = new Map(); // key code -> keysym sent down, so the same is let go

  function keysymOf(e) {
    if (RIGHT_HAND[e.code]) return RIGHT_HAND[e.code];
    if (/^F\d{1,2}$/.test(e.key)) return 0xffbe + Number(e.key.slice(1)) - 1;
    if (KEYSYMS[e.key]) return KEYSYMS[e.key];
    return charKeysym(e.key);
  }

  function charKeysym(ch) {
    if ([...ch].length !== 1) return null;
    const cp = ch.codePointAt(0);
    if ((cp >= 0x20 && cp <= 0x7e) || (cp >= 0xa0 && cp <= 0xff)) return cp;
    return 0x01000000 | cp;
  }

  async function connect() {
    line?.close();
    rfb?.stop();
    state = 'connecting';
    problem = '';
    name = '';
    try {
      line = await openRelay(source, kind, {
        ondata: (bytes) => rfb?.receive(bytes),
        onclose: (reason) => {
          rfb?.stop();
          problem = reason || problem || 'The screen closed.';
          state = 'ended';
        },
      });
      rfb = new Rfb({
        canvas,
        send: (bytes) => line?.send(bytes),
        onready: (info) => {
          state = 'open';
          name = info.name;
          canResize = rfb.canResize;
          canvas.focus();
        },
        onresize: (s) => {
          size = s;
          canResize = rfb?.canResize || false;
        },
        onclipboard: (text) => (boxClipboard = text),
        onerror: (message) => {
          problem = message;
          line?.close();
        },
      });
    } catch (err) {
      state = 'ended';
      problem = err?.message || 'The screen could not be opened.';
    }
  }

  // ---- Where on the screen ----

  function at(e) {
    const rect = canvas.getBoundingClientRect();
    return { x: ((e.clientX - rect.left) * size.width) / rect.width, y: ((e.clientY - rect.top) * size.height) / rect.height };
  }

  /** Browser buttons (left 1, right 2, middle 4) to VNC's (left 1, middle 2, right 4). */
  const vncButtons = (b) => (b & 1) | ((b & 4) >> 1) | ((b & 2) << 1);

  // ---- Mouse ----

  let moveQueued = null;
  function mouse(e) {
    if (!rfb || state !== 'open' || e.pointerType === 'touch') return;
    e.preventDefault();
    if (e.type === 'pointerdown') canvas.focus();
    const p = at(e);
    if (e.type === 'pointermove') {
      // Moves go at most once a frame.
      const first = !moveQueued;
      moveQueued = { ...p, buttons: vncButtons(e.buttons) };
      if (first) requestAnimationFrame(() => {
        const m = moveQueued;
        moveQueued = null;
        rfb?.pointer(m.x, m.y, m.buttons);
      });
    } else rfb.pointer(p.x, p.y, vncButtons(e.buttons));
  }

  let wheelSum = 0;
  function wheel(e) {
    if (!rfb || state !== 'open') return;
    e.preventDefault();
    wheelSum += e.deltaMode === 1 ? e.deltaY * 20 : e.deltaY;
    const p = at(e);
    while (Math.abs(wheelSum) >= WHEEL_STEP) {
      rfb.wheel(p.x, p.y, wheelSum > 0);
      wheelSum -= Math.sign(wheelSum) * WHEEL_STEP;
    }
  }

  // ---- Touch ----

  const touches = new Map();
  let touch = null; // { start, startAt, moved, timer, dragging, scrollY }
  function touchDown(e) {
    if (e.pointerType !== 'touch' || !rfb || state !== 'open') return;
    e.preventDefault();
    canvas.setPointerCapture?.(e.pointerId);
    touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (touches.size === 1) {
      const p = at(e);
      touch = { start: { x: e.clientX, y: e.clientY }, point: p, moved: false, dragging: false, held: false, scrollY: e.clientY };
      touch.timer = setTimeout(() => {
        if (!touch || touch.moved) return;
        touch.held = true;
        rfb.pointer(p.x, p.y, 0);
        rfb.pointer(p.x, p.y, 4);
        rfb.pointer(p.x, p.y, 0);
        navigator.vibrate?.(15);
      }, HOLD_MS);
    } else if (touch) {
      clearTimeout(touch.timer);
      touch.scrollY = [...touches.values()].reduce((s, t) => s + t.y, 0) / touches.size;
      if (touch.dragging) rfb.pointer(touch.point.x, touch.point.y, 0);
      touch.dragging = false;
    }
  }

  function touchMove(e) {
    if (e.pointerType !== 'touch' || !touch || !rfb) return;
    e.preventDefault();
    touches.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (touches.size >= 2) {
      const y = [...touches.values()].reduce((s, t) => s + t.y, 0) / touches.size;
      const p = touch.point;
      while (Math.abs(y - touch.scrollY) >= WHEEL_STEP / 2) {
        const down = y < touch.scrollY;
        rfb.wheel(p.x, p.y, down);
        touch.scrollY += down ? -WHEEL_STEP / 2 : WHEEL_STEP / 2;
      }
      touch.moved = true;
      return;
    }
    if (!touch.moved && Math.hypot(e.clientX - touch.start.x, e.clientY - touch.start.y) < TAP_MOVE) return;
    clearTimeout(touch.timer);
    const p = at(e);
    if (!touch.moved) {
      touch.moved = true;
      touch.dragging = true;
      rfb.pointer(touch.point.x, touch.point.y, 1);
    }
    touch.point = p;
    if (touch.dragging) rfb.pointer(p.x, p.y, 1);
  }

  function touchUp(e) {
    if (e.pointerType !== 'touch') return;
    touches.delete(e.pointerId);
    if (!touch || !rfb || touches.size) return;
    clearTimeout(touch.timer);
    const p = touch.point;
    if (touch.dragging) rfb.pointer(p.x, p.y, 0);
    else if (!touch.moved && !touch.held) {
      rfb.pointer(p.x, p.y, 0);
      rfb.pointer(p.x, p.y, 1);
      rfb.pointer(p.x, p.y, 0);
    }
    touch = null;
  }

  // ---- Keyboard ----

  function keydown(e) {
    if (!rfb || state !== 'open' || e.isComposing || e.keyCode === 229) return;
    const sym = keysymOf(e);
    if (sym === null) return;
    e.preventDefault();
    held.set(e.code || e.key, sym);
    rfb.key(sym, true);
  }

  function keyup(e) {
    if (!rfb || state !== 'open') return;
    const sym = held.get(e.code || e.key) ?? keysymOf(e);
    held.delete(e.code || e.key);
    if (sym === null) return;
    e.preventDefault();
    rfb.key(sym, false);
  }

  /** Lets go of every key still down (the view lost focus mid-press). */
  function releaseAll() {
    for (const sym of held.values()) rfb?.key(sym, false);
    held.clear();
  }

  /** Types text on the box, a key at a time. */
  function type(text) {
    if (!rfb) return;
    for (const ch of text) {
      if (ch === '\n' || ch === '\r') rfb.tap(KEYSYMS.Enter);
      else if (ch === '\t') rfb.tap(KEYSYMS.Tab);
      else {
        const sym = charKeysym(ch);
        if (sym !== null) rfb.tap(sym);
      }
    }
  }

  const KEEP = ' ';
  function typed(e) {
    if (!rfb) return;
    if (e.inputType === 'deleteContentBackward') rfb.tap(KEYSYMS.Backspace);
    else if (e.inputType === 'insertLineBreak') rfb.tap(KEYSYMS.Enter);
    else type(input.value.startsWith(KEEP) ? input.value.slice(KEEP.length) : input.value);
    input.value = KEEP;
  }

  async function pasteFromClipboard() {
    try {
      type(await navigator.clipboard.readText());
    } catch {
      problem = 'This device would not share its clipboard.';
    }
  }

  async function copyBoxClipboard() {
    try {
      await navigator.clipboard.writeText(boxClipboard);
    } catch {
      problem = 'This device would not take the text.';
    }
  }

  function fitDesktop() {
    if (!rfb || !frame) return;
    rfb.askSize(frame.clientWidth, frame.clientHeight);
  }

  async function toggleFull() {
    try {
      if (document.fullscreenElement) await document.exitFullscreen();
      else await frame.parentElement.requestFullscreen();
    } catch {
      /* not allowed here */
    }
  }

  onMount(() => {
    const changed = () => (full = !!document.fullscreenElement);
    document.addEventListener('fullscreenchange', changed);
    connect();
    return () => document.removeEventListener('fullscreenchange', changed);
  });

  onDestroy(() => {
    releaseAll();
    rfb?.stop();
    line?.close();
  });
</script>

<div class="flex h-full min-h-[24rem] flex-col bg-void">
  <div class="mb-2 flex flex-wrap items-center gap-2">
    <Monitor class="h-4 w-4 text-chiral" />
    <p class="micro min-w-0 flex-1 truncate text-text-dim">
      {state === 'open' ? `${(name || 'THE BOX').toUpperCase()} · ${size.width}×${size.height}` : state === 'connecting' ? 'STARTING THE BOX’S SCREEN…' : 'CLOSED'}
    </p>
    {#if state === 'open'}
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60 md:hidden" onclick={() => input?.focus()}>
        <Keyboard class="h-3.5 w-3.5" /> KEYS
      </button>
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={pasteFromClipboard} title="Types this device's clipboard on the box">
        <ClipboardPaste class="h-3.5 w-3.5" /> <span class="hidden sm:inline">TYPE CLIPBOARD</span>
      </button>
      {#if boxClipboard}
        <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={copyBoxClipboard} title="Copies what the box copied">
          <ClipboardCopy class="h-3.5 w-3.5" /> <span class="hidden sm:inline">COPY FROM BOX</span>
        </button>
      {/if}
      {#if canResize}
        <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={fitDesktop} title="Makes the box's desktop the size of this view">
          <Scaling class="h-3.5 w-3.5" /> <span class="hidden sm:inline">FIT DESKTOP HERE</span>
        </button>
      {/if}
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={() => (actual = !actual)}>
        {actual ? 'FIT' : '1:1'}
      </button>
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={toggleFull} aria-label={full ? 'Leave full screen' : 'Full screen'}>
        {#if full}<Minimize2 class="h-3.5 w-3.5" />{:else}<Maximize2 class="h-3.5 w-3.5" />{/if}
      </button>
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={() => line?.close()}>
        <Power class="h-3.5 w-3.5" /> <span class="hidden sm:inline">DISCONNECT</span>
      </button>
    {:else if state === 'ended'}
      <button class="expo t-hover micro flex h-9 items-center gap-2 border border-chiral/60 px-3 font-bold text-white" onclick={connect}>
        <RotateCcw class="h-3.5 w-3.5" /> CONNECT AGAIN
      </button>
    {/if}
  </div>

  <div bind:this={frame} class="relative flex min-h-0 flex-1 border border-hairline bg-black {actual ? 'items-start justify-start overflow-auto' : 'items-center justify-center overflow-hidden'}">
    <canvas
      bind:this={canvas}
      tabindex="0"
      aria-label="The box's screen"
      class="block outline-none {actual ? '' : 'max-h-full max-w-full'} {state === 'open' ? 'cursor-none' : 'opacity-40'}"
      style="touch-action: none; {actual ? '' : 'object-fit: contain;'}"
      onpointerdown={(e) => (e.pointerType === 'touch' ? touchDown(e) : mouse(e))}
      onpointermove={(e) => (e.pointerType === 'touch' ? touchMove(e) : mouse(e))}
      onpointerup={(e) => (e.pointerType === 'touch' ? touchUp(e) : mouse(e))}
      onpointercancel={touchUp}
      oncontextmenu={(e) => e.preventDefault()}
      onwheel={wheel}
      onkeydown={keydown}
      onkeyup={keyup}
      onblur={releaseAll}
    ></canvas>
    {#if state !== 'open'}
      <div class="pointer-events-none absolute inset-0 flex items-center justify-center p-6 text-center">
        <p class="max-w-md text-[13px] leading-relaxed text-text-dim">
          {state === 'connecting' ? (kind === 'torrents' ? 'Opening qBittorrent’s window on the box.' : 'Starting a desktop on the box. It opens locked: type the account’s password on it.') : problem || 'Not connected.'}
        </p>
      </div>
    {/if}
    <textarea
      bind:this={input}
      class="absolute bottom-0 left-0 h-px w-px resize-none opacity-0"
      aria-label="Type on the box's screen"
      autocapitalize="off"
      autocomplete="off"
      autocorrect="off"
      spellcheck="false"
      value={KEEP}
      oninput={typed}
      onkeydown={(e) => {
        if (e.key in KEYSYMS && e.key.length > 1 && e.keyCode !== 229) {
          e.preventDefault();
          rfb?.tap(KEYSYMS[e.key]);
        }
      }}
    ></textarea>
  </div>
  {#if problem && state === 'open'}
    <p class="mt-2 text-[13px] text-chiral">{problem}</p>
  {/if}
</div>
