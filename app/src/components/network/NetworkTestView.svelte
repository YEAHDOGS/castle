<!-- NetworkTestView: Network > Network test. A switch chooses which side is measured
     (lib/network-test.js), and the page says so in plain words:
       CLIENT → HOST     this Castle client's connection to the Castle host, with the client's
                         own line to the internet beside it
       HOST → INTERNET   the host's own line, measured by the host
     One press runs the chosen test. The host keeps every test of either kind from every client
     (castled/src/netlog.rs), with when, where and on what network, so a ship, a hotel and home
     are one log. A test the host cannot take yet waits on this client and goes with the next. -->
<script>
  import { untrack } from 'svelte';
  import { Play, Copy, MapPin, CloudOff } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { deviceName } from '../../lib/box.js';
  import { fmtSize } from '../../lib/format.js';
  import { measure, keep, mbps, millis, placeOf, pathOf, numbersOf, KINDS, STEP_WORDS } from '../../lib/network-test.js';

  let { source, route = '' } = $props();

  const NOTE_INPUT = 'micro h-12 w-full min-w-0 shrink-0 border border-hairline bg-white/[0.03] px-3 normal-case text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none sm:w-auto sm:flex-1 sm:shrink';
  const KIND_WORDS = { client: 'CLIENT', host: 'HOST' };

  let kind = $state('client'); // which side the next press measures
  let step = $state(''); // the leg being measured now
  let note = $state('');
  let entries = $state([]); // what the host keeps, newest first: { savedAt, person, path, test }
  let fresh = $state(null); // the test just taken, shown until the host's own copy is read
  let waiting = $state(0); // tests on this client the host has not taken yet
  let problem = $state('');

  const chosen = $derived(KINDS.find((k) => k.id === kind));
  /** The newest test of the chosen kind: the one just taken, else the newest the host keeps. */
  const shownEntry = $derived(fresh?.kind === kind ? { test: fresh } : entries.find((entry) => entry.test?.kind === kind) || null);
  const shown = $derived(shownEntry?.test || null);
  const numbers = $derived(shown ? numbersOf(shown) : null);
  const shownPath = $derived(shownEntry?.savedAt ? pathOf(shownEntry) : route);

  async function load(from) {
    if (!from?.networkTests) return;
    try {
      if (!from.isDemo) waiting = (await keep(from)).waiting;
      entries = (await from.networkTests()).tests || [];
      fresh = null;
      problem = '';
    } catch (err) {
      // A host from before it kept tests answers "not found": the page still measures.
      problem = err?.status === 404 ? 'This host does not keep network tests yet. Tests wait on this client until it is updated.' : err?.message || 'The log could not be read';
    }
  }

  async function run() {
    step = kind === 'host' ? 'hostInternet' : 'where';
    try {
      if (source.isDemo) {
        await source.networkTest(kind, (next) => (step = next), note);
      } else {
        fresh = await measure(source, { kind, note, route, app: deviceName(), onStep: (next) => (step = next) });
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
      store.toast('This client would not copy the log');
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

{#snippet card(label, down, up, trip, error, measuring)}
  <div class="glass p-4">
    <p class="micro flex items-center justify-between gap-2 text-text-faint">
      <span>{label}</span>
      {#if measuring}<span class="text-chiral">MEASURING</span>{/if}
    </p>
    <div class="mt-3 grid grid-cols-3 gap-2">
      <p><span class="block text-[26px] font-black leading-none tabular-nums text-bridge">{mbps(down)}</span><span class="micro text-text-faint">MBPS DOWN</span></p>
      <p><span class="block text-[26px] font-black leading-none tabular-nums text-chiral">{mbps(up)}</span><span class="micro text-text-faint">MBPS UP</span></p>
      <p><span class="block text-[26px] font-black leading-none tabular-nums text-white">{millis(trip)}</span><span class="micro text-text-faint">MS</span></p>
    </div>
    <p class="mt-2 h-4 truncate text-[12px] text-red-400">{error || ''}</p>
  </div>
{/snippet}

<div class="grid grid-cols-2 gap-px border border-hairline bg-hairline" role="tablist" aria-label="Which side to test">
  {#each KINDS as option (option.id)}
    <button
      role="tab"
      aria-selected={kind === option.id}
      disabled={!!step}
      onclick={() => (kind = option.id)}
      class="micro expo t-hover h-11 font-bold transition-colors disabled:opacity-60 {kind === option.id ? 'bg-chiral text-black' : 'bg-black text-text-dim hover:text-white'}"
    >
      {option.label}
    </button>
  {/each}
</div>
<p class="mt-2 min-h-10 text-[13px] leading-snug text-white sm:min-h-5">{chosen.about}</p>

<div class="mt-3 flex flex-col gap-3 sm:flex-row">
  <button
    disabled={!!step}
    onclick={run}
    class="expo t-hover hud-corners micro flex h-12 w-full shrink-0 items-center justify-center gap-2 bg-chiral font-bold text-black transition-all hover:brightness-110 active:scale-[0.99] disabled:opacity-50 sm:w-80"
  >
    <Play class="h-4 w-4 fill-black" strokeWidth={2} /> {step ? STEP_WORDS[step] : `TEST ${chosen.label}`}
  </button>
  <input class={NOTE_INPUT} bind:value={note} maxlength="200" placeholder={kind === 'client' ? 'Where is this? (optional)' : 'A note (optional)'} aria-label="A note kept with this test" />
</div>

<div class="mt-3 grid gap-3 {kind === 'client' ? 'lg:grid-cols-2' : ''}">
  {@render card(chosen.label, numbers?.downBps, numbers?.upBps, numbers?.tripMs, numbers?.error, step === 'clientHost' || step === 'hostInternet')}
  {#if kind === 'client'}
    {@render card("THIS CLIENT'S OWN LINE → INTERNET", numbers?.own?.downBps, numbers?.own?.upBps, numbers?.own?.pingMs, numbers?.own?.error, step === 'clientInternet')}
  {/if}
</div>

{#if shown}
  <dl class="glass micro mt-3 grid gap-x-6 gap-y-2 p-4 text-text-faint sm:grid-cols-2 {kind === 'client' ? 'lg:grid-cols-4' : ''}">
    <div class="min-w-0"><dt>WHEN AND WHERE</dt><dd class="mt-0.5 flex items-start gap-1 text-[13px] normal-case tracking-normal text-white"><MapPin class="mt-0.5 h-3.5 w-3.5 shrink-0" />{when(shown.at)} · {placeOf(shown) || 'not known'}</dd></div>
    <div class="min-w-0"><dt>ASKED FROM</dt><dd class="mt-0.5 break-words text-[13px] normal-case tracking-normal text-white">{shown.device?.app || 'a Castle client'}</dd></div>
    {#if kind === 'client'}
      <div class="min-w-0"><dt>WAY TO THE HOST</dt><dd class="mt-0.5 break-words text-[13px] normal-case tracking-normal text-white">{shownPath || 'unknown'} · jitter {millis(shown.clientHost?.jitterMs)} ms · {mbps(shown.clientHost?.downManyBps)} Mbps on {shown.clientHost?.streams || 4} connections</dd></div>
      <div class="min-w-0"><dt>THIS CLIENT'S NETWORK</dt><dd class="mt-0.5 break-words text-[13px] normal-case tracking-normal text-white">{[shown.device?.network?.type, shown.device?.network?.effectiveType, shown.clientInternet?.address].filter(Boolean).join(' · ') || 'not said by this device'} · used {fmtSize(shown.usedBytes || 0)}</dd></div>
    {/if}
  </dl>
{/if}

{#if waiting}
  <p class="micro mt-3 flex items-center gap-2 text-chiral"><CloudOff class="h-4 w-4" strokeWidth={1.75} /> {waiting} {waiting === 1 ? 'TEST WAITS' : 'TESTS WAIT'} ON THIS CLIENT FOR THE HOST</p>
{/if}
{#if problem}<p class="mt-3 text-[12px] text-text-dim">{problem}</p>{/if}

<p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
  {#if kind === 'client'}
    Times this client to the host with filler that cannot be squeezed smaller, then this client to Cloudflare's speed-test service, so a
    slow result can be told apart: the network here, or the way home. Each grows until it takes over a second, so a fast line moves
    more data: mind a phone plan. Cloudflare sees this client's public address.
  {:else}
    The host downloads 50 MB and uploads 10 MB to Cloudflare's speed-test service over one connection and times each. It takes about
    20 seconds and uses the host's data, not this client's. This is the ceiling for everything a client can pull from home.
  {/if}
  The host keeps every test of both kinds, from every client.
</p>

{#if entries.length}
  <div class="glass mt-5 overflow-x-auto p-4">
    <div class="mb-3 flex items-center justify-between gap-3">
      <p class="micro text-text-faint">THE LOG · {entries.length} NEWEST, BOTH TESTS, EVERY CLIENT</p>
      <button class="micro t-hover flex h-8 shrink-0 items-center gap-1.5 whitespace-nowrap border border-hairline px-3 text-white hover:border-chiral/60" onclick={copyLog}><Copy class="h-3.5 w-3.5" /> COPY LOG</button>
    </div>
    <table class="w-full text-left text-[13px]">
      <thead class="micro text-text-faint">
        <tr>
          <th class="pb-2 font-normal">WHEN</th><th class="pb-2 font-normal">TEST</th><th class="pb-2 font-normal">WHERE</th><th class="pb-2 font-normal">WAY TO THE HOST</th>
          <th class="pb-2 text-right font-normal">DOWN ↓ UP ↑</th><th class="pb-2 text-right font-normal">ROUND TRIP</th><th class="pb-2 text-right font-normal">CLIENT'S OWN LINE ↓ ↑</th>
        </tr>
      </thead>
      <tbody>
        {#each entries as entry (entry.savedAt + ':' + entry.test.at)}
          {@const row = numbersOf(entry.test)}
          <tr class="border-t border-hairline-faint {entry.test.kind === kind ? '' : 'opacity-50'}">
            <td class="whitespace-nowrap py-2 pr-3 text-white">{when(entry.test.at)}</td>
            <td class="whitespace-nowrap py-2 pr-3 {entry.test.kind === 'host' ? 'text-bridge' : 'text-chiral'}">{KIND_WORDS[entry.test.kind] || 'CLIENT'}</td>
            <td class="max-w-[14rem] truncate py-2 pr-3 text-text-dim">{placeOf(entry.test)}</td>
            <td class="whitespace-nowrap py-2 pr-3 text-text-dim">{entry.test.kind === 'host' ? '—' : pathOf(entry)}</td>
            <td class="whitespace-nowrap py-2 text-right tabular-nums"><span class="text-bridge">{mbps(row.downBps)}</span> <span class="text-chiral">{mbps(row.upBps)}</span></td>
            <td class="whitespace-nowrap py-2 text-right tabular-nums text-text-dim">{millis(row.tripMs)} ms</td>
            <td class="whitespace-nowrap py-2 text-right tabular-nums">{#if row.own}<span class="text-bridge">{mbps(row.own.downBps)}</span> <span class="text-chiral">{mbps(row.own.upBps)}</span>{:else}<span class="text-text-faint">—</span>{/if}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/if}
