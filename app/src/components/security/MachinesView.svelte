<!-- MachinesView: Security > Machines. What was installed, updated, removed or set to run on
     the box and on every PC that reports to it (castled/src/watch.rs): when, where, how, by
     whom and why, as far as each machine recorded it. Machines and their keys, a month of
     changes per day, filters, every event opened in full, exports and a check of each
     machine's chain. In the desktop app, this computer can be made to report here. -->
<script>
  import { untrack } from 'svelte';
  import { fly, fade } from 'svelte/transition';
  import { Search, Download, Link2, RefreshCw, X, ChevronDown, Plus, KeyRound, Trash2, Monitor, Server, TriangleAlert, Eye, Copy } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { viewIn } from '../../lib/motion.js';
  import { isDesktopApp, reportThisComputer, reportingState, stopReporting } from '../../lib/box.js';

  let { source } = $props();

  const PAGE = 200;
  const REFRESH_MS = 30_000;
  const TYPING_MS = 350;
  const HASH_SHOWN = 12;
  const RANGES = [
    { id: '24h', label: 'Last 24 hours', ms: 86_400_000 },
    { id: '7d', label: 'Last 7 days', ms: 7 * 86_400_000 },
    { id: '30d', label: 'Last 30 days', ms: 30 * 86_400_000 },
    { id: 'all', label: 'Everything kept', ms: 0 },
  ];
  const KINDS = [
    { id: '', label: 'Every kind' },
    { id: 'install,update,remove,change,failed', label: 'Installs, updates, removals' },
    { id: 'install', label: 'Installs' },
    { id: 'update', label: 'Updates' },
    { id: 'remove', label: 'Removals' },
    { id: 'service,task,startup', label: 'Services, tasks, startup' },
    { id: 'account,admin', label: 'Accounts and admin' },
    { id: 'security,failed', label: 'Threats and failures' },
    { id: 'system', label: 'Restarts and crashes' },
  ];
  const KIND_WORDS = {
    install: 'INSTALLED',
    update: 'UPDATED',
    remove: 'REMOVED',
    change: 'CHANGED',
    failed: 'FAILED',
    service: 'SERVICE',
    task: 'TASK',
    startup: 'STARTUP',
    account: 'ACCOUNT',
    admin: 'ADMIN',
    security: 'THREAT',
    system: 'SYSTEM',
  };
  const INPUT = 'expo t-hover h-10 min-w-0 border border-hairline bg-white/[0.03] px-3 text-[13px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';
  const BUTTON = 'expo t-hover micro flex h-10 items-center justify-center gap-2 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50';

  let range = $state('7d');
  let machine = $state('');
  let kind = $state('');
  let flaggedOnly = $state(false);
  let routine = $state(false);
  let search = $state('');
  let typed = $state('');

  let overview = $state(null);
  let events = $state([]);
  let next = $state(null);
  let loading = $state(false);
  let more = $state(false);
  let problem = $state('');
  let open = $state(null); // the event shown in full
  let verdicts = $state({}); // machine id -> the last chain check
  let checking = $state('');
  let exporting = $state('');
  let adding = $state(false);
  let newName = $state('');
  let added = $state(null); // { machine, key } just made: the key is shown once
  let reporting = $state(null); // this computer's reporting, in the desktop app
  let busy = $state('');

  const rangeOf = $derived(RANGES.find((r) => r.id === range) || RANGES[1]);
  const filter = $derived({ machine, kind, flagged: flaggedOnly, routine, q: typed.trim() });
  const machines = $derived(overview?.machines || []);
  const days = $derived(overview?.days || []);
  const peak = $derived(Math.max(1, ...days.map((d) => d.install + d.update + d.remove + d.other)));
  const week = $derived(days.slice(-7).reduce((sum, d) => sum + d.install + d.update + d.remove, 0));
  const flaggedWeek = $derived(machines.reduce((sum, m) => sum + m.flagged, 0));
  const lastLook = $derived(Math.max(0, ...machines.map((m) => m.lastLook)));
  const box = $derived(machines.find((m) => m.this));
  const canReport = $derived(isDesktopApp() && !store.isDemo && !!store.boxUrl);

  const when = (ms) => new Date(ms).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'medium' });
  const shortWhen = (ms) =>
    Date.now() - ms < 86_400_000
      ? new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
      : new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  const dayLabel = (ms) => new Date(ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric' });
  const ago = (ms) => {
    if (!ms) return 'never';
    const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
    if (s < 90) return 'just now';
    if (s < 5400) return `${Math.round(s / 60)} min ago`;
    if (s < 129_600) return `${Math.round(s / 3600)} h ago`;
    return `${Math.round(s / 86_400)} days ago`;
  };
  const num = (n) => (n ?? 0).toLocaleString();
  const windowed = () => ({ ...filter, from: rangeOf.ms ? Date.now() - rangeOf.ms : '' });
  const timeOf = (e) => (e.after ? `between ${when(e.after)} and ${when(e.at)}` : when(e.at));
  const versions = (e) => (e.from && e.to ? `${e.from} → ${e.to}` : e.to || e.from || '');
  const kindTone = (e) => (e.flag && !e.routine ? 'text-chiral' : e.kind === 'remove' ? 'text-bridge' : e.kind === 'install' ? 'text-live' : 'text-text-faint');

  async function loadOverview(from) {
    if (!from?.watch) return;
    try {
      overview = await from.watch();
    } catch (err) {
      problem = err?.message || 'Machines could not be read';
    }
  }

  async function loadEvents(from, keep = false) {
    if (!from?.watchEvents) return;
    if (keep) more = true;
    else loading = true;
    try {
      const page = await from.watchEvents({ ...windowed(), limit: PAGE, before: keep ? next : '' });
      events = keep ? [...events, ...page.events] : page.events;
      next = page.next;
      problem = '';
    } catch (err) {
      problem = err?.message || 'The events could not be read';
    } finally {
      loading = false;
      more = false;
    }
  }

  async function lookNow() {
    busy = 'look';
    try {
      await source.watchCheck();
      store.toast('The box is looking at itself. New events show up in a minute or so.');
      setTimeout(() => {
        loadOverview(source);
        loadEvents(source);
      }, 15_000);
    } catch (err) {
      store.toast(err?.message || 'The box could not look');
    } finally {
      busy = '';
    }
  }

  async function verify(m) {
    checking = m.id;
    try {
      const verdict = await source.watchVerify(m.id);
      verdicts = { ...verdicts, [m.id]: verdict };
      store.toast(verdict.intact ? `${m.name}: chain intact, ${num(verdict.events)} events` : `${m.name}: chain broken at event ${verdict.brokenAt}`);
    } catch (err) {
      store.toast(err?.message || 'Could not check the chain');
    } finally {
      checking = '';
    }
  }

  async function addMachine(event) {
    event?.preventDefault();
    const name = newName.trim();
    if (!name) return;
    busy = 'add';
    try {
      added = await source.watchMachineAdd(name);
      newName = '';
      adding = false;
      await loadOverview(source);
    } catch (err) {
      store.toast(err?.message || 'The machine could not be added');
    } finally {
      busy = '';
    }
  }

  async function rekey(m) {
    const yes = await ask(`Make a new key for ${m.name}? The key it has now stops working at once; the new one goes into Castle on that computer.`, { yes: 'Make a new key' });
    if (!yes) return;
    try {
      const { key } = await source.watchMachineRekey(m.id);
      added = { machine: m, key };
    } catch (err) {
      store.toast(err?.message || 'No new key was made');
    }
  }

  async function remove(m) {
    const yes = await ask(`Stop watching ${m.name}? Its key stops working, and everything the box kept about it is deleted, its chain included.`, { yes: 'Stop watching', danger: true });
    if (!yes) return;
    try {
      await source.watchMachineRemove(m.id);
      if (machine === m.id) machine = '';
      await loadOverview(source);
      await loadEvents(source);
    } catch (err) {
      store.toast(err?.message || 'The machine was not removed');
    }
  }

  async function reportHere(key) {
    busy = 'report';
    try {
      reporting = await reportThisComputer(store.boxUrl, key);
      store.toast('This computer now reports to this box while Castle is open.');
      setTimeout(() => loadOverview(source), 20_000);
    } catch (err) {
      store.toast(err?.message || String(err) || 'This computer could not be set to report');
    } finally {
      busy = '';
    }
  }

  async function reportOff() {
    try {
      await stopReporting();
      reporting = await reportingState();
    } catch (err) {
      store.toast(err?.message || String(err));
    }
  }

  async function copy(text) {
    try {
      await navigator.clipboard.writeText(text);
      store.toast('Copied');
    } catch {
      store.toast('Copy did not work here; select the key and copy it by hand');
    }
  }

  async function exportAs(format) {
    exporting = format;
    try {
      const blob = await source.watchExport(windowed(), format);
      const a = document.createElement('a');
      a.href = URL.createObjectURL(blob);
      a.download = `castle-machines-${new Date().toISOString().slice(0, 16).replace(/[-:T]/g, '')}.${format}`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(a.href), 10_000);
    } catch (err) {
      store.toast(err?.message || 'The events could not be written out');
    } finally {
      exporting = '';
    }
  }

  $effect(() => {
    const latest = search;
    const timer = setTimeout(() => (typed = latest), TYPING_MS);
    return () => clearTimeout(timer);
  });

  $effect(() => {
    const from = source;
    untrack(() => loadOverview(from));
    const timer = setInterval(() => loadOverview(from), REFRESH_MS);
    return () => clearInterval(timer);
  });

  $effect(() => {
    const from = source;
    void filter;
    void rangeOf;
    untrack(() => {
      open = null;
      loadEvents(from);
    });
    const timer = setInterval(() => events.length <= PAGE && !open && loadEvents(from), REFRESH_MS);
    return () => clearInterval(timer);
  });

  $effect(() => {
    if (!canReport) return;
    reportingState()
      .then((state) => (reporting = state))
      .catch(() => (reporting = null));
  });
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && (open = null)} />

