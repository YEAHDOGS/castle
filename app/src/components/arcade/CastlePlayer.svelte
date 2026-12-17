<!-- CastlePlayer: a game the castle is playing, on this screen (lib/arcade-player.js has the
     picture, the sound and the line; lib/arcade-stream.js what each button is). Over the whole
     app: the picture, the console's own pad on a touch screen (CastlePad), and a menu that
     pauses the game and has save, load and quit.

     The menu opens with its button, Escape, the phone's Back, or View and Menu held together
     on a controller. While it is closed every key and every controller button is the game's. -->
<script>
  import { Menu, Play, Save, FolderOpen, Volume2, VolumeX, Gamepad2, Maximize, Minimize, Power, X } from '@lucide/svelte';
  import { onMount, untrack } from 'svelte';
  import { Player } from '../../lib/arcade-player.js';
  import { padOf, merge, fromGamepad, fromKeys, takesKey, MENU_CHORD, NOTHING } from '../../lib/arcade-stream.js';
  import { fullScreen } from '../../lib/fullscreen.svelte.js';
  import { input, focusSoon } from '../../lib/input.svelte.js';
  import CastlePad from './CastlePad.svelte';

  /** game: { id, title, system } as the castle answered it; onclose: the player is done with. */
  let { source, game, onclose } = $props();

  const SAID_MS = 3500;
  const CHORD_MS = 600; // some games use the two buttons together themselves, for a moment
  const GUIDE = 16; // the controller's own home button, where the browser gives it
  const LINES = {
    connecting: 'REACHING YOUR CASTLE',
    starting: 'STARTING THE GAME',
    lost: 'THE LINE TO YOUR CASTLE DROPPED. TRYING AGAIN',
    stalled: 'THE PICTURE STOPPED. TRYING TO BRING IT BACK',
  };

  const pad = $derived(padOf(game.system));
  let canvas = $state();
  let player;
  let phase = $state('connecting'); // connecting | starting | playing | paused | lost
  let over = $state(''); // why the game is over
  let menu = $state(false);
  let asked = true; // the menu that is open was opened here
  let said = $state('');
  let size = $state({ width: 4, height: 3 });
  let hasSound = $state(true);
  let muted = $state(false);
  let busy = $state(false); // saving, loading or stopping
  let stats = $state({ delay: null, kbps: 0 });
  let touch = $state(matchMedia('(pointer: coarse)').matches);
  let tall = $state(matchMedia('(orientation: portrait)').matches);
  const upright = $derived(tall && touch);

  let saidTimer;
  function say(words) {
    said = words;
    clearTimeout(saidTimer);
    saidTimer = setTimeout(() => (said = ''), SAID_MS);
  }

  // ---- what is held, from everything there is to hold ----

  let fingers = NOTHING;
  let controller = NOTHING;
  const keys = new Set();

  function hold() {
    player?.hold(menu ? NOTHING : merge(fingers, controller, fromKeys(keys, pad.stick)));
  }
  function letGo() {
    keys.clear();
    fingers = NOTHING;
    hold();
  }

  let chordSince = 0;
  function readControllers(now) {
    const pads = [...(navigator.getGamepads?.() || [])].filter(Boolean);
    if (!pads.length && controller === NOTHING) return;
    const next = pads.length && document.hasFocus() ? merge(...pads.map(fromGamepad)) : NOTHING;
    const asks = (next.buttons & MENU_CHORD) === MENU_CHORD;
    chordSince = asks ? chordSince || now : 0;
    if (!menu && ((asks && now - chordSince > CHORD_MS) || pads.some((p) => p.buttons[GUIDE]?.pressed))) return openMenu();
    if (next.buttons && touch) touch = false; // a controller is in hand: the screen is for the picture
    controller = next;
    hold();
  }

  function keydown(e) {
    if (over) return;
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      if (!e.repeat) menu ? closeMenu() : openMenu();
      return;
    }
    if (menu || e.ctrlKey || e.metaKey || e.altKey) return;
    if (!/^F\d+$/.test(e.key)) e.stopPropagation(); // what the app does with keys waits until the game is over
    if (!takesKey(e.code)) return;
    e.preventDefault();
    player.wake();
    if (e.repeat) return;
    keys.add(e.code);
    hold();
  }
  function keyup(e) {
    if (keys.delete(e.code)) hold();
  }

  // ---- the menu ----

  async function act(name) {
    try {
      await source.arcadeStreamDo(game.id, name);
      return true;
    } catch (err) {
      say(err?.message || 'Your castle did not take that.');
      return false;
    }
  }

  function openMenu() {
    if (menu || over) return;
    [menu, asked] = [true, true];
    letGo();
    act('pause');
    focusSoon('[data-carry-on]');
  }
  function closeMenu() {
    if (!menu) return;
    menu = false;
    player.wake();
    act('resume');
  }

  async function saveNow() {
    busy = true;
    await act('save');
    busy = false;
  }
  async function loadNow() {
    busy = true;
    const took = await act('load');
    busy = false;
    if (took) closeMenu();
  }

  async function quit() {
    busy = true;
    try {
      await source.arcadeStreamStop(game.id);
    } catch {
      // Out of reach: with nobody watching, the castle ends it by itself in a minute.
    }
    leave();
  }

  function mute() {
    muted = !muted;
    player.volume = muted ? 0 : 1;
    player.wake();
  }

  let left = false;
  function leave() {
    if (left) return;
    left = true;
    player?.close();
    onclose();
  }

  // ---- the screen ----

  // Moved to the page itself, as PhoneScreen is: a section slides in with a transform, and a
  // fixed view inside a transformed one is fixed to it, not to the screen.
  function onPage(node) {
    document.body.append(node);
    return { destroy: () => node.remove() };
  }

  // The app's own use of the keys and the controller stands aside while the game has them.
  $effect(() => {
    input.game = !menu && !over;
    return () => (input.game = false);
  });

  let awake = null;
  async function stayAwake() {
    try {
      awake = await navigator.wakeLock?.request('screen');
    } catch {
      awake = null; // not allowed here, or the battery is low: the screen dims as it does
    }
  }

  onMount(() => {
    // `game` does not change while this is open.
    player = new Player(source, untrack(() => game.id), canvas, {
      state: (now) => {
        // Paused when this app began to watch: its menu did that when it was last here. While
        // it plays, the word only answers a press here, and may come after the next one.
        if (now === 'paused' && phase !== 'playing' && !menu) [menu, asked] = [true, false];
        // It was only waiting for someone to watch, and goes on.
        if (now === 'playing' && !asked) menu = false;
        phase = now;
      },
      said: say,
      size: (now) => (size = now),
      sound: (has) => (hasSound = has),
      over: (words) => {
        if (left) return;
        menu = false;
        over = words || 'The game is over.';
      },
    });
    player.start();
    stayAwake();
    const ticking = setInterval(() => {
      if (player.playing && !menu) stats = { delay: player.stats.delay, kbps: player.stats.kbps };
    }, 1000);
    let frame = requestAnimationFrame(function look(now) {
      frame = requestAnimationFrame(look);
      readControllers(now);
    });
    const portrait = matchMedia('(orientation: portrait)');
    const turned = () => (tall = portrait.matches);
    portrait.addEventListener('change', turned);
    const hidden = () => {
      if (document.hidden) openMenu();
      else stayAwake();
    };
    document.addEventListener('visibilitychange', hidden);
    return () => {
      left = true;
      player.close();
      clearInterval(ticking);
      clearTimeout(saidTimer);
      cancelAnimationFrame(frame);
      portrait.removeEventListener('change', turned);
      document.removeEventListener('visibilitychange', hidden);
      awake?.release().catch(() => {});
    };
  });

  const item = 'expo t-hover micro flex h-12 w-full items-center gap-3 border border-hairline px-4 text-left font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50';
