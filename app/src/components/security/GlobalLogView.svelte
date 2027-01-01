<!-- GlobalLogView: Security > Global log. What happened to the box itself (castled/src/global.rs):
     every start, clean shutdown and power cut (worked out from the system journal, so the
     times nothing was running are in it too), Castle starting and stopping, the wired network
     going and coming back, the 06:20 update window, sign-ins to the box, every change to
     Castle's drives and setup, and everything a person did on the box (each command, word for
     word, and each file they wrote), through Castle or behind its back, and what hosted apps
     (Money24) did in their own accounts. Newest first,
     with the time the box was off shown between its last record and its next start. -->
<script>
  import { logFilters } from '../../lib/global-log.js';
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { RefreshCw, Link2, Power, PlugZap, Wifi, WifiOff, LogIn, Package, Castle as CastleIcon, BellRing, BellOff, FilePen, SquareTerminal, ChevronDown, ChevronRight, LoaderCircle, AppWindow, Hand, Lock, LockOpen } from '@lucide/svelte';
  import ChainBreaks from './ChainBreaks.svelte';
  import SessionRunList from './SessionRunList.svelte';
  import SessionRunsPage from './SessionRunsPage.svelte';
  import { store } from '../../lib/store.svelte.js';
  import { alerts } from '../../lib/alerts.svelte.js';
  import { viewIn } from '../../lib/motion.js';
  import { shell } from '../../lib/shell.svelte.js';

  let { source } = $props();

  const REFRESH_MS = 15_000;
  const LIMIT = 25;
  let search = $state('');
  let query = $state('');
  let date = $state('');
  let page = $state(1);
  let collapsed = $state([]);
  let controls;
  let requestId = 0;
  const pages = $derived(Math.max(1, Math.ceil((data?.total || 0) / LIMIT)));
  $effect(() => {
    const next = search;
    const timer = setTimeout(() => { query = next; }, 300);
    return () => clearTimeout(timer);
  });
  const MONTH_MS = 30 * 86_400_000;
  const GROUPS = [
    { id: '', label: 'Everything' },
    { id: 'touch', label: 'Hands on the box' },
    { id: 'person', label: 'What people did' },
    { id: 'app', label: 'What apps did' },
    { id: 'files', label: 'File changes' },
    { id: 'box', label: 'Box' },
    { id: 'castle', label: 'Castle' },
    { id: 'network', label: 'Network' },
    { id: 'update', label: 'Updates' },
    { id: 'signin', label: 'Sign-ins' },
  ];
  const LABELS = {
    'box.started': 'Box started',
    'box.shutdown': 'Clean shutdown',
    'box.power-lost': 'Went down without shutting down',
    'castle.started': 'Castle started',
    'castle.stopping': 'Castle stopped',
    'stable.waiting': 'An automation needs you',
    'network.lost': 'Network lost',
    'network.back': 'Network back',
    'network.reconnect': 'Reconnecting',
    'network.bounce': 'Network port reset',
    'network.tailscale': 'Tailscale',
    'update.ok': 'Update window',
    'update.failed': 'Update failed',
    'update.rolled-back': 'Update rolled back',
    'update.offline': 'Update skipped, no internet',
    'update.restart': 'Update restarted the box',
    'signin.ssh': 'SSH sign-in',
    'signin.sudo': 'sudo',
    'signin.su': 'su',
    'signin.console': 'Console sign-in',
    'signin.desktop': 'Desktop sign-in',
    'signin.unlock': 'Box screen unlocked',
    'signin.polkit': 'Admin password given',
    'signin.vnc': 'VNC sign-in',
    'signin.other': 'Password accepted',
    'files.changed': 'Files changed, not by Castle',
    'files.by-castle': 'Files changed by Castle',
    'person.ran': 'Command run',
    'person.wrote': 'File written',
    'app.wrote': 'App wrote files',
    'app.ran': 'App ran a program',
    'box.config-changed': "Castle's setup changed",
    'box.castle-changed': 'Castle program changed',
    'box.audit-changed': 'Change watch changed',
    'box.drive-mount': 'Drive mounted or unmounted',
    'touch.usb-in': 'USB plugged in',
    'touch.usb-out': 'USB pulled out',
    'touch.keyboard-in': 'Keyboard plugged in',
    'touch.cable-out': 'Cable pulled',
    'touch.cable-in': 'Cable back in',
    'touch.cable-blip': 'Cable pulled and put back',
    'touch.router-changed': 'Router changed',
    'touch.screen-in': 'Screen plugged in',
    'touch.screen-out': 'Screen unplugged',
    'touch.disk-in': 'Disk added inside',
    'touch.disk-out': 'Disk removed inside',
    'touch.case-opened': 'Case opened',
    'touch.clock-changed': 'Clock moved',
    'touch.power-key': 'Button pressed',
    'touch.knock': 'Knock from the network',
    'touch.while-off': 'Changed while off',
    'touch.seal-ok': 'Seal checked',
    'touch.seal-note': 'Changed, no seal',
    'touch.blocked': 'Blocked by lockdown',
    'touch.lockdown-on': 'Lockdown on',
    'touch.lockdown-off': 'Lockdown off',
    'touch.lockdown-failed': 'Lockdown failed',
  };
  const ICONS = { touch: Hand, files: FilePen, box: Power, castle: CastleIcon, update: Package, signin: LogIn, person: SquareTerminal, app: AppWindow };
  const TONES = { alert: 'text-red-400', notice: 'text-live', warn: 'text-chiral', info: 'text-text-dim' };
  const DOTS = { alert: 'bg-red-400', notice: 'bg-[var(--color-live)]', warn: 'bg-[var(--color-chiral)]', info: 'bg-white/30' };

  let group = $state('');
  let data = $state(null);
  let problem = $state('');
  let loading = $state(false);
  let verdict = $state(null);
  let verifying = $state(false);

  // Lockdown (castled/src/lockdown.rs): the Owner closes the box to anyone standing at it.
  const owner = $derived(shell.me?.id === 'owner');
  let lock = $state(null);
  let locking = $state(false);
  let lockProblem = $state('');
  async function readLock(from) {
    try {
      lock = await from.lockdown();
    } catch {
      lock = null;
    }
  }
  async function setLock(on) {
    if (on === false && !confirm('Open the box again?')) return;
    locking = true;
    lockProblem = '';
    try {
      lock = await source.setLockdown(on);
    } catch (e) {
      lockProblem = e?.message || 'Did not work.';
    } finally {
      locking = false;
    }
  }

  const entries = $derived(data?.entries || []);

  // A sign-in that got in opens to the commands of its session (castled/src/runs.rs): the first
  // few here, all of them on their own page.
  const FIRST_RUNS = 5;
  const opensRuns = (e) => e.action.startsWith('signin.') && !e.action.endsWith('.refused') && e.action !== 'signin.session';
  let openSeq = $state(0);
  let sessions = $state({}); // seq -> { loading } | { error } | SessionRuns
  let fullPage = $state(null); // { entry, session }
  async function toggleRuns(e) {
    if (openSeq === e.seq) {
      openSeq = 0;
      return;
    }
    openSeq = e.seq;
    // Shown at once if read before, then read again: the session may still be going.
    if (!sessions[e.seq] || sessions[e.seq].error) sessions[e.seq] = { loading: true };
    try {
      sessions[e.seq] = await source.globalSession(e.seq);
    } catch (err) {
      sessions[e.seq] = { error: err?.message || 'The commands could not be read' };
    }
  }
  const logDate = new Intl.DateTimeFormat('en-US', { month: '2-digit', day: '2-digit', year: 'numeric' });
  const clock = (ms) => new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  const day = (ms) => new Date(ms).toLocaleDateString(undefined, { weekday: 'long', month: 'long', day: 'numeric', year: 'numeric' });
  /** The time alone today, the day and time before that: short enough for a tile. */
  const short = (ms) =>
    new Date(ms).toDateString() === new Date().toDateString()
      ? new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
      : new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  function span(ms) {
    const minutes = Math.round(ms / 60_000);
    if (minutes < 1) return `${Math.max(1, Math.round(ms / 1000))} seconds`;
    const d = Math.floor(minutes / 1440), h = Math.floor(minutes / 60) % 24, m = minutes % 60;
    const part = (n, w) => `${n} ${w}${n === 1 ? '' : 's'}`;
    if (d) return [part(d, 'day'), h && part(h, 'hour')].filter(Boolean).join(' ');
    if (h) return [part(h, 'hour'), m && part(m, 'minute')].filter(Boolean).join(' ');
    return part(m, 'minute');
  }
  function label(e) {
    if (LABELS[e.action]) return LABELS[e.action];
    if (e.action.endsWith('.refused')) return `${LABELS[e.action.slice(0, -8)] || e.action.slice(0, -8)} refused`;
    return e.action;
  }
  function iconOf(e) {
    if (e.action === 'box.power-lost') return PlugZap;
    if (e.group === 'network') return e.action === 'network.lost' ? WifiOff : Wifi;
    return ICONS[e.group] || Power;
  }

  // The most recent ending of the box, and how often it lost power or its network lately.
  const ended = $derived(data?.summary?.ended ?? entries.find((e) => e.action === 'box.power-lost' || e.action === 'box.shutdown'));
  const restarted = $derived(data?.summary?.restarted != null ? { at: data.summary.restarted } : ended ? entries.find((e) => e.action === 'box.started' && e.at > ended.at) : null);
  const recent = $derived(entries.filter((e) => Date.now() - e.at < MONTH_MS));
  const powerCuts = $derived(data?.summary?.powerCuts ?? recent.filter((e) => e.action === 'box.power-lost').length);
  const drops = $derived(data?.summary?.drops ?? recent.filter((e) => e.action === 'network.lost').length);

  /** The timeline: days, and between a box's end and its next start, how long it was off. */
  const rows = $derived.by(() => {
    const out = [];
    let lastDay = '';
    entries.forEach((e, i) => {
      const d = day(e.at);
      if (d !== lastDay) {
        out.push({ kind: 'day', key: `day-${d}`, text: d });
        lastDay = d;
      }
      if (collapsed.includes(d)) return;
      out.push({ kind: 'entry', key: `e-${e.seq}`, e });
      const older = entries[i + 1];
      if (e.action === 'box.started' && older && (older.action === 'box.power-lost' || older.action === 'box.shutdown')) {
        out.push({ kind: 'off', key: `off-${e.seq}`, ms: e.at - older.at, cut: older.action === 'box.power-lost' });
      }
    });
    return out;
  });

  async function load(target = 1, scroll = false) {
    if (!source?.globalLog) return;
    const id = ++requestId;
    loading = true;
    try {
      const result = await source.globalLog({
        limit: LIMIT, offset: (target - 1) * LIMIT, group,
        snapshot: scroll ? data?.snapshot : undefined,
        ...logFilters(date, query, LABELS),
      });
      if (id !== requestId) return;
      data = result;
      page = target;
      problem = '';
      if (scroll) {
        openSeq = 0;
        controls?.scrollIntoView({ block: 'start' });
      }
    } catch (err) {
      if (id === requestId) problem = err?.message || 'The global log could not be read';
    } finally {
      if (id === requestId) loading = false;
    }
  }
  async function verifyNow() {
    verifying = true;
    try {
      verdict = await source.globalVerify();
      store.toast(verdict.intact ? `Global log intact: ${verdict.entries} entries` : `Global log: ${verdict.summary || `broken at entry ${verdict.brokenAt}`}`);
    } catch (err) {
      store.toast(err?.message || 'Could not check the global log');
    } finally {
      verifying = false;
    }
  }
  $effect(() => {
    const from = source;
    // Filters start a fresh snapshot. Keep historical pages still during polling.
    void group; void query; void date;
    untrack(() => {
      data = null;
      page = 1;
      openSeq = 0;
      problem = '';
      load();
      if (from?.lockdown) readLock(from);
    });
    const stop = every('security.global', () => {
      if (page === 1 && !loading && !date && !query && !openSeq) load();
      if (from?.lockdown) readLock(from);
    }, REFRESH_MS);
    return () => { requestId++; stop(); };
  });
