<!-- BoxSection: the machine Castle runs on, all of it. Its vital signs and what it is; its
     screen, live, to drive with mouse and keyboard; a terminal at its own sign-in prompt;
     and everything installed and running on it: every package, every service, every
     process, its hardware, disks, sensors, network, sign-ins and problems. Admins only:
     the terminal and the screen reach the machine itself. -->
<script>
  import { untrack } from 'svelte';
  import { Server, Monitor, TerminalSquare, Package, Cog, Activity, Cpu, HardDrive, Network, Thermometer, LogIn, TriangleAlert, Gauge, HeartPulse, PictureInPicture2 } from '@lucide/svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { fmtSize } from '../../lib/format.js';
  import SectionFrame from '../SectionFrame.svelte';
  import Notice from '../Notice.svelte';
  import InventoryTable from '../box/InventoryTable.svelte';
  import HostScreen from '../box/HostScreen.svelte';
  import HostTerminal from '../box/HostTerminal.svelte';
  import HostActivity from '../box/HostActivity.svelte';
  import { canOpenMonitor, toggleMonitor } from '../../lib/monitor.js';

  const ADMIN = 'Admin';
  const REPORT_ICONS = { packages: Package, services: Cog, processes: Activity, hardware: Cpu, disks: HardDrive, network: Network, sensors: Thermometer, logins: LogIn, problems: TriangleAlert };
  const VITALS_MS = 2000;
  // Quick filters per report: a label and a test on a row (col(name) finds a column).
  const FILTERS = {
    services: [
      { id: 'running', label: 'Running', test: (row, col) => row[col('STATE')] === 'running' },
      { id: 'boot', label: 'Starts with the box', test: (row, col) => row[col('STARTS WITH BOX')] === 'enabled' },
      { id: 'failed', label: 'Failed', test: (row, col) => row[col('NOW')] === 'failed' || row[col('STATE')] === 'failed' },
      { id: 'kind-service', label: 'Services only', test: (row, col) => row[col('KIND')] === 'service' },
    ],
    packages: [
      { id: 'chosen', label: 'Chosen', test: (row, col) => row[col('WHY')] === 'chosen' },
      { id: 'foreign', label: 'Not from a repository', test: (row, col) => row[col('FROM')] === 'not from a repository' },
    ],
    processes: [{ id: 'busy', label: 'Using the processor', test: (row, col) => Number(row[col('CPU %')]) > 0 }],
    disks: [{ id: 'mounted', label: 'Mounted', test: (row, col) => row[col('MOUNTED AT')] !== '-' }],
  };

  // A link can name the view too: /?section=box&view=packages
  const linkedView = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('view');
  let view = $state(linkedView || 'overview');
  let list = $state(null); // { available, reason, reports }
  let consoleState = $state(null); // { terminal, screen, reason }
  let vitals = $state(null);
  let overview = $state(null); // the "overview" report
  let problem = $state('');

  const allowed = $derived(shell.user.role === ADMIN);
  const source = $derived(shell.boxSource);
  const reports = $derived((list?.reports || []).filter((r) => r.id !== 'overview'));
  const views = $derived([
    { id: 'overview', label: 'Overview', icon: Server },
    { id: 'activity', label: 'Activity', icon: HeartPulse },
    { id: 'screen', label: 'Screen', icon: Monitor },
    { id: 'terminal', label: 'Terminal', icon: TerminalSquare },
    ...reports.map((r) => ({ id: r.id, label: r.label, icon: REPORT_ICONS[r.id] || Gauge })),
  ]);
  const current = $derived(reports.find((r) => r.id === view));
  const SUBTITLES = {
    overview: 'The machine Castle runs on, and everything on it',
    activity: 'What it is doing right now: disks, programs, processor',
    screen: 'Its screen, live: mouse and keyboard go to it',
    terminal: 'Its own sign-in prompt, as if at its keyboard',
  };
  const subtitle = $derived(SUBTITLES[view] || current?.about || '');

  // Open the view named in a link (/?section=box&view=packages) or by another section.
  $effect(() => {
    const focus = shell.focus;
    if (focus?.section === 'box' && focus.view)
      untrack(() => {
        view = focus.view;
        shell.focus = null; // read: going back to Box later opens where it was left
      });
  });

  $effect(() => {
    const from = source;
    if (!from || !allowed) return;
    untrack(() => {
      list = null;
      consoleState = null;
      overview = null;
      problem = '';
      from.hostInventory?.().then((l) => (list = l)).catch((err) => (problem = err?.message || 'The box could not be read.'));
      from.hostConsole?.().then((c) => (consoleState = c)).catch(() => (consoleState = { terminal: false, screen: false, reason: 'This box is too old for a terminal or a screen: update it.' }));
      from.hostInventoryReport?.('overview').then((r) => (overview = r)).catch(() => {});
    });
    const readVitals = () => from.system().then((v) => (vitals = v)).catch(() => {});
    readVitals();
    const timer = setInterval(readVitals, VITALS_MS);
    return () => clearInterval(timer);
  });

  function uptime(seconds) {
    const d = Math.floor(seconds / 86400);
    const h = Math.floor((seconds % 86400) / 3600);
    const m = Math.floor((seconds % 3600) / 60);
    return d ? `${d} d ${h} h` : h ? `${h} h ${m} min` : `${m} min`;
  }
</script>

