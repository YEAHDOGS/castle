<!-- TrayPage: the whole app when it is opened with ?tray=1 (main.js mounts this instead of the
     shell): the popup above the desktop app's tray icon (app/src-tauri/src/tray.rs).

     Uploads & Downloads: everything the signed-in person is moving, and what ended lately.
     Ordinary uploads and downloads from any of their devices (the box's transfers), backup
     jobs (the box's timeline) and the backups this computer is sending (its senders' own
     numbers): each with its name, where from and where to, how much of how much, the speed,
     the percent with a bar, and its state. A backup opens to its steps. Only ever the
     person's own: see lib/tray.js.

     Settings: the desktop app's own switches (start at sign-in, keep running, the monitor),
     and pausing every backup this computer sends. About: the version, the box, who is signed
     in. Open Castle brings up the main window at Home.

     It reads the box session the app keeps; it has no sign-in of its own. It is made hidden
     when the app starts and kept, and works out the tray icon's tooltip as well, so it looks
     again whenever the app tells it to (every second while shown, every few while hidden).
     At /demo/?tray=1 it shows samples, with no box. -->
<script>
  import { onMount } from 'svelte';
  import { House, Upload, Download, Globe, ShieldCheck, Copy, ChevronDown, ChevronRight, CircleCheck, CircleX, CircleDashed, LoaderCircle, Pause, Play, FolderUp, ArrowUpRight, LogIn, ExternalLink } from '@lucide/svelte';
  import { HttpAdapter, readBox, secretOf } from '../lib/box.js';
  import { isDemoRoute } from '../lib/demo.js';
  import { SHOWCASE } from '../lib/showcase.js';
  import { isDesktopComputer } from '../lib/monitor.js';
  import { STEP_WORDS, durationWords } from '../lib/backup.js';
  import { fmtSize } from '../lib/format.js';
  import { transferItems, transferReadings, backupItems, backupReadings, nextRates, arrange, summarize, activityWords, tooltipText, stateWord, rateWords, sizeWords, demoItems } from '../lib/tray.js';

  const UNREACHABLE = "Can't reach the box";
  const HISTORY_ROWS = 40; // the newest history rows looked at for Recent (files sent together are one line)
  const BROWSER_EVERY_MS = 1000; // a browser (the demo) has no app to say when to look again
  const CASTLE_SITE = 'https://castle.dogs.red/';
  const TABS = [
    { id: 'transfers', label: 'Uploads & Downloads' },
    { id: 'settings', label: 'Settings' },
    { id: 'about', label: 'About' },
  ];
  const KIND_ICON = { upload: Upload, download: Download, fetch: Globe, backup: ShieldCheck, copy: Copy };

  const demo = isDemoRoute() || SHOWCASE;
  const desktop = !demo && isDesktopComputer();

  // The part to start at (`&tab=settings`); the app's menu switches it with an event later.
  const startTab = new URLSearchParams(location.search).get('tab');
  let tab = $state(TABS.some((t) => t.id === startTab) ? startTab : 'transfers');
  let status = $state('starting'); // starting | ok | signedout | unreachable | refused
  let message = $state('');
  let source = null; // HttpAdapter
  let held = ''; // the session the adapter was made with
  let me = $state(null); // { id, name }
  let boxUrl = $state('');
  let view = $state.raw({ running: [], history: [] });
  let jobs = $state.raw([]);
  let local = $state.raw([]); // this computer's senders (backup_local)
  let heard = $state.raw({}); // local id → what its sender last said
  let rates = $state.raw({});
  let facts = $state(null); // tray_facts: version, switches, the box this computer reaches
  let opened = $state(new Set());
  let acting = $state('');
  let looking = false;
  let lastTooltip = '';

  async function invoke(cmd, args) {
    const { invoke: call } = await import('@tauri-apps/api/core');
    return call(cmd, args);
  }

  const items = $derived.by(() => {
    if (demo) return demoItems();
    const jobIds = new Set(jobs.map((j) => j.id));
    return [...transferItems({ running: view.running, history: view.history, me: me?.id, rates, jobIds }), ...backupItems({ jobs, local, heard, rates })];
  });
  const lists = $derived(arrange(items));
  const summary = $derived(summarize(items));
  // This computer's unfinished backups that the box says are this person's (see backupItems).
  const sending = $derived(local.filter((l) => l.job && jobs.some((j) => j.id === l.job) && l.outcome !== 'verified' && l.outcome !== 'failed'));
  const anyRunning = $derived(sending.some((l) => l.outcome !== 'paused'));
  const anyPaused = $derived(sending.some((l) => l.outcome === 'paused' || l.outcome === 'waiting' || l.outcome === 'stopped'));

  /** The box this device is signed in to, again: a new session (signed in again in the app) makes a new adapter. */
  function pickSource() {
    const box = readBox();
    const secret = secretOf(box);
    if (!box || !secret) {
      source = null;
      held = '';
      me = null;
      boxUrl = box?.url || '';
      return false;
    }
    if (secret !== held || !source) {
      source = new HttpAdapter(box);
      held = secret;
      me = null;
      boxUrl = box.url;
    }
    return true;
  }

  /** Who is signed in: the box says (GET /me, or the people list on an older box). */
  async function whoAmI() {
    const access = await source.me().catch(() => null);
    let id = access?.person?.id || access?.id || '';
    let name = access?.person?.name || access?.name || '';
    if (!id) {
      const listed = await source.people().catch(() => null);
      id = listed?.me?.id || '';
      name = listed?.me?.name || '';
    }
    me = id ? { id, name: name || id } : null;
  }

  async function readBackups() {
    try {
      return (await (await source.call('/backups')).json()).jobs || [];
    } catch (err) {
      if (err?.status === 404) return []; // a box older than backups
      throw err;
    }
  }

  /** Looks at everything once: what this computer is sending, then the box. One look at a time. */
  async function look() {
    if (demo || looking) return;
    looking = true;
    try {
      if (desktop) local = await invoke('backup_local').catch(() => local);
      if (!pickSource()) {
        status = 'signedout';
        view = { running: [], history: [] };
        jobs = [];
        return;
      }
      if (!me) await whoAmI();
      // Only this person's own, asked for by name: the Owner is otherwise answered with everyone's.
      const [seen, nextJobs] = await Promise.all([me ? source.transfers({ person: me.id, limit: HISTORY_ROWS }) : null, readBackups()]);
      const now = Date.now();
      const jobIds = new Set(nextJobs.map((j) => j.id));
      const running = seen?.running || [];
      rates = nextRates(rates, [...transferReadings(running, me?.id, jobIds), ...backupReadings(nextJobs, local)], now);
      view = { running, history: seen?.history || [] };
      jobs = nextJobs;
      status = 'ok';
      message = '';
    } catch (err) {
      if (source && !source.token) status = 'signedout';
      else if (err?.message === UNREACHABLE) status = 'unreachable';
      else {
        status = 'refused';
        message = err?.message || 'The box would not say.';
      }
    } finally {
      looking = false;
      tellTray();
    }
  }

  /** The tray icon's tooltip, when it changed. */
  function tellTray() {
    if (!desktop) return;
    const text = tooltipText(summarize(items), status === 'signedout' || status === 'unreachable' ? status : 'ok');
    if (text === lastTooltip) return;
    lastTooltip = text;
    invoke('tray_tooltip', { text }).catch(() => {});
  }

  async function readFacts() {
    if (demo) {
      facts = { version: '0.2.0', startAtSignIn: true, keepRunning: true, monitorOpen: false, tunnel: null, port: 8787 };
      return;
    }
    if (!desktop) return;
    facts = await invoke('tray_facts').catch(() => facts);
  }

  async function flip(setting, on) {
    if (demo) {
      facts = { ...facts, [{ 'sign-in': 'startAtSignIn', keep: 'keepRunning', monitor: 'monitorOpen' }[setting]]: on };
      return;
    }
    acting = setting;
    try {
      facts = await invoke('tray_set', { setting, on });
    } catch (err) {
      message = String(err?.message || err);
    } finally {
      acting = '';
    }
  }

  /** Pauses or carries on with one backup this computer sends; `bearer` lets a paused one go on after its session ended. */
  async function pauseOrResume(localId, pause) {
    if (demo || !desktop) return;
    acting = localId;
    try {
      await invoke(pause ? 'backup_pause' : 'backup_resume', pause ? { local: localId } : { local: localId, bearer: source?.token || null });
    } catch (err) {
      message = String(err?.message || err);
    } finally {
      acting = '';
      look();
    }
  }

  async function pauseAll(pause) {
    for (const l of sending) {
      const paused = l.outcome === 'paused' || l.outcome === 'waiting' || l.outcome === 'stopped';
      if (pause !== paused) await pauseOrResume(l.local, pause);
    }
  }

  function openCastle(section = 'home') {
    if (desktop) invoke('tray_open', { section }).catch(() => {});
    else if (!demo) window.open(`${location.pathname}?section=${section}`, '_blank');
  }

  function openUploadsWindow() {
    if (desktop) invoke('uploads_show').catch(() => {});
  }

  function openSite() {
    if (desktop) invoke('open_castle_page', { url: CASTLE_SITE }).catch(() => {});
    else window.open(CASTLE_SITE, '_blank', 'noopener');
  }

  function toggle(key) {
    const next = new Set(opened);
    next.has(key) ? next.delete(key) : next.add(key);
    opened = next;
  }

  onMount(() => {
    document.title = 'Castle';
    readFacts();
    if (demo || !desktop) {
      look();
      const timer = setInterval(look, BROWSER_EVERY_MS);
      return () => clearInterval(timer);
    }
    const stops = [];
    let gone = false;
    const keep = (p) => p.then((stop) => (gone ? stop() : stops.push(stop))).catch(() => {});
    import('@tauri-apps/api/event').then(({ listen }) => {
      // The app says when to look again (tray.rs), so a hidden popup keeps the tooltip right.
      keep(listen('castle-tray-tick', () => look()));
      keep(listen('castle-tray-tab', (e) => TABS.some((t) => t.id === e.payload) && (tab = e.payload)));
      keep(listen('castle-tray-settings', () => readFacts()));
      // This computer's senders say each step and how far they are as it happens.
      keep(
        listen('castle-backup', (e) => {
          heard = { ...heard, [e.payload.local]: e.payload.event };
          if (['done', 'failed', 'paused', 'started', 'ended'].includes(e.payload.event?.event)) look();
          else tellTray();
        }),
      );
    });
    // Signing in or out in the app (another window of the same app) shows here at once.
    const onStorage = () => look();
    window.addEventListener('storage', onStorage);
    look();
    return () => {
      gone = true;
      stops.forEach((stop) => stop());
      window.removeEventListener('storage', onStorage);
    };
  });

  function onKey(e) {
    if (e.key === 'Escape' && desktop) invoke('tray_hide').catch(() => {});
  }

  const tone = (i) => (i.state === 'done' ? 'text-live' : i.state === 'failed' ? 'text-down' : i.state === 'running' || i.state === 'verifying' ? 'text-chiral' : 'text-text-dim');
  const fill = (i) => (i.state === 'done' ? 'bg-live' : i.state === 'failed' ? 'bg-down' : i.state === 'verifying' ? 'bg-bridge' : i.state === 'running' ? 'bg-chiral' : 'bg-text-faint');
  const when = (ts) => (ts ? new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) : '');
  const boxWhere = $derived(facts?.tunnel ? `${facts.tunnel}, through the tunnel` : boxUrl.startsWith('http://127.0.0.1') ? `On this computer (${boxUrl.replace('http://', '')})` : boxUrl || 'Not connected');
