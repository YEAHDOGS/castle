<!-- MusicBar: the music player. A solid bar along the bottom while a song plays, on every
     screen of the app; tap it (or the arrow) and it opens upward into the full player.

     The bar: the cover, the song, play and pause, next, and a line showing how far in it is.
     The full player: the cover with the visualizer under it, a bar to seek on, previous and
     next, back and forward ten seconds, shuffle, repeat (the list, or the one song), speed,
     the visualizer, a star for the song (the same star Storage shows), and the list of what
     plays next.

     Keys while the full player is open: Space plays and pauses, left and right jump ten
     seconds, Shift+N and Shift+P are next and previous, Escape (and a phone's Back) closes
     it. On a touch screen, swipe down to close. A headset's buttons and the lock screen
     work whether it is open or not (lib/music.svelte.js). -->
<script>
  import { X, SkipBack, SkipForward, Play, Pause, ChevronDown, ChevronUp, Shuffle, Repeat, Repeat1, RotateCcw, RotateCw, ListMusic, AudioLines, LoaderCircle, Music, Star } from '@lucide/svelte';
  import { fly } from 'svelte/transition';
  import { untrack } from 'svelte';
  import { music, clock, SPEEDS, SKIP_S, REPEAT_OFF, REPEAT_ONE } from '../lib/music.svelte.js';
  import { reducedMotion } from '../lib/motion.js';
  import { input } from '../lib/input.svelte.js';
  import MusicVisualizer from './MusicVisualizer.svelte';
  import { store } from '../lib/store.svelte.js';
  import { shell } from '../lib/shell.svelte.js';
  import { hostId } from '../lib/computer.js';
  import { isBucketId } from '../lib/bucket.js';

  const SWIPE_PX = 70;
  const OPEN_MS = 320;

  const song = $derived(music.current);
  const byline = $derived(song ? [song.artist, song.album].filter(Boolean).join(' · ') : '');
  const progress = $derived(music.duration ? Math.min(100, (music.time / music.duration) * 100) : 0);
  // "Repeat album" when the list is one album, as it is when an album was opened in Theater.
  const oneAlbum = $derived(music.queue.length > 1 && !!music.queue[0].album && music.queue.every((s) => s.album === music.queue[0].album));
  const repeatSays = $derived(music.repeat === REPEAT_ONE ? 'REPEAT SONG' : music.repeat === REPEAT_OFF ? 'REPEAT OFF' : oneAlbum ? 'REPEAT ALBUM' : 'REPEAT ALL');
  // On a phone the list takes the cover's place; on a wide screen it sits beside it.
  let listOpen = $state(false);
  // While a finger drags the seek bar, the bar shows the finger, not the song.
  let dragging = $state(null);
  const shownTime = $derived(dragging ?? music.time);

  // The song's star is its file's star: a Storage song is its own item; a Theater song is its
  // file on the computer (a Theater item names its library and its path).
  const starId = $derived(!song ? null : song.library !== undefined ? (song.path ? hostId(song.path) : null) : isBucketId(song.id) ? null : song.id);
  let starred = $state(false);
  let starring = $state(false);
  $effect(() => {
    const id = starId;
    starred = false;
    if (!id) return;
    let gone = false;
    store.adapter
      .get(id)
      .then((node) => !gone && (starred = !!node?.starred))
      .catch(() => {});
    return () => (gone = true);
  });

  async function toggleStar() {
    const id = starId;
    if (!id || starring) return;
    starring = true;
    try {
      const node = await store.adapter.toggleStar(id);
      if (id === starId) starred = !!node?.starred;
      store.toast(node?.starred ? 'Starred' : 'Unstarred');
      if (store.view === 'starred' || store.items.some((i) => i.id === id)) store.refresh();
    } catch (e) {
      store.toast(e?.message || 'The star could not be saved');
    } finally {
      starring = false;
    }
  }

  // The song's name, artist and album lead to its tracklist: a Theater song's album page in
  // Theater; a song from Storage shows the list it is playing from, here.
  function openTracklist() {
    if (song?.library !== undefined) {
      music.expanded = false;
      shell.openWith('theater', { song });
    } else {
      listOpen = true;
    }
  }

  function commitSeek() {
    if (dragging === null) return;
    music.seek(dragging);
    dragging = null;
  }

  function onKey(e) {
    if (!music.active || !music.expanded || e.defaultPrevented || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.target?.closest?.('input, textarea, select')) return;
    const k = e.key;
    if (k === 'Escape') music.expanded = false;
    else if (k === ' ' && !e.target?.closest?.('button')) music.toggle();
    else if (k === 'ArrowLeft') music.skip(-SKIP_S);
    else if (k === 'ArrowRight') music.skip(SKIP_S);
    else if (e.shiftKey && k === 'N') music.next();
    else if (e.shiftKey && k === 'P') music.previous();
    else return;
    e.preventDefault();
  }

  let touch = null;
  function touchStart(e) {
    touch = e.touches.length === 1 && !e.target?.closest?.('input, [data-no-swipe]') ? { x: e.touches[0].clientX, y: e.touches[0].clientY } : null;
  }
  function touchEnd(e) {
    if (!touch) return;
    const [dx, dy] = [e.changedTouches[0].clientX - touch.x, e.changedTouches[0].clientY - touch.y];
    touch = null;
    if (dy > SWIPE_PX && dy > Math.abs(dx)) music.expanded = false;
  }

  // The controller hints move up over the bar, and lists leave room for it (--music).
  const BAR_ROOM = '3.9rem';
  $effect(() => {
    if (!music.active) return;
    input.lift = true;
    document.documentElement.style.setProperty('--music', BAR_ROOM);
    return () => {
      input.lift = false;
      document.documentElement.style.removeProperty('--music');
    };
  });

  // The lock screen's own seek bar follows the song.
  $effect(() => {
    void music.duration;
    void music.playing;
    untrack(() => music.position());
  });
</script>

<svelte:document onkeydown={onKey} />

{#snippet playButton(size)}
  <button
    class="expo t-hover grid shrink-0 place-items-center bg-chiral text-black hover:brightness-110 disabled:opacity-40 {size}"
    onclick={() => music.toggle()}
    disabled={!music.link}
    aria-label={music.playing ? 'Pause' : 'Play'}
  >
    {#if music.loading}<LoaderCircle class="h-1/2 w-1/2 animate-spin" />{:else if music.playing}<Pause class="h-1/2 w-1/2" fill="currentColor" />{:else}<Play class="ml-[8%] h-1/2 w-1/2" fill="currentColor" />{/if}
  </button>
{/snippet}

{#snippet coverArt()}
  {#if music.cover}
    <img src={music.cover} alt="" class="h-full w-full object-cover" draggable="false" />
  {:else}
    <div class="grid h-full w-full place-items-center bg-white/[0.03] text-text-faint"><Music class="h-1/3 w-1/3" strokeWidth={1.25} /></div>
  {/if}
{/snippet}

{#if music.active && song}
  {#if !music.expanded}
    <!-- the bar: solid, so what is behind it never shows through the words -->
    <div class="fixed inset-x-0 bottom-[var(--strip)] z-[55] border-t border-hairline bg-panel-solid" role="region" aria-label="Now playing" transition:fly={{ y: 60, duration: reducedMotion() ? 0 : 220 }}>
      <div class="h-0.5 w-full bg-white/[0.06]"><div class="h-full bg-chiral" style:width="{progress}%"></div></div>
      <div class="mx-auto flex max-w-5xl items-center gap-2 px-3 py-2 md:gap-3 md:px-4">
        <button class="flex min-w-0 flex-1 items-center gap-3 text-left" onclick={() => (music.expanded = true)} aria-label="Open the player">
          <div class="h-11 w-11 shrink-0 overflow-hidden border border-hairline">{@render coverArt()}</div>
          <div class="min-w-0 flex-1">
            <p class="truncate text-[13px] font-semibold text-white">{song.title}</p>
            <p class="micro truncate text-text-faint">{byline || `${clock(music.time)} / ${clock(music.duration)}`}</p>
          </div>
        </button>
        <span class="micro hidden shrink-0 text-text-faint md:inline">{clock(music.time)} / {clock(music.duration)}</span>
        <button class="expo t-hover hidden p-2 text-text-dim hover:text-white sm:block" onclick={() => music.previous()} aria-label="Previous song"><SkipBack class="h-4 w-4" /></button>
        {@render playButton('h-10 w-10')}
        <button class="expo t-hover p-2 text-text-dim hover:text-white disabled:opacity-30" onclick={() => music.next()} disabled={music.following() === null} aria-label="Next song"><SkipForward class="h-4 w-4" /></button>
        <button class="expo t-hover hidden p-2 text-text-dim hover:text-white sm:block" onclick={() => (music.expanded = true)} aria-label="Open the player"><ChevronUp class="h-4 w-4" /></button>
        <button class="expo t-hover p-2 text-text-dim hover:text-white" onclick={() => music.stop()} aria-label="Stop and close"><X class="h-4 w-4" /></button>
      </div>
    </div>
  {:else}
    <div
      class="fixed inset-x-0 top-0 bottom-[var(--strip)] z-[70] flex flex-col bg-void"
      role="dialog"
      tabindex="-1"
      aria-modal="true"
      aria-label="Music player"
      ontouchstart={touchStart}
      ontouchend={touchEnd}
      transition:fly={{ y: 600, duration: reducedMotion() ? 0 : OPEN_MS }}
    >
      <div class="flex shrink-0 items-center gap-2 border-b border-hairline px-3 py-2.5">
        <button class="expo t-hover p-2 text-text-dim hover:text-white" onclick={() => (music.expanded = false)} aria-label="Close the player"><ChevronDown class="h-5 w-5" /></button>
        <p class="micro min-w-0 flex-1 truncate text-center text-text-faint">NOW PLAYING · {music.order.indexOf(music.at) + 1} OF {music.queue.length}</p>
        <button class="expo t-hover p-2 hover:text-white lg:hidden {listOpen ? 'text-chiral' : 'text-text-dim'}" onclick={() => (listOpen = !listOpen)} aria-label="What plays next" aria-pressed={listOpen}><ListMusic class="h-5 w-5" /></button>
        <button class="expo t-hover p-2 text-text-dim hover:text-white" onclick={() => music.stop()} aria-label="Stop and close"><X class="h-5 w-5" /></button>
      </div>

      <div class="mx-auto flex min-h-0 w-full max-w-6xl flex-1 gap-8 px-5 py-4 lg:px-8 lg:py-8">
        <!-- the song: cover, visualizer, seek and the buttons -->
        <div class="min-h-0 min-w-0 flex-1 flex-col items-center justify-center gap-4 {listOpen ? 'hidden lg:flex' : 'flex'}">
          <div class="relative aspect-square min-h-0 w-full max-w-[min(26rem,44dvh)] shrink overflow-hidden border border-hairline">
            {@render coverArt()}
            {#if music.visual && music.analyser}
              <div class="pointer-events-none absolute inset-x-0 bottom-0 h-1/2 bg-gradient-to-t from-black/80 to-transparent"><MusicVisualizer /></div>
            {/if}
          </div>

          <button class="expo t-hover block w-full max-w-xl shrink-0 text-center hover:opacity-80" onclick={openTracklist} aria-label={song.library !== undefined ? 'Open the album' : 'What plays next'}>
            <span class="block truncate text-[19px] font-semibold text-white">{song.title}</span>
            <span class="micro mt-1 block truncate text-chiral">{byline || ' '}</span>
          </button>

          <div class="w-full max-w-xl shrink-0" data-no-swipe>
            <input
              type="range"
              class="seek w-full"
              min="0"
              max={music.duration || 1}
              step="0.1"
              value={shownTime}
              disabled={!music.duration}
              style:--at="{music.duration ? (shownTime / music.duration) * 100 : 0}%"
              oninput={(e) => (dragging = Number(e.currentTarget.value))}
              onchange={commitSeek}
              aria-label="Where in the song"
              aria-valuetext="{clock(shownTime)} of {clock(music.duration)}"
            />
            <div class="micro mt-1 flex justify-between text-text-faint"><span>{clock(shownTime)}</span><span>{clock(music.duration)}</span></div>
          </div>

          <div class="flex w-full max-w-xl shrink-0 items-center justify-between">
            <button class="expo t-hover p-2.5 hover:text-white {music.shuffle ? 'text-chiral' : 'text-text-dim'}" onclick={() => music.toggleShuffle()} aria-label="Shuffle" aria-pressed={music.shuffle}><Shuffle class="h-5 w-5" /></button>
            <button class="expo t-hover p-2.5 text-white hover:text-chiral" onclick={() => music.previous()} aria-label="Previous song"><SkipBack class="h-6 w-6" fill="currentColor" /></button>
            <button class="expo t-hover relative p-2.5 text-text-dim hover:text-white" onclick={() => music.skip(-SKIP_S)} aria-label="Back {SKIP_S} seconds"><RotateCcw class="h-6 w-6" /><span class="absolute inset-0 grid place-items-center text-[8px] font-bold">{SKIP_S}</span></button>
            {@render playButton('h-16 w-16')}
            <button class="expo t-hover relative p-2.5 text-text-dim hover:text-white" onclick={() => music.skip(SKIP_S)} aria-label="Forward {SKIP_S} seconds"><RotateCw class="h-6 w-6" /><span class="absolute inset-0 grid place-items-center text-[8px] font-bold">{SKIP_S}</span></button>
            <button class="expo t-hover p-2.5 text-white hover:text-chiral disabled:opacity-30" onclick={() => music.next()} disabled={music.following() === null} aria-label="Next song"><SkipForward class="h-6 w-6" fill="currentColor" /></button>
            <button class="expo t-hover p-2.5 hover:text-white {music.repeat === REPEAT_OFF ? 'text-text-dim' : 'text-chiral'}" onclick={() => music.cycleRepeat()} aria-label={repeatSays}>
              {#if music.repeat === REPEAT_ONE}<Repeat1 class="h-5 w-5" />{:else}<Repeat class="h-5 w-5" />{/if}
            </button>
          </div>

          <!-- one line: speed (each choice the same width), what repeats, the visualizer, the star -->
          <div class="flex w-full max-w-xl shrink-0 items-center gap-2">
            <div class="grid h-10 shrink-0 border border-hairline" style:grid-template-columns="repeat({SPEEDS.length}, 3rem)" role="group" aria-label="Speed">
              {#each SPEEDS as speed (speed)}
                <!-- the left pad evens out the letter spacing after the last letter -->
                <button class="micro expo t-hover grid h-full place-items-center pl-[0.14em] {music.rate === speed ? 'bg-chiral font-bold text-black' : 'text-text-dim hover:text-white'}" onclick={() => music.setRate(speed)} aria-pressed={music.rate === speed}>{speed}×</button>
              {/each}
            </div>
            <span class="micro min-w-0 flex-1 truncate text-center text-text-faint">{music.shuffle ? 'SHUFFLE · ' : ''}{repeatSays}</span>
            <button class="expo t-hover grid h-10 w-10 shrink-0 place-items-center border border-hairline hover:text-white {music.visual ? 'text-chiral' : 'text-text-dim'}" onclick={() => music.toggleVisual()} aria-pressed={music.visual} aria-label="Visualizer" title="Visualizer">
              <AudioLines class="h-4 w-4" />
            </button>
            {#if starId}
              <button class="expo t-hover grid h-10 w-10 shrink-0 place-items-center border border-hairline hover:text-white disabled:opacity-50 {starred ? 'text-chiral' : 'text-text-dim'}" onclick={toggleStar} disabled={starring} aria-pressed={starred} aria-label={starred ? 'Unstar this song' : 'Star this song'} title={starred ? 'Starred' : 'Star'}>
                <Star class="h-4 w-4" fill={starred ? 'currentColor' : 'none'} />
              </button>
            {/if}
          </div>
        </div>

        <!-- what plays next -->
        <div class="min-h-0 w-full flex-col lg:flex lg:w-80 lg:shrink-0 lg:border-l lg:border-hairline lg:pl-6 {listOpen ? 'flex' : 'hidden'}" data-no-swipe>
          <p class="micro mb-2 shrink-0 text-text-faint">{music.shuffle ? 'SHUFFLED' : 'IN ORDER'} · {music.queue.length} {music.queue.length === 1 ? 'SONG' : 'SONGS'}</p>
          <ol class="min-h-0 flex-1 overflow-y-auto">
            {#each music.order as place, i (place)}
              {@const it = music.queue[place]}
              <li>
                <button class="expo t-hover flex w-full items-center gap-3 border-b border-hairline-faint px-1 py-2.5 text-left hover:bg-white/[0.04]" onclick={() => music.jumpTo(place)} aria-current={place === music.at}>
                  <span class="micro w-6 shrink-0 text-right {place === music.at ? 'text-chiral' : 'text-text-faint'}">{#if place === music.at && music.playing}<AudioLines class="ml-auto h-3.5 w-3.5" />{:else}{i + 1}{/if}</span>
                  <span class="min-w-0 flex-1">
                    <span class="block truncate text-[13px] {place === music.at ? 'font-semibold text-chiral' : 'text-white'}">{it.title}</span>
                    {#if it.artist}<span class="micro block truncate text-text-faint">{it.artist}</span>{/if}
                  </span>
                </button>
              </li>
            {/each}
          </ol>
        </div>
      </div>
    </div>
  {/if}
{/if}

<style>
  /* The seek bar: a thin line, orange up to where the song is, with a thumb big enough for a thumb. */
  .seek {
    appearance: none;
    -webkit-appearance: none;
    height: 1.75rem;
    background: transparent;
    cursor: pointer;
  }
  .seek::-webkit-slider-runnable-track {
    height: 4px;
    background: linear-gradient(to right, var(--color-chiral) var(--at), rgba(255, 255, 255, 0.14) var(--at));
  }
  .seek::-moz-range-track {
    height: 4px;
    background: linear-gradient(to right, var(--color-chiral) var(--at), rgba(255, 255, 255, 0.14) var(--at));
  }
  .seek::-webkit-slider-thumb {
    -webkit-appearance: none;
    width: 16px;
    height: 16px;
    margin-top: -6px;
    border-radius: 50%;
    background: #fff;
  }
  .seek::-moz-range-thumb {
    width: 16px;
    height: 16px;
    border: 0;
    border-radius: 50%;
    background: #fff;
  }
  .seek:disabled {
    opacity: 0.4;
  }
</style>
