<!-- MonitorPage: the whole app when it is opened with ?widget=1 (main.js mounts this instead
     of the shell). A small dark square for a window that stays on top: is the box there, its
     processor and memory, each disk with a live activity bar and the program writing to the
     busy one, network in and out, anything that failed, and buttons into Box > Screen and
     Terminal. It reads the box session the app keeps; it has no sign-in of its own.
     Built for about 320 px square, usable from 240 to 480: sizes follow the window width.
     The background drags the window; in the desktop app the corners resize it. -->
<script>
  import { onMount } from 'svelte';
  import { Monitor, TerminalSquare, X, TriangleAlert, ArrowDown, ArrowUp, LogIn } from '@lucide/svelte';
  import { HttpAdapter, readBox, secretOf } from '../../lib/box.js';
  import { isDemoRoute } from '../../lib/demo.js';
  import { SHOWCASE } from '../../lib/showcase.js';
  import { openInCastle, closeMonitor, fmtRate, activityLevel, diskLabel, busiestDisk, pct, isDesktopComputer } from '../../lib/monitor.js';
  import { fmtSize } from '../../lib/format.js';

  const ACTIVITY_MS = 2000;
  const WRITERS_MS = 10000;
  const HISTORY = 60; // readings kept for the strip of writes: two minutes
  const UNREACHABLE = "Can't reach the box";
  const CORNERS = [
    { dir: 'NorthWest', cls: 'left-0 top-0 cursor-nwse-resize' },
    { dir: 'NorthEast', cls: 'right-0 top-0 cursor-nesw-resize' },
    { dir: 'SouthWest', cls: 'bottom-0 left-0 cursor-nesw-resize' },
    { dir: 'SouthEast', cls: 'bottom-0 right-0 cursor-nwse-resize' },
  ];

  const demo = isDemoRoute() || SHOWCASE;
  const desktop = isDesktopComputer();

  let source = $state(null); // HttpAdapter or the demo box
  let held = ''; // the session the adapter was made with
  let status = $state('starting'); // starting | ok | unreachable | signedout | refused
  let message = $state('');
  let act = $state(null);
  let writers = $state(null);
  let win = null; // this window, for dragging and resizing (desktop app only)
  let history = $state([]); // how busy the disks were writing, one bar per reading, 0 to 100

  const busy = $derived(busiestDisk(act?.disks));
  const topWriter = $derived(writers?.available ? writers.writers?.[0] : null);
  const name = $derived(act?.host || (source?.url ? new URL(source.url).hostname : 'Castle'));
  const live = $derived(status === 'ok');
  const memoryShare = $derived(act?.memoryTotal ? (act.memoryUsed / act.memoryTotal) * 100 : 0);

  /** The box this device is signed in to, again: a new session (signed in again in the app) makes a new adapter. */
  function pickSource() {
    if (demo) return !!source; // the demo box arrives a moment after the page
    const box = readBox();
    const secret = secretOf(box);
    if (!box) {
      source = null;
      held = '';
      return false;
    }
    if (secret !== held || !source) {
      source = new HttpAdapter(box);
      held = secret;
    }
    return true;
  }

  function failed(err) {
    if (source && !source.isDemo && !source.token) {
      status = 'signedout';
    } else if (err?.message === UNREACHABLE) {
      status = 'unreachable';
    } else {
      status = 'refused';
      message = err?.message || 'The box would not say.';
    }
  }

  async function readActivity() {
    if (!pickSource()) {
      if (!demo) status = 'signedout';
      return;
    }
    if (status === 'signedout' && source && !source.isDemo && !source.token) return; // still the ended session
    try {
      const next = await source.hostActivity();
      if (next?.at !== act?.at) {
        const written = (next.disks || []).reduce((sum, d) => sum + (d.writtenBytesPerSec || 0), 0);
        history = [...history, activityLevel({ writtenBytesPerSec: written })].slice(-HISTORY);
      }
      act = next;
      status = 'ok';
    } catch (err) {
      failed(err);
    }
  }

  async function readWriters() {
    if (status !== 'ok' || !source) return;
    try {
      writers = await source.hostActivityWriters();
    } catch {
      /* the next activity reading says what is wrong */
    }
  }

  /** Runs `step` now and then every `ms`, one at a time, resting while the window is hidden. */
  function every(ms, step) {
    let timer = null;
    let stopped = false;
    const run = async () => {
      if (stopped) return;
      if (!document.hidden) await step();
      if (!stopped) timer = setTimeout(run, ms);
    };
    run();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  }

  onMount(() => {
    document.title = 'Castle monitor';
    // Loaded now, so a drag starts while the mouse button is still down.
    if (desktop) import('@tauri-apps/api/window').then(({ getCurrentWindow }) => (win = getCurrentWindow())).catch(() => {});
    if (demo) {
      import('../../lib/demo-shell.js').then(({ DemoBox }) => {
        source = new DemoBox();
        readActivity().then(readWriters);
      });
    }
    // Signing in or out in the app (another window of the same app) shows here at once.
    const onStorage = () => readActivity();
    window.addEventListener('storage', onStorage);
    const stopActivity = every(ACTIVITY_MS, readActivity);
    const stopWriters = every(WRITERS_MS, async () => {
      if (!writers && status !== 'ok') await new Promise((r) => setTimeout(r, ACTIVITY_MS));
      await readWriters();
    });
    return () => {
      window.removeEventListener('storage', onStorage);
      stopActivity();
      stopWriters();
    };
  });

  // The background drags the window; buttons and the corners do their own thing.
  // (Tauri drags by itself from an element marked data-tauri-drag-region; this covers the text inside.)
  function drag(e) {
    if (!win || e.button !== 0) return;
    if (e.target.closest('button, a, [data-corner]') || e.target.hasAttribute('data-tauri-drag-region')) return;
    win.startDragging().catch(() => {});
  }

  function resize(e, dir) {
    if (!win || e.button !== 0) return;
    e.preventDefault();
    win.startResizeDragging(dir).catch(() => {});
  }

  function diskLine(d) {
    const label = diskLabel(d);
    const total = (d.readBytesPerSec || 0) + (d.writtenBytesPerSec || 0);
    if (d === busy && topWriter?.writeBytesPerSec > 0) return `${label} · ${topWriter.name} · ${fmtRate(topWriter.writeBytesPerSec)}`;
    if (total > 0) return `${label} · ${fmtRate(total)}`;
    return `${label} · idle`;
  }

  function diskTitle(d) {
    const parts = [`${d.name}${d.model ? ` (${d.model})` : ''}${d.size ? `, ${fmtSize(d.size)}` : ''}`, `Reading ${fmtRate(d.readBytesPerSec)}, writing ${fmtRate(d.writtenBytesPerSec)}`];
    if (d === busy && topWriter) parts.push(`Busiest writer: ${topWriter.command || topWriter.name} (${topWriter.account || 'unknown account'})`);
    return parts.join('\n');
  }
