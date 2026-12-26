<!-- NetworkTestView: Network > Network test. A switch chooses which line is measured
     (lib/network-test.js), and the page says so in plain words:
       CLIENT → HOST       this Castle client's connection to the Castle host, with the client's
                           own line to the internet beside it
       CLIENT → INTERNET   only the network this client is on; the host is not part of it
       HOST → INTERNET     the host's own line, measured by the host
     One press runs the chosen test. The host keeps every test of every kind from every client
     (castled/src/netlog.rs), with when, where and on what network, so a ship, a hotel and home
     are one log. A test the host cannot take yet waits on this client and goes with the next. -->
<script>
  import { onDestroy, untrack } from 'svelte';
  import { Play, Copy, MapPin, CloudOff } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { deviceName } from '../../lib/box.js';
  import { fmtSize } from '../../lib/format.js';
  import { measure, keep, mbps, millis, placeOf, pathOf, numbersOf, detailsOf, entriesOf, KINDS, STEP_WORDS, NOTE_MAX } from '../../lib/network-test.js';

  let { source, route = '' } = $props();

  const NOTE_INPUT = 'micro h-12 w-full min-w-0 shrink-0 border border-hairline bg-white/[0.03] px-3 normal-case text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none sm:w-auto sm:flex-1 sm:shrink';
  const KIND_TONES = { client: 'text-chiral', internet: 'text-white', host: 'text-bridge' };
  const OWN_LINE = KINDS[1].label;
  const LOG_FILE = 'castle-network-tests.json';
  const WHEN = { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' };
  const DETAIL = 'mt-0.5 break-words text-[13px] normal-case tracking-normal text-white';

  let kind = $state('client'); // which line the next press measures
  let step = $state(''); // the leg being measured now
  let note = $state('');
  let entries = $state([]); // what the host keeps, newest first: { key, savedAt, person, path, test }
  let fresh = $state(null); // the test just taken, shown until the host's own copy is read
  let waiting = $state(0); // tests on this client the host has not taken yet
  let problem = $state('');
  const stop = new AbortController(); // ends a running test when the page is left

  const chosen = $derived(KINDS.find((k) => k.id === kind));
  /** The newest test of the chosen kind: the one just taken, else the newest the host keeps. */
  const shownEntry = $derived(fresh?.kind === kind ? { test: fresh } : entries.find((entry) => entry.test.kind === kind) || null);
  const shown = $derived(shownEntry?.test || null);
  const numbers = $derived(shown ? numbersOf(shown) : null);
  const details = $derived(shown ? detailsOf(shown, shownEntry.savedAt ? pathOf(shownEntry) : route) : null);

  /** Reads the log. `taken` is a test just measured that the host did not keep: it stays on the cards. */
  async function load(from, taken = null) {
    if (!from?.networkTests) return;
    try {
      if (!from.isDemo && !taken) waiting = (await keep(from)).waiting;
      const said = await from.networkTests();
      if (from !== source) return;
      entries = entriesOf(said.tests);
      fresh = taken;
      problem = '';
    } catch (err) {
      // A host from before it kept tests answers "not found": the page still measures.
      problem = err?.status === 404 ? 'This host does not keep network tests yet. Tests wait on this client until it is updated.' : err?.message || 'The log could not be read';
    }
  }

  async function run() {
    if (step) return;
    const from = source;
    const asked = kind;
    step = asked === 'host' ? 'hostInternet' : 'where';
    try {
      if (from.isDemo) {
        await from.networkTest(asked, (next) => (step = next), note);
        await load(from);
        return;
      }
      const test = await measure(from, { kind: asked, note, route, app: deviceName(), onStep: (next) => (step = next), signal: stop.signal });
      if (stop.signal.aborted) return;
      fresh = test;
      // A host test that never reached the host measured nothing: it is not kept as a result.
      if (asked === 'host' && test.hostInternet.error) return store.toast(test.hostInternet.error);
      step = 'save';
      const sent = await keep(from, test);
      waiting = sent.waiting;
      if (sent.denied) store.toast('Only an admin keeps network tests on the host. This one is shown here and not kept.');
      if (sent.refused) store.toast('The host would not keep this test');
      await load(from, sent.kept ? null : test);
    } catch (err) {
      store.toast(err?.message || 'The test did not finish');
    } finally {
      step = '';
    }
  }

  /** The whole log as JSON: on the clipboard, or as a file where a page may not use it (plain http). */
  async function copyLog() {
    const text = JSON.stringify(entries.map(({ key, ...entry }) => entry), null, 1);
    try {
      await navigator.clipboard.writeText(text);
      store.toast(`Copied ${entries.length} tests`);
    } catch {
      const link = Object.assign(document.createElement('a'), { href: URL.createObjectURL(new Blob([text], { type: 'application/json' })), download: LOG_FILE });
      link.click();
      URL.revokeObjectURL(link.href);
    }
  }

  $effect(() => {
    const from = source;
    untrack(() => {
      entries = [];
      fresh = null;
      load(from);
    });
  });
  onDestroy(() => stop.abort());
</script>

{#snippet card(label, down, up, trip, error, measuring)}
  <div class="glass p-4" aria-busy={measuring}>
    <p class="micro flex items-center justify-between gap-2 whitespace-nowrap text-text-faint">
      <span>{label}</span>
      <span class={measuring ? 'text-chiral' : 'invisible'}>MEASURING</span>
    </p>
    <div class="mt-3 grid grid-cols-3 gap-2">
      <p><span class="block text-[26px] font-black leading-none tabular-nums text-bridge">{mbps(down)}</span><span class="micro text-text-faint">MBPS DOWN</span></p>
      <p><span class="block text-[26px] font-black leading-none tabular-nums text-chiral">{mbps(up)}</span><span class="micro text-text-faint">MBPS UP</span></p>
      <p><span class="block text-[26px] font-black leading-none tabular-nums text-white">{millis(trip)}</span><span class="micro text-text-faint">MS</span></p>
    </div>
    <p class="mt-2 min-h-8 text-[12px] leading-4 text-red-400" role="alert">{error || ''}</p>
  </div>
{/snippet}

<div class="max-w-6xl">
  <div class="grid grid-cols-3 gap-px border border-hairline bg-hairline" role="radiogroup" aria-label="Which line to test">
    {#each KINDS as option (option.id)}
      {@const [from, to] = option.label.split(' → ')}
      <button
        role="radio"
        aria-checked={kind === option.id}
        aria-disabled={!!step}
        onclick={() => step || (kind = option.id)}
        class="micro expo t-hover flex h-12 flex-col items-center justify-center font-bold leading-tight transition-colors sm:flex-row sm:gap-1.5 {kind === option.id ? 'bg-chiral text-black' : 'bg-black text-text-dim hover:text-white'} {step ? 'opacity-60' : ''}"
      >
        <span>{from}</span><span>→ {to}</span>
      </button>
    {/each}
  </div>
  <p class="mt-2 min-h-[3.75rem] text-[13px] leading-5 text-white sm:min-h-10 lg:min-h-5">{chosen.about}</p>

  <div class="mt-3 flex flex-col gap-3 sm:flex-row">
    <button
      aria-disabled={!!step}
      onclick={run}
      class="expo t-hover hud-corners micro flex h-12 w-full shrink-0 items-center justify-center gap-2 bg-chiral font-bold text-black transition-all hover:brightness-110 active:scale-[0.99] sm:w-80 {step ? 'opacity-50' : ''}"
    >
      <Play class="h-4 w-4 fill-black" strokeWidth={2} /> <span aria-live="polite">{step ? STEP_WORDS[step] : `TEST ${chosen.label}`}</span>
    </button>
    <input class={NOTE_INPUT} bind:value={note} maxlength={NOTE_MAX} placeholder={kind === 'host' ? 'A note (optional)' : 'Where is this? (optional)'} aria-label="A note kept with this test" />
  </div>

  <div class="mt-3 grid gap-3 {kind === 'client' ? 'md:grid-cols-2' : ''}">
    {@render card(chosen.label, numbers?.downBps, numbers?.upBps, numbers?.tripMs, numbers?.error, step === (kind === 'client' ? 'clientHost' : kind === 'host' ? 'hostInternet' : 'clientInternet'))}
    {#if kind === 'client'}
      {@render card(OWN_LINE, numbers?.own?.downBps, numbers?.own?.upBps, numbers?.own?.pingMs, numbers?.own?.error, step === 'clientInternet')}
    {/if}
  </div>

  {#if shown}
    <dl class="glass micro mt-3 grid gap-x-6 gap-y-2 p-4 text-text-faint sm:grid-cols-2 {kind === 'client' ? 'lg:grid-cols-4' : 'lg:grid-cols-3'}">
      <div class="min-w-0"><dt>WHEN AND WHERE</dt><dd class="mt-0.5 flex items-start gap-1 text-[13px] normal-case tracking-normal text-white"><MapPin class="mt-0.5 h-3.5 w-3.5 shrink-0" />{new Date(shown.at).toLocaleString(undefined, WHEN)} · {placeOf(shown) || 'not known'}</dd></div>
      <div class="min-w-0"><dt>ASKED FROM</dt><dd class={DETAIL}>{shown.device?.app || 'a Castle client'}</dd></div>
      {#if kind === 'client'}<div class="min-w-0"><dt>WAY TO THE HOST</dt><dd class={DETAIL}>{details.way}</dd></div>{/if}
      {#if kind !== 'host'}<div class="min-w-0"><dt>THIS CLIENT'S NETWORK</dt><dd class={DETAIL}>{details.network} · used {fmtSize(shown.usedBytes || 0)}</dd></div>{/if}
    </dl>
  {/if}

  {#if waiting}
    <p class="micro mt-3 flex items-center gap-2 text-chiral"><CloudOff class="h-4 w-4" strokeWidth={1.75} /> {waiting} {waiting === 1 ? 'TEST WAITS' : 'TESTS WAIT'} ON THIS CLIENT FOR THE HOST</p>
  {/if}
  {#if problem}<p class="mt-3 text-[12px] text-text-dim">{problem}</p>{/if}

  <p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
    {#if kind === 'client'}
      Times this client to the host with filler that cannot be squeezed smaller, then this client to Cloudflare's speed-test service, so a
      slow result can be told apart: the network here, or the way home.
    {:else if kind === 'internet'}
      Times this client to Cloudflare's speed-test service and nothing else. It works when the host cannot be reached; the result
      waits here and goes to the host's log when it can.
    {:else}
      The host downloads 50 MB and uploads 10 MB to Cloudflare's speed-test service over one connection and times each. It takes about
      20 seconds and uses the host's data, not this client's. This is the ceiling for everything a client can pull from home.
    {/if}
    {#if kind !== 'host'}
      Each download is read for 8 seconds, 32 MB at most, and each upload is sized to the line, so a thin line is not left waiting and a
      fast one uses about 100 MB. Cloudflare sees this client's public address. The place is kept only if this device gives it.
    {/if}
    The host keeps every test of all three kinds, from every client.
  </p>

  {#if entries.length}
    <div class="glass mt-5 p-4">
      <div class="mb-3 flex items-center justify-between gap-3">
        <p class="micro text-text-faint">THE LOG · {entries.length} NEWEST, EVERY TEST, EVERY CLIENT</p>
        <button class="micro t-hover flex h-8 shrink-0 items-center gap-1.5 whitespace-nowrap border border-hairline px-3 text-white hover:border-chiral/60" onclick={copyLog}><Copy class="h-3.5 w-3.5" /> COPY LOG</button>
      </div>
      <table class="w-full text-left text-[13px]">
        <thead class="micro text-text-faint">
          <tr>
            <th scope="col" class="pb-2 font-normal">WHEN</th><th scope="col" class="pb-2 font-normal">TEST</th><th scope="col" class="hidden pb-2 font-normal sm:table-cell">WHERE</th>
            <th scope="col" class="hidden pb-2 font-normal lg:table-cell">WAY TO THE HOST</th><th scope="col" class="pb-2 text-right font-normal">↓ ↑ MBPS</th><th scope="col" class="pb-2 text-right font-normal">MS</th>
          </tr>
        </thead>
        <tbody>
          {#each entries as entry (entry.key)}
            {@const row = numbersOf(entry.test)}
            {@const known = KINDS.find((k) => k.id === entry.test.kind)}
            <tr class="border-t border-hairline-faint {entry.test.kind === kind ? '' : 'opacity-60'}">
              <td class="whitespace-nowrap py-2 pr-3 text-white">{new Date(entry.test.at).toLocaleString(undefined, WHEN)}</td>
              <td class="whitespace-nowrap py-2 pr-3 {KIND_TONES[entry.test.kind] || 'text-text-dim'}">{known?.short || row.label}</td>
              <td class="hidden max-w-[14rem] truncate py-2 pr-3 text-text-dim sm:table-cell">{placeOf(entry.test)}</td>
              <td class="hidden whitespace-nowrap py-2 pr-3 text-text-dim lg:table-cell">{entry.test.kind === 'client' ? pathOf(entry) : '—'}</td>
              <td class="whitespace-nowrap py-2 text-right tabular-nums"><span class="text-bridge">{mbps(row.downBps)}</span> <span class="text-chiral">{mbps(row.upBps)}</span></td>
              <td class="whitespace-nowrap py-2 pl-3 text-right tabular-nums text-text-dim">{millis(row.tripMs)}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
</div>
