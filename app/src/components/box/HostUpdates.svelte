<!-- HostUpdates: Home > Specs > Updates. Explicit OS update control for the Castle box:
     overview of update policy (explicit only by default), running/installed kernels, on-demand
     update check (zero background network/disk activity), pending package list with old -> new
     version diffs, expandable package changelogs & Arch packaging commits, explicit install with
     live streamed output, and update history. -->
<script>
  import { untrack } from 'svelte';
  import { RefreshCw, Download, Search, X, ChevronDown, ExternalLink, ShieldCheck, TriangleAlert, LoaderCircle, Clock } from '@lucide/svelte';
  import { ask } from '../../lib/ask.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { fmtSize } from '../../lib/format.js';
  import Notice from '../Notice.svelte';

  const JOB_POLL_MS = 2000;
  const FILTERS = [
    { id: '', label: 'All' },
    { id: 'system', label: 'Kernel & core' },
    { id: 'explicit', label: 'Chosen' },
    { id: 'dependency', label: 'Dependencies' },
  ];

  let { source } = $props();

  let data = $state(null);
  let problem = $state('');
  let loading = $state(false);
  let busyAction = $state('');
  let query = $state('');
  let filter = $state('');
  let expanded = $state('');
  let changelogs = $state({}); // pkg -> { loading, data, error }
  let pollTimer = null;

  const job = $derived(data?.job || null);
  const jobRunning = $derived(job?.state === 'running');
  const packages = $derived(data?.packages || []);

  const filtered = $derived.by(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return packages.filter((p) => {
      if (filter === 'system' && p.category !== 'kernel' && p.category !== 'core') return false;
      if (filter === 'explicit' && p.reason !== 'explicit') return false;
      if (filter === 'dependency' && p.reason !== 'dependency') return false;
      if (!words.length) return true;
      const hay = `${p.name} ${p.repo} ${p.currentVersion} ${p.newVersion} ${p.description}`.toLowerCase();
      return words.every((w) => hay.includes(w));
    });
  });

  const totalDownload = $derived(packages.reduce((sum, p) => sum + (p.downloadBytes || 0), 0));
  const systemCount = $derived(packages.filter((p) => p.category === 'kernel' || p.category === 'core').length);
  const rebootPending = $derived(packages.some((p) => p.reboot));

  function stopPoll() {
    if (pollTimer) {
      clearTimeout(pollTimer);
      pollTimer = null;
    }
  }

  async function load(quiet = false) {
    if (!source?.hostUpdates) return;
    if (!quiet) loading = true;
    try {
      const next = await source.hostUpdates();
      data = next;
      problem = '';
      stopPoll();
      if (next?.job?.state === 'running') {
        pollTimer = setTimeout(() => load(true), JOB_POLL_MS);
      }
    } catch (err) {
      problem = err?.message || 'Could not read update status from the box.';
    } finally {
      if (!quiet) loading = false;
    }
  }

  async function runCheck() {
    if (busyAction || jobRunning || !source?.hostUpdatesCheck) return;
    busyAction = 'check';
    try {
      await source.hostUpdatesCheck();
      changelogs = {};
      expanded = '';
      await load(true);
    } catch (err) {
      store.toast(err?.message || 'Could not start update check.');
    } finally {
      busyAction = '';
    }
  }

  async function runApply() {
    if (busyAction || jobRunning || !source?.hostUpdatesApply) return;
    const msg = rebootPending
      ? `Install ${packages.length} pending update${packages.length === 1 ? '' : 's'} now? A kernel or core update is included, so Castle will reboot cleanly and verify health automatically.`
      : `Install ${packages.length} pending update${packages.length === 1 ? '' : 's'} on the box now? Castle keeps a rollback snapshot of every changed package.`;
    if (!(await ask(msg, { yes: 'Install updates' }))) return;
    busyAction = 'apply';
    try {
      await source.hostUpdatesApply();
      await load(true);
    } catch (err) {
      store.toast(err?.message || 'Could not start update.');
    } finally {
      busyAction = '';
    }
  }

  async function togglePolicy() {
    if (busyAction || jobRunning || !source?.hostUpdatesPolicy || !data) return;
    const nextAuto = !data.autoEnabled;
    const msg = nextAuto
      ? 'Enable automatic daily updates at 06:20? Castle will install OS packages and reboot for new kernels on its own.'
      : 'Switch to explicit updates only? Nothing on the OS will upgrade unless you command it here.';
    if (!(await ask(msg, { yes: nextAuto ? 'Enable daily 06:20' : 'Explicit only' }))) return;
    busyAction = 'policy';
    try {
      await source.hostUpdatesPolicy(nextAuto);
      store.toast(nextAuto ? 'Automatic 06:20 updates enabled.' : 'Switched to explicit updates only.');
      await load(true);
    } catch (err) {
      store.toast(err?.message || 'Could not change update policy.');
    } finally {
      busyAction = '';
    }
  }

  async function togglePkg(name) {
    if (expanded === name) {
      expanded = '';
      return;
    }
    expanded = name;
    if (changelogs[name]?.data || changelogs[name]?.loading) return;
    changelogs = { ...changelogs, [name]: { loading: true, data: null, error: '' } };
    try {
      const detail = await source.hostUpdatesChangelog(name);
      changelogs = { ...changelogs, [name]: { loading: false, data: detail, error: '' } };
    } catch (err) {
      changelogs = { ...changelogs, [name]: { loading: false, data: null, error: err?.message || 'Could not load changelog.' } };
    }
  }

  function fmtWhen(ms) {
    if (!ms) return 'NEVER';
    return new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }).toUpperCase();
  }

  function fmtCommitDate(iso) {
    if (!iso) return '';
    const d = new Date(iso);
    return Number.isNaN(d.getTime()) ? iso : d.toLocaleDateString(undefined, { year: 'numeric', month: 'short', day: 'numeric' });
  }

  $effect(() => {
    const from = source;
    untrack(() => {
      data = null;
      problem = '';
      expanded = '';
      changelogs = {};
      if (from) load();
    });
    return () => stopPoll();
  });
