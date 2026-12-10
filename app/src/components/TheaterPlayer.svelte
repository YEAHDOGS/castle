<!-- TheaterPlayer: plays what Theater opens. A film or an episode fills the screen with its
     subtitles; a photo opens large, with the arrows (on screen or on the keyboard) walking
     the album. A song is handed to the music player (MusicBar), which belongs to the whole
     app, so it keeps playing after this closes.

     The box gives each item a play link that works without the box token (a video player
     cannot send one), so the browser streams it straight from the box, seeking as it goes.

     On a touch screen: swipe left and right for the next and the previous, swipe down to
     close. Photos sit on a strip that follows the finger and slides on, the ones either side
     already loaded, so an album can be flicked through; the arrows and keys slide it too.
     The top bar has the file's properties and full screen.

     Keys while a film plays (a controller in brackets): Space, Enter or K (A) play and pause;
     left and right (D-pad) jump 10 seconds back and on; up and down change the volume; M mutes;
     C (X) turns subtitles on and off; F (Y) fills the screen; Shift+P and Shift+N (LB and RB)
     the previous and next item; Escape (B) closes. Media keys work for films. -->
<script>
  import MediaProblem from './MediaProblem.svelte';
  import { X, SkipBack, SkipForward, ChevronLeft, ChevronRight, LoaderCircle, ExternalLink, Info, Maximize, Minimize } from '@lucide/svelte';
  import { fade } from 'svelte/transition';
  import { untrack } from 'svelte';
  import { store } from '../lib/store.svelte.js';
  import { prefs } from '../lib/prefs.svelte.js';
  import { episodeCode } from '../lib/theater.js';
  import { reducedMotion } from '../lib/motion.js';
  import { PAD, setHints } from '../lib/input.svelte.js';
  import { music } from '../lib/music.svelte.js';
  import { openElsewhere, formatLine } from '../lib/handoff.js';
  import { fmtSize, fmtDate } from '../lib/format.js';
  import { fullScreen } from '../lib/fullscreen.svelte.js';
  import { isDesktopApp } from '../lib/box.js';

  const SEEK_S = 10;
  const VOLUME_STEP = 0.1;
  const FLASH_MS = 1100;

  /**
   * queue: the items in play order. at: which one is playing (bindable).
   * source: where play links come from. onclose: called when the player is shut.
   */
  let { queue = [], at = $bindable(0), source, onclose = () => {} } = $props();

  const item = $derived(queue[at] || null);
  const mode = $derived(!item ? null : item.kind === 'track' ? 'audio' : item.kind === 'photo' ? 'photo' : 'video');
  let link = $state(null); // { url, mime, subtitles } for the item playing
  let fallback = $state(null); // a picture to show when there is no file to open (the demo)
  let loading = $state(false);
  // The built-in player gave up on the file: it has no decoder for what is inside.
  let broken = $state(false);
  const inside = $derived(formatLine(link));

  // ---- properties: what is known about the file showing ----
  let infoOpen = $state(false);
  let isFull = $state(false);
  const facts = $derived.by(() => {
    if (!item) return [];
    const rows = [['NAME', item.title]];
    if (item.where || item.path || item.folder) rows.push(['IN', item.where || item.path || item.folder]);
    if (item.mime) rows.push(['TYPE', item.mime]);
    if (item.size) rows.push(['SIZE', fmtSize(item.size)]);
    if (item.modified) rows.push(['CHANGED', fmtDate(item.modified)]);
    if (mode === 'photo' && sizes[item.id]) rows.push(['PICTURE', sizes[item.id]]);
    if (link?.seconds) rows.push(['LENGTH', clock(link.seconds)]);
    if (link?.height) rows.push(['PICTURE', `${link.height}p`]);
    if (link?.video) rows.push(['VIDEO FORMAT', link.video.toUpperCase()]);
    if (link?.audio) rows.push(['SOUND FORMAT', link.audio.toUpperCase()]);
    if (queue.length > 1) rows.push(['POSITION', `${at + 1} of ${queue.length}`]);
    return rows;
  });

  // ---- touch: swipe sideways for the next and previous, down to close ----
  const SWIPE_PX = 70;
  // A video's own controls sit along its bottom edge: a drag that starts there is a seek.
  const VIDEO_CONTROLS_PX = 96;
  let touch = null;

  function touchStart(e) {
    touch = null;
    if (e.touches.length !== 1) return; // two fingers are a pinch
    const { clientX: x, clientY: y } = e.touches[0];
    if (mode === 'video' && video && y > video.getBoundingClientRect().bottom - VIDEO_CONTROLS_PX) return;
    if (e.target?.closest?.('button, [data-no-swipe]')) return;
    if (sliding) landSlide(); // a flick during a slide: the strip lands at once and goes on
    touch = { x, y, at: performance.now(), axis: '' };
  }

  // A photo follows the finger sideways; the first few pixels decide which way the drag is.
  function touchMove(e) {
    if (!touch || mode !== 'photo' || e.touches.length !== 1) return;
    const dx = e.touches[0].clientX - touch.x;
    const dy = e.touches[0].clientY - touch.y;
    if (!touch.axis && Math.max(Math.abs(dx), Math.abs(dy)) > AXIS_PX) touch.axis = Math.abs(dx) > Math.abs(dy) ? 'x' : 'y';
    if (touch.axis !== 'x') return;
    // Past the first or the last photo the strip gives, but only a little.
    const end = (dx > 0 && at === 0) || (dx < 0 && at >= queue.length - 1);
    drag = end ? dx / 3 : dx;
  }

  function touchEnd(e) {
    if (!touch) return;
    const { clientX, clientY } = e.changedTouches[0];
    const [dx, dy] = [clientX - touch.x, clientY - touch.y];
    const { axis, at: began } = touch;
    touch = null;
    if (mode === 'photo' && axis === 'x') {
      // Far enough, or quick enough, goes on; anything less springs back.
      const fast = Math.abs(dx) / Math.max(1, performance.now() - began) > FLICK_PX_PER_MS;
      if (Math.abs(dx) > Math.min(SWIPE_PX, paneWidth * 0.2) || (fast && Math.abs(dx) > AXIS_PX * 2)) slide(dx < 0 ? 1 : -1);
      else settle();
      return;
    }
    if (Math.max(Math.abs(dx), Math.abs(dy)) < SWIPE_PX) return;
    if (Math.abs(dx) > Math.abs(dy)) step(dx < 0 ? 1 : -1);
    else if (dy > 0) {
      if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
      else onclose();
    }
  }

  // ---- photos: a strip of the one showing and the ones either side ----
  const SLIDE_MS = 260;
  const AXIS_PX = 8;
  const FLICK_PX_PER_MS = 0.45;
  let paneWidth = $state(0);
  let drag = $state(0); // how far the strip is pulled, in pixels
  let sliding = $state(false); // the strip is moving on its own (to the next, or back)
  let slideTo = null; // where a slide that is under way lands
  let slideTimer = 0;
  // What each photo shows from, its size once drawn, and the ones that would not draw.
  let photoSrc = $state({});
  let sizes = $state({});
  let unshown = $state({});
  const retried = new Set();
  const asking = new Map();
  const slots = $derived(mode === 'photo' ? [-1, 0, 1].map((off) => ({ off, item: queue[at + off] })).filter((s) => s.item && s.item.kind === 'photo') : []);

  /** A photo's link, asked once and shared by the strip and the properties. */
  function askLink(it) {
    let asked = asking.get(it.id);
    if (!asked) {
      asked = source.theaterPlay(it.id);
      asking.set(it.id, asked);
      asked.catch(() => asking.delete(it.id));
    }
    return asked;
  }

  function landSlide() {
    clearTimeout(slideTimer);
    sliding = false;
    drag = 0;
    if (slideTo !== null) at = slideTo;
    slideTo = null;
  }

  /** The strip slides one photo on (1) or back (-1), and that one is showing. */
  function slide(dir) {
    if (sliding) landSlide();
    const next = at + dir;
    if (next < 0 || next >= queue.length) return settle();
    if (reducedMotion() || !paneWidth) {
      drag = 0;
      at = next;
      return;
    }
    sliding = true;
    slideTo = next;
    drag = -dir * paneWidth;
    slideTimer = setTimeout(landSlide, SLIDE_MS);
  }

  /** Back to the photo showing, after a drag that was not far enough. */
  function settle() {
    if (!drag) return;
    sliding = true;
    slideTo = null;
    drag = 0;
    clearTimeout(slideTimer);
    slideTimer = setTimeout(() => (sliding = false), SLIDE_MS);
  }

  // The photos either side are fetched before they are needed, so a flick never waits.
  $effect(() => {
    if (mode !== 'photo') return;
    for (const off of [1, -1, 2]) {
      const it = queue[at + off];
      if (it?.kind !== 'photo' || photoSrc[it.id]) continue;
      untrack(() =>
        askLink(it)
          .then((l) => {
            if (!photoSrc[it.id]) photoSrc[it.id] = l.url;
          })
          .catch(() => {})
      );
    }
  });

  /**
   * A photo that would not draw. An error from a picture that was since replaced is not this
   * one's; the first real one asks again with a new link (a hiccup while flicking fast), and
   * only a second says why it cannot be shown.
   */
  function photoFailed(it, src) {
    if (photoSrc[it.id] !== src) return;
    if (retried.has(it.id)) {
      unshown[it.id] = true;
      return;
    }
    retried.add(it.id);
    asking.delete(it.id);
    askLink(it)
      .then((l) => (photoSrc[it.id] = l.url === src ? `${l.url}#again` : l.url))
      .catch(() => (unshown[it.id] = true));
  }

  $effect(() => () => clearTimeout(slideTimer));

  // A song: the music player takes the songs of this list from here, and this closes.
  $effect(() => {
    const current = item;
    if (current?.kind !== 'track') return;
    const songs = queue.filter((q) => q.kind === 'track');
    const from = source;
    untrack(() => {
      music.play(songs, songs.indexOf(current), from);
      onclose();
    });
  });

  $effect(() => {
    const current = item;
    if (!current || current.kind === 'track') return;
    link = null;
    broken = false;
    fallback = null;
    loading = true;
    const from = source;
    (current.kind === 'photo' ? untrack(() => askLink(current)) : from.theaterPlay(current.id))
      .then((next) => {
        if (current.kind === 'photo' && !untrack(() => photoSrc[current.id])) photoSrc[current.id] = next.url;
        if (item === current) link = next;
      })
      .catch(async (err) => {
        if (item !== current) return;
        if (current.kind === 'photo') {
          fallback = await from.theaterArt(current.id, 'thumb');
          if (fallback) photoSrc[current.id] = fallback;
        } else {
          store.toast(err?.message || 'That could not be played');
          onclose();
        }
      })
      .finally(() => {
        if (item === current) loading = false;
      });
  });

  const title = $derived(
    !item ? '' : item.kind === 'episode' ? `${item.show} · ${episodeCode(item)} · ${item.title}` : item.kind === 'track' ? item.title : item.year ? `${item.title} (${item.year})` : item.title
  );

  function step(dir) {
    if (mode === 'photo') return slide(dir);
    const next = at + dir;
    if (next >= 0 && next < queue.length) at = next;
  }

  function ended() {
    if (prefs.get('theater.autoplay') && at < queue.length - 1) at += 1;
  }

  // ---- the keyboard and a controller ----

  let root = $state(null);
  let video = $state(null);
  let flash = $state(''); // a word or two over the picture after a key: "+10 S", "VOLUME 60%"
  let flashTimer = null;

  function show(text) {
    flash = text;
    clearTimeout(flashTimer);
    flashTimer = setTimeout(() => (flash = ''), FLASH_MS);
  }

  const clock = (s) => {
    const t = Math.max(0, Math.floor(s || 0));
    const h = Math.floor(t / 3600);
    const m = Math.floor((t % 3600) / 60);
    const sec = String(t % 60).padStart(2, '0');
    return h ? `${h}:${String(m).padStart(2, '0')}:${sec}` : `${m}:${sec}`;
  };

  function togglePlay(el) {
    if (!el) return;
    if (el.paused) el.play().catch(() => {});
    else el.pause();
    if (el === video) show(el.paused ? 'PAUSED' : 'PLAYING');
  }

  function seek(by) {
    if (!video) return;
    const end = Number.isFinite(video.duration) ? video.duration : Infinity;
    video.currentTime = Math.min(end, Math.max(0, video.currentTime + by));
    const total = Number.isFinite(video.duration) ? ` / ${clock(video.duration)}` : '';
    show(`${by > 0 ? '+' : '-'}${Math.abs(by)} S · ${clock(video.currentTime)}${total}`);
  }

  function changeVolume(by) {
    if (!video) return;
    video.muted = false;
    video.volume = Math.round(Math.min(1, Math.max(0, video.volume + by)) * 10) / 10;
    show(`VOLUME ${Math.round(video.volume * 100)}%`);
  }

  // A track's language from its label ("en", "en.sdh" -> en); English when it does not say.
  function langOf(label) {
    const first = String(label).toLowerCase().split(/[^a-z]+/)[0];
    return first?.length === 2 ? first : 'en';
  }

  function toggleSubtitles() {
    // The captions track is always there; when the video has none it is empty and skipped.
    const tracks = video ? [...video.textTracks].filter((t) => t.kind !== 'captions' || link?.captions?.found) : [];
    if (!tracks.length) return show('NO SUBTITLES');
    const on = tracks.find((t) => t.mode === 'showing');
    for (const t of tracks) t.mode = 'disabled';
    if (on) return show('SUBTITLES OFF');
    tracks[0].mode = 'showing';
    show(`SUBTITLES ${(tracks[0].label || 'ON').toUpperCase()}`);
  }

  // Full screen is the picture alone, edge to edge, like a video site: no bar, no app around
  // it. The desktop app makes its window full screen (an element's full screen fills only the
  // window there); a browser makes the player full screen; where neither is allowed (the
  // Android app) the player still drops its bar over the whole app. The bar comes back for a
  // moment on a move or a tap.
  const CHROME_MS = 2500;
  let chrome = $state(true);
  // A tap on a photo puts everything else away (the bar, the arrows, the properties) so the
  // picture has the whole screen; another tap brings it back. Swipes still move and close.
  let bare = $state(false);
  const shown = $derived(chrome && !bare);
  function tapPicture(e) {
    if (mode !== 'photo' || e.target?.closest?.('button, a, [data-no-swipe]')) return;
    bare = !bare;
  }
  let chromeTimer = 0;
  let windowWasFull = false;

  function poke() {
    chrome = true;
    clearTimeout(chromeTimer);
    if (isFull) chromeTimer = setTimeout(() => (chrome = false), CHROME_MS);
  }

  async function enterFull() {
    isFull = true;
    poke();
    if (isDesktopApp()) {
      await fullScreen.refresh();
      windowWasFull = fullScreen.on;
      if (!fullScreen.on) await fullScreen.toggle();
    } else {
      await root?.requestFullscreen?.({ navigationUI: 'hide' }).catch(() => {});
    }
  }

  async function leaveFull() {
    isFull = false;
    clearTimeout(chromeTimer);
    chrome = true;
    if (isDesktopApp()) {
      if (!windowWasFull && fullScreen.on) await fullScreen.toggle();
    } else if (document.fullscreenElement) {
      await document.exitFullscreen().catch(() => {});
    }
  }

  function toggleFullscreen() {
    if (isFull) leaveFull();
    else enterFull();
  }

  function close() {
    if (isFull) leaveFull();
    onclose();
  }

  // However the player goes (Close, a swipe, Back), the window does not stay full screen.
  $effect(() => () => {
    if (isFull) leaveFull();
  });

  $effect(() => {
    // The browser's own way out (its Esc) leaves our full screen too.
    const onChange = () => {
      if (!document.fullscreenElement && isFull && !isDesktopApp()) {
        isFull = false;
        chrome = true;
      }
    };
    document.addEventListener('fullscreenchange', onChange);
    return () => {
      document.removeEventListener('fullscreenchange', onChange);
      clearTimeout(chromeTimer);
    };
  });

  function onKey(e) {
    if (e.defaultPrevented || !item || e.ctrlKey || e.metaKey || e.altKey) return;
    const k = e.key;
    if (mode === 'audio') return; // a song is the music player's
    const prev = k === PAD.PREV || k === 'MediaTrackPrevious' || (e.shiftKey && k === 'P') || (mode === 'photo' && k === 'ArrowLeft');
    const next = k === PAD.NEXT || k === 'MediaTrackNext' || (e.shiftKey && k === 'N') || (mode === 'photo' && k === 'ArrowRight');
    if (k === 'Escape') {
      if (bare) bare = false;
      else if (isFull) leaveFull();
      else onclose();
    } else if (prev) step(-1);
    else if (next) step(1);
    else if (mode === 'video' && video) {
      const onButton = e.target?.closest?.('button');
      if (((k === 'Enter' || k === ' ') && !onButton) || k === 'k' || k === 'MediaPlayPause') togglePlay(video);
      else if (k === 'ArrowLeft' || k === 'j') seek(-SEEK_S);
      else if (k === 'ArrowRight' || k === 'l') seek(SEEK_S);
      else if (k === 'ArrowUp') changeVolume(VOLUME_STEP);
      else if (k === 'ArrowDown') changeVolume(-VOLUME_STEP);
      else if (k === 'm') {
        video.muted = !video.muted;
        show(video.muted ? 'MUTED' : `VOLUME ${Math.round(video.volume * 100)}%`);
      } else if (k === 'c' || k === PAD.X) toggleSubtitles();
      else if (k === 'f' || k === PAD.Y) toggleFullscreen();
      else return;
    } else return;
    e.preventDefault();
  }

  // The controller's buttons for what is showing, along the bottom.
  $effect(() => {
    const many = queue.length > 1;
    if (mode === 'video') {
      return setHints('player', [
        { btn: 'A', label: 'Play / pause' },
        { btn: 'DPAD', label: 'Seek · volume' },
        ...(many ? [{ btn: 'LB/RB', label: 'Previous / next' }] : []),
        { btn: 'X', label: 'Subtitles' },
        { btn: 'Y', label: 'Full screen' },
        { btn: 'B', label: 'Close' },
      ], 3);
    }
    if (mode === 'photo') {
      return setHints('player', [...(many ? [{ btn: 'DPAD', label: 'Photos' }] : []), { btn: 'B', label: 'Close' }], 3);
    }
  });

  // The film or photo arrives after the player opens: focus moves onto it then (off the
  // top bar, where A would press Close).
  $effect(() => {
    if (loading || !root || mode === 'audio') return;
    const frame = requestAnimationFrame(() => root?.querySelector('[data-autofocus]:not(:disabled)')?.focus({ preventScroll: true }));
    return () => cancelAnimationFrame(frame);
  });
