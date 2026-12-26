<!-- PhoneScreen: driving a docked phone from anywhere, full screen over the app.

     It is pictures, not video: the box takes a picture of the phone's screen (castled/src/docked.rs)
     and the next is asked for as soon as the last arrived, the old one staying on screen
     meanwhile. Over a phone's USB 2 cable that is one or two a second. Touches go back as
     taps, long presses and swipes in the phone's own pixels, worked out from where on the
     picture the pointer was (the picture is letter-boxed to fit, so the bars do nothing).
     A small ripple shows where each touch landed, so a slow picture still says it went.

     Typing: a physical keyboard's letters are gathered for a moment and sent as text; Enter,
     Backspace, Tab, Escape and the arrows go as keys (Shift+Escape closes). On a phone, Keys
     opens its own keyboard on a hidden text box. The box never records what is typed.

     Words: the screen as Android describes it to a screen reader (castled/src/docked.rs,
     /docked/words), beside the picture or under it on a phone. Tapping a line taps the middle
     of that thing on the phone: a way in for icon-only buttons and small text.

     The same view drives a clone (VmScreen): `source` is then a stand-in whose dockedScreen and
     dockedInput go to the clone's picture and /clones/input. With `desktop` it is a Linux
     desktop or a VM rather than a phone: a held touch keeps the left button down,
     the wheel scrolls, and the buttons below are a keyboard's (Esc, Tab, Backspace, Enter,
     arrows) instead of a phone's.

     source: where Automation Stable reads from. phone: the docked phone as the list last read
     it (its awake state comes from there), or { id, name } of a clone. onclose: closes the view. -->
