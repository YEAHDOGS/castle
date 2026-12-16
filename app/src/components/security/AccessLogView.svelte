<!-- AccessLogView: Security > Access log. Every call the box answered (castled/src/access.rs):
     a day at a glance, an hourly chart, filters, the calls themselves with any one opened in
     full, exports, a check of the log's chain, and the box's own sign-ins from its journal
     (SSH, sudo, su, the console). Secrets never reach the log, so none can be shown here. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { fly, fade } from 'svelte/transition';
  import { Search, Download, Link2, RefreshCw, LogIn, ShieldX, X, ChevronDown } from '@lucide/svelte';
  import ChainBreaks from './ChainBreaks.svelte';
  import { store } from '../../lib/store.svelte.js';
  import { viewIn } from '../../lib/motion.js';
  import { fmtSize } from '../../lib/format.js';

  let { source } = $props();

  const PAGE = 200;
  const REFRESH_MS = 15_000;
  const TYPING_MS = 350;
  const HASH_SHOWN = 12;
  const RANGES = [
    { id: '1h', label: 'Last hour', ms: 3600_000, hours: 24 },
    { id: '24h', label: 'Last 24 hours', ms: 86_400_000, hours: 24 },
    { id: '7d', label: 'Last 7 days', ms: 7 * 86_400_000, hours: 7 * 24 },
    { id: '30d', label: 'Last 30 days', ms: 30 * 86_400_000, hours: 30 * 24 },
    { id: 'all', label: 'Everything kept', ms: 0, hours: 30 * 24 },
  ];
  const METHODS = ['GET', 'POST', 'PUT'];
  const LOGIN_DAYS = [1, 7, 30];
  const CALLERS = { token: 'Box token', ticket: 'A link', tailnet: 'Tailscale', key: 'A device key', none: 'Not signed in' };
  const LOGIN_KINDS = { ssh: 'SSH', sudo: 'SUDO', su: 'SU', console: 'CONSOLE', desktop: 'DESKTOP', session: 'SESSION', unlock: 'UNLOCK', polkit: 'POLKIT', vnc: 'VNC', other: 'PASSWORD' };
  const INPUT = 'expo t-hover h-10 min-w-0 border border-hairline bg-white/[0.03] px-3 text-[13px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';

  let range = $state('24h');
  let who = $state(''); // "person|session", or '' for everyone
  let addr = $state('');
  let method = $state('');
  let deniedOnly = $state(false);
  let search = $state('');
  let typed = $state({ addr: '', search: '' }); // the text filters, after the typing pause

  let summary = $state(null);
  let entries = $state([]);
  let next = $state(null);
  let loading = $state(false);
  let more = $state(false);
  let problem = $state('');
  let open = $state(null); // the entry shown in full
  let verdict = $state(null);
  let verifying = $state(false);
  let exporting = $state('');
  let logins = $state(null);
  let loginDays = $state(7);

  const rangeOf = $derived(RANGES.find((r) => r.id === range) || RANGES[1]);
  const filter = $derived.by(() => {
    const [person, session] = who ? who.split('|') : ['', ''];
    return {
      person,
      device: session,
      addr: typed.addr.trim(),
      method,
      status: deniedOnly ? 'denied' : '',
      q: typed.search.trim(),
    };
  });
  const peak = $derived(Math.max(1, ...(summary?.hours || []).map((h) => h.total)));
  const hourCount = $derived(summary?.hours?.length || 0);
  const signins = $derived(logins?.entries || []);
  const refusedSignins = $derived(signins.filter((l) => !l.ok).length);

  const when = (ms) => new Date(ms).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'medium' });
  const clock = (ms) => new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const shortWhen = (ms) => (Date.now() - ms < 86_400_000 ? clock(ms) : new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' }));
  const hourLabel = (ms) => new Date(ms).toLocaleString(undefined, hourCount > 48 ? { month: 'short', day: 'numeric' } : { hour: '2-digit', minute: '2-digit' });
  const num = (n) => (n ?? 0).toLocaleString();
  /** The filters with the time range counted back from now, so a refresh moves with the clock. */
  const windowed = () => ({ ...filter, from: rangeOf.ms ? Date.now() - rangeOf.ms : '' });

  function whoOf(e) {
    if (e.note) return 'The box';
    if (e.caller === 'session') return [e.person, e.device].filter(Boolean).join(' · ') || 'A device';
    if (e.caller === 'token') return e.person ? `${e.person} · box token` : 'Box token';
    return CALLERS[e.caller] || e.caller;
  }
  function addressOf(e) {
    const address = e.client || e.peer;
    if (!address) return 'Unknown';
    if (!e.client && (e.peer === '127.0.0.1' || e.peer === '::1')) return 'This computer or a tunnel';
    return e.tailnetName ? `${e.tailnetName} · ${address}` : address;
  }
  function statusTone(status) {
    if (status >= 500) return 'text-red-400';
    if (status >= 400) return 'text-chiral';
    if (status >= 300) return 'text-bridge';
    return 'text-live';
  }

  async function loadEntries(from, keep = false) {
    if (!from?.accessLog) return;
    if (keep) more = true;
    else loading = true;
    try {
      const page = await from.accessLog({ ...windowed(), limit: PAGE, before: keep ? next : '' });
      entries = keep ? [...entries, ...page.entries] : page.entries;
      next = page.next;
      problem = '';
    } catch (err) {
      problem = err?.message || 'The access log could not be read';
    } finally {
      loading = false;
      more = false;
    }
  }

  async function loadSummary(from) {
    if (!from?.accessSummary) return;
    try {
      summary = await from.accessSummary(rangeOf.hours);
    } catch {
      /* the list below says what went wrong */
    }
  }

  async function loadLogins(from, days) {
    if (!from?.boxLogins) return;
    try {
      logins = await from.boxLogins(days);
    } catch (err) {
      logins = { available: false, reason: err?.message || 'The box’s sign-ins could not be read.', entries: [], history: [] };
    }
  }

  async function verifyNow() {
    verifying = true;
    try {
      verdict = await source.accessVerify();
      store.toast(verdict.intact ? `Access log intact: ${num(verdict.entries)} entries` : `Access log: ${verdict.summary || `broken at entry ${verdict.brokenAt}`}`);
    } catch (err) {
      store.toast(err?.message || 'Could not check the access log');
    } finally {
      verifying = false;
    }
  }

  async function exportAs(format) {
    exporting = format;
    try {
      const blob = await source.accessExport(windowed(), format);
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `castle-access-${new Date().toISOString().slice(0, 16).replace(/[-:T]/g, '')}.${format}`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
    } catch (err) {
      store.toast(err?.message || 'The access log could not be written out');
    } finally {
      exporting = '';
    }
  }

  // Text filters wait for a pause in typing before asking the box.
  $effect(() => {
    const latest = { addr, search };
    const timer = setTimeout(() => (typed = latest), TYPING_MS);
    return () => clearTimeout(timer);
  });

  // The list follows the filters, and refreshes itself while only its first page is shown.
  $effect(() => {
    const from = source;
    void filter;
    void rangeOf;
    untrack(() => {
      open = null;
      loadEntries(from);
    });
    return every('security.access', () => entries.length <= PAGE && !open && loadEntries(from), REFRESH_MS);
  });

  $effect(() => {
    const from = source;
    void rangeOf;
    untrack(() => loadSummary(from));
    return every('security.access-summary', () => loadSummary(from), REFRESH_MS);
  });

  $effect(() => {
    const from = source;
    const days = loginDays;
    untrack(() => loadLogins(from, days));
  });
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (open = null)} />