</script>

<svelte:window onkeydown={onKey} />

{#snippet row(i)}
  {@const Kind = KIND_ICON[i.kind] || Upload}
  {@const open = opened.has(i.key)}
  <li class="border border-hairline">
    <button class="expo t-hover flex w-full items-start gap-2.5 px-3 pt-2.5 pb-1.5 text-left {i.steps ? 'hover:bg-white/[0.03]' : 'cursor-default'}" onclick={() => i.steps && toggle(i.key)} aria-expanded={i.steps ? open : undefined}>
      <Kind class="mt-0.5 h-4 w-4 shrink-0 {i.kind === 'backup' || i.kind === 'copy' ? 'text-backups' : 'text-bridge'}" />
      <span class="min-w-0 flex-1">
        <span class="block truncate text-[13px] font-medium text-white" title={i.name}>{i.name}{#if i.filesTotal > 1}<span class="font-normal text-text-faint">{` · ${i.filesTotal.toLocaleString()} files`}</span>{/if}</span>
        <span class="block truncate text-[11px] text-text-faint" title="{i.from} → {i.to}">{i.from || '…'} → {i.to || '…'}</span>
      </span>
      <span class="micro mt-0.5 shrink-0 {tone(i)}">{stateWord(i)}</span>
      {#if i.steps}{#if open}<ChevronDown class="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-faint" />{:else}<ChevronRight class="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-faint" />{/if}{/if}
    </button>
    <div class="px-3 pb-2.5">
      <div class="h-1 overflow-hidden bg-white/10" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={i.percent ?? undefined} aria-label="{i.name}: how far">
        <div class="expo t-ui h-full transition-[width] {fill(i)} {i.percent == null && i.state === 'running' ? 'animate-pulse' : ''}" style="width: {i.percent ?? (i.state === 'running' ? 100 : 0)}%"></div>
      </div>
      <p class="mt-1 flex gap-2 text-[11px] tabular-nums text-text-dim">
        <span class="min-w-0 flex-1 truncate">{[sizeWords(i.bytes, i.total), i.state === 'running' || i.state === 'verifying' ? rateWords(i.rate) : when(i.ended)].filter(Boolean).join(' · ')}</span>
        {#if i.percent != null}<span class="shrink-0 text-white">{i.percent}%</span>{/if}
      </p>
      {#if i.kind === 'backup' || i.kind === 'copy'}
        {#if i.waiting}
          <p class="truncate text-[11px] text-text-faint">Waiting for {i.waiting} to finish</p>
        {:else if i.step && (i.state === 'running' || i.state === 'verifying' || i.state === 'paused')}
          <p class="truncate text-[11px] text-text-faint" title={i.file || ''}>{[STEP_WORDS[i.step] || i.step, i.filesTotal ? `${i.files.toLocaleString()} of ${i.filesTotal.toLocaleString()} files` : '', i.file].filter(Boolean).join(' · ')}</p>
        {/if}
      {/if}
      {#if i.error}<p class="mt-0.5 text-[11px] text-down">{i.error}</p>{:else if i.report && i.state === 'done'}<p class="mt-0.5 truncate text-[11px] text-text-dim" title={i.report}>{i.report}</p>{/if}
      {#if i.local && (desktop || demo) && i.state !== 'done' && i.state !== 'failed'}
        <div class="mt-2 flex gap-2">
          {#if i.state === 'paused' || i.state === 'waiting' || i.state === 'stopped'}
            <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2 py-1 text-text-dim hover:text-white disabled:opacity-40" disabled={acting === i.local} onclick={() => pauseOrResume(i.local, false)}><Play class="h-3 w-3" />Resume</button>
          {:else}
            <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2 py-1 text-text-dim hover:text-white disabled:opacity-40" disabled={acting === i.local} onclick={() => pauseOrResume(i.local, true)}><Pause class="h-3 w-3" />Pause</button>
          {/if}
        </div>
      {/if}
    </div>
    {#if open && i.steps}
      <ol class="border-t border-hairline-faint px-3 py-1.5">
        {#each i.steps as s (s.key || s.step)}
          <li class="flex gap-2 py-1">
            {#if s.state === 'done'}<CircleCheck class="mt-0.5 h-3.5 w-3.5 shrink-0 text-live" />{:else if s.state === 'failed'}<CircleX class="mt-0.5 h-3.5 w-3.5 shrink-0 text-down" />{:else if s.state === 'running'}<LoaderCircle class="mt-0.5 h-3.5 w-3.5 shrink-0 animate-spin text-chiral" />{:else}<CircleDashed class="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-faint" />{/if}
            <div class="min-w-0 flex-1">
              <p class="text-[12px] text-white">{STEP_WORDS[s.step] || s.step}</p>
              <p class="text-[11px] text-text-faint">{[when(s.started), s.ended && s.ended >= s.started ? durationWords(s.ended - s.started) : '', s.bytes ? fmtSize(s.bytes) : '', s.files ? `${s.files.toLocaleString()} ${s.files === 1 ? 'file' : 'files'}` : ''].filter(Boolean).join(' · ')}</p>
              {#if s.detail}<p class="text-[11px] {s.state === 'failed' ? 'text-down' : 'text-text-dim'}">{s.detail}</p>{/if}
            </div>
          </li>
        {/each}
      </ol>
    {/if}
  </li>
{/snippet}

{#snippet toggleRow(label, help, on, setting)}
  <div class="flex items-start gap-3 border-b border-hairline-faint py-3">
    <div class="min-w-0 flex-1">
      <p class="text-[13px] text-white">{label}</p>
      <p class="mt-0.5 text-[11px] leading-relaxed text-text-dim">{help}</p>
    </div>
    <button
      role="switch"
      aria-checked={!!on}
      aria-label={label}
      disabled={!facts || acting === setting}
      onclick={() => flip(setting, !on)}
      class="expo t-hover relative h-6 w-11 shrink-0 border transition-colors disabled:opacity-40 {on ? 'border-chiral bg-chiral-dim' : 'border-hairline bg-white/[0.03]'}"
    >
      <span class="expo t-ui absolute top-1/2 h-3.5 w-3.5 -translate-y-1/2 transition-all {on ? 'left-[24px] bg-chiral' : 'left-1 bg-text-faint'}"></span>
    </button>
  </div>
{/snippet}

<div class="flex h-dvh select-none flex-col overflow-hidden border border-hairline bg-void text-white">
  <header class="flex shrink-0 items-center gap-2 px-3 pt-3 pb-2">
    <span class="h-2 w-2 shrink-0 rounded-full {status === 'ok' || demo ? 'bg-live' : status === 'starting' ? 'bg-text-faint' : 'bg-chiral'}" title={status === 'ok' || demo ? 'The box answers' : status === 'unreachable' ? UNREACHABLE : 'Not signed in'}></span>
    <span class="micro text-chiral">CASTLE</span>
    <span class="min-w-0 flex-1 truncate text-[11px] text-text-faint">{demo ? 'Sample' : me?.name || ''}</span>
    <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:border-chiral hover:text-white" onclick={() => openCastle('home')}>
      <House class="h-3.5 w-3.5" />Open Castle
    </button>
  </header>

  <nav class="flex shrink-0 gap-4 border-b border-hairline px-3" aria-label="Tray">
    {#each TABS as t (t.id)}
      <button class="micro expo t-hover -mb-px border-b-2 py-2 {tab === t.id ? 'border-chiral text-white' : 'border-transparent text-text-faint hover:text-text-dim'}" aria-current={tab === t.id ? 'page' : undefined} onclick={() => (tab = t.id)}>{t.label}</button>
    {/each}
  </nav>

  <main class="min-h-0 flex-1 overflow-y-auto px-3 py-3">
    {#if tab === 'transfers'}
      {#if status === 'signedout' && !demo}
        <div class="flex items-start gap-3 border border-hairline px-3 py-3">
          <LogIn class="mt-0.5 h-4 w-4 shrink-0 text-text-dim" />
          <div class="min-w-0 flex-1">
            <p class="text-[13px] text-text-dim">Sign in to your box in Castle to see your uploads, downloads and backups here.</p>
            <button class="micro expo t-hover mt-2 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => openCastle('home')}>Open Castle</button>
          </div>
        </div>
      {:else}
        {#if status === 'unreachable'}<p class="mb-2 text-[12px] text-chiral">{UNREACHABLE}. What is shown is from the last time it answered.</p>{/if}
        {#if status === 'refused'}<p class="mb-2 text-[12px] text-down">{message}</p>{/if}
        <p class="mb-2 flex items-baseline gap-2 text-[12px] text-text-dim">
          <span class="min-w-0 flex-1 truncate">{activityWords(summary) || 'Nothing moving'}</span>
          {#if summary.percent != null}<span class="shrink-0 tabular-nums text-white">{summary.percent}%</span>{/if}
          {#if rateWords(summary.rate)}<span class="shrink-0 tabular-nums text-chiral">{rateWords(summary.rate)}</span>{/if}
        </p>
        {#if lists.active.length}
          <ul class="space-y-2">
            {#each lists.active as i (i.key)}{@render row(i)}{/each}
          </ul>
        {:else if status !== 'starting'}
          <p class="text-[13px] text-text-dim">Nothing is moving. Uploads, downloads and backups you start, on any of your devices, show here.</p>
        {/if}
        {#if lists.recent.length}
          <p class="micro mt-4 mb-2 text-text-faint">Recent</p>
          <ul class="space-y-2">
            {#each lists.recent as i (i.key)}{@render row(i)}{/each}
          </ul>
        {/if}
      {/if}
    {:else if tab === 'settings'}
      {#if desktop || demo}
        {@render toggleRow('Start at sign-in', 'Castle starts with Windows, in the tray only, and runs the box.', facts?.startAtSignIn, 'sign-in')}
        {@render toggleRow('Keep running when the window closes', 'Closing Castle hides it; the box carries on until Quit in this icon’s menu.', facts?.keepRunning, 'keep')}
        {@render toggleRow('Monitor', 'A small window on top with the box’s processor, memory, disks and network.', facts?.monitorOpen, 'monitor')}
        {#if sending.length}
          <div class="flex items-start gap-3 border-b border-hairline-faint py-3">
            <div class="min-w-0 flex-1">
              <p class="text-[13px] text-white">Backups from this computer</p>
              <p class="mt-0.5 text-[11px] leading-relaxed text-text-dim">{sending.length} {sending.length === 1 ? 'is' : 'are'} not finished. Paused ones carry on from where they were.</p>
            </div>
            <div class="flex shrink-0 gap-2">
              {#if anyRunning}<button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2 py-1 text-text-dim hover:text-white" onclick={() => pauseAll(true)}><Pause class="h-3 w-3" />Pause all</button>{/if}
              {#if anyPaused}<button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2 py-1 text-text-dim hover:text-white" onclick={() => pauseAll(false)}><Play class="h-3 w-3" />Resume all</button>{/if}
            </div>
          </div>
        {/if}
      {:else}
        <p class="text-[13px] text-text-dim">These settings are the desktop app’s.</p>
      {/if}
      {#if message && status === 'ok'}<p class="mt-2 text-[12px] text-down">{message}</p>{/if}
      <button class="micro expo t-hover mt-3 flex items-center gap-1.5 text-text-dim hover:text-white" onclick={() => openCastle('settings')}>All settings in Castle<ArrowUpRight class="h-3.5 w-3.5" /></button>
    {:else}
      <dl class="text-[13px]">
        <div class="flex gap-3 border-b border-hairline-faint py-2.5"><dt class="micro w-24 shrink-0 pt-0.5 text-text-faint">Castle</dt><dd class="min-w-0 flex-1 text-white">Version {facts?.version || '…'}</dd></div>
        <div class="flex gap-3 border-b border-hairline-faint py-2.5"><dt class="micro w-24 shrink-0 pt-0.5 text-text-faint">Box</dt><dd class="min-w-0 flex-1 break-words text-white">{demo ? 'The sample box' : boxWhere}{#if status === 'unreachable'}<span class="block text-[11px] text-chiral">{UNREACHABLE}</span>{/if}</dd></div>
        <div class="flex gap-3 border-b border-hairline-faint py-2.5"><dt class="micro w-24 shrink-0 pt-0.5 text-text-faint">Signed in</dt><dd class="min-w-0 flex-1 text-white">{demo ? 'You' : me ? `${me.name}${me.name !== me.id ? ` (${me.id})` : ''}` : 'Nobody yet'}</dd></div>
      </dl>
      <div class="mt-3 flex flex-col items-start gap-2">
        <button class="micro expo t-hover flex items-center gap-1.5 text-text-dim hover:text-white" onclick={() => openCastle('home')}><House class="h-3.5 w-3.5" />Castle home</button>
        <button class="micro expo t-hover flex items-center gap-1.5 text-text-dim hover:text-white" onclick={openSite}><ExternalLink class="h-3.5 w-3.5" />castle.dogs.red</button>
      </div>
    {/if}
  </main>

  {#if tab === 'transfers'}
    <footer class="flex shrink-0 gap-2 border-t border-hairline px-3 py-2">
      {#if desktop || demo}<button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={openUploadsWindow}><FolderUp class="h-3.5 w-3.5" />Back up a folder</button>{/if}
      <span class="flex-1"></span>
      <button class="micro expo t-hover flex items-center gap-1 px-1 py-1.5 text-text-dim hover:text-white" onclick={() => openCastle('transfers')}>All transfers<ArrowUpRight class="h-3.5 w-3.5" /></button>
    </footer>
  {/if}
</div>
