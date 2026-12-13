<!-- VmScreen: the screen of a running machine, shown in the app. The box asks the machine
     for a picture of its display about once a second, so it works from any device, the box
     anywhere. Take control opens it full screen with taps, clicks, keys and typing sent back
     (clones/PhoneScreen.svelte over /clones/input), with on-screen buttons for a phone. On the
     computer the machine runs on, a container's live viewer (LiveScreen) is used instead: its
     address is that computer's own. -->
<script>
  import { onDestroy } from 'svelte';
  import { Monitor, Maximize2, Minimize2, MousePointer2, ZoomOut } from '@lucide/svelte';
  import { Zoom } from '../lib/zoom.svelte.js';
  import LiveScreen from './LiveScreen.svelte';
  import PhoneScreen from './clones/PhoneScreen.svelte';

  /** source: where Automation Stable reads from. id: the machine to show. controllable: it runs in a
      container, so a live viewer can be opened on it. local: the machine runs on this computer, where
      that viewer's address works. android: it is an Android machine (phone buttons, not keys).
      name: what to call it. */
  let { source, id, controllable = false, local = false, android = false, name = 'the machine', control = false, oncontrolled = () => {} } = $props();
  let controlling = $state(false);
  // Asked to open in Take Control (a run waiting for a person): once, then the caller is told.
  $effect(() => {
    if (!control) return;
    controlling = true;
    oncontrolled();
  });
  const viewer = $derived(controllable && local && typeof source.cloneLive === 'function');
  const drivable = $derived(typeof source.cloneInput === 'function');
  /** The full-screen view drives the machine through the box: its picture and /clones/input. */
  const driver = $derived.by(() => {
    const box = source;
    const which = id;
    return { dockedScreen: () => box.cloneScreen(which), dockedInput: (_, action) => box.cloneInput(which, action) };
  });

  const FRAME_MS = 1000; // pause between one picture arriving and the next being asked for
  const RETRY_MS = 3000; // after a failed picture

  let frame = $state(null); // object URL of the newest picture
  let problem = $state('');
  let large = $state(false);
  // Pinch to zoom on the picture; zoomed in, one finger (or the mouse) moves it.
  const zoom = new Zoom({ onePan: true });
  let pictureBox = $state();
  const boxRect = () => pictureBox.getBoundingClientRect();
  function zoomDown(e) {
    if (zoom.down(e, boxRect())) {
      e.preventDefault();
      pictureBox.setPointerCapture?.(e.pointerId);
    }
  }
  function zoomMove(e) {
    if (zoom.move(e, boxRect())) e.preventDefault();
  }
  let seenAt = $state(0);

  // The card re-reads its automation every couple of seconds and hands the same id down
  // again. These only change when the value really does, so that does not restart the view.
  const from = $derived(source);
  const machine = $derived(id);
  let shown = null; // the object URL on screen; kept across restarts so the picture never blanks

  onDestroy(() => {
    if (shown) URL.revokeObjectURL(shown);
  });

  $effect(() => {
    const box = from;
    const which = machine;
    if (controlling) return; // the full-screen view asks for pictures of its own meanwhile
    let stopped = false;
    let timer;

    async function next() {
      try {
        const url = await box.cloneScreen(which);
        // Load the new picture before showing it, so the view never blinks empty between frames.
        // (The load event, not decode(): decode waits for the page to be drawn, which a
        // minimised window never does.)
        await new Promise((loaded, failed) => {
          const loading = new Image();
          loading.onload = loaded;
          loading.onerror = () => failed(new Error('The machine sent a picture that could not be shown'));
          loading.src = url;
        });
        if (stopped) return URL.revokeObjectURL(url);
        if (shown) URL.revokeObjectURL(shown);
        shown = url;
        frame = url;
        seenAt = Date.now();
        problem = '';
        timer = setTimeout(next, FRAME_MS);
      } catch (err) {
        if (stopped) return;
        problem = err?.message || 'The screen could not be read';
        timer = setTimeout(next, RETRY_MS);
      }
    }
    next();

    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  });