</script>

{#snippet stat(label, value, sub = '', tone = 'text-white')}
  <div class="glass p-4">
    <p class="micro text-text-faint">{label}</p>
    <p class="mt-2 truncate text-[22px] font-black leading-none tabular-nums {tone}">{value}</p>
    {#if sub}<p class="micro mt-2 truncate text-text-faint">{sub}</p>{/if}
  </div>
{/snippet}

{#if problem && !data}
  <p class="text-[13px] text-chiral">{problem}</p>
{:else if !data}
  <p class="micro flex items-center gap-2 text-text-faint"><LoaderCircle class="h-3.5 w-3.5 animate-spin text-chiral" /> READING UPDATE STATUS…</p>
{:else if !data.available}
  <Notice icon={RefreshCw} title="UPDATES HELPER NOT SET UP YET">
    {data.reason} Install <code class="font-mono text-white">castle-updates.socket</code> and <code class="font-mono text-white">castle-updates</code> from <code class="font-mono text-white">os/tools/castle/box</code>.
  </Notice>
{:else}
  <div class="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
    {@render stat('UPDATE POLICY', data.autoEnabled ? 'AUTO 06:20' : 'EXPLICIT ONLY', data.autoEnabled ? 'UNATTENDED DAILY TIMER ON' : 'ONLY ON YOUR COMMAND', data.autoEnabled ? 'text-chiral' : 'text-live')}
    {@render stat('PENDING UPDATES', String(packages.length), packages.length ? `${systemCount} KERNEL/CORE · ${fmtSize(totalDownload)} DOWNLOAD` : 'SYSTEM IS CURRENT', packages.length ? 'text-chiral' : 'text-live')}
    {@render stat('KERNEL', data.kernelRunning || '—', data.kernelsInstalled?.join(' · ').toUpperCase() || '', data.rebootNow ? 'text-chiral' : 'text-white')}
    {@render stat('LAST CHECKED', fmtWhen(data.checkedAt), data.rebootNow ? 'REBOOT NEEDED FOR NEW KERNEL' : 'ON-DEMAND CHECK ONLY')}
  </div>

  {#if data.rebootNow}
    <div class="glass mt-3 flex items-start gap-3 border-chiral/60 p-4">
      <TriangleAlert class="mt-0.5 h-5 w-5 shrink-0 text-chiral" />
      <p class="text-[13px] text-white">A newer kernel is installed on disk than the one currently running ({data.kernelRunning}). Reboot when convenient to switch to it.</p>
    </div>
  {/if}

  <div class="glass mt-3 flex flex-wrap items-center gap-2 p-3">
    <button
      class="micro expo t-hover flex h-10 items-center gap-2 border border-chiral/60 px-4 font-bold text-white hover:bg-chiral hover:text-black disabled:opacity-40"
      disabled={jobRunning || !!busyAction}
      onclick={runCheck}
    >
      <RefreshCw class="h-3.5 w-3.5 {jobRunning && job?.kind === 'check' || busyAction === 'check' ? 'animate-spin' : ''}" />
      {jobRunning && job?.kind === 'check' ? 'CHECKING MIRRORS…' : 'CHECK FOR UPDATES'}
    </button>

    <button
      class="micro expo t-hover flex h-10 items-center gap-2 bg-chiral px-4 font-bold text-black disabled:opacity-40"
      disabled={jobRunning || !!busyAction || packages.length === 0}
      onclick={runApply}
    >
      {#if jobRunning && job?.kind === 'apply'}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Download class="h-4 w-4" />{/if}
      {jobRunning && job?.kind === 'apply' ? 'INSTALLING…' : `INSTALL ALL (${packages.length})`}
    </button>

    <button
      class="micro expo t-hover ml-auto flex h-10 items-center gap-2 border border-hairline px-3 font-bold text-text-dim hover:border-chiral/60 hover:text-white disabled:opacity-40"
      disabled={jobRunning || !!busyAction}
      onclick={togglePolicy}
    >
      <ShieldCheck class="h-3.5 w-3.5 {data.autoEnabled ? 'text-chiral' : 'text-live'}" />
      {data.autoEnabled ? 'SWITCH TO EXPLICIT ONLY' : 'AUTO-UPDATES: OFF'}
    </button>
  </div>

  {#if job}
    <section class="glass mt-3 p-4">
      <p class="micro {job.state === 'failed' ? 'text-chiral' : job.state === 'running' ? 'text-chiral' : 'text-live'}">
        {job.kind === 'apply' ? 'INSTALL' : 'CHECK'} · {job.state.toUpperCase()}{#if job.summary} · {job.summary.toUpperCase()}{/if} · BY {job.by.toUpperCase()}
      </p>
      {#if job.lines?.length}
        <pre class="mt-2 max-h-60 overflow-auto whitespace-pre-wrap border border-hairline-faint bg-black/40 p-3 font-mono text-[11.5px] leading-relaxed text-white/80">{job.lines.slice(-80).join('\n')}</pre>
      {/if}
    </section>
  {/if}

  <p class="micro mt-6 text-text-faint">COMING IN · CLICK ANY PACKAGE FOR ITS CHANGELOG</p>
  <div class="glass mt-2 flex flex-wrap items-center gap-2 p-3">
    <label class="flex h-10 min-w-[12rem] flex-1 items-center gap-2 border border-hairline px-3 focus-within:border-chiral/60">
      <Search class="h-4 w-4 shrink-0 text-text-faint" />
      <input class="min-w-0 flex-1 bg-transparent text-[14px] text-white outline-none placeholder:text-text-faint" placeholder="Filter packages, versions, descriptions" bind:value={query} />
      {#if query}
        <button aria-label="Clear filter" onclick={() => (query = '')}><X class="h-4 w-4 text-text-dim" /></button>
      {/if}
    </label>
    {#each FILTERS as f (f.id)}
      <button
        class="micro h-10 border px-3 font-bold transition-colors {filter === f.id ? 'border-chiral bg-chiral-dim text-white' : 'border-hairline text-text-dim hover:border-chiral/60'}"
        onclick={() => (filter = f.id)}>{f.label.toUpperCase()}</button
      >
    {/each}
  </div>

  {#if packages.length === 0}
    <div class="glass mt-2 p-5 text-[13px] text-text-dim">
      {data.checkedAt ? 'No pending package updates found on the last check.' : 'No check has been run yet. Click CHECK FOR UPDATES to inspect what is waiting on the mirrors without installing anything.'}
    </div>
  {:else if filtered.length === 0}
    <div class="glass mt-2 p-5 text-[13px] text-text-dim">No pending packages match that filter.</div>
  {:else}
    <div class="mt-2 space-y-1.5">
      {#each filtered as pkg (pkg.name)}
        {@const isOpen = expanded === pkg.name}
        {@const log = changelogs[pkg.name]}
        <article class="glass overflow-hidden">
          <button
            class="flex w-full flex-wrap items-center gap-x-4 gap-y-1.5 px-4 py-3 text-left transition-colors hover:bg-white/[0.03]"
            onclick={() => togglePkg(pkg.name)}
            aria-expanded={isOpen}
          >
            <ChevronDown class="h-4 w-4 shrink-0 text-text-faint transition-transform {isOpen ? '' : '-rotate-90'}" />
            <div class="min-w-[10rem] flex-1">
              <div class="flex flex-wrap items-center gap-2">
                <span class="font-mono text-[14px] font-bold text-white">{pkg.name}</span>
                {#if pkg.category === 'kernel'}<span class="micro border border-chiral/60 px-1.5 py-0.5 text-[10px] text-chiral">KERNEL</span>{/if}
                {#if pkg.category === 'core'}<span class="micro border border-bridge/60 px-1.5 py-0.5 text-[10px] text-bridge">CORE</span>{/if}
                {#if pkg.reboot}<span class="micro text-[10px] text-chiral">REBOOT</span>{/if}
                {#if pkg.reason === 'explicit'}<span class="micro text-[10px] text-live">CHOSEN</span>{/if}
                {#if pkg.repo}<span class="micro text-[10px] text-text-faint">{pkg.repo.toUpperCase()}</span>{/if}
              </div>
              {#if pkg.description}<p class="mt-0.5 truncate text-[12px] text-text-dim">{pkg.description}</p>{/if}
            </div>
            <div class="flex shrink-0 flex-wrap items-center gap-2 font-mono text-[12px] tabular-nums">
              <span class="text-text-dim">{pkg.currentVersion}</span>
              <span class="text-text-faint">→</span>
              <span class="font-bold text-chiral">{pkg.newVersion}</span>
              {#if pkg.downloadBytes}<span class="micro ml-2 text-text-faint">{fmtSize(pkg.downloadBytes)}</span>{/if}
            </div>
          </button>

          {#if isOpen}
            <div class="border-t border-hairline-faint bg-black/30 px-5 py-4 text-[12.5px]">
              {#if log?.loading}
                <p class="micro flex items-center gap-2 text-text-faint"><LoaderCircle class="h-3.5 w-3.5 animate-spin text-chiral" /> LOADING CHANGELOG & PACKAGING COMMITS…</p>
              {:else if log?.error}
                <p class="text-chiral">{log.error}</p>
              {:else if log?.data}
                {@const d = log.data}
                <div class="flex flex-wrap items-center gap-3 pb-3">
                  {#if d.url}
                    <a class="micro flex items-center gap-1 border border-hairline px-2.5 py-1 text-white hover:border-chiral/60" href={d.url} target="_blank" rel="noopener noreferrer">UPSTREAM <ExternalLink class="h-3 w-3" /></a>
                  {/if}
                  {#if d.archUrl}
                    <a class="micro flex items-center gap-1 border border-hairline px-2.5 py-1 text-white hover:border-chiral/60" href={d.archUrl} target="_blank" rel="noopener noreferrer">ARCH PACKAGE <ExternalLink class="h-3 w-3" /></a>
                  {/if}
                  {#if d.gitlabUrl}
                    <a class="micro flex items-center gap-1 border border-hairline px-2.5 py-1 text-white hover:border-chiral/60" href={d.gitlabUrl} target="_blank" rel="noopener noreferrer">GITLAB COMMITS <ExternalLink class="h-3 w-3" /></a>
                  {/if}
                  {#if d.buildDate}<span class="micro text-text-faint">BUILT {d.buildDate.toUpperCase()}</span>{/if}
                </div>

                {#if d.commits?.length}
                  <p class="micro mb-2 text-text-faint">RECENT ARCH PACKAGING CHANGES ({d.pkgbase.toUpperCase()})</p>
                  <ul class="space-y-1.5 border-l border-hairline pl-3">
                    {#each d.commits as c (c.id)}
                      <li class="flex flex-wrap items-baseline gap-x-3 gap-y-0.5">
                        <span class="font-mono text-[11px] text-chiral">{c.id}</span>
                        <span class="text-white">{c.title}</span>
                        {#if c.date}<span class="micro text-text-faint">{fmtCommitDate(c.date)}</span>{/if}
                        {#if c.url}<a class="micro text-bridge hover:underline" href={c.url} target="_blank" rel="noopener noreferrer">DIFF</a>{/if}
                      </li>
                    {/each}
                  </ul>
                {:else if d.commitsError}
                  <p class="text-text-dim">{d.commitsError}</p>
                {/if}

                {#if d.localChangelog}
                  <p class="micro mt-4 mb-1 text-text-faint">PACKAGE CHANGELOG</p>
                  <pre class="max-h-48 overflow-auto whitespace-pre-wrap border border-hairline-faint bg-black/40 p-3 font-mono text-[11px] text-white/75">{d.localChangelog}</pre>
                {/if}
              {/if}
            </div>
          {/if}
        </article>
      {/each}
    </div>
  {/if}

  {#if data.history?.length}
    <p class="micro mt-6 flex items-center gap-2 text-text-faint"><Clock class="h-3.5 w-3.5" /> UPDATE HISTORY</p>
    <div class="glass mt-2 overflow-x-auto">
      <table class="w-full text-left text-[13px]">
        <thead class="micro text-text-faint">
          <tr><th class="px-3 py-2 font-normal">WHEN</th><th class="px-3 py-2 font-normal">RESULT</th><th class="px-3 py-2 font-normal">SUMMARY</th></tr>
        </thead>
        <tbody>
          {#each data.history as row, i (row.at + i)}
            <tr class="border-t border-hairline-faint">
              <td class="whitespace-nowrap px-3 py-1.5 font-mono text-[12px] text-text-dim">{row.at}</td>
              <td class="whitespace-nowrap px-3 py-1.5 micro {row.status === 'ok' ? 'text-live' : 'text-chiral'}">{row.status.toUpperCase()}</td>
              <td class="px-3 py-1.5 text-white/85">{row.summary}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  {/if}
{/if}