</script>

<!-- on the document, so the player has the keys before the app's own navigation (on the window) -->
<svelte:document onkeydown={onKey} />

{#if mode === 'video' || mode === 'photo'}
  <!-- Above the section wheel's corner button (z-70), so nothing covers Close. -->
  <div bind:this={root} tabindex="-1" class="fixed inset-0 z-[80] flex flex-col bg-black {(isFull && !chrome) || bare ? 'cursor-none' : ''}" role="dialog" aria-modal="true" aria-label={title} transition:fade={{ duration: reducedMotion() ? 0 : 180 }} onpointermove={poke} onpointerdown={poke}>
    <div class="z-20 flex shrink-0 items-center gap-3 border-b border-white/10 bg-black/80 px-4 py-2.5 pt-[max(0.625rem,env(safe-area-inset-top))] transition-[opacity,transform] duration-300 ease-out {isFull || mode === 'photo' ? 'absolute inset-x-0 top-0' : ''} {shown ? '' : 'pointer-events-none -translate-y-full opacity-0'}">
      <p class="min-w-0 flex-1 truncate text-[14px] font-semibold text-white">{title}</p>
      {#if mode === 'video' && link}
        {#if inside}<span class="micro hidden shrink-0 text-text-faint sm:inline">{inside}</span>{/if}
        <button class="expo t-hover p-1.5 text-text-dim hover:text-white" onclick={() => openElsewhere(link.url, link.mime)} aria-label="Open in another app" title="Open in another app">
          <ExternalLink class="h-4 w-4" />
        </button>
      {/if}
      {#if queue.length > 1}
        <span class="micro text-text-faint">{at + 1} OF {queue.length}</span>
        <button class="expo t-hover p-1.5 text-text-dim hover:text-white disabled:opacity-30" onclick={() => step(-1)} disabled={at === 0} aria-label="Previous">
          <SkipBack class="h-4 w-4" />
        </button>
        <button class="expo t-hover p-1.5 text-text-dim hover:text-white disabled:opacity-30" onclick={() => step(1)} disabled={at >= queue.length - 1} aria-label="Next">
          <SkipForward class="h-4 w-4" />
        </button>
      {/if}
      <button class="expo t-hover p-1.5 hover:text-white {infoOpen ? 'text-chiral' : 'text-text-dim'}" onclick={() => (infoOpen = !infoOpen)} aria-label="Properties" aria-pressed={infoOpen} title="Properties">
        <Info class="h-4 w-4" />
      </button>
      <button class="expo t-hover p-1.5 text-text-dim hover:text-white" onclick={toggleFullscreen} aria-label={isFull ? 'Leave full screen' : 'Full screen'} title={isFull ? 'Leave full screen' : 'Full screen'}>
        {#if isFull}<Minimize class="h-4 w-4" />{:else}<Maximize class="h-4 w-4" />{/if}
      </button>
      <button class="micro expo t-hover flex shrink-0 items-center gap-1.5 border border-white/20 px-2.5 py-1.5 text-white hover:border-white/60" onclick={close} aria-label="Close player">
        <X class="h-4 w-4" />CLOSE
      </button>
    </div>
    <!-- The picture fills what is left and always fits it whole (object-contain): a tall phone
         video is as high as the space, a wide one as wide, never cut off. -->
    <div class="relative grid min-h-0 flex-1 place-items-center overflow-hidden {mode === 'photo' ? 'touch-pan-y' : ''}" ontouchstart={touchStart} ontouchmove={touchMove} ontouchend={touchEnd} onclick={tapPicture} role="presentation" bind:clientWidth={paneWidth}>
      {#if mode === 'photo'}
        <!-- the strip: the photo showing, and the ones either side waiting off the edges -->
        {#each slots as s (s.item.id)}
          <div class="absolute inset-0 grid place-items-center {sliding ? 'transition-transform ease-out' : ''}" style:transition-duration={sliding ? `${SLIDE_MS}ms` : null} style:transform={`translateX(calc(${s.off * 100}% + ${drag}px))`} aria-hidden={s.off !== 0}>
            {#if unshown[s.item.id]}
              {#if s.off === 0}<MediaProblem url={photoSrc[s.item.id]} name={s.item.name || s.item.title} />{/if}
            {:else if photoSrc[s.item.id]}
              {@const src = photoSrc[s.item.id]}
              <img
                {src}
                alt={s.item.title}
                decoding="async"
                onload={(e) => (sizes[s.item.id] = `${e.currentTarget.naturalWidth} × ${e.currentTarget.naturalHeight}`)}
                onerror={() => photoFailed(s.item, src)}
                class="absolute inset-0 m-auto max-h-full max-w-full select-none object-contain"
                draggable="false"
              />
            {:else if s.off === 0}
              <LoaderCircle class="h-8 w-8 animate-spin text-text-faint" />
            {/if}
          </div>
        {/each}
        {#if queue.length > 1}
          <button class="nav-arrow expo t-hover absolute left-3 top-1/2 z-10 -translate-y-1/2 border border-white/15 bg-black/60 p-3 text-white transition-opacity duration-300 hover:border-white/40 disabled:opacity-20 {shown ? '' : 'pointer-events-none !opacity-0'}" tabindex={shown ? 0 : -1} onclick={() => step(-1)} disabled={at === 0} aria-label="Previous photo">
            <ChevronLeft class="h-6 w-6" />
          </button>
          <button data-autofocus class="nav-arrow expo t-hover absolute right-3 top-1/2 z-10 -translate-y-1/2 border border-white/15 bg-black/60 p-3 text-white transition-opacity duration-300 hover:border-white/40 disabled:opacity-20 {shown ? '' : 'pointer-events-none !opacity-0'}" tabindex={shown ? 0 : -1} onclick={() => step(1)} disabled={at >= queue.length - 1} aria-label="Next photo">
            <ChevronRight class="h-6 w-6" />
          </button>
        {/if}
      {:else if loading}
        <LoaderCircle class="h-8 w-8 animate-spin text-text-faint" />
      {:else if mode === 'video' && link}
        {#key link.url}
          <!-- crossorigin lets the subtitles load from the box when the app is served elsewhere -->
          <!-- focused when the player opens, so the keys work at once -->
          <!-- captions first: the box always sends a captions track, empty ("No captions") when the video has none -->
          <video bind:this={video} tabindex="0" data-autofocus class="absolute inset-0 h-full w-full bg-black object-contain outline-none" controls autoplay playsinline crossorigin="anonymous" src={link.url} onerror={() => (broken = true)} onended={ended}>
            <track kind="captions" label={link.captions.label} srclang={langOf(link.captions.label)} src={link.captions.url} default={link.captions.found} />
            {#each link.subtitles as sub (sub.url)}
              <track kind="subtitles" label={sub.label} srclang={langOf(sub.label)} src={sub.url} />
            {/each}
          </video>
        {/key}
      {/if}
      {#if flash}
        <p class="micro pointer-events-none absolute left-1/2 top-6 -translate-x-1/2 bg-black/75 px-3 py-2 text-white" role="status">{flash}</p>
      {/if}
      {#if infoOpen && shown}
        <!-- the file's properties, over the corner of the picture -->
        <dl data-no-swipe transition:fade={{ duration: reducedMotion() ? 0 : 200 }} class="glass absolute right-3 {mode === 'photo' || isFull ? 'top-[calc(4rem+env(safe-area-inset-top))]' : 'top-3'} z-10 max-h-[70%] w-[min(22rem,calc(100%-1.5rem))] overflow-y-auto border-hairline p-4">
          {#each facts as [label, value] (label + value)}
            <dt class="micro text-text-faint">{label}</dt>
            <dd class="mb-2.5 break-words text-[13px] text-white last:mb-0">{value}</dd>
          {/each}
        </dl>
      {/if}
      {#if broken && mode === 'video' && link}
        <!-- over the dead player: why, and the way to watch it anyway -->
        <div class="absolute inset-0 grid place-items-center bg-black/90 p-6" role="alert">
          <div class="flex max-w-sm flex-col items-center gap-4 text-center">
            <p class="text-[15px] font-semibold text-white">This player cannot open this file</p>
            <p class="text-[13px] leading-relaxed text-text-dim">
              {#if inside}It holds {inside}, and this device's built-in player has no decoder for that.{:else}This device's built-in player has no decoder for what is inside it.{/if}
              A player app such as VLC plays it straight from the box, as it is. Or the box can make a kept copy that plays here; the
              original stays as it is.
            </p>
            <button data-autofocus class="expo t-hover hud-corners flex h-11 items-center gap-2 bg-chiral px-4 font-semibold text-black" onclick={() => openElsewhere(link.url, link.mime)}>
              <ExternalLink class="h-4 w-4" strokeWidth={2.25} />
              <span class="micro font-bold">OPEN IN ANOTHER APP</span>
            </button>
            {#if typeof store.adapter.convert === 'function'}
              <div class="flex flex-wrap justify-center gap-2">
                {#each [['720', 'CONVERT · 720P'], ['1080', 'CONVERT · 1080P'], ['', 'CONVERT · FULL SIZE']] as [quality, label] (quality)}
                  <button class="micro expo t-hover h-9 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={() => store.convert(item.library ? { host: item.path } : item.id, quality)}>{label}</button>
                {/each}
              </div>
            {/if}
          </div>
        </div>
      {/if}
    </div>
  </div>
{/if}