</script>

{#snippet bar(label, share, value)}
  <div class="row">
    <span class="micro label text-text-faint">{label}</span>
    <span class="track"><span class="fill bg-bridge" style="width: {Math.max(0, Math.min(100, share))}%"></span></span>
    <span class="value tabular-nums text-white">{value}</span>
  </div>
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div class="monitor relative flex h-dvh select-none flex-col overflow-hidden border border-hairline bg-void text-white" data-tauri-drag-region onpointerdown={drag}>
  <header class="flex shrink-0 items-center gap-2" data-tauri-drag-region>
    <span class="dot {live ? 'bg-live' : status === 'starting' ? 'bg-text-faint' : 'bg-chiral'}" title={live ? 'Reachable' : 'Not reachable'}></span>
    <span class="min-w-0 flex-1 truncate font-bold" data-tauri-drag-region>{name}</span>
    {#if demo}<span class="micro text-text-faint">SAMPLE</span>{/if}
    <button class="icon-btn text-text-dim hover:text-white" aria-label="Close the monitor" onclick={closeMonitor}><X class="h-[1.1em] w-[1.1em]" /></button>
  </header>

  {#if status === 'signedout'}
    <div class="flex flex-1 flex-col items-center justify-center gap-3 text-center" data-tauri-drag-region>
      <p class="text-text-dim" data-tauri-drag-region>This device is signed out of the box.</p>
      <button class="btn border-chiral text-white" onclick={() => openInCastle(null)}><LogIn class="h-[1em] w-[1em]" /> Open Castle</button>
    </div>
  {:else if status === 'refused'}
    <div class="flex flex-1 flex-col items-center justify-center gap-3 text-center" data-tauri-drag-region>
      <p class="text-text-dim" data-tauri-drag-region>{message}</p>
      <button class="btn border-hairline text-white" onclick={() => openInCastle(null)}>Open Castle</button>
    </div>
  {:else}
    <div class="body flex min-h-0 flex-1 flex-col {status === 'unreachable' ? 'opacity-50' : ''}" data-tauri-drag-region>
      {#if status === 'unreachable'}
        <p class="shrink-0 text-chiral" data-tauri-drag-region>Can't reach the box. Trying again…</p>
      {/if}
      {@render bar('CPU', act?.cpuPercent || 0, act ? pct(act.cpuPercent) : '…')}
      {@render bar('MEM', memoryShare, act ? `${fmtSize(act.memoryUsed)} / ${fmtSize(act.memoryTotal)}` : '…')}

      <div class="disks min-h-0 flex-1 overflow-y-auto" data-tauri-drag-region>
        {#each act?.disks || [] as d (d.name)}
          <div class="disk" title={diskTitle(d)}>
            <div class="flex items-center gap-[0.5em]">
              <span class="light {d.writtenBytesPerSec > 0 ? 'bg-chiral' : d.readBytesPerSec > 0 ? 'bg-bridge' : 'bg-white/10'}"></span>
              <span class="min-w-0 flex-1 truncate {d === busy ? 'text-white' : 'text-text-dim'}">{diskLine(d)}</span>
            </div>
            <span class="track mt-[0.25em] block"><span class="fill {d.writtenBytesPerSec > 0 ? 'bg-chiral' : 'bg-bridge'}" style="width: {activityLevel(d)}%"></span></span>
          </div>
        {:else}
          {#if act}<p class="text-text-faint">No disks to show on this box.</p>{/if}
        {/each}
        {#if act?.disks?.length}
          <div class="writes mt-auto shrink-0" data-tauri-drag-region title="How much the disks wrote over the last two minutes, one bar per reading">
            <p class="micro history-label text-text-faint" data-tauri-drag-region>WRITES · 2 MIN</p>
            <div class="history mt-[0.3em] flex items-end gap-px" data-tauri-drag-region>
              {#each Array.from({ length: HISTORY - history.length }, () => 0).concat(history) as level, i (i)}
                <span class="flex-1 {level > 0 ? 'bg-chiral/80' : 'bg-white/[0.06]'}" style="height: {Math.max(6, level)}%"></span>
              {/each}
            </div>
          </div>
        {/if}
      </div>

      {#if act}
        <div class="flex shrink-0 items-center gap-[0.8em] tabular-nums text-text-dim" data-tauri-drag-region>
          <span class="micro text-text-faint">NET</span>
          <span class="flex items-center gap-[0.2em]"><ArrowDown class="h-[1em] w-[1em] text-bridge" />{fmtRate(act.netInPerSec)}</span>
          <span class="flex items-center gap-[0.2em]"><ArrowUp class="h-[1em] w-[1em] text-chiral" />{fmtRate(act.netOutPerSec)}</span>
        </div>
        {#if act.failedUnits?.length}
          <p class="flex shrink-0 items-center gap-[0.4em] truncate text-chiral" title={act.failedUnits.join('\n')}>
            <TriangleAlert class="h-[1em] w-[1em] shrink-0" />
            <span class="truncate">{act.failedUnits.length === 1 ? `${act.failedUnits[0]} failed` : `${act.failedUnits.length} services failed`}</span>
          </p>
        {/if}
      {/if}
    </div>

    <div class="flex shrink-0 gap-[0.5em]">
      <button class="btn flex-1 border-hairline text-white hover:border-chiral/60" onclick={() => openInCastle('screen')}><Monitor class="h-[1em] w-[1em] text-chiral" /> Screen</button>
      <button class="btn flex-1 border-hairline text-white hover:border-chiral/60" onclick={() => openInCastle('terminal')}><TerminalSquare class="h-[1em] w-[1em] text-chiral" /> Terminal</button>
    </div>
  {/if}

  {#if desktop}
    {#each CORNERS as c (c.dir)}
      <!-- svelte-ignore a11y_no_static_element_interactions -->
      <span class="absolute h-3 w-3 {c.cls}" data-corner onpointerdown={(e) => resize(e, c.dir)}></span>
    {/each}
  {/if}
</div>

<style>
  /* Everything is measured in em, and the em follows the window: 240 px wide reads at 11 px, 480 at 15. */
  .monitor {
    font-size: clamp(11px, 3.6vw, 15px);
    padding: 0.8em;
    gap: 0.6em;
  }
  .body {
    gap: 0.55em;
    /* Shorter than everything in it: it scrolls, so nothing is drawn over the buttons. */
    overflow-y: auto;
    scrollbar-width: none;
  }
  .disks {
    display: flex;
    flex-direction: column;
    gap: 0.55em;
    /* At least one disk row stays in sight however short the window is (it scrolls for the rest). */
    min-height: 2.4em;
  }
  .disk {
    flex-shrink: 0;
  }
  /* A short window gives the disks the room the two-minute strip would take. */
  @media (max-height: 300px) {
    .writes {
      display: none;
    }
  }
  .history {
    height: 2.2em;
  }
  .history-label {
    font-size: 0.7em;
  }
  .dot {
    width: 0.6em;
    height: 0.6em;
    border-radius: 9999px;
    flex-shrink: 0;
  }
  .light {
    width: 0.5em;
    height: 0.5em;
    flex-shrink: 0;
    transition: background-color 150ms var(--ease-expo);
  }
  .row {
    display: grid;
    grid-template-columns: 2.6em 1fr auto;
    align-items: center;
    gap: 0.6em;
  }
  .row .micro.label {
    font-size: 0.75em;
  }
  .value {
    font-size: 0.95em;
  }
  .track {
    height: 0.35em;
    background: rgba(255, 255, 255, 0.07);
    overflow: hidden;
  }
  .fill {
    display: block;
    height: 100%;
    transition: width 600ms var(--ease-expo);
  }
  .btn {
    display: flex;
    align-items: center;
    justify-content: center;
    gap: 0.4em;
    height: 2.4em;
    padding: 0 0.8em;
    border-width: 1px;
    font-weight: 700;
    transition: border-color 150ms;
  }
  .icon-btn {
    display: grid;
    place-items: center;
    width: 1.8em;
    height: 1.8em;
  }
</style>
