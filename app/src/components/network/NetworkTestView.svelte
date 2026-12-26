<!-- NetworkTestView: one press measures every leg between this device and the box at home
     (lib/network-test.js): this device to the internet, this device to the box, the box to the
     internet. The box keeps every test from every device (castled/src/netlog.rs), with when,
     where and on what network, so a ship, a hotel and home are one log. A test the box cannot
     take yet waits on this device and goes with the next one. -->
<script>
  import { untrack } from 'svelte';
  import { Play, Copy, MapPin, CloudOff } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { deviceName } from '../../lib/box.js';
  import { fmtSize } from '../../lib/format.js';
  import { measure, keep, mbps, millis, placeOf, pathOf, STEP_WORDS } from '../../lib/network-test.js';

  let { source, route = '' } = $props();

  const LEGS = [
    { key: 'internet', label: 'THIS DEVICE → INTERNET', down: (t) => t.internet?.downBps, up: (t) => t.internet?.upBps, trip: (t) => t.internet?.pingMs },
    { key: 'link', label: 'THIS DEVICE → BOX', down: (t) => t.link?.downBps, up: (t) => t.link?.upBps, trip: (t) => t.link?.pingMs },
    { key: 'box', label: 'BOX → INTERNET', down: (t) => megabits(t.box?.downMbps), up: (t) => megabits(t.box?.upMbps), trip: (t) => t.box?.latencyMs },
  ];
  const BYTES_PER_MEGABIT = 125_000;
  const NOTE_INPUT = 'micro h-12 w-full min-w-0 shrink-0 border border-hairline bg-white/[0.03] px-3 normal-case text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none sm:w-auto sm:flex-1 sm:shrink';

  let step = $state(''); // the leg being measured now
  let note = $state('');
  let entries = $state([]); // what the box keeps, newest first: { savedAt, person, path, test }
  let fresh = $state(null); // the test just taken, shown until the box's own copy is read
  let waiting = $state(0); // tests on this device the box has not taken yet
  let problem = $state('');

  const shown = $derived(fresh || entries[0]?.test || null);
  const shownPath = $derived(fresh ? route : pathOf(entries[0]));

  /** The box's speed test answers megabits per second; the cards take bytes per second. */
  function megabits(value) {
    return Number.isFinite(value) ? value * BYTES_PER_MEGABIT : undefined;
  }

  async function load(from) {
    if (!from?.networkTests) return;
    try {
      if (!from.isDemo) waiting = (await keep(from)).waiting;
      entries = (await from.networkTests()).tests || [];
      fresh = null;
      problem = '';
    } catch (err) {
      // A box from before it kept tests answers "not found": the page still measures.
      problem = err?.status === 404 ? 'This box does not keep network tests yet. Tests wait on this device until it is updated.' : err?.message || 'The log could not be read';
    }
  }

  async function run() {
    step = 'where';
    try {
      if (source.isDemo) {
        await source.networkTest((next) => (step = next), note);
      } else {
        fresh = await measure(source, { note, route, app: deviceName(), onStep: (next) => (step = next) });
        step = 'save';
        waiting = (await keep(source, fresh)).waiting;
      }
      await load(source);
    } catch (err) {
      store.toast(err?.message || 'The test did not finish');
    }
    step = '';
  }

  async function copyLog() {
    try {
      await navigator.clipboard.writeText(JSON.stringify(entries, null, 1));
      store.toast(`Copied ${entries.length} tests`);
    } catch {
      store.toast('This device would not copy the log');
    }
  }

  const when = (ms) => new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });

  $effect(() => {
    const from = source;
    untrack(() => {
      entries = [];
      fresh = null;
      load(from);
    });
  });
</script>

<div class="flex flex-col gap-3 sm:flex-row">
  <button
    disabled={!!step}
    onclick={run}
    class="expo t-hover hud-corners micro flex h-12 w-full shrink-0 items-center justify-center gap-2 bg-chiral font-bold text-black transition-all hover:brightness-110 active:scale-[0.99] disabled:opacity-50 sm:w-80"
  >
    <Play class="h-4 w-4 fill-black" strokeWidth={2} /> {step ? STEP_WORDS[step] : 'RUN A NETWORK TEST'}
  </button>
  <input class={NOTE_INPUT} bind:value={note} maxlength="200" placeholder="Where is this? (optional)" aria-label="A note about where this test is taken" />
</div>

