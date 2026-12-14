<!-- LiveUpdatesView: Settings > Live updates. Every timer in Castle that asks the box something
     again and again (lib/poll.svelte.js): what it asks, when it runs, how often, a switch for each
     and one for all of them. Kept on this device. What the box can say by itself comes on its push
     stream instead and is not listed: those need no asking. -->
<script>
  import { onMount } from 'svelte';
  import { Radio, Pause, Play, Cloud } from '@lucide/svelte';
  import { polls, pace, throughCloud } from '../../lib/poll.svelte.js';

  const RATES = [
    { ms: 0, label: 'Its own' },
    { ms: 5000, label: '5 s' },
    { ms: 15_000, label: '15 s' },
    { ms: 60_000, label: '1 min' },
    { ms: 5 * 60_000, label: '5 min' },
    { ms: 15 * 60_000, label: '15 min' },
    { ms: 60 * 60_000, label: '1 hour' },
  ];

  let now = $state(Date.now());
  onMount(() => {
    // A clock on this device for "last asked"; it asks the box nothing.
    const timer = setInterval(() => (now = Date.now()), 1000);
    return () => clearInterval(timer);
  });

  const cloud = $derived(throughCloud());
  const rows = $derived(polls.list.sort((a, b) => b.running - a.running || a.label.localeCompare(b.label)));

  function words(ms) {
    if (ms < 1000) return `${ms} ms`;
    if (ms < 60_000) return `${Math.round(ms / 1000)} s`;
    if (ms < 3_600_000) return `${Math.round(ms / 60_000)} min`;
    return `${Math.round(ms / 3_600_000)} h`;
  }

  const ago = (at) => (at ? `${words(Math.max(0, now - at))} ago` : 'not this session');
</script>

<section class="glass mb-4 p-5">
  <div class="flex flex-wrap items-center gap-3">
    <Radio class="h-5 w-5 shrink-0 {polls.off ? 'text-text-faint' : 'text-live'}" />
    <div class="min-w-[14rem] flex-1">
      <h2 class="text-[15px] font-bold text-white">{polls.off ? 'Every live update is off' : 'Live updates are on'}</h2>
      <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
        These are the screens that ask the box again and again. Nothing is asked while this window is hidden, and everything slows
        down after 5 minutes with nobody using it. Alerts, join requests and runs waiting for you still arrive: the box sends those
        by itself.
      </p>
    </div>
    <button
      class="expo t-hover micro flex h-9 shrink-0 items-center gap-2 border px-3 {polls.off ? 'border-live/60 text-live' : 'border-hairline text-text-dim hover:text-white'}"
      onclick={() => polls.setAll(polls.off)}
    >
      {#if polls.off}<Play class="h-3.5 w-3.5" />TURN ALL ON{:else}<Pause class="h-3.5 w-3.5" />TURN ALL OFF{/if}
    </button>
  </div>
  {#if cloud}
    <p class="micro mt-4 flex items-start gap-2 border border-hairline px-3 py-2 leading-relaxed text-text-dim">
      <Cloud class="mt-0.5 h-3.5 w-3.5 shrink-0 text-bridge" />
      THIS DEVICE REACHES THE BOX THROUGH CASTLE.DOGS.RED: EVERY UPDATE IS AT LEAST 5 TIMES SLOWER, NEVER UNDER 15 S, SO ONE OPEN
      WINDOW CANNOT USE UP THE DAY'S FREE CLOUDFLARE REQUESTS.
    </p>
  {/if}
</section>

<ul class="glass mb-4">
  {#each rows as row (row.name)}
    {@const on = polls.isOn(row.name)}
    {@const own = polls.items[row.name]?.ms || 0}
    <li class="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-hairline-faint px-4 py-3 last:border-0">
      <span class="h-2 w-2 shrink-0 rounded-full {row.running && on ? 'bg-live' : 'bg-hairline'}" title={row.running ? 'Running now' : 'Not running'}></span>
      <div class="min-w-[14rem] flex-1">
        <p class="text-[14px] {on ? 'text-white' : 'text-text-faint line-through'}">{row.label}</p>
        <p class="micro mt-0.5 text-text-faint">
          {row.running ? 'RUNNING NOW' : (row.when || 'while its screen is open').toUpperCase()}
          · ASKS EVERY {words(pace(own || row.ms)).toUpperCase()}
          · LAST {ago(row.last).toUpperCase()}
        </p>
      </div>
      <label class="micro flex items-center gap-2 text-text-dim">
        EVERY
        <select
          class="h-8 border border-hairline bg-black px-2 font-mono text-[12px] text-white"
          value={own}
          onchange={(e) => polls.setMs(row.name, Number(e.currentTarget.value))}
          disabled={!on}
        >
          {#each RATES as rate (rate.ms)}
            <option value={rate.ms}>{rate.ms ? rate.label : `${rate.label} (${words(row.ms)})`}</option>
          {/each}
        </select>
      </label>
      <button
        class="expo t-hover micro h-8 w-16 shrink-0 border {on ? 'border-live/60 text-live' : 'border-hairline text-text-faint'}"
        onclick={() => polls.setOne(row.name, !!polls.items[row.name]?.off)}
        disabled={polls.off}
        aria-pressed={on}
      >
        {on ? 'ON' : 'OFF'}
      </button>
    </li>
  {/each}
</ul>