</script>

{#snippet stat(label, value, tone, hint)}
  <div class="glass min-w-0 p-4">
    <p class="micro truncate text-text-faint">{label}</p>
    <p class="mt-2 truncate text-[22px] font-black leading-tight sm:text-[26px] {tone}">{value}</p>
    {#if hint}<p class="micro mt-1.5 text-text-faint">{hint}</p>{/if}
  </div>
{/snippet}

<div class="grid grid-cols-2 gap-3 lg:grid-cols-4">
  {@render stat('BOX UP SINCE', data?.bootedAt ? short(data.bootedAt) : '—', 'text-white', data?.bootedAt ? `for ${span(Date.now() - data.bootedAt)}` : 'not known on this box')}
  {@render stat(
    'LAST TIME IT WENT DOWN',
    ended ? (ended.action === 'box.power-lost' ? 'Power cut' : 'Clean shutdown') : 'Not on record',
    ended?.action === 'box.power-lost' ? 'text-red-400' : 'text-white',
    ended ? `${short(ended.at)}${restarted ? ` · off ${span(restarted.at - ended.at)}` : ''}` : '',
  )}
  {@render stat('POWER CUTS · 30 D', String(powerCuts), powerCuts ? 'text-red-400' : 'text-white', 'went down without shutting down')}
  {@render stat('NETWORK LOST · 30 D', String(drops), drops ? 'text-chiral' : 'text-white', 'the cable or the router went away')}
</div>

{#if owner && lock?.available}
  <div class="glass mt-3 flex items-center gap-3 p-4 {lock.on ? 'border border-red-400/60' : ''}">
    {#if lock.on}<Lock class="h-5 w-5 shrink-0 text-red-400" />{:else}<LockOpen class="h-5 w-5 shrink-0 text-text-faint" />{/if}
    <div class="min-w-0 flex-1">
      <p class="text-[14px] font-bold {lock.on ? 'text-red-400' : 'text-white'}">{lock.on ? `Locked down since ${short(lock.since)}` : 'Lockdown off'}</p>
      <p class="text-[12px] text-text-dim">No USB, console, SSH, screen or power button at the box. Survives restarts.</p>
      {#if lockProblem}<p class="text-[12px] text-chiral">{lockProblem}</p>{/if}
    </div>
    <button
      class="expo t-hover micro h-10 shrink-0 border px-4 {lock.on ? 'border-hairline text-text-dim hover:text-white' : 'border-red-400/70 text-red-400 hover:bg-red-400/10'}"
      disabled={locking}
      onclick={() => setLock(!lock.on)}>{locking ? '…' : lock.on ? 'OPEN' : 'LOCK DOWN'}</button
    >
  </div>
{/if}

{#if alerts.onPhone}
  <div class="glass mt-3 flex items-center gap-3 p-4">
    {#if alerts.phone}<BellRing class="h-4 w-4 shrink-0 text-live" />{:else}<BellOff class="h-4 w-4 shrink-0 text-text-faint" />{/if}
    <div class="min-w-0 flex-1">
      <p class="text-[14px] text-white">Alerts on this phone {alerts.phone ? 'on' : 'off'}</p>
      <p class="text-[12px] text-text-dim">
        Castle keeps a quiet notification while it watches, and tells you when the box shuts down, stops answering, or comes back, even with the app closed.
      </p>
    </div>
    <button class="expo t-hover micro h-9 shrink-0 border border-hairline px-3 text-text-dim hover:text-white" onclick={() => alerts.setPhone(!alerts.phone)}>
      {alerts.phone ? 'TURN OFF' : 'TURN ON'}
    </button>
  </div>
{/if}

{#snippet pager()}
  <nav aria-label="Global log pages" class="flex flex-wrap items-center gap-2 py-3 text-[13px]">
    <span aria-live="polite" class="mr-auto tabular-nums text-text-dim">{(page - 1) * LIMIT + 1}–{Math.min(page * LIMIT, data.total)} of {data.total.toLocaleString()}</span>
    {#each [['First', 1], ['Previous', page - 1], ['Next', page + 1], ['Last', pages]] as [name, target]}
      {#if name === 'Next'}<span class="tabular-nums">Page {page} of {pages}</span>{/if}
      <button class="h-10 border border-hairline px-3 hover:border-chiral disabled:opacity-40" disabled={loading || target < 1 || target > pages || target === page} onclick={() => load(target, true)}>{name}</button>
    {/each}
  </nav>
{/snippet}

<div bind:this={controls} class="glass mt-3 scroll-mt-4 p-4">
  <div class="mb-3 flex flex-wrap items-center gap-2">
    <input type="search" aria-label="Search global log" placeholder="Search events, users, files…" maxlength="160" bind:value={search} class="h-10 min-w-0 flex-1 basis-56 border border-hairline bg-transparent px-3 text-sm" />
    <input type="date" aria-label="Filter by date" bind:value={date} class="h-10 border border-hairline bg-transparent px-3 text-sm [color-scheme:dark]" />
    {#if search || date || group}
      <button class="micro h-10 px-3 text-chiral" onclick={() => { search = query = date = group = ''; }}>CLEAR FILTERS</button>
    {/if}
  </div>
  <div class="flex flex-wrap items-center gap-2">
    {#each GROUPS as g (g.id)}
      <button
        class="expo t-hover micro h-9 border px-3 {group === g.id ? 'border-chiral/60 text-white' : 'border-hairline text-text-dim hover:text-white'}"
        aria-pressed={group === g.id}
        onclick={() => (group = g.id)}>{g.label.toUpperCase()}</button
      >
    {/each}
    <span class="flex-1"></span>
    <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 text-text-dim hover:text-white" onclick={() => load()} disabled={loading}>
      <RefreshCw class="h-3.5 w-3.5 {loading ? 'animate-spin' : ''}" />REFRESH
    </button>
    <button class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 text-text-dim hover:text-white" onclick={verifyNow} disabled={verifying}>
      <Link2 class="h-3.5 w-3.5" />{verifying ? 'CHECKING' : 'CHECK THE CHAIN'}
    </button>
  </div>
  {#if verdict}
    <p class="micro mt-2 {verdict.intact ? 'text-live' : verdict.explained ? 'text-chiral' : 'text-red-400'}">
      {verdict.intact ? `INTACT · ${verdict.entries} ENTRIES · HEAD ${verdict.head.slice(0, 12)}` : `${verdict.entries} ENTRIES CHECKED`}
    </p>
    <ChainBreaks {verdict} />
  {/if}
</div>

{#if data?.legacy}<p class="mt-3 text-sm text-chiral">Update the Castle Host to search beyond the newest 5,000 records.</p>{/if}
{#if problem}
  <p class="glass mt-3 p-4 text-[13px] text-chiral">{problem}</p>
{/if}
{#if !data && !problem}
  <p class="glass mt-3 p-4 text-[13px] text-text-dim">Reading.</p>
{:else if data && !entries.length}
  <p class="glass mt-3 p-4 text-[13px] text-text-dim">{query || date || group ? 'No matching events. Try another search or clear the filters.' : 'No events recorded yet.'}</p>
{:else if data}
  {@render pager()}
  <ol data-selectable class="glass mt-3 p-2 sm:p-4" in:fly={viewIn()}>
    {#each rows as row (row.key)}
      {#if row.kind === 'day'}
        {@const folded = collapsed.includes(row.text)}
        <li>
          <button class="micro flex min-h-11 w-full items-center gap-2 px-2 text-left text-text-dim hover:text-white" aria-expanded={!folded}
            onclick={() => { collapsed = folded ? collapsed.filter((d) => d !== row.text) : [...collapsed, row.text]; }}>
            {#if folded}<ChevronRight size={16} />{:else}<ChevronDown size={16} />{/if}
            {row.text.toUpperCase()}
          </button>
        </li>
      {:else if row.kind === 'off'}
        <li class="my-1 flex items-center gap-3 border-y border-dashed border-hairline px-2 py-2">
          <span class="micro {row.cut ? 'text-red-400' : 'text-text-faint'}">OFF {span(row.ms).toUpperCase()}</span>
          <span class="text-[12px] text-text-faint">{row.cut ? 'no power or frozen: nothing ran' : 'shut down: nothing ran'}</span>
        </li>
      {:else}
        {@const Icon = iconOf(row.e)}
        {@const opens = opensRuns(row.e) && !!source.globalSession}
        {@const isOpen = opens && openSeq === row.e.seq}
        <li class="border-b border-hairline-faint last:border-0">
          <svelte:element
            this={opens ? 'button' : 'div'}
            onclick={opens ? () => toggleRuns(row.e) : undefined}
            aria-expanded={opens ? isOpen : undefined}
            class="grid w-full grid-cols-[6rem_1rem_1fr] items-start gap-2 px-2 py-2 text-left sm:grid-cols-[6rem_1rem_14rem_1fr] sm:gap-3 {opens ? 't-hover hover:bg-white/[0.03]' : ''}"
          >
            <span class="pt-0.5 font-mono text-[12px] leading-4 tabular-nums text-text-dim">
              <span class="block">{logDate.format(row.e.at)}</span>
              <span class="block">{clock(row.e.at)}</span>
            </span>
            <span class="mt-1.5 inline-block h-2 w-2 {DOTS[row.e.level] || DOTS.info}" title={row.e.level}></span>
            <span class="flex min-w-0 items-center gap-2 text-[13px] {row.e.action === 'box.shutdown' ? 'text-white' : row.e.action === 'castle.stopping' ? 'text-chiral' : TONES[row.e.level] || TONES.info}">
              <Icon class="h-3.5 w-3.5 shrink-0" /><span class="truncate">{label(row.e)}</span>
              {#if opens}{#if isOpen}<ChevronDown class="h-3.5 w-3.5 shrink-0 text-text-faint" />{:else}<ChevronRight class="h-3.5 w-3.5 shrink-0 text-text-faint" />{/if}{/if}
            </span>
            <span class="col-span-3 min-w-0 break-words text-[13px] text-white/80 sm:col-span-1">{row.e.detail}</span>
          </svelte:element>
          {#if isOpen}
            {@const s = sessions[row.e.seq]}
            <div class="mx-2 mb-3 border-l-2 border-chiral/40 pl-3">
              {#if !s || s.loading}
                <p class="micro flex items-center gap-2 py-2 text-text-faint"><LoaderCircle class="h-3.5 w-3.5 animate-spin" />READING THE BOX'S AUDIT RECORDS</p>
              {:else if s.error}
                <p class="py-2 text-[12px] text-chiral">{s.error}</p>
              {:else if !s.found}
                <p class="py-2 text-[12px] text-text-dim">{s.note}</p>
              {:else if !s.total}
                <p class="py-2 text-[12px] text-text-dim">No programs were run in this session.{s.note ? ` ${s.note}` : ''}</p>
              {:else}
                <p class="micro pt-1 text-text-faint">
                  {s.total} {s.total === 1 ? 'COMMAND' : 'COMMANDS'} · <span class="text-live">{s.succeeded} WORKED</span> · <span class={s.failed ? 'text-red-400' : ''}>{s.failed} FAILED</span>{s.exitsRecorded ? '' : ' · EXIT CODES NOT RECORDED THEN'}
                </p>
                <SessionRunList runs={s.runs.slice(0, FIRST_RUNS)} user={s.user} />
                <button
                  class="expo t-hover micro mt-1 flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60"
                  onclick={() => (fullPage = { entry: row.e, session: s })}
                >
                  {s.total > FIRST_RUNS ? `SHOW ALL ${s.total}` : 'OPEN ON ITS OWN PAGE'}<ChevronRight class="h-3.5 w-3.5" />
                </button>
              {/if}
            </div>
          {/if}
        </li>
      {/if}
    {/each}
  </ol>
  {#if pages > 1}{@render pager()}{/if}
{/if}

{#if fullPage}
  <SessionRunsPage entry={fullPage.entry} session={fullPage.session} title={`${label(fullPage.entry)} · ${logDate.format(fullPage.entry.at)} ${clock(fullPage.entry.at)}`} onclose={() => (fullPage = null)} />
{/if}
