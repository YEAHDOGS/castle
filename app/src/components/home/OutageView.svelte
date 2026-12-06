<!-- OutageView: Home when the box this device is signed in to stops answering. A clock counts
     up from the last time this device heard from it, in the outage colour, and a button opens
     what the box was doing then: its last readings and the last entries of its global log,
     kept on this device beforehand (lib/outage.js), with why it went quiet as far as can be
     told. Under it, the ways to reach a box (ConnectPanel), which keeps retrying by itself. -->
<script>
  import { slide } from 'svelte/transition';
  import { ScrollText, ChevronDown, WifiOff } from '@lucide/svelte';
  import { reducedMotion, expoOut, DUR } from '../../lib/motion.js';
  import { whyDown } from '../../lib/outage.js';
  import ConnectPanel from '../ConnectPanel.svelte';

  /** record: what this device last knew of the box (lib/outage.js lastContact). */
  let { record } = $props();

  const SECOND_MS = 1000;
  const MINUTE_MS = 60 * SECOND_MS;
  const HOUR_MS = 60 * MINUTE_MS;
  const DAY_MS = 24 * HOUR_MS;
  const TICK_MS = 1000;
  const SHOWN_ENTRIES = 12;
  // Where each kind of entry is from, as the global log groups them (castled/src/global.rs).
  const GROUP_WORDS = { box: 'BOX', castle: 'CASTLE', network: 'NETWORK', update: 'UPDATE', signin: 'SIGN-IN' };

  let now = $state(Date.now());
  let online = $state(typeof navigator === 'undefined' ? true : navigator.onLine);
  let open = $state(false);

  $effect(() => {
    const timer = setInterval(() => (now = Date.now()), TICK_MS);
    const net = () => (online = navigator.onLine);
    addEventListener('online', net);
    addEventListener('offline', net);
    return () => {
      clearInterval(timer);
      removeEventListener('online', net);
      removeEventListener('offline', net);
    };
  });

  const two = (n) => String(n).padStart(2, '0');
  const off = $derived(Math.max(0, now - record.at));
  const clock = $derived({
    days: Math.floor(off / DAY_MS),
    hours: two(Math.floor((off % DAY_MS) / HOUR_MS)),
    minutes: two(Math.floor((off % HOUR_MS) / MINUTE_MS)),
    seconds: two(Math.floor((off % MINUTE_MS) / SECOND_MS)),
  });
  // In words for a screen reader, once a minute rather than every second.
  const spoken = $derived.by(() => {
    const { days } = clock;
    return `${record.name} ${record.unknown ? 'has not answered' : 'has been off'} for ${days ? `${days} days, ` : ''}${Number(clock.hours)} hours and ${Number(clock.minutes)} minutes`;
  });
  const when = (ms) => new Date(ms).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'medium' });
  const ranFor = $derived.by(() => {
    if (!record.upSince) return '';
    const ms = record.at - record.upSince;
    const days = Math.floor(ms / DAY_MS);
    const hours = Math.floor((ms % DAY_MS) / HOUR_MS);
    return days ? `${days} days ${hours} h` : `${hours} h ${Math.floor((ms % HOUR_MS) / MINUTE_MS)} min`;
  });
  const why = $derived(whyDown(record, online));
  const entries = $derived((record.entries || []).slice(0, SHOWN_ENTRIES));
  const reveal = () => (reducedMotion() ? { duration: 0 } : { duration: DUR.UI, easing: expoOut });
</script>