</script>

<svelte:window onkeydowncapture={keydown} onkeyupcapture={keyup} onblur={letGo} />

<div
  use:onPage
  class="fixed inset-0 z-[72] flex flex-col overflow-hidden bg-black outline-none select-none"
  style="height: 100dvh"
  role="dialog"
  aria-modal="true"
  tabindex="-1"
  aria-label={`${game.title}, played on your castle`}
  onpointerdown={(e) => {
    player?.wake();
    if (e.pointerType === 'touch') touch = true;
  }}
>
  <div class="picture" class:upright style:aspect-ratio={upright ? `${size.width} / ${size.height}` : null}>
    <canvas bind:this={canvas} class="block h-full w-full object-contain" aria-label={`The picture of ${game.title}`}></canvas>
  </div>

  {#if touch && !menu && !over}
    <CastlePad {pad} {upright} onhold={(held) => { fingers = held; hold(); }} />
  {/if}

  {#if !over}
    <button class="menu-button expo t-hover" onclick={() => (menu ? closeMenu() : openMenu())} aria-label="Menu" title="Menu (Esc)">
      <Menu class="h-5 w-5" strokeWidth={1.75} />
    </button>
  {/if}

  {#if LINES[phase] && !over && !menu}
    <p class="micro pointer-events-none absolute inset-x-0 top-[28%] px-8 text-center text-white" role="status">{LINES[phase]}</p>
  {/if}
  {#if said}
    <p class="pointer-events-none absolute left-1/2 top-4 z-30 max-w-[80vw] -translate-x-1/2 border border-hairline bg-black/85 px-4 py-2 text-[13px] text-white" role="status">{said}</p>
  {/if}

  {#if menu && !over}
    <div class="absolute inset-0 z-20 grid place-items-center overflow-y-auto bg-black/70 p-4">
      <div class="hud-corners glass w-full max-w-xl p-5">
        <p class="micro text-chiral">PAUSED · PLAYED ON YOUR CASTLE</p>
        <h2 class="mt-1 text-[18px] font-bold leading-tight text-white">{game.title}</h2>
        <div class="mt-4 grid gap-2 sm:grid-cols-2">
          <button data-autofocus data-carry-on class="expo t-hover micro flex h-12 w-full items-center gap-3 bg-chiral px-4 text-left font-bold text-black transition-all hover:brightness-110 sm:col-span-2" onclick={closeMenu}>
            <Play class="h-4 w-4 fill-black" /> CARRY ON
          </button>
          <button class={item} disabled={busy} onclick={saveNow}><Save class="h-4 w-4 text-chiral" /> SAVE THIS MOMENT</button>
          <button class={item} disabled={busy} onclick={loadNow}><FolderOpen class="h-4 w-4 text-chiral" /> GO BACK TO THE SAVED MOMENT</button>
          <button class={item} disabled={!hasSound} onclick={mute} aria-pressed={!muted}>
            {#if muted || !hasSound}<VolumeX class="h-4 w-4 text-chiral" />{:else}<Volume2 class="h-4 w-4 text-chiral" />{/if}
            {!hasSound ? 'NO SOUND HERE' : muted ? 'SOUND IS OFF' : 'SOUND IS ON'}
          </button>
          <button class={item} onclick={() => (touch = !touch)} aria-pressed={touch}><Gamepad2 class="h-4 w-4 text-chiral" /> {touch ? 'HIDE THE BUTTONS ON SCREEN' : 'SHOW THE BUTTONS ON SCREEN'}</button>
          <button class={item} onclick={async () => { const trouble = await fullScreen.toggle(); if (trouble) say(trouble); }}>
            {#if fullScreen.on}<Minimize class="h-4 w-4 text-chiral" /> LEAVE FULL SCREEN{:else}<Maximize class="h-4 w-4 text-chiral" /> FULL SCREEN{/if}
          </button>
          <button class={item} disabled={busy} onclick={quit}><Power class="h-4 w-4 text-chiral" /> QUIT THE GAME</button>
        </div>
        <p class="mt-4 text-[12px] leading-relaxed text-text-dim">
          What the game saves by itself is kept. Quitting loses what came after the last save.
          {#if !touch}
            Keys: arrows, Z X A S for the four buttons, Q W and E R for the shoulders, Enter for Start, Backspace for Select{pad.stick ? ', T F G H for the direction pad' : ''}{pad.stick2 ? ', I J K L for the right stick' : ''}. A controller works too: hold View and Menu for this menu.
          {/if}
        </p>
        {#if stats.delay !== null}
          <p class="micro mt-2 text-text-faint" title="How long a button takes to reach the game and be answered, and how much the picture and sound take">
            A BUTTON AND BACK: {Math.round(stats.delay)} MS · {(stats.kbps / 1000).toFixed(1)} MBIT A SECOND
          </p>
        {/if}
      </div>
    </div>
  {/if}

  {#if over}
    <div class="absolute inset-0 z-20 grid place-items-center bg-black/80 p-6">
      <div class="hud-corners glass w-full max-w-md p-5 text-center" role="alert">
        <p class="text-[14px] leading-relaxed text-white">{over}</p>
        <button data-autofocus class="expo t-hover micro mx-auto mt-4 flex h-11 items-center gap-2 bg-chiral px-5 font-bold text-black hover:brightness-110" onclick={leave} aria-label="Close">
          <X class="h-4 w-4" /> CLOSE
        </button>
      </div>
    </div>
  {/if}
</div>

<style>
  .picture {
    position: absolute;
    inset: 0;
  }
  /* A phone held upright: the picture on top, as wide as the screen, the pad under it. */
  .picture.upright {
    position: relative;
    inset: auto;
    flex: none;
    width: 100%;
    max-height: 52%;
    margin-top: calc(52px + env(safe-area-inset-top));
  }
  .menu-button {
    position: absolute;
    top: calc(6px + env(safe-area-inset-top));
    right: calc(6px + env(safe-area-inset-right));
    z-index: 25;
    display: grid;
    place-items: center;
    width: 44px;
    height: 40px;
    color: rgba(255, 255, 255, 0.7);
    background: rgba(0, 0, 0, 0.4);
    border: 1px solid var(--color-hairline);
  }
  .menu-button:hover {
    color: #fff;
    border-color: var(--color-chiral);
  }
</style>