</script>

<div class="mt-4">
  <div class="mb-2 flex flex-wrap items-center gap-2 sm:gap-3">
    <p class="micro flex min-w-[10rem] flex-1 items-center gap-2 text-text-faint">
      <Monitor class="h-3.5 w-3.5" /> THE MACHINE'S SCREEN
      {#if frame && !problem}<span class="flex items-center gap-1.5 text-live"><span class="h-1.5 w-1.5 animate-pulse rounded-full bg-current"></span> LIVE</span>{/if}
    </p>
    {#if viewer || drivable}
      <button
        class="expo t-hover micro flex h-8 items-center gap-1.5 border border-chiral/60 px-2.5 font-bold text-chiral transition-colors hover:bg-chiral-dim"
        onclick={() => (controlling = true)}
        title={android ? 'Tap, swipe and type on it, with its buttons' : 'Click and type in the machine'}
      >
        <MousePointer2 class="h-3.5 w-3.5" /> TAKE CONTROL
      </button>
    {/if}
    {#if zoom.zoomed}
      <button class="expo t-hover micro flex h-8 items-center gap-1.5 border border-chiral/60 px-2.5 font-bold text-chiral hover:bg-chiral-dim" onclick={() => zoom.reset()} title="Back to the whole screen">
        <ZoomOut class="h-3.5 w-3.5" />{zoom.z.toFixed(1)}×
      </button>
    {/if}
    <button
      class="expo t-hover micro flex h-8 items-center gap-1.5 border border-hairline px-2.5 font-bold text-white transition-colors hover:border-chiral/60"
      onclick={() => { large = !large; zoom.reset(); }}
      aria-pressed={large}
    >
      {#if large}<Minimize2 class="h-3.5 w-3.5" /> SMALLER{:else}<Maximize2 class="h-3.5 w-3.5" /> LARGER{/if}
    </button>
  </div>
  <div class="expo t-ui grid place-items-center overflow-hidden border border-hairline bg-black transition-all {large ? 'max-h-[80dvh]' : 'max-h-[26rem]'}">
    {#if frame}
      <!-- The picture box is exactly the picture's size, so the zoom's coordinates are the picture's.
           Unzoomed, one finger still scrolls the page; zoomed, it moves the picture. -->
      <div
        bind:this={pictureBox}
        class="relative overflow-hidden"
        style="touch-action: {zoom.zoomed ? 'none' : 'pan-x pan-y'}"
        role="img"
        aria-label="The machine's screen: pinch to zoom"
        onpointerdown={zoomDown}
        onpointermove={zoomMove}
        onpointerup={(e) => zoom.up(e)}
        onpointercancel={(e) => zoom.up(e)}
        onwheel={(e) => zoom.wheel(e, boxRect())}
        ondblclick={() => zoom.reset()}
      >
        <img src={frame} alt="The virtual machine's screen" draggable="false" class="pointer-events-none block h-auto max-w-full object-contain select-none {large ? 'max-h-[80dvh]' : 'max-h-[26rem]'}" style={zoom.style} />
      </div>
    {:else}
      <p class="micro p-10 text-text-faint">{problem || 'ASKING THE MACHINE FOR ITS SCREEN'}</p>
    {/if}
  </div>
  <p class="mt-2 text-[12px] leading-relaxed text-text-dim">
    {#if problem && frame}
      <span class="text-chiral">{problem}.</span> Showing the last picture, from {new Date(seenAt).toLocaleTimeString()}.
    {:else if viewer || drivable}
      A new picture about once a second; pinch to zoom. This view only watches: Take control to {android ? 'tap and type on' : 'click and type in'} it.
    {:else}
      A new picture about once a second. This view only watches: to click or type, use the machine's own window.
    {/if}
  </p>
</div>

{#if controlling && viewer}
  <LiveScreen {source} {id} {name} onclose={() => (controlling = false)} />
{:else if controlling}
  <PhoneScreen source={driver} phone={{ id, name }} desktop={!android} onclose={() => (controlling = false)} />
{/if}