<section class="outage hud-corners glass mb-3 px-5 py-4" aria-labelledby="outage-title">
  <div class="flex flex-wrap items-end justify-between gap-x-6 gap-y-2">
    <div class="min-w-0">
      <p id="outage-title" class="micro flex items-center gap-2 text-down"><span class="beacon"></span> {record.name.toUpperCase()} {record.unknown ? 'HAS NOT ANSWERED FOR' : 'HAS BEEN OFF FOR'}</p>
      <p class="clock mt-1" aria-hidden="true">
        {#if clock.days}<span class="days">{clock.days}<span class="unit">D</span></span>{/if}
        <span>{clock.hours}</span><span class="colon">:</span><span>{clock.minutes}</span><span class="colon">:</span><span>{clock.seconds}</span>
      </p>
      <p class="sr-only" role="timer">{spoken}</p>
    </div>
    <p class="micro pb-1 text-right text-text-faint">{record.unknown ? 'FIRST TRIED' : 'LAST HEARD'} {when(record.at).toUpperCase()}</p>
  </div>

  <p class="mt-3 flex items-start gap-2 text-[13px] {why.said ? 'text-white' : 'text-text-dim'}">
    {#if !online}<WifiOff class="mt-0.5 h-4 w-4 shrink-0 text-down" />{/if}
    <span>{why.text}</span>
  </p>

  <button class="expo t-ui mt-3 flex items-center gap-2 border border-down/50 px-3 py-2 text-[13px] font-bold text-white hover:border-down hover:bg-down/10 active:scale-[0.97]" aria-expanded={open} onclick={() => (open = !open)}>
    <ScrollText class="h-4 w-4 text-down" />
    {open ? 'Hide' : 'Show'} what it was doing
    <ChevronDown class="chev h-4 w-4 text-text-faint {open ? 'turned' : ''}" />
  </button>

  {#if open}
    <div class="mt-3 border-t border-hairline pt-3" transition:slide={reveal()}>
      <p class="micro text-text-faint">LAST READING</p>
      <p class="mt-1 text-[13px] text-text-dim">
        {record.host || record.name}{#if ranFor}, up {ranFor}{/if}{#if record.cpu || record.memory}. CPU {Math.round(record.cpu)}%, memory {Math.round(record.memory)}%{/if}.
      </p>
      <p class="micro mt-3 text-text-faint">ITS LAST ENTRIES</p>
      {#if entries.length}
        <ol class="log mt-1 max-h-72 overflow-y-auto">
          {#each entries as e, i (e.at + e.action + i)}
            <li class="grid gap-x-3 sm:grid-cols-[auto_1fr] border-b border-hairline-faint py-1.5 text-[12px]">
              <span class="micro whitespace-nowrap {i === 0 ? 'text-down' : 'text-text-faint'}">{when(e.at)} · {GROUP_WORDS[e.action.split('.')[0]] || e.action.toUpperCase()}</span>
              <span class="min-w-0 text-text-dim">{e.detail}</span>
            </li>
          {/each}
        </ol>
      {:else}
        <p class="mt-1 text-[13px] text-text-dim">This device has not read the box's log yet. It keeps a copy from the next time the box answers, so a later outage shows here.</p>
      {/if}
    </div>
  {/if}
</section>

<div class="mb-4"><ConnectPanel down /></div>

<style>
  /* The outage clock: the uptime clock's twin (HomeSection), in the outage colour. */
  .clock {
    display: flex;
    align-items: baseline;
    font-family: ui-monospace, 'Cascadia Mono', 'SF Mono', Menlo, Consolas, monospace;
    font-variant-numeric: tabular-nums;
    font-size: clamp(34px, 7.2vw, 68px);
    font-weight: 800;
    line-height: 1;
    letter-spacing: 0.02em;
    color: var(--color-down);
    text-shadow: 0 0 28px color-mix(in srgb, var(--color-down) 40%, transparent);
  }
  .clock .days { margin-right: 0.35em; }
  .clock .unit {
    margin-left: 0.08em;
    font-size: 0.42em;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: var(--color-text-faint);
  }
  .clock .colon {
    padding: 0 0.04em;
    opacity: 0.6;
    animation: colon-beat 1s steps(2, jump-none) infinite;
  }
  @keyframes colon-beat { 50% { opacity: 0.2; } }
  .outage {
    --corner: var(--color-down);
    border-color: color-mix(in srgb, var(--color-down) 35%, transparent);
    background-image: linear-gradient(90deg, color-mix(in srgb, var(--color-down) 9%, transparent), transparent 60%);
  }
  .beacon {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--color-down);
    box-shadow: 0 0 10px var(--color-down);
    animation: beacon 1.6s var(--ease-expo) infinite;
  }
  @keyframes beacon { 50% { opacity: 0.25; transform: scale(0.7); } }
  :global(.chev) { transition: transform 250ms var(--ease-expo); }
  :global(.chev.turned) { transform: rotate(180deg); }
  :global([data-motion='reduced']) .clock .colon,
  :global([data-motion='reduced']) .beacon { animation: none; }
  @media (prefers-reduced-motion: reduce) {
    .clock .colon, .beacon { animation: none; }
  }
</style>