<div class="mt-3 grid gap-3 lg:grid-cols-3">
  {#each LEGS as leg (leg.key)}
    <div class="glass p-4">
      <p class="micro flex items-center justify-between gap-2 text-text-faint">
        <span>{leg.label}</span>
        {#if step === leg.key}<span class="text-chiral">MEASURING</span>{/if}
      </p>
      <div class="mt-3 grid grid-cols-3 gap-2">
        <p><span class="block text-[26px] font-black leading-none tabular-nums text-bridge">{shown ? mbps(leg.down(shown)) : '—'}</span><span class="micro text-text-faint">MBPS DOWN</span></p>
        <p><span class="block text-[26px] font-black leading-none tabular-nums text-chiral">{shown ? mbps(leg.up(shown)) : '—'}</span><span class="micro text-text-faint">MBPS UP</span></p>
        <p><span class="block text-[26px] font-black leading-none tabular-nums text-white">{shown ? millis(leg.trip(shown)) : '—'}</span><span class="micro text-text-faint">MS</span></p>
      </div>
      <p class="mt-2 h-4 truncate text-[12px] text-red-400">{shown?.[leg.key]?.error || ''}</p>
    </div>
  {/each}
</div>

{#if shown}
  <dl class="glass micro mt-3 grid gap-x-6 gap-y-2 p-4 text-text-faint sm:grid-cols-2 lg:grid-cols-4">
    <div class="min-w-0"><dt>WHEN AND WHERE</dt><dd class="mt-0.5 flex items-start gap-1 text-[13px] normal-case tracking-normal text-white"><MapPin class="mt-0.5 h-3.5 w-3.5 shrink-0" />{when(shown.at)} · {placeOf(shown) || 'not known'}</dd></div>
    <div class="min-w-0"><dt>WAY TO THE BOX</dt><dd class="mt-0.5 break-words text-[13px] normal-case tracking-normal text-white">{shownPath || 'unknown'} · jitter {millis(shown.link?.jitterMs)} ms</dd></div>
    <div class="min-w-0"><dt>{shown.link?.streams || 4} CONNECTIONS AT ONCE</dt><dd class="mt-0.5 break-words text-[13px] normal-case tracking-normal text-white">{mbps(shown.link?.downManyBps)} Mbps down from the box</dd></div>
    <div class="min-w-0"><dt>THIS NETWORK</dt><dd class="mt-0.5 break-words text-[13px] normal-case tracking-normal text-white">{[shown.device?.network?.type, shown.device?.network?.effectiveType, shown.internet?.address].filter(Boolean).join(' · ') || 'not said by this device'} · used {fmtSize(shown.usedBytes || 0)}</dd></div>
  </dl>
{/if}

{#if waiting}
  <p class="micro mt-3 flex items-center gap-2 text-chiral"><CloudOff class="h-4 w-4" strokeWidth={1.75} /> {waiting} {waiting === 1 ? 'TEST WAITS' : 'TESTS WAIT'} ON THIS DEVICE FOR THE BOX</p>
{/if}
{#if problem}<p class="mt-3 text-[12px] text-text-dim">{problem}</p>{/if}

<p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
  One press times three legs, one after another: this device to Cloudflare's speed-test service, this device to the box with filler that
  cannot be squeezed smaller, and the box's own line. Each grows until it takes over a second, so a fast line moves more data: mind a
  phone plan. Cloudflare sees this device's public address. The box keeps every test with the time, the place this device gives and
  the network it was on.
</p>

{#if entries.length}
  <div class="glass mt-5 overflow-x-auto p-4">
    <div class="mb-3 flex items-center justify-between gap-3">
      <p class="micro text-text-faint">THE LOG · {entries.length} NEWEST, FROM EVERY DEVICE</p>
      <button class="micro t-hover flex h-8 items-center gap-1.5 border border-hairline px-3 text-white hover:border-chiral/60" onclick={copyLog}><Copy class="h-3.5 w-3.5" /> COPY ALL OF IT</button>
    </div>
    <table class="w-full text-left text-[13px]">
      <thead class="micro text-text-faint">
        <tr>
          <th class="pb-2 font-normal">WHEN</th><th class="pb-2 font-normal">WHERE</th><th class="pb-2 font-normal">WAY TO THE BOX</th>
          <th class="pb-2 text-right font-normal">INTERNET ↓ ↑</th><th class="pb-2 text-right font-normal">BOX ↓ ↑</th><th class="pb-2 text-right font-normal">ROUND TRIP</th>
        </tr>
      </thead>
      <tbody>
        {#each entries as entry (entry.savedAt + ':' + entry.test.at)}
          <tr class="border-t border-hairline-faint">
            <td class="whitespace-nowrap py-2 pr-3 text-white">{when(entry.test.at)}</td>
            <td class="max-w-[14rem] truncate py-2 pr-3 text-text-dim">{placeOf(entry.test)}</td>
            <td class="whitespace-nowrap py-2 pr-3 text-text-dim">{pathOf(entry)}</td>
            <td class="whitespace-nowrap py-2 text-right tabular-nums"><span class="text-bridge">{mbps(entry.test.internet?.downBps)}</span> <span class="text-chiral">{mbps(entry.test.internet?.upBps)}</span></td>
            <td class="whitespace-nowrap py-2 text-right tabular-nums"><span class="text-bridge">{mbps(entry.test.link?.downBps)}</span> <span class="text-chiral">{mbps(entry.test.link?.upBps)}</span></td>
            <td class="whitespace-nowrap py-2 text-right tabular-nums text-text-dim">{millis(entry.test.link?.pingMs)} ms</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}
