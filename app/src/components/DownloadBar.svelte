<!-- DownloadBar: every download from the box while it goes, on every screen. The browser
     saves a download by itself; the box says how much it has sent (lib/download-watch.svelte.js),
     so each shows its name, a bar, how much of the full size, the speed and the time left.
     A saved one goes away by itself after a few seconds; a stopped or failed one stays until
     it is closed. Sits above the music player when one is playing. -->
<script>
  import { Download, Check, X, CircleSlash, TriangleAlert } from '@lucide/svelte';
  import { fly } from 'svelte/transition';
  import { flip } from 'svelte/animate';
  import { downloadWatch } from '../lib/download-watch.svelte.js';
  import { percentOf, progressLine } from '../lib/download-progress.js';
  import { reducedMotion } from '../lib/motion.js';

  const ms = (n) => (reducedMotion() ? 0 : n);
  const ICON = { done: Check, failed: TriangleAlert, stopped: CircleSlash, gone: CircleSlash };
  // A phone shows the first few, and how many more there are.
  const PHONE_SHOWS = 3;
  const TONE = { done: 'text-live', failed: 'text-down', stopped: 'text-text-dim', gone: 'text-text-faint' };
</script>

{#if downloadWatch.list.length}
  <div
    class="pointer-events-none fixed inset-x-2 bottom-[calc(var(--strip)+var(--music,0px)+0.5rem+env(safe-area-inset-bottom))] z-[56] flex flex-col gap-2 md:inset-x-auto md:right-4 md:bottom-[calc(var(--strip)+var(--music,0px)+1rem)] md:w-[24rem]"
    role="region"
    aria-label="Downloads"
    aria-live="polite"
  >
    {#each downloadWatch.list as d, i (d.ticket)}
      {@const pct = percentOf(d)}
      {@const Icon = ICON[d.state] || Download}
      <div class="pointer-events-auto border border-hairline bg-panel-solid px-3 py-2.5 {i >= PHONE_SHOWS ? 'max-md:hidden' : ''} shadow-[0_10px_40px_rgba(0,0,0,0.55)]" transition:fly={{ y: 24, duration: ms(200) }} animate:flip={{ duration: ms(200) }}>
        <div class="flex items-center gap-2.5">
          <Icon class="h-4 w-4 shrink-0 {TONE[d.state] || 'text-chiral'} {d.state === 'sending' ? 'animate-pulse' : ''}" />
          <p class="min-w-0 flex-1 truncate text-[13px] font-semibold text-white" title={d.name}>{d.name}</p>
          {#if d.state === 'sending' && pct !== null}
            <span class="font-mono text-[11.5px] tabular-nums text-chiral">{pct}%</span>
          {/if}
          <button class="t-hover -mr-1 grid h-7 w-7 shrink-0 place-items-center text-text-dim hover:text-white" onclick={() => downloadWatch.close(d.ticket)} aria-label={`Hide ${d.name}`} title={d.state === 'sending' ? 'Hide (the download goes on in the browser)' : 'Close'}>
            <X class="h-3.5 w-3.5" />
          </button>
        </div>
        <div class="relative mt-2 h-1 overflow-hidden bg-white/[0.08]" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={pct ?? undefined} aria-label={`${d.name} progress`}>
          {#if pct === null && (d.state === 'sending' || d.state === 'waiting')}
            <div class="dl-sweep absolute inset-y-0 w-1/3 bg-chiral/80"></div>
          {:else}
            <div class="h-full transition-[width] duration-700 ease-out {d.state === 'done' ? 'bg-live' : d.state === 'failed' ? 'bg-down' : d.state === 'sending' ? 'bg-chiral' : 'bg-white/30'}" style:width={`${pct ?? 0}%`}></div>
          {/if}
        </div>
        <p class="mt-1.5 truncate font-mono text-[11px] tabular-nums text-text-dim">{progressLine(d)}</p>
      </div>
    {/each}
    {#if downloadWatch.list.length > PHONE_SHOWS}
      <p class="pointer-events-auto self-end border border-hairline bg-panel-solid px-2.5 py-1 font-mono text-[11px] text-text-dim md:hidden">+{downloadWatch.list.length - PHONE_SHOWS} more</p>
    {/if}
  </div>
{/if}

<style>
  .dl-sweep {
    animation: dl-sweep 1.2s ease-in-out infinite;
  }
  @keyframes dl-sweep {
    from {
      left: -33%;
    }
    to {
      left: 100%;
    }
  }
  @media (prefers-reduced-motion: reduce) {
    .dl-sweep {
      animation: none;
      left: 0;
      width: 100%;
      opacity: 0.4;
    }
  }
</style>