{#snippet stat(label, value, tone, hint)}
  <div class="glass min-w-0 p-4">
    <p class="micro truncate text-text-faint">{label}</p>
    <p class="mt-2 text-[28px] font-black leading-none tabular-nums sm:text-[34px] {tone}">{value}</p>
    {#if hint}<p class="micro mt-1.5 truncate text-text-faint">{hint}</p>{/if}
  </div>
{/snippet}

{#snippet field(label, value, mono = false)}
  {#if value !== '' && value != null}
    <div class="grid grid-cols-[7.5rem_1fr] gap-3 border-b border-hairline-faint py-1.5 last:border-0">
      <dt class="micro pt-0.5 text-text-faint">{label}</dt>
      <dd class="min-w-0 break-all text-[13px] text-white {mono ? 'font-mono text-[12px]' : ''}">{value}</dd>
    </div>
  {/if}
{/snippet}

<div class="grid grid-cols-2 gap-3 lg:grid-cols-4">
  {@render stat(`CALLS · ${rangeOf.hours > 24 ? `${rangeOf.hours / 24} D` : '24 H'}`, num(summary?.total), 'text-white', summary?.errors ? `${num(summary.errors)} box errors` : '')}
  {@render stat('REFUSED', num(summary?.denied), summary?.denied ? 'text-chiral' : 'text-white', 'wrong token or not allowed')}
  {@render stat('ADDRESSES', num(summary?.distinctAddresses), summary?.newAddresses ? 'text-chiral' : 'text-white', summary?.newAddresses ? `${summary.newAddresses} seen for the first time` : 'none new')}
  {@render stat('DEVICES', num(summary?.devices), 'text-white', 'signed-in sessions that called')}
</div>

<div class="glass mt-3 p-4">
  <div class="flex items-baseline justify-between gap-3">
    <p class="micro text-text-faint">CALLS PER HOUR</p>
    <p class="micro flex items-center gap-3 text-text-faint">
      <span class="flex items-center gap-1.5"><span class="inline-block h-2 w-2 bg-white/40"></span>ANSWERED</span>
      <span class="flex items-center gap-1.5"><span class="inline-block h-2 w-2 bg-chiral"></span>REFUSED</span>
    </p>
  </div>
  {#if hourCount}
    <svg class="mt-3 block h-20 w-full" viewBox="0 0 {hourCount * 10} 60" preserveAspectRatio="none" role="img" aria-label="Calls per hour">
      {#each summary.hours as hour, i (hour.at)}
        {@const height = (hour.total / peak) * 58}
        {@const refused = hour.total ? (hour.denied / hour.total) * height : 0}
        <g>
          <title>{hourLabel(hour.at)}: {num(hour.total)} calls, {num(hour.denied)} refused</title>
          <rect x={i * 10 + 1} y="0" width="8" height="60" fill="transparent" />
          {#if hour.total}
            <rect x={i * 10 + 1} y={60 - height} width="8" height={height - refused} class="fill-white/40" />
            {#if refused}<rect x={i * 10 + 1} y={60 - refused} width="8" height={refused} class="fill-[var(--color-chiral)]" />{/if}
          {:else}
            <rect x={i * 10 + 1} y="59" width="8" height="1" class="fill-white/10" />
          {/if}
        </g>
      {/each}
    </svg>
    <div class="micro mt-1.5 flex justify-between text-text-faint">
      <span>{hourLabel(summary.hours[0].at)}</span>
      <span class="hidden sm:inline">{hourLabel(summary.hours[Math.floor(hourCount / 2)].at)}</span>
      <span>NOW</span>
    </div>
  {:else}
    <p class="mt-3 text-[13px] text-text-dim">Reading.</p>
  {/if}
</div>

{#if summary?.addresses?.length || summary?.people?.length}
  <div class="mt-3 grid gap-3 lg:grid-cols-2">
    <div class="glass min-w-0 p-4">
      <p class="micro text-text-faint">WHERE CALLS CAME FROM</p>
      <ul data-selectable class="mt-2">
        {#each summary.addresses as a (a.address)}
          <li class="flex items-center gap-3 border-b border-hairline-faint py-1.5 text-[13px] last:border-0">
            <button class="min-w-0 flex-1 truncate text-left text-white hover:text-chiral" title="Show only this address" onclick={() => (addr = a.address)}>
              {a.tailnet ? `${a.tailnet} · ` : ''}{a.address || 'Unknown'}
            </button>
            {#if a.new}<span class="micro shrink-0 text-chiral">NEW</span>{/if}
            {#if a.denied}<span class="micro shrink-0 text-chiral">{num(a.denied)} REFUSED</span>{/if}
            <span class="shrink-0 tabular-nums text-text-dim">{num(a.count)}</span>
          </li>
        {/each}
      </ul>
    </div>
    <div class="glass min-w-0 p-4">
      <p class="micro text-text-faint">WHO CALLED</p>
      <ul data-selectable class="mt-2">
        {#each summary.people as p (`${p.person}|${p.session}|${p.device}`)}
          <li class="flex items-center gap-3 border-b border-hairline-faint py-1.5 text-[13px] last:border-0">
            <button class="min-w-0 flex-1 truncate text-left text-white hover:text-chiral" title="Show only this device" onclick={() => (who = `${p.person}|${p.session}`)}>
              {p.person || 'Unknown'} <span class="text-text-dim">· {p.device || 'a device'}</span>
            </button>
            {#if p.denied}<span class="micro shrink-0 text-chiral">{num(p.denied)} REFUSED</span>{/if}
            <span class="hidden shrink-0 text-[12px] text-text-faint sm:inline">{shortWhen(p.last)}</span>
            <span class="shrink-0 tabular-nums text-text-dim">{num(p.count)}</span>
          </li>
        {/each}
      </ul>
    </div>
  </div>
{/if}

<div class="glass mt-3 p-4">
  <div class="grid grid-cols-2 gap-2 sm:flex sm:flex-wrap sm:items-center">
    <select bind:value={range} class="{INPUT} bg-panel-solid" aria-label="Time">
      {#each RANGES as r (r.id)}<option value={r.id}>{r.label}</option>{/each}
    </select>
    <select bind:value={who} class="{INPUT} bg-panel-solid sm:max-w-[16rem]" aria-label="Person or device">
      <option value="">Everyone</option>
      {#each summary?.people || [] as p (`${p.person}|${p.session}|${p.device}`)}
        <option value="{p.person}|{p.session}">{p.person} · {p.device}</option>
      {/each}
    </select>
    <input bind:value={addr} class="{INPUT} sm:w-40" placeholder="Address" aria-label="Address" spellcheck="false" autocomplete="off" />
    <select bind:value={method} class="{INPUT} bg-panel-solid" aria-label="Method">
      <option value="">Any method</option>
      {#each METHODS as m (m)}<option value={m}>{m}</option>{/each}
    </select>
    <label class="relative col-span-2 flex items-center sm:min-w-[12rem] sm:flex-1">
      <Search class="pointer-events-none absolute left-3 h-3.5 w-3.5 text-text-faint" />
      <input bind:value={search} class="{INPUT} w-full pl-8" placeholder="Search paths, devices, browsers" aria-label="Search" spellcheck="false" autocomplete="off" />
    </label>
    <button
      onclick={() => (deniedOnly = !deniedOnly)}
      aria-pressed={deniedOnly}
      class="expo t-hover micro flex h-10 items-center justify-center gap-2 border px-3 font-bold transition-colors {deniedOnly ? 'border-chiral bg-chiral text-black' : 'border-hairline text-white hover:border-chiral/60'}"
    >
      <ShieldX class="h-3.5 w-3.5" /> REFUSED ONLY
    </button>
    {#if who || addr || method || deniedOnly || search}
      <button
        onclick={() => {
          who = '';
          addr = '';
          method = '';
          deniedOnly = false;
          search = '';
        }}
        class="expo t-hover micro flex h-10 items-center justify-center gap-2 border border-hairline px-3 font-bold text-text-dim transition-colors hover:text-white"
      >
        <X class="h-3.5 w-3.5" /> CLEAR
      </button>
    {/if}
  </div>
</div>

<div class="glass mt-3 p-2 sm:p-4">
  {#if problem}
    <p class="p-2 text-[13px] text-chiral">{problem}</p>
  {/if}
  <table class="w-full table-fixed text-left text-[13px]">
    <thead class="micro text-text-faint">
      <tr>
        <th class="w-[5.5rem] pb-2 pr-2 font-normal sm:w-[9rem]">WHEN</th>
        <th class="hidden pb-2 pr-3 font-normal md:table-cell md:w-[13rem]">WHO</th>
        <th class="hidden pb-2 pr-3 font-normal lg:table-cell lg:w-[12rem]">FROM</th>
        <th class="pb-2 pr-2 font-normal">CALL</th>
        <th class="w-11 pb-2 pr-2 text-right font-normal">STATUS</th>
        <th class="hidden w-14 pb-2 text-right font-normal sm:table-cell">MS</th>
      </tr>
    </thead>
    <tbody>
      {#each entries as e (e.seq)}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <tr class="cursor-pointer border-t border-hairline-faint align-top hover:bg-white/[0.03]" onclick={() => (open = e)}>
          <td class="whitespace-nowrap py-1.5 pr-2 text-[12px] tabular-nums text-text-dim">{shortWhen(e.at)}</td>
          <td class="hidden truncate py-1.5 pr-3 text-white md:table-cell">{whoOf(e)}</td>
          <td class="hidden truncate py-1.5 pr-3 text-text-dim lg:table-cell">{addressOf(e)}</td>
          <td class="min-w-0 py-1.5 pr-2">
            {#if e.note}
              <span class="text-chiral">{e.note}</span>
            {:else}
              <button class="block w-full truncate text-left" onclick={(ev) => { ev.stopPropagation(); open = e; }}><span class="micro mr-1.5 text-text-faint">{e.method}</span><span class="text-white">{e.path}</span>{#if e.query}<span class="text-text-faint">?{e.query}</span>{/if}</button>
              <p class="truncate text-[11px] text-text-faint md:hidden">{whoOf(e)} · {addressOf(e)}</p>
            {/if}
            {#if e.count > 1}<span class="micro text-bridge">×{e.count} UNTIL {clock(e.last)}</span>{/if}
          </td>
          <td class="py-1.5 pr-2 text-right font-bold tabular-nums {statusTone(e.status)}">{e.note ? '' : e.status}</td>
          <td class="hidden py-1.5 text-right tabular-nums text-text-faint sm:table-cell">{e.note ? '' : e.ms}</td>
        </tr>
      {:else}
        <tr><td colspan="6" class="py-6 text-center text-text-dim">{loading ? 'Reading.' : 'No call matches.'}</td></tr>
      {/each}
    </tbody>
  </table>
  {#if next}
    <button
      disabled={more}
      onclick={() => loadEntries(source, true)}
      class="expo t-hover micro mx-auto mt-3 flex h-9 items-center gap-2 border border-hairline px-4 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50"
    >
      <ChevronDown class="h-3.5 w-3.5" /> {more ? 'READING' : 'SHOW OLDER'}
    </button>
  {/if}
</div>

<div class="glass mt-3 flex flex-wrap items-center gap-x-6 gap-y-3 p-4">
  <div class="min-w-0 flex-1 basis-60">
    <p class="micro flex items-center gap-2 {verdict ? (verdict.intact ? 'text-live' : verdict.explained ? 'text-chiral' : 'text-red-400') : 'text-text-faint'}">
      <Link2 class="h-3.5 w-3.5" />
      {#if !verdict}
        NOT CHECKED YET
      {:else if verdict.intact}
        INTACT · {num(verdict.entries)} ENTRIES IN {verdict.files} {verdict.files === 1 ? 'FILE' : 'FILES'}
      {:else}
        {verdict.breaks?.length || 1} {(verdict.breaks?.length || 1) === 1 ? 'BREAK' : 'BREAKS'} · {num(verdict.entries)} ENTRIES CHECKED
      {/if}
    </p>
    <ChainBreaks {verdict} />
    {#if verdict}
      <p class="mt-1 truncate font-mono text-[12px] text-text-dim" title="The newest entry's fingerprint">{verdict.head}</p>
      {#if verdict.prunedBefore}<p class="micro mt-1 text-text-faint">ENTRIES BEFORE {verdict.prunedBefore + 1} WERE DELETED BY AGE OR SIZE</p>{/if}
    {/if}
  </div>
  <div class="flex flex-wrap gap-2">
    <button
      disabled={verifying}
      onclick={verifyNow}
      class="expo t-hover micro flex h-10 items-center gap-2 border border-hairline px-4 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50"
    >
      <RefreshCw class="h-3.5 w-3.5 {verifying ? 'animate-spin' : ''}" /> {verifying ? 'CHECKING' : 'CHECK THE CHAIN'}
    </button>
    {#each ['csv', 'jsonl'] as format (format)}
      <button
        disabled={!!exporting}
        onclick={() => exportAs(format)}
        class="expo t-hover micro flex h-10 items-center gap-2 border border-hairline px-4 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50"
      >
        <Download class="h-3.5 w-3.5" /> {exporting === format ? 'WRITING' : format.toUpperCase()}
      </button>
    {/each}
  </div>
</div>
<p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
  Every call the box answers is written here, refused ones included. Tokens, tickets, passwords and what was sent are never kept; a
  ticket shows as a short fingerprint, so one link used many times can still be followed. A member's searches and file names are not
  shown, only that they called. Repeated reads, like the app checking in, are kept as one line with a count. Each line carries the
  fingerprint of the one before it, so changing or removing one breaks the chain. Lines are kept 90 days; exports follow the filters
  above. Not written here: game downloads served by the Steam cache, which answers Steam on its own port without a sign-in.
</p>

<div class="glass mt-6 p-4">
  <div class="flex flex-wrap items-center gap-3">
    <h2 class="flex flex-1 items-center gap-2 text-[15px] font-bold text-white"><LogIn class="h-4 w-4 text-text-faint" /> Box sign-ins</h2>
    {#if logins?.available}
      <span class="micro {refusedSignins ? 'text-chiral' : 'text-text-faint'}">{signins.length - refusedSignins} ACCEPTED · {refusedSignins} REFUSED</span>
    {/if}
    <select bind:value={loginDays} class="{INPUT} h-9 bg-panel-solid" aria-label="How far back">
      {#each LOGIN_DAYS as d (d)}<option value={d}>{d === 1 ? 'Last day' : `Last ${d} days`}</option>{/each}
    </select>
  </div>
  <p class="mt-1 max-w-2xl text-[13px] leading-relaxed text-text-dim">
    Who signed in to the box's own computer, from its system journal: SSH, sudo, su, the console and new sessions. These do not go
    through Castle, so they are not in the log above.
  </p>
  {#if !logins}
    <p class="mt-3 text-[13px] text-text-dim">Reading.</p>
  {:else if !logins.available}
    <p class="mt-3 border border-hairline p-3 text-[13px] leading-relaxed text-text-dim">{logins.reason}</p>
  {:else}
    <ul data-selectable class="mt-3 border border-hairline">
      {#each signins as l, i (`${l.at}:${i}`)}
        <li class="flex items-start gap-3 border-b border-hairline-faint px-3 py-2 last:border-0" title={l.what}>
          {#if l.ok}
            <LogIn class="mt-0.5 h-4 w-4 shrink-0 text-live" strokeWidth={2} />
          {:else}
            <ShieldX class="mt-0.5 h-4 w-4 shrink-0 text-chiral" strokeWidth={2} />
          {/if}
          <div class="min-w-0 flex-1">
            <p class="truncate text-[13px] text-white">
              <span class="micro mr-1.5 {l.ok ? 'text-live' : 'text-chiral'}">{l.ok ? 'ACCEPTED' : 'REFUSED'}</span>
              <span class="micro mr-1.5 text-text-faint">{LOGIN_KINDS[l.kind] || l.kind}</span>
              {l.user || 'unknown user'}{#if l.from}<span class="text-text-dim"> from {l.from}</span>{/if}
            </p>
            <p class="truncate text-[11px] text-text-faint">{shortWhen(l.at)}{l.method ? ` · ${l.method}` : ''}</p>
          </div>
        </li>
      {:else}
        <li class="px-3 py-4 text-center text-[13px] text-text-dim">No sign-ins in this time.</li>
      {/each}
    </ul>
    {#if logins.history?.length}
      <details class="mt-3">
        <summary class="micro cursor-pointer text-text-faint hover:text-white">PAST SESSIONS ({logins.history.length})</summary>
        <pre class="mt-2 whitespace-pre-wrap break-all border border-hairline p-3 font-mono text-[11px] leading-relaxed text-text-dim">{logins.history.join('\n')}</pre>
      </details>
    {/if}
  {/if}
</div>

{#if open}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div class="fixed inset-0 z-50 flex items-end justify-center bg-black/70 p-0 sm:items-center sm:p-6" transition:fade={{ duration: 120 }} onclick={(ev) => ev.target === ev.currentTarget && (open = null)} role="presentation">
    <div in:fly={viewIn()} class="glass max-h-[85vh] w-full max-w-2xl overflow-y-auto p-4" role="dialog" aria-modal="true" aria-label="Call {open.seq}">
      <div class="flex items-start gap-3">
        <div class="min-w-0 flex-1">
          <p class="micro text-text-faint">ENTRY {open.seq}</p>
          <p class="mt-1 break-all text-[15px] font-bold text-white">
            {#if open.note}{open.note}{:else}<span class="micro mr-2 text-text-faint">{open.method}</span>{open.path}{/if}
          </p>
        </div>
        <button onclick={() => (open = null)} class="expo t-hover flex h-9 w-9 shrink-0 items-center justify-center border border-hairline text-white hover:border-chiral/60" aria-label="Close">
          <X class="h-4 w-4" />
        </button>
      </div>
      <dl class="mt-3">
        {@render field('WHEN', when(open.at))}
        {@render field('REPEATED', open.count > 1 ? `${num(open.count)} times, the last at ${when(open.last)}` : '')}
        {@render field('STATUS', open.note ? '' : open.status)}
        {@render field('QUERY', open.query, true)}
        {@render field('TOOK', open.note ? '' : `${open.ms} ms to start answering`)}
        {@render field('SIZE', open.bytes != null ? fmtSize(open.bytes) : '')}
        {@render field('CALLER', open.note ? '' : whoOf(open))}
        {@render field('SESSION', open.session, true)}
        {@render field('CONNECTED FROM', open.peer, true)}
        {@render field('CLIENT', open.client, true)}
        {@render field('TAILNET', [open.tailnetName, open.tailnetLogin].filter(Boolean).join(' · '))}
        {@render field('BROWSER', open.agent)}
        {@render field('FINGERPRINT', open.hash.slice(0, HASH_SHOWN * 2), true)}
        {@render field('FOLLOWS', open.prev.slice(0, HASH_SHOWN * 2), true)}
      </dl>
      <div class="mt-4 flex flex-wrap gap-2">
        {#if open.client || open.peer}
          <button
            onclick={() => {
              addr = open.client || open.peer;
              open = null;
            }}
            class="expo t-hover micro h-9 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60"
          >
            ALL FROM THIS ADDRESS
          </button>
        {/if}
        {#if open.session}
          <button
            onclick={() => {
              who = `${open.person}|${open.session}`;
              open = null;
            }}
            class="expo t-hover micro h-9 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60"
          >
            ALL FROM THIS DEVICE
          </button>
        {/if}
      </div>
    </div>
  </div>
{/if}