<script>
  import { onMount, onDestroy } from 'svelte';
  import { X, Smartphone, Monitor, ChevronLeft, Circle, Square, Power, Volume1, Volume2, LockOpen, Keyboard, Sun, Unplug, ListTree, RefreshCw, CornerDownLeft, Delete, ArrowUp, ArrowDown, ArrowLeft, ArrowRight, ArrowRightToLine, ZoomOut } from '@lucide/svelte';
  import { backStep } from '../../lib/back.js';
  import { Zoom } from '../../lib/zoom.svelte.js';

  let { source, phone, onclose, desktop = false } = $props();
  const thing = $derived(desktop ? 'machine' : 'phone');
  const WHEEL_PER_STEP = 100; // wheel pixels that make one scroll step on a desktop
  const MAX_SCROLL_STEPS = 20;

  const RETRY_MS = 2000; // after a picture that did not come
  const MIN_GAP_MS = 60; // never ask more often than this, even when pictures come at once
  const RATE_WINDOW_MS = 4000; // pictures a second, counted over this long
  const HOLD_MS = 550; // a touch held this long is a long press
  const TAP_MOVE = 12; // a touch that moved further (in this view's pixels) is a swipe
  const SWIPE_MIN_MS = 80;
  const SWIPE_MAX_MS = 1500;
  const TYPE_GATHER_MS = 300; // letters typed this close together go as one text
  const WHEEL_GATHER_MS = 120;
  const WHEEL_PER_SCREEN = 1200; // wheel pixels that make a swipe the screen's height
  const RIPPLE_MS = 650;
  const AWAKE_GRACE_MS = 6000; // after Wake, the phone list takes a moment to say it is on
  const KEEP = ' '; // the hidden text box always holds this, so Backspace has something to delete
  const KEYS = { Enter: 'enter', Backspace: 'delete', Tab: 'tab', Escape: 'escape', ArrowUp: 'up', ArrowDown: 'down', ArrowLeft: 'left', ArrowRight: 'right' };

  let frame = $state(null); // object URL of the newest picture
  let natural = $state({ width: 0, height: 0 }); // the picture's own pixels: the phone's screen as it is turned now
  let seenAt = $state(0);
  let problem = $state(''); // the last picture did not come
  let sendProblem = $state(''); // the last touch or key did not go
  let skipped = $state(''); // characters the phone could not be sent
  let rate = $state(0);
  let ripples = $state([]); // { id, x, y, kind } in the view's pixels
  let wokeAt = $state(0);
  let area; // the element the picture is fitted in
  // Two fingers pinch and move the picture; one finger stays a click or a drag on the machine.
  const zoom = new Zoom();
  let input; // the hidden text box a phone's keyboard types into
  let wordsOpen = $state(false);
  let words = $state(null); // { app, items, more } as the box last read the screen
  let wordsProblem = $state('');
  let readingWords = $state(false);
  let shown = null;
  let arrivals = [];
  let rippleId = 0;

  const serial = $derived(phone.id);
  const screenOff = $derived(phone.awake === false && Date.now() - wokeAt > AWAKE_GRACE_MS && !problem);

  // Back (the Android app's, or the browser's) closes this first.
  $effect(() =>
    backStep(() => {
      onclose();
      return true;
    }),
  );

  // ---- Pictures ----

  $effect(() => {
    const box = source;
    const which = serial;
    let stopped = false;
    let timer;

    async function next() {
      if (stopped) return;
      if (document.hidden) return; // picked up again when the tab is shown
      const askedAt = Date.now();
      try {
        const url = await box.dockedScreen(which);
        // Load the new picture before showing it, so the view never blinks empty between pictures.
        const size = await new Promise((loaded, failed) => {
          const loading = new Image();
          loading.onload = () => loaded({ width: loading.naturalWidth, height: loading.naturalHeight });
          loading.onerror = () => failed(new Error(`The ${thing} sent a picture that could not be shown`));
          loading.src = url;
        });
        if (stopped) return URL.revokeObjectURL(url);
        if (shown) URL.revokeObjectURL(shown);
        shown = url;
        frame = url;
        natural = size;
        seenAt = Date.now();
        problem = '';
        arrivals = [...arrivals.filter((t) => seenAt - t < RATE_WINDOW_MS), seenAt];
        rate = arrivals.length > 1 ? ((arrivals.length - 1) * 1000) / (arrivals.at(-1) - arrivals[0]) : 0;
        timer = setTimeout(next, Math.max(0, MIN_GAP_MS - (Date.now() - askedAt)));
      } catch (err) {
        if (stopped) return;
        problem = err?.message || `The ${thing} did not send its screen`;
        arrivals = [];
        rate = 0;
        timer = setTimeout(next, RETRY_MS);
      }
    }

    const visibility = () => {
      clearTimeout(timer);
      if (document.hidden) cancelTouch();
      else next();
    };
    document.addEventListener('visibilitychange', visibility);
    next();

    return () => {
      stopped = true;
      clearTimeout(timer);
      document.removeEventListener('visibilitychange', visibility);
    };
  });

  onDestroy(() => {
    if (shown) URL.revokeObjectURL(shown);
    clearTimeout(typeTimer);
    clearTimeout(wheelTimer);
    cancelTouch();
  });

  // ---- Sending, one at a time and in order ----

  let queue = Promise.resolve();
  function send(action) {
    const box = source;
    const id = serial;
    queue = queue.then(async () => {
      try {
        const done = await box.dockedInput(id, action);
        sendProblem = '';
        if (action.action === 'text') skipped = done?.skipped || '';
      } catch (err) {
        sendProblem = err?.message || `The ${thing} did not take that`;
      }
    });
    return queue;
  }

  // ---- The screen in words ----

  async function readWords() {
    if (readingWords || typeof source.dockedWords !== 'function') return;
    readingWords = true;
    try {
      await queue; // after the taps already sent, so the words match what they did
      words = await source.dockedWords(serial);
      wordsProblem = '';
    } catch (err) {
      wordsProblem = err?.message || 'The phone did not say what is on its screen';
    } finally {
      readingWords = false;
    }
  }

  function toggleWords() {
    wordsOpen = !wordsOpen;
    if (wordsOpen) readWords();
  }

  /** A tap on the middle of a thing the words listed, then the words again once it has had a moment. */
  async function tapItem(item) {
    flushText();
    await send({ action: 'tap', x: item.x, y: item.y });
    setTimeout(readWords, 700);
  }

  const wordsOf = (item) => item.text || item.label || item.id.split('/').pop() || 'A button with no name';

  function key(name) {
    flushText();
    if (name === 'wake' || name === 'power' || name === 'unlock') wokeAt = Date.now();
    send({ action: 'key', name });
  }

  // ---- Where on the phone ----

  /** The picture's place inside the view: letter-boxed to fit, as object-contain draws it. */
  function fitted() {
    const rect = area.getBoundingClientRect();
    const w = natural.width || phone.screenWidth || 1;
    const h = natural.height || phone.screenHeight || 1;
    const scale = Math.min(rect.width / w, rect.height / h);
    return { rect, w, h, scale, left: (rect.width - w * scale) / 2, top: (rect.height - h * scale) / 2 };
  }

  /** A pointer's place on the phone, in its pixels; `inside` false on the bars around the picture. */
  function onPhone(e, clamp = false) {
    const f = fitted();
    const on = zoom.toContent(e.clientX, e.clientY, f.rect);
    let x = (on.x - f.left) / f.scale;
    let y = (on.y - f.top) / f.scale;
    const inside = x >= 0 && y >= 0 && x < f.w && y < f.h;
    if (clamp || inside) {
      x = Math.min(f.w - 1, Math.max(0, Math.round(x)));
      y = Math.min(f.h - 1, Math.max(0, Math.round(y)));
    }
    return { x, y, inside, view: { x: e.clientX - f.rect.left, y: e.clientY - f.rect.top } };
  }

  function ripple(view, kind = 'tap') {
    const id = ++rippleId;
    ripples = [...ripples, { id, x: view.x, y: view.y, kind }];
    setTimeout(() => (ripples = ripples.filter((r) => r.id !== id)), RIPPLE_MS);
  }

  // ---- Touch and mouse: tap, hold, swipe ----

  let touch = null; // { id, start, startAt, last, moved, held, timer }
  let lastPointer = 'mouse'; // a held finger fires the context menu too; only a mouse's means Back

  function cancelTouch() {
    clearTimeout(touch?.timer);
    if (touch?.held && desktop) send({ action: 'mouseUp' });
    touch = null;
  }

  function down(e) {
    lastPointer = e.pointerType;
    // A second finger makes it a pinch: the first one's touch is dropped, nothing is sent.
    if (e.pointerType === 'touch' && zoom.down(e, area.getBoundingClientRect())) {
      e.preventDefault();
      area.setPointerCapture?.(e.pointerId);
      cancelTouch();
      return;
    }
    if (!frame || (e.pointerType === 'mouse' && e.button !== 0)) return;
    const at = onPhone(e);
    if (!at.inside) return;
    e.preventDefault();
    area.setPointerCapture?.(e.pointerId);
    flushText();
    cancelTouch();
    touch = { id: e.pointerId, start: at, startAt: Date.now(), last: at, client: { x: e.clientX, y: e.clientY }, moved: false, held: false };
    touch.timer = setTimeout(() => {
      if (!touch || touch.moved) return;
      touch.held = true;
      ripple(at.view, 'hold');
      navigator.vibrate?.(15);
      send({ action: desktop ? 'mouseDown' : 'longPress', x: at.x, y: at.y });
    }, HOLD_MS);
  }

  function move(e) {
    if (e.pointerType === 'touch' && zoom.move(e, area.getBoundingClientRect())) return e.preventDefault();
    if (!touch || e.pointerId !== touch.id) return;
    e.preventDefault();
    if (!touch.moved && Math.hypot(e.clientX - touch.client.x, e.clientY - touch.client.y) < TAP_MOVE) return;
    if (touch.held) return;
    touch.moved = true;
    clearTimeout(touch.timer);
    touch.last = onPhone(e, true);
  }

  function up(e) {
    if (e.pointerType === 'touch') zoom.up(e);
    if (!touch || e.pointerId !== touch.id) return;
    const t = touch;
    cancelTouch();
    if (e.type !== 'pointerup' || t.held) return;
    if (!t.moved) {
      ripple(t.start.view);
      send({ action: 'tap', x: t.start.x, y: t.start.y });
      return;
    }
    const ms = Math.min(SWIPE_MAX_MS, Math.max(SWIPE_MIN_MS, Date.now() - t.startAt));
    ripple(t.last.view, 'swipe');
    send({ action: 'swipe', x1: t.start.x, y1: t.start.y, x2: t.last.x, y2: t.last.y, ms });
  }

  // The right mouse button is Back, as on most ways of driving a phone from a computer. On a
  // desktop it is the right button there too.
  function context(e) {
    e.preventDefault();
    if (!frame || lastPointer !== 'mouse' || (e.pointerType ?? 'mouse') !== 'mouse') return;
    if (!desktop) return key('back');
    const at = onPhone(e);
    if (!at.inside) return;
    flushText();
    ripple(at.view, 'hold');
    send({ action: 'longPress', x: at.x, y: at.y });
  }

  // ---- The mouse wheel: short swipes ----

  let wheelSum = 0;
  let wheelAt = null;
  let wheelTimer;
  function wheel(e) {
    if (!frame) return;
    if (zoom.wheel(e, area.getBoundingClientRect())) return;
    e.preventDefault();
    const at = onPhone(e, true);
    wheelAt = at;
    wheelSum += e.deltaMode === 1 ? e.deltaY * 40 : e.deltaMode === 2 ? e.deltaY * WHEEL_PER_SCREEN : e.deltaY;
    clearTimeout(wheelTimer);
    wheelTimer = setTimeout(() => {
      if (desktop) {
        // A desktop scrolls with its own wheel: whole steps, down positive.
        const steps = Math.max(-MAX_SCROLL_STEPS, Math.min(MAX_SCROLL_STEPS, Math.round(wheelSum / WHEEL_PER_STEP) || Math.sign(wheelSum)));
        wheelSum = 0;
        if (steps) send({ action: 'scroll', x: wheelAt.x, y: wheelAt.y, dy: steps });
        return;
      }
      const f = fitted();
      // Wheel down moves the page up: a finger dragging from lower to higher.
      const distance = Math.max(-0.45, Math.min(0.45, wheelSum / WHEEL_PER_SCREEN)) * f.h;
      wheelSum = 0;
      if (Math.abs(distance) < 4) return;
      const y1 = Math.min(f.h - 1, Math.max(0, Math.round(wheelAt.y + distance / 2)));
      const y2 = Math.min(f.h - 1, Math.max(0, Math.round(wheelAt.y - distance / 2)));
      send({ action: 'swipe', x1: wheelAt.x, y1, x2: wheelAt.x, y2, ms: 200 });
    }, WHEEL_GATHER_MS);
  }

  // ---- Typing ----

  let pending = '';
  let typeTimer;
  function gather(text) {
    if (!text) return;
    pending += text;
    clearTimeout(typeTimer);
    typeTimer = setTimeout(flushText, TYPE_GATHER_MS);
  }

  function flushText() {
    clearTimeout(typeTimer);
    if (!pending) return;
    const text = pending;
    pending = '';
    // The box takes 500 characters a call: a long paste goes in pieces, in order.
    const chars = [...text];
    for (let i = 0; i < chars.length; i += 500) send({ action: 'text', text: chars.slice(i, i + 500).join('') });
  }

  function keydown(e) {
    // Synthetic Escapes come from the app's own Back: they close this, not go to the phone.
    if (!e.isTrusted || e.isComposing || e.keyCode === 229) return;
    if (e.key === 'Escape' && e.shiftKey) {
      e.preventDefault();
      onclose();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    const inBox = e.target === input;
    if (KEYS[e.key]) {
      // In the hidden box Enter and Backspace arrive as typing (typed()): only the rest here.
      if (inBox && (e.key === 'Enter' || e.key === 'Backspace')) return;
      e.preventDefault();
      key(KEYS[e.key]);
    } else if (!inBox && e.key.length === 1) {
      e.preventDefault();
      gather(e.key);
    }
  }

  function typed(e) {
    if (e.isComposing) return;
    if (e.inputType === 'deleteContentBackward') key('delete');
    else if (e.inputType === 'insertLineBreak' || e.inputType === 'insertParagraph') key('enter');
    else gather((input.value.startsWith(KEEP) ? input.value.slice(KEEP.length) : input.value).replace(/[\r\n]/g, ''));
    input.value = KEEP;
  }

  function composed() {
    gather(input.value.startsWith(KEEP) ? input.value.slice(KEEP.length) : input.value);
    input.value = KEEP;
  }

  onMount(() => area?.focus());

  // Moved to the page itself: a section slides in with a transform, and a fixed view inside
  // a transformed one is fixed to it, not to the screen. It sits above the wheel button and
  // the toasts (z 70 and 60), which would cover Done and the buttons; it says its own errors.
  function onPage(node) {
    document.body.append(node);
    return { destroy: () => node.remove() };
  }

  const PHONE_BUTTONS = [
    { name: 'back', label: 'Back', icon: ChevronLeft },
    { name: 'home', label: 'Home', icon: Circle },
    { name: 'recents', label: 'Recents', icon: Square },
    { name: 'volumeDown', label: 'Volume down', icon: Volume1 },
    { name: 'volumeUp', label: 'Volume up', icon: Volume2 },
    { name: 'power', label: 'Power', icon: Power },
    { name: 'unlock', label: 'Unlock', icon: LockOpen },
  ];
  const DESKTOP_BUTTONS = [
    { name: 'escape', label: 'Esc', text: 'ESC' },
    { name: 'tab', label: 'Tab', icon: ArrowRightToLine },
    { name: 'delete', label: 'Backspace', icon: Delete },
    { name: 'enter', label: 'Enter', icon: CornerDownLeft },
    { name: 'left', label: 'Left', icon: ArrowLeft },
    { name: 'up', label: 'Up', icon: ArrowUp },
    { name: 'down', label: 'Down', icon: ArrowDown },
    { name: 'right', label: 'Right', icon: ArrowRight },
  ];
  const BUTTONS = $derived(desktop ? DESKTOP_BUTTONS : PHONE_BUTTONS);
  const hasWords = $derived(typeof source.dockedWords === 'function');
</script>

<svelte:window onblur={cancelTouch} onkeydown={keydown} />

<div use:onPage class="fixed inset-0 z-[72] flex flex-col bg-black p-2 sm:p-3" style="height: 100dvh" role="dialog" aria-modal="true" aria-label={`The screen of ${phone.name || `the ${thing}`}`}>
  <header class="mb-2 flex items-center gap-2">
    {#if desktop}<Monitor class="h-4 w-4 shrink-0 text-chiral" />{:else}<Smartphone class="h-4 w-4 shrink-0 text-chiral" />{/if}
    <p class="micro min-w-0 flex-1 truncate text-white">
      {(phone.name || (desktop ? 'The machine' : 'Android phone')).toUpperCase()}
      <span class="text-text-faint">· {frame && !problem ? `${rate.toFixed(1)} PICTURES A SECOND` : problem ? 'NOT ANSWERING' : 'ASKING FOR ITS SCREEN'}</span>
    </p>
    {#if zoom.zoomed}
      <button class="expo t-hover micro flex h-9 shrink-0 items-center gap-1.5 border border-chiral/60 px-2.5 font-bold text-chiral hover:bg-chiral-dim" onclick={() => zoom.reset()} title="Back to the whole screen">
        <ZoomOut class="h-4 w-4" />{zoom.z.toFixed(1)}×
      </button>
    {/if}
    <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={onclose}>
      <X class="h-4 w-4" /> DONE
    </button>
  </header>

  <div class="flex min-h-0 flex-1 flex-col gap-2 sm:flex-row">
  <div
    bind:this={area}
    class="relative min-h-0 flex-1 overflow-hidden border border-hairline bg-black outline-none select-none"
    style="touch-action: none"
    tabindex="-1"
    role="application"
    aria-label={desktop ? "The machine's screen: click, press and hold the left button, drag or scroll; pinch with two fingers to zoom" : "The phone's screen: tap, hold or swipe on it; pinch with two fingers to zoom"}
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onpointercancel={up}
    onlostpointercapture={up}
    oncontextmenu={context}
    onwheel={wheel}
  >
    {#if frame}
      <img src={frame} alt="" draggable="false" class="pointer-events-none block h-full w-full object-contain" style={zoom.style} />
    {:else}
      <p class="micro absolute inset-0 grid place-items-center p-10 text-center {problem ? 'text-chiral' : 'text-text-faint'}">{problem || `ASKING THE ${thing.toUpperCase()} FOR ITS SCREEN`}</p>
    {/if}
    {#each ripples as r (r.id)}
      <span class="ripple {r.kind}" style="left: {r.x}px; top: {r.y}px"></span>
    {/each}
    {#if screenOff && frame}
      <div class="absolute inset-x-0 bottom-4 flex justify-center px-3">
        <button class="expo t-hover flex items-center gap-2 border border-chiral/60 bg-black/85 px-4 py-2.5 text-[13px] text-white" onclick={() => key('wake')}>
          <Sun class="h-4 w-4 text-chiral" /> The phone's screen is off: <span class="font-bold text-chiral">Wake</span>
        </button>
      </div>
    {/if}
    {#if problem && frame}
      <div class="absolute inset-x-0 top-3 flex justify-center px-3">
        <p class="flex items-center gap-2 border border-chiral/60 bg-black/85 px-3 py-2 text-[12px] text-white">
          <Unplug class="h-4 w-4 shrink-0 text-chiral" />
          <span>The {thing} stopped answering. Showing its screen from {new Date(seenAt).toLocaleTimeString()}; trying again.</span>
        </p>
      </div>
    {/if}
    <textarea
      bind:this={input}
      class="absolute bottom-0 left-0 h-px w-px resize-none opacity-0"
      aria-label={`Type on the ${thing}`}
      autocapitalize="off"
      autocomplete="off"
      autocorrect="off"
      spellcheck="false"
      value={KEEP}
      oninput={typed}
      oncompositionend={composed}
    ></textarea>
  </div>
  {#if wordsOpen}
    <section class="flex max-h-[40%] min-h-0 flex-col border border-hairline sm:max-h-none sm:w-72 sm:shrink-0" aria-label="What the screen shows, in words">
      <header class="flex items-center gap-2 border-b border-hairline-faint px-3 py-2">
        <p class="micro min-w-0 flex-1 truncate text-text-dim">{words?.app ? words.app.toUpperCase() : 'ON THE SCREEN'}</p>
        <button class="expo t-hover flex h-7 w-7 items-center justify-center text-text-dim hover:text-white" onclick={readWords} title="Read the screen again" aria-label="Read the screen again">
          <RefreshCw class="h-3.5 w-3.5 {readingWords ? 'animate-spin' : ''}" />
        </button>
      </header>
      {#if wordsProblem}
        <p class="px-3 py-2 text-[12px] leading-snug text-chiral">{wordsProblem}</p>
      {/if}
      {#if words}
        <ul class="min-h-0 flex-1 overflow-y-auto py-1">
          {#each words.items as item, i (i)}
            <li>
              {#if item.tappable}
                <button class="t-hover flex w-full items-baseline gap-2 px-3 py-1.5 text-left text-[13px] text-white hover:bg-white/[0.05]" onclick={() => tapItem(item)} title="Tap it on the phone">
                  <span class="micro shrink-0 text-chiral">TAP</span>
                  <span class="min-w-0 break-words {item.text || item.label ? '' : 'text-text-faint'}">{wordsOf(item)}</span>
                </button>
              {:else}
                <p class="px-3 py-1.5 pl-[3.1rem] text-[13px] break-words text-text-dim">{wordsOf(item)}</p>
              {/if}
            </li>
          {:else}
            <li class="px-3 py-2 text-[12px] text-text-faint">Nothing on this screen has words. A game or a video says nothing to a screen reader.</li>
          {/each}
          {#if words.more}<li class="px-3 py-2 text-[12px] text-text-faint">More is on the screen than is listed.</li>{/if}
        </ul>
      {:else if !wordsProblem}
        <p class="micro px-3 py-3 text-text-faint">READING THE SCREEN</p>
      {/if}
    </section>
  {/if}
  </div>

  {#if sendProblem || skipped}
    <p class="mt-2 text-[12px] leading-snug text-chiral">
      {sendProblem || `Left out ${skipped}: only plain letters, digits and symbols can be typed on the ${thing}.`}
    </p>
  {/if}

  <nav class="mt-2 grid gap-1" style="grid-template-columns: repeat({BUTTONS.length + 1 + (hasWords ? 1 : 0)}, minmax(0, 1fr))" aria-label={desktop ? 'Keys' : "The phone's buttons"}>
    {#each BUTTONS as b (b.name)}
      <button
        class="expo t-hover flex h-11 items-center justify-center border border-hairline text-white hover:border-chiral/60 active:bg-chiral-dim"
        onclick={() => key(b.name)}
        title={b.label}
        aria-label={b.label}
      >
        {#if b.icon}<b.icon class="h-4 w-4" />{:else}<span class="micro font-bold">{b.text}</span>{/if}
      </button>
    {/each}
    <button
      class="expo t-hover flex h-11 items-center justify-center border border-hairline text-white hover:border-chiral/60 active:bg-chiral-dim"
      onclick={() => input?.focus()}
      title={`Keys: type on the ${thing}`}
      aria-label={`Type on the ${thing}`}
    >
      <Keyboard class="h-4 w-4" />
    </button>
    {#if hasWords}
      <button
        class="expo t-hover flex h-11 items-center justify-center border text-white hover:border-chiral/60 {wordsOpen ? 'border-chiral bg-chiral-dim' : 'border-hairline'}"
        onclick={toggleWords}
        title="Words: what the screen shows, to read and tap"
        aria-label="What the screen shows, in words"
        aria-pressed={wordsOpen}
      >
        <ListTree class="h-4 w-4" />
      </button>
    {/if}
  </nav>
</div>

<style>
  .ripple {
    position: absolute;
    width: 44px;
    height: 44px;
    margin: -22px 0 0 -22px;
    border-radius: 9999px;
    border: 2px solid rgb(255 255 255 / 0.9);
    background: rgb(255 255 255 / 0.18);
    pointer-events: none;
    animation: ripple 650ms ease-out forwards;
  }
  .ripple.hold {
    border-color: var(--color-chiral);
  }
  .ripple.swipe {
    width: 30px;
    height: 30px;
    margin: -15px 0 0 -15px;
  }
  @keyframes ripple {
    from {
      transform: scale(0.4);
      opacity: 1;
    }
    to {
      transform: scale(1.6);
      opacity: 0;
    }
  }
</style>