{#snippet stat(label, value, tone, hint)}
  <div class="glass min-w-0 p-4">
    <p class="micro truncate text-text-faint">{label}</p>
    <p class="mt-2 truncate text-[28px] font-black leading-none tabular-nums sm:text-[34px] {tone}">{value}</p>
    {#if hint}<p class="micro mt-1.5 truncate text-text-faint">{hint}</p>{/if}
  </div>
{/snippet}

{#snippet field(label, value, mono = false)}
  {#if value !== '' && value != null}
    <div class="grid grid-cols-[6.5rem_1fr] gap-3 border-b border-hairline-faint py-1.5 last:border-0">
      <dt class="micro pt-0.5 text-text-faint">{label}</dt>
      <dd class="min-w-0 whitespace-pre-wrap break-words text-[13px] text-white {mono ? 'font-mono text-[12px]' : ''}">{value}</dd>
    </div>
  {/if}
{/snippet}

<div class="grid grid-cols-2 gap-3 lg:grid-cols-4">
  {@render stat('MACHINES', num(machines.length), 'text-white', `${machines.filter((m) => Date.now() - m.lastLook < 3_600_000).length} looked at in the last hour`)}
  {@render stat('CHANGES · 7 D', num(week), 'text-white', 'installs, updates and removals')}
  {@render stat('WORTH A LOOK · 7 D', num(flaggedWeek), flaggedWeek ? 'text-chiral' : 'text-white', flaggedWeek ? 'new services, startup entries, silent updates' : 'nothing stood out')}
  {@render stat('LAST LOOK', lastLook ? ago(lastLook) : '—', 'text-white', overview ? `every ${Math.round((overview.lookEvery || 900_000) / 60_000)} min` : '')}
</div>

<div class="glass mt-3 p-4">
  <div class="flex items-baseline justify-between gap-3">
    <p class="micro text-text-faint">CHANGES PER DAY · ALL MACHINES</p>
    <p class="micro flex flex-wrap items-center justify-end gap-3 text-text-faint">
      <span class="flex items-center gap-1.5"><span class="inline-block h-2 w-2 bg-[var(--color-live)]"></span>INSTALLED</span>
      <span class="flex items-center gap-1.5"><span class="inline-block h-2 w-2 bg-white/40"></span>UPDATED</span>
      <span class="flex items-center gap-1.5"><span class="inline-block h-2 w-2 bg-[var(--color-bridge)]"></span>REMOVED</span>
      <span class="flex items-center gap-1.5"><span class="inline-block h-2 w-2 bg-white/15"></span>OTHER</span>
      <span class="flex items-center gap-1.5"><span class="inline-block h-2 w-2 bg-chiral"></span>WORTH A LOOK</span>
    </p>
  </div>
  {#if days.length}
    <svg class="mt-3 block h-24 w-full" viewBox="0 0 {days.length * 10} 64" preserveAspectRatio="none" role="img" aria-label="Changes per day">
      {#each days as d, i (d.at)}
        {@const parts = [
          { n: d.install, cls: 'fill-[var(--color-live)]' },
          { n: d.update, cls: 'fill-white/40' },
          { n: d.remove, cls: 'fill-[var(--color-bridge)]' },
          { n: d.other, cls: 'fill-white/15' },
        ]}
        {@const total = d.install + d.update + d.remove + d.other}
        <g>
          <title>{dayLabel(d.at)}: {d.install} installed, {d.update} updated, {d.remove} removed, {d.other} other{d.flagged ? `, ${d.flagged} worth a look` : ''}</title>
          <rect x={i * 10 + 1} y="0" width="8" height="64" fill="transparent" />
          {#if total}
            {#each parts as part, p (p)}
              {@const below = parts.slice(0, p).reduce((s, x) => s + x.n, 0)}
              {#if part.n}<rect x={i * 10 + 1} y={60 - ((below + part.n) / peak) * 58} width="8" height={(part.n / peak) * 58} class={part.cls} />{/if}
            {/each}
          {:else}
            <rect x={i * 10 + 1} y="59" width="8" height="1" class="fill-white/10" />
          {/if}
          {#if d.flagged}<rect x={i * 10 + 1} y="62" width="8" height="2" class="fill-[var(--color-chiral)]" />{/if}
        </g>
      {/each}
    </svg>
    <div class="micro mt-1.5 flex justify-between text-text-faint">
      <span>{dayLabel(days[0].at)}</span>
      <span class="hidden sm:inline">{dayLabel(days[Math.floor(days.length / 2)].at)}</span>
      <span>TODAY</span>
    </div>
  {:else}
    <p class="mt-3 text-[13px] text-text-dim">Reading.</p>
  {/if}
</div>

<div class="mt-3 grid gap-3 lg:grid-cols-3">
  {#each machines as m (m.id)}
    {@const verdict = verdicts[m.id]}
    <div class="glass flex min-w-0 flex-col p-4 {machine === m.id ? 'border-chiral/60' : ''}">
      <button class="flex min-w-0 items-start gap-3 text-left" onclick={() => (machine = machine === m.id ? '' : m.id)} title={machine === m.id ? 'Show every machine' : 'Show only this machine'}>
        {#if m.this}<Server class="mt-0.5 h-5 w-5 shrink-0 text-text-faint" />{:else}<Monitor class="mt-0.5 h-5 w-5 shrink-0 text-text-faint" />{/if}
        <span class="min-w-0 flex-1">
          <span class="block truncate text-[15px] font-bold text-white">{m.name}</span>
          <span class="block truncate text-[12px] text-text-dim">{m.system || 'Has not reported yet'}</span>
        </span>
        {#if m.flagged}<span class="micro shrink-0 text-chiral">{m.flagged} TO LOOK AT</span>{/if}
      </button>
      <dl class="mt-3 grid grid-cols-3 gap-2 text-[12px]">
        <div><dt class="micro text-text-faint">LOOKED</dt><dd class="truncate text-white">{ago(m.lastLook)}</dd></div>
        <div><dt class="micro text-text-faint">EVENTS</dt><dd class="tabular-nums text-white">{num(m.events)}</dd></div>
        <div><dt class="micro text-text-faint">{m.this ? 'ACCOUNT' : 'PROGRAMS'}</dt><dd class="truncate text-white">{m.this ? m.account || '—' : num(m.programs)}</dd></div>
      </dl>
      {#if m.lastProblem}<p class="mt-2 flex items-start gap-1.5 text-[12px] text-chiral"><TriangleAlert class="mt-0.5 h-3.5 w-3.5 shrink-0" />{m.lastProblem}</p>{/if}
      {#each m.notes as note (note)}<p class="mt-2 text-[12px] leading-snug text-text-faint">{note}</p>{/each}
      {#if verdict}
        <p class="micro mt-2 flex items-center gap-1.5 {verdict.intact ? 'text-live' : 'text-chiral'}" title={verdict.head}>
          <Link2 class="h-3.5 w-3.5" />{verdict.intact ? `CHAIN INTACT · ${num(verdict.events)}` : `CHAIN BROKEN AT ${verdict.brokenAt}`}
        </p>
      {/if}
      <div class="mt-auto flex flex-wrap gap-2 pt-3">
        {#if m.this}
          <button class="{BUTTON} h-9" disabled={busy === 'look' || overview?.looking || !!overview?.unavailable} onclick={lookNow} title={overview?.unavailable || 'Look now instead of at the next turn'}>
            <RefreshCw class="h-3.5 w-3.5 {overview?.looking ? 'animate-spin' : ''}" />{overview?.looking ? 'LOOKING' : 'LOOK NOW'}
          </button>
        {/if}
        <button class="{BUTTON} h-9" disabled={checking === m.id} onclick={() => verify(m)}><Link2 class="h-3.5 w-3.5" />{checking === m.id ? 'CHECKING' : 'CHECK CHAIN'}</button>
        {#if !m.this}
          <button class="{BUTTON} h-9 px-2.5" onclick={() => rekey(m)} title="New key" aria-label="New key for {m.name}"><KeyRound class="h-3.5 w-3.5" /></button>
          <button class="{BUTTON} h-9 px-2.5" onclick={() => remove(m)} title="Stop watching" aria-label="Stop watching {m.name}"><Trash2 class="h-3.5 w-3.5" /></button>
        {/if}
      </div>
    </div>
  {/each}

  <div class="glass flex min-w-0 flex-col p-4">
    <p class="flex items-center gap-2 text-[15px] font-bold text-white"><Plus class="h-4 w-4 text-text-faint" /> Watch another computer</p>
    <p class="mt-1 text-[12px] leading-relaxed text-text-dim">
      The box gives it a key of its own, which can send that computer's events here and do nothing else. Castle on that computer sends them
      every 15 minutes while it is open, with its icon in the tray.
    </p>
    {#if adding}
      <form class="mt-3 flex gap-2" onsubmit={addMachine}>
        <!-- svelte-ignore a11y_autofocus -->
        <input bind:value={newName} class="{INPUT} min-w-0 flex-1" placeholder="Its name, like Laptop" aria-label="Name" maxlength="60" autofocus />
        <button class={BUTTON} disabled={busy === 'add' || !newName.trim()}>ADD</button>
      </form>
    {:else}
      <button class="{BUTTON} mt-auto self-start" onclick={() => (adding = true)}><Plus class="h-3.5 w-3.5" /> ADD A COMPUTER</button>
    {/if}
    {#if reporting?.on}
      <div class="mt-3 border border-hairline p-3 text-[12px] leading-relaxed text-text-dim">
        <p class="micro text-live">THIS COMPUTER REPORTS TO {reporting.box}</p>
        <p class="mt-1">Last sent {ago(reporting.lastReport)}{reporting.lastProblem ? ` · ${reporting.lastProblem}` : ''}</p>
        <button class="micro mt-2 text-text-faint underline hover:text-white" onclick={reportOff}>STOP REPORTING</button>
      </div>
    {/if}
  </div>
</div>

<div class="glass mt-3 p-4">
  <div class="grid grid-cols-2 gap-2 sm:flex sm:flex-wrap sm:items-center">
    <select bind:value={range} class="{INPUT} bg-panel-solid" aria-label="Time">
      {#each RANGES as r (r.id)}<option value={r.id}>{r.label}</option>{/each}
    </select>
    <select bind:value={machine} class="{INPUT} bg-panel-solid sm:max-w-[14rem]" aria-label="Machine">
      <option value="">Every machine</option>
      {#each machines as m (m.id)}<option value={m.id}>{m.name}</option>{/each}
    </select>
    <select bind:value={kind} class="{INPUT} bg-panel-solid" aria-label="Kind">
      {#each KINDS as k (k.id)}<option value={k.id}>{k.label}</option>{/each}
    </select>
    <label class="relative col-span-2 flex items-center sm:min-w-[12rem] sm:flex-1">
      <Search class="pointer-events-none absolute left-3 h-3.5 w-3.5 text-text-faint" />
      <input bind:value={search} class="{INPUT} w-full pl-8" placeholder="Search names, versions, folders, accounts" aria-label="Search" spellcheck="false" autocomplete="off" />
    </label>
    <button onclick={() => (flaggedOnly = !flaggedOnly)} aria-pressed={flaggedOnly} class="{BUTTON} {flaggedOnly ? 'border-chiral bg-chiral text-black' : ''}">
      <Eye class="h-3.5 w-3.5" /> WORTH A LOOK
    </button>
    <button onclick={() => (routine = !routine)} aria-pressed={routine} class="{BUTTON} {routine ? 'border-white/60' : 'text-text-dim'}" title="Virus definitions, winget's catalogue, shutting down">
      {routine ? 'ROUTINE SHOWN' : 'ROUTINE HIDDEN'}
    </button>
    {#if machine || kind || flaggedOnly || search}
      <button
        onclick={() => {
          machine = '';
          kind = '';
          flaggedOnly = false;
          search = '';
        }}
        class="{BUTTON} text-text-dim"
      >
        <X class="h-3.5 w-3.5" /> CLEAR
      </button>
    {/if}
  </div>
</div>

<div class="glass mt-3 p-2 sm:p-4">
  {#if problem}<p class="p-2 text-[13px] text-chiral">{problem}</p>{/if}
  <table class="w-full table-fixed text-left text-[13px]">
    <thead class="micro text-text-faint">
      <tr>
        <th class="w-[5.5rem] pb-2 pr-2 font-normal sm:w-[8.5rem]">WHEN</th>
        <th class="hidden pb-2 pr-3 font-normal md:table-cell md:w-[11rem]">MACHINE</th>
        <th class="w-[5.5rem] pb-2 pr-2 font-normal">WHAT</th>
        <th class="pb-2 pr-2 font-normal"></th>
        <th class="hidden pb-2 font-normal lg:table-cell lg:w-[11rem]">RECORDED BY</th>
      </tr>
    </thead>
    <tbody>
      {#each events as e (`${e.machine}:${e.seq}`)}
        <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
        <tr class="cursor-pointer border-t border-hairline-faint align-top hover:bg-white/[0.03] {e.routine ? 'opacity-60' : ''}" onclick={() => (open = e)}>
          <td class="whitespace-nowrap py-1.5 pr-2 text-[12px] tabular-nums text-text-dim" title={timeOf(e)}>{e.after ? '≤ ' : ''}{shortWhen(e.at)}</td>
          <td class="hidden truncate py-1.5 pr-3 text-text-dim md:table-cell">{e.machineName}</td>
          <td class="micro py-1.5 pr-2 pt-2 {kindTone(e)}">{KIND_WORDS[e.kind] || e.kind}</td>
          <td class="min-w-0 py-1.5 pr-2">
            <button class="block w-full truncate text-left" onclick={(ev) => { ev.stopPropagation(); open = e; }}>
              <span class="text-white">{e.what}</span>{#if versions(e)}<span class="ml-2 font-mono text-[12px] text-text-dim">{versions(e)}</span>{/if}
            </button>
            {#if e.flag && !e.routine}<p class="truncate text-[11px] text-chiral">{e.flag}</p>{/if}
            <p class="truncate text-[11px] text-text-faint lg:hidden">{e.source}<span class="md:hidden"> · {e.machineName}</span></p>
          </td>
          <td class="hidden truncate py-1.5 text-text-dim lg:table-cell">{e.source}</td>
        </tr>
      {:else}
        <tr><td colspan="5" class="py-6 text-center text-text-dim">{loading ? 'Reading.' : machines.some((m) => m.lastLook) ? 'Nothing matches.' : 'No look has run yet. The box looks at itself a minute after it starts.'}</td></tr>
      {/each}
    </tbody>
  </table>
  {#if next}
    <button disabled={more} onclick={() => loadEvents(source, true)} class="{BUTTON} mx-auto mt-3 h-9 px-4">
      <ChevronDown class="h-3.5 w-3.5" /> {more ? 'READING' : 'SHOW OLDER'}
    </button>
  {/if}
</div>

<div class="mt-3 flex flex-wrap gap-2">
  {#each ['csv', 'jsonl'] as format (format)}
    <button disabled={!!exporting} onclick={() => exportAs(format)} class="{BUTTON} px-4">
      <Download class="h-3.5 w-3.5" /> {exporting === format ? 'WRITING' : format.toUpperCase()}
    </button>
  {/each}
</div>
<p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
  Each look only reads. On Windows it reads Windows Installer, Windows Update, app packages, new services, restarts and crashes, Microsoft
  Defender and Google's updater log (the only record of a Chrome update anywhere on a PC), then lists the programs, apps, services,
  scheduled tasks and startup entries and compares them with the last look. On the box it reads pacman's or dpkg's log and what was run
  with sudo, and compares its services, timers, unit files, crontabs, accounts, sudo rules and SSH keys. A time marked ≤ is when the change
  was noticed: nothing logged it, so it happened between that look and the one before. "Why" is what the machine recorded, put in plain
  words; where it recorded nothing, Castle says so rather than guess. Each machine's events carry the fingerprint of the one before, so
  changing or removing one breaks its chain. Not seen: Windows sign-ins and which program started which (they need Castle to run as an
  administrator), and anything that changes files while logging nothing and appearing in no list. Phones are not watched here.
</p>

{#if added}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div class="fixed inset-0 z-50 flex items-end justify-center bg-black/70 p-0 sm:items-center sm:p-6" transition:fade={{ duration: 120 }} role="presentation">
    <div in:fly={viewIn()} class="glass max-h-[85vh] w-full max-w-xl overflow-y-auto p-4" role="dialog" aria-modal="true" aria-label="Key for {added.machine.name}">
      <p class="micro text-text-faint">KEY FOR {added.machine.name.toUpperCase()} · SHOWN ONCE</p>
      <div class="mt-2 flex items-center gap-2">
        <code class="min-w-0 flex-1 select-all break-all border border-hairline bg-white/[0.03] p-2 font-mono text-[12px] text-white">{added.key}</code>
        <button class="{BUTTON} h-9 px-2.5" onclick={() => copy(added.key)} aria-label="Copy the key"><Copy class="h-3.5 w-3.5" /></button>
      </div>
      <p class="mt-3 text-[13px] leading-relaxed text-text-dim">The box keeps only a fingerprint of it, so it cannot be shown again. A new key can be made any time.</p>
      {#if canReport}
        <p class="mt-3 text-[13px] leading-relaxed text-white">Is this the computer you are using now?</p>
        <button class="{BUTTON} mt-2" disabled={busy === 'report'} onclick={async () => { await reportHere(added.key); added = null; }}>
          <Monitor class="h-3.5 w-3.5" /> {busy === 'report' ? 'SETTING UP' : 'THIS COMPUTER REPORTS HERE'}
        </button>
      {/if}
      <p class="mt-4 text-[13px] leading-relaxed text-text-dim">
        For another computer, the easy way is to do this from that computer: open the Castle desktop app there, connect it to this box, add
        it here in Security › Machines and choose “This computer reports here”. Or, with Castle's <span class="font-mono">castled</span> on
        that computer, from a command line there:
      </p>
      <pre class="mt-2 whitespace-pre-wrap break-all border border-hairline p-2 font-mono text-[11px] text-text-dim">set CASTLE_WATCH_KEY={added.key}
castled watch-report --box {store.boxUrl || 'https://your-box'}</pre>
      <div class="mt-4 flex justify-end">
        <button class={BUTTON} onclick={() => (added = null)}>DONE</button>
      </div>
    </div>
  </div>
{/if}

{#if open}
  <!-- svelte-ignore a11y_click_events_have_key_events -->
  <div class="fixed inset-0 z-50 flex items-end justify-center bg-black/70 p-0 sm:items-center sm:p-6" transition:fade={{ duration: 120 }} onclick={(ev) => ev.target === ev.currentTarget && (open = null)} role="presentation">
    <div in:fly={viewIn()} class="glass max-h-[85vh] w-full max-w-2xl overflow-y-auto p-4" role="dialog" aria-modal="true" aria-label={open.what}>
      <div class="flex items-start gap-3">
        <div class="min-w-0 flex-1">
          <p class="micro {kindTone(open)}">{KIND_WORDS[open.kind] || open.kind} · {open.machineName.toUpperCase()} · EVENT {open.seq}</p>
          <p class="mt-1 break-words text-[15px] font-bold text-white">{open.what}{#if versions(open)}<span class="ml-2 font-mono text-[13px] font-normal text-text-dim">{versions(open)}</span>{/if}</p>
          {#if open.flag}<p class="mt-1 text-[13px] {open.routine ? 'text-text-dim' : 'text-chiral'}">{open.flag}</p>{/if}
        </div>
        <button onclick={() => (open = null)} class="expo t-hover flex h-9 w-9 shrink-0 items-center justify-center border border-hairline text-white hover:border-chiral/60" aria-label="Close">
          <X class="h-4 w-4" />
        </button>
      </div>
      <dl class="mt-3">
        {@render field('WHEN', timeOf(open))}
        {@render field('WHERE', [open.machineName, open.where].filter(Boolean).join(' · '))}
        {@render field('HOW', open.how)}
        {@render field('WHY', open.why || 'The machine recorded no reason.')}
        {@render field('WHO', open.who)}
        {@render field('RECORDED BY', open.source)}
        {@render field('DETAIL', open.detail)}
        {@render field('ROUTINE', open.routine ? 'Yes: hidden unless routine events are shown' : '')}
        {@render field('WRITTEN DOWN', when(open.seen))}
        {@render field('FINGERPRINT', open.hash.slice(0, HASH_SHOWN * 2), true)}
        {@render field('FOLLOWS', open.prev.slice(0, HASH_SHOWN * 2), true)}
      </dl>
      <div class="mt-4 flex flex-wrap gap-2">
        <button
          onclick={() => {
            search = open.what;
            open = null;
          }}
          class="{BUTTON} h-9"
        >
          EVERYTHING ABOUT {open.what.length > 28 ? 'THIS' : open.what.toUpperCase()}
        </button>
        <button
          onclick={() => {
            machine = open.machine;
            open = null;
          }}
          class="{BUTTON} h-9"
        >
          ONLY {open.machineName.length > 24 ? 'THIS MACHINE' : open.machineName.toUpperCase()}
        </button>
      </div>
    </div>
  </div>
{/if}