{#snippet stat(label, value, sub = '')}
  <div class="glass p-4">
    <p class="micro text-text-faint">{label}</p>
    <p class="mt-2 text-[30px] font-black leading-none tabular-nums text-white">{value}</p>
    {#if sub}<p class="micro mt-2 text-text-faint">{sub}</p>{/if}
  </div>
{/snippet}

<!-- The monitor: a small window that stays on top with these numbers (lib/monitor.js). -->
{#snippet actions()}
  {#if allowed && source && canOpenMonitor()}
    <button class="micro flex h-10 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" title="A small window with the box's numbers that stays above the others" onclick={() => toggleMonitor().catch(() => {})}>
      <PictureInPicture2 class="h-3.5 w-3.5 text-chiral" /> MONITOR
    </button>
  {/if}
{/snippet}

<SectionFrame title="Box" {subtitle} tag={store.isDemo ? 'SAMPLE DATA' : ''} items={views} active={view} onselect={(id) => (view = id)} {actions}>
  {#if !allowed}
    <Notice icon={Server} title="ADMINS ONLY">
      Box reaches the machine itself: its screen, a terminal and everything installed on it. Only an admin can use this section.
    </Notice>
  {:else if !source}
    <Notice icon={Server} title="NO BOX CONNECTED">
      Box shows the machine a Castle box runs on. Connect to one from Storage, or open the
      <a class="text-bridge underline" href="/demo">demo</a> to see it with sample data.
    </Notice>
  {:else if view === 'overview'}
    <div class="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
      {@render stat('PROCESSOR', vitals ? `${Math.round(vitals.cpuPercent)}%` : '…', vitals ? `${vitals.cores} THREADS` : '')}
      {@render stat('MEMORY', vitals ? fmtSize(vitals.memoryUsed) : '…', vitals ? `OF ${fmtSize(vitals.memoryTotal)}` : '')}
      {@render stat('VAULT DISK FREE', vitals ? fmtSize(vitals.diskFree) : '…', vitals ? `OF ${fmtSize(vitals.diskTotal)}` : '')}
      {@render stat('UP FOR', vitals ? uptime(vitals.uptimeSeconds) : '…', vitals?.host ? vitals.host.toUpperCase() : '')}
    </div>

    <div class="mt-3 grid gap-3 md:grid-cols-2">
      <button class="glass t-hover flex items-center gap-4 p-4 text-left hover:border-chiral/60" onclick={() => (view = 'screen')}>
        <Monitor class="h-7 w-7 shrink-0 text-chiral" />
        <span class="min-w-0">
          <span class="block text-[15px] font-bold text-white">Screen</span>
          <span class="block text-[13px] text-text-dim">
            {consoleState && !consoleState.screen ? 'Not set up on this box yet.' : 'See the box’s desktop and drive it with your mouse, keyboard or fingers.'}
          </span>
        </span>
      </button>
      <button class="glass t-hover flex items-center gap-4 p-4 text-left hover:border-chiral/60" onclick={() => (view = 'terminal')}>
        <TerminalSquare class="h-7 w-7 shrink-0 text-chiral" />
        <span class="min-w-0">
          <span class="block text-[15px] font-bold text-white">Terminal</span>
          <span class="block text-[13px] text-text-dim">
            {consoleState && !consoleState.terminal ? 'Not set up on this box yet.' : 'The box’s own sign-in: an account and its password, then its shell.'}
          </span>
        </span>
      </button>
    </div>

    {#if problem}
      <p class="mt-3 text-[13px] text-chiral">{problem}</p>
    {/if}
    {#if list && !list.available}
      <Notice icon={Server} title="NO INVENTORY ON THIS BOX">{list.reason}</Notice>
    {:else if overview}
      <div class="glass mt-3 p-4">
        <dl class="grid gap-x-6 gap-y-2 text-[13px] md:grid-cols-[12rem_1fr]">
          {#each overview.rows as [field, value] (field)}
            <dt class="micro pt-0.5 text-text-faint">{field.toUpperCase()}</dt>
            <dd class="break-words text-white">{value}</dd>
          {/each}
        </dl>
      </div>
      <div class="mt-3 flex flex-wrap gap-2">
        {#each reports as r (r.id)}
          {@const Icon = REPORT_ICONS[r.id] || Gauge}
          <button class="micro flex h-10 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" onclick={() => (view = r.id)}>
            <Icon class="h-3.5 w-3.5 text-chiral" /> {r.label.toUpperCase()}
          </button>
        {/each}
      </div>
    {:else if list}
      <p class="micro mt-4 text-text-faint">READING THE BOX…</p>
    {/if}
  {:else if view === 'activity'}
    {#key source}
      <HostActivity {source} />
    {/key}
  {:else if view === 'screen' || view === 'terminal'}
    {#if !consoleState}
      <p class="micro text-text-faint">ASKING THE BOX…</p>
    {:else if !(view === 'screen' ? consoleState.screen : consoleState.terminal)}
      <Notice icon={view === 'screen' ? Monitor : TerminalSquare} title={view === 'screen' ? 'NO SCREEN ON THIS BOX YET' : 'NO TERMINAL ON THIS BOX YET'}>
        {consoleState.reason ||
          'This box has not been set up for it. On a Linux box, the set-up script in os/tools/castle/box installs it.'}
      </Notice>
    {:else}
      <div class="h-[calc(100dvh-11rem)] md:h-[calc(100dvh-8rem)]">
        {#key source}
          {#if view === 'screen'}
            <HostScreen {source} />
          {:else}
            <HostTerminal {source} />
          {/if}
        {/key}
      </div>
    {/if}
  {:else if current}
    {#if list && !list.available}
      <Notice icon={Server} title="NO INVENTORY ON THIS BOX">{list.reason}</Notice>
    {:else}
      <InventoryTable {source} id={current.id} filters={FILTERS[current.id] || []} />
    {/if}
  {/if}
</SectionFrame>
