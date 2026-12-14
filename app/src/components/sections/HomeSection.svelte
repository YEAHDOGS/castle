<!-- HomeSection: the box at a glance. A running uptime clock, one card of live meters for
     the machine it runs on, and a square tile for every other section with a few words on
     its state right now. A tile opens its section. Two tiles are not sections: Specs opens the
     machine itself (below), and TV remote switches TV remote mode on and off
     (lib/tv.svelte.js), big enough to hit with a TV's cursor.
     For an admin, the rail also has Specs: the machine Castle runs on, all of it (vitals,
     activity, its screen, a terminal and every report; components/home/SpecsView.svelte).
     It was the Box section, and old links to Box (?section=box&view=...) open it here. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Tv, CalendarDays, House, Server } from '@lucide/svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { tv, setTv } from '../../lib/tv.svelte.js';
  import { SECTIONS } from '../../lib/sections.js';
  import { fmtSize } from '../../lib/format.js';
  import { today, addDays, weekday, WEEKDAYS, whenOn } from '../../lib/calendar.js';
  import { itemIn, reducedMotion } from '../../lib/motion.js';
  import SectionFrame from '../SectionFrame.svelte';
  import BoxDoors from '../BoxDoors.svelte';
  import ConnectPanel from '../ConnectPanel.svelte';
  import AppTiles from '../AppTiles.svelte';
  import SpecsView, { specViews, SPEC_SUBTITLES } from '../home/SpecsView.svelte';
  import UpdatesCard from '../UpdatesCard.svelte';
  import OutageView from '../home/OutageView.svelte';
  import { lastContact, heardVitals, heardLog, heardFrom, heardSpare, noContact, lastDown, spanWords } from '../../lib/outage.js';

  const HOME = 'home';
  const GLANCE = 'home'; // the view with the clock, the meters and the tiles
  const SPECS = '@specs'; // the rail's Specs heading, not a view
  const VITALS_MS = 2000;
  const STATUS_MS = 15_000;
  const PERCENT = 100;
  const BUSY_PERCENT = 85; // a meter turns orange from here up
  // What a tile says when its section has nothing live to report: a word or two, no more.
  const SHORT = {
    storage: 'Files', ai: 'Images and chat', arcade: 'Games', theater: 'Films and music', comms: 'Texts and calls',
    contacts: 'People', links: 'Saved pages', clones: 'Machines', phoenix: 'Clean and set up', network: 'Traffic', invites: 'Invite links', security: 'Checks', settings: 'Configure',
  };
  const SECOND_MS = 1000;
  const MINUTE_MS = 60 * SECOND_MS;
  const HOUR_MS = 60 * MINUTE_MS;
  const DAY_MS = 24 * HOUR_MS;
  // The clock runs on this device between readings. A reading that disagrees with it by
  // more than this (the box slept, or restarted) resets it; smaller differences are only
  // the time the reading took to arrive, and following them would make the digits jitter.
  const CLOCK_DRIFT_MS = 750;
  const STILL_TICK_MS = 1000; // with motion reduced the clock steps once a second
  const DOWN_AFTER_MISSES = 3; // readings in a row without an answer before Home shows the outage
  const LOG_KEPT = 20; // global log entries kept on this device for the outage page (lib/outage.js)

  let vitals = $state(null);
  let problem = $state('');
  // What this device last knew of the box, once it stops answering: Home becomes the outage page.
  let outage = $state(null);
  let firstMiss = 0; // when this device first got no answer, for a box it never heard from
  // The box's latest time off, from its own log, shown under the uptime once it is back.
  let lastOff = $state(null);
  const RECENT_OFF_MS = 7 * 24 * 60 * 60_000; // a time off this recent is shown in the outage colour
  const down = $derived(!!problem && !vitals);
  let statuses = $state({}); // section id -> one line about its state now
  let upcoming = $state([]); // the next few times on the calendar
  // "Today", "Tomorrow" or the weekday, for a time in the coming week.
  const dayWord = (day) => (day <= today() ? 'Today' : day === addDays(today(), 1) ? 'Tomorrow' : WEEKDAYS[weekday(day)]);
  let upMs = $state(null); // how long the box has been up, right now, in milliseconds
  let clock = null; // { base, at }: the uptime at one reading, and when this device took it
  // Which view is open: the glance, or one of Specs. A link can name one:
  // /?section=home&view=packages, and an old Box link /?section=box&view=packages.
  const linked = typeof location === 'undefined' ? null : new URLSearchParams(location.search);
  const linkedSection = linked?.get('section');
  const startView = linkedSection === 'box' ? linked.get('view') || 'overview' : (linkedSection === HOME && linked.get('view')) || GLANCE;
  let view = $state(startView);
  let specsOpen = $state(startView !== GLANCE);
  let reports = $state([]); // the box's reports, for the rail (SpecsView fills it in)
  const glance = $derived(view === GLANCE || !shell.isAdmin);

  const source = $derived(shell.boxSource);
  // The rail: only an admin with a box has Specs; everyone else has the glance alone.
  const items = $derived(
    shell.isAdmin && source
      ? [
          { id: GLANCE, label: 'At a glance', icon: House },
          { id: SPECS, label: 'Specs', icon: Server, expanded: specsOpen },
          ...(specsOpen ? specViews(reports).map((v) => ({ ...v, indent: true })) : []),
        ]
      : [],
  );
  function pick(id) {
    if (id === SPECS) {
      specsOpen = !specsOpen;
      return;
    }
    view = id;
    if (id !== GLANCE) specsOpen = true;
  }
  const subtitle = $derived(glance ? vitals?.host || 'Castle' : SPEC_SUBTITLES[view] || reports.find((r) => r.id === view)?.about || '');

  // Another part of the app can open a view of Specs (the monitor window's buttons).
  $effect(() => {
    const focus = shell.focus;
    if (focus?.section === HOME && focus.view)
      untrack(() => {
        pick(focus.view);
        shell.focus = null;
      });
  });
  const tiles = $derived(shell.sections.filter((s) => s.id !== HOME));
  const gauges = $derived(
    vitals
      ? [
          { id: 'cpu', label: 'CPU', percent: vitals.cpuPercent, detail: `${vitals.cores} cores` },
          { id: 'memory', label: 'MEMORY', percent: share(vitals.memoryUsed, vitals.memoryTotal), detail: `${fmtSize(vitals.memoryUsed)} / ${fmtSize(vitals.memoryTotal)}` },
          { id: 'disk', label: 'VAULT', percent: share(vitals.diskTotal - vitals.diskFree, vitals.diskTotal), detail: `${fmtSize(vitals.diskFree)} free` },
        ]
      : [],
  );

  function share(part, whole) {
    return whole > 0 ? (part / whole) * PERCENT : 0;
  }

  const two = (n) => String(n).padStart(2, '0');
  const uptimeOf = (reading) => reading.uptimeMillis ?? reading.uptimeSeconds * SECOND_MS;

  /** The clock's digits: days apart, then hours, minutes, seconds and thousandths. */
  const up = $derived.by(() => {
    if (upMs == null) return null;
    const ms = Math.max(0, Math.floor(upMs));
    return {
      days: Math.floor(ms / DAY_MS),
      hours: two(Math.floor((ms % DAY_MS) / HOUR_MS)),
      minutes: two(Math.floor((ms % HOUR_MS) / MINUTE_MS)),
      seconds: two(Math.floor((ms % MINUTE_MS) / SECOND_MS)),
      millis: String(ms % SECOND_MS).padStart(3, '0'),
    };
  });
  /** The same in words, for a screen reader. It changes each reading, not each frame. */
  const upSpoken = $derived.by(() => {
    if (!vitals) return '';
    const ms = uptimeOf(vitals);
    const days = Math.floor(ms / DAY_MS);
    const hours = Math.floor((ms % DAY_MS) / HOUR_MS);
    const minutes = Math.floor((ms % HOUR_MS) / MINUTE_MS);
    return `Up ${days ? `${days} days, ` : ''}${hours} hours, ${minutes} minutes`;
  });
  const offWhen = (ms) => new Date(ms).toLocaleString(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }).toUpperCase();
  const since = $derived(vitals ? new Date(vitals.at - uptimeOf(vitals)).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : '');

  let reading = false; // a vitals reading is on its way: a slow box is not asked again meanwhile
  let misses = 0; // readings in a row the box did not answer
  async function readVitals(from) {
    if (reading) return;
    reading = true;
    try {
      const reading = await from.system();
      const base = uptimeOf(reading);
      const now = performance.now();
      if (!clock || Math.abs(clock.base + (now - clock.at) - base) > CLOCK_DRIFT_MS) clock = { base, at: now };
      vitals = reading;
      problem = '';
      outage = null;
      misses = 0;
      firstMiss = 0;
      heardVitals(store.boxUrl, reading);
    } catch (err) {
      problem = err?.message || 'The box did not answer';
      // A box that stops answering for a few readings in a row (one slow reading is not an
      // outage) gets its outage page, if it ever answered on this device.
      misses += 1;
      firstMiss ||= Date.now();
      if (vitals && misses < DOWN_AFTER_MISSES) return;
      vitals = null;
      outage = lastContact(store.boxUrl) || noContact(store.boxUrl, firstMiss);
    } finally {
      reading = false;
    }
  }

  /** Runs the uptime clock: every frame, or once a second when motion is reduced. */
  function runClock() {
    const tick = () => {
      if (clock) upMs = clock.base + (performance.now() - clock.at);
    };
    if (reducedMotion()) {
      const timer = setInterval(tick, STILL_TICK_MS);
      return () => clearInterval(timer);
    }
    let frame = requestAnimationFrame(function loop() {
      tick();
      frame = requestAnimationFrame(loop);
    });
    return () => cancelAnimationFrame(frame);
  }

  /** One short line per section. A section that is off or unreachable keeps its tagline. */
  async function readStatuses() {
    const readers = {
      storage: async () => {
        const stats = await store.adapter.stats();
        return `${fmtSize(stats.used)} stored`;
      },
      ai: async () => {
        if (store.isDemo || !store.adapter.aiStatus) throw new Error('no box'); // the tile keeps its tagline
        const ai = await store.adapter.aiStatus();
        return ai.running ? 'Running' : ai.dir ? 'Stopped' : 'Not installed';
      },
      clones: async () => {
        const list = await shell.clonesSource.clones();
        const running = list.filter((a) => a.state === 'running').length;
        return running ? `${running} running` : `${list.length} idle`;
      },
      arcade: async () => {
        const systems = await shell.arcadeSource.arcadeSystems();
        const games = systems.reduce((sum, system) => sum + (system.games || 0), 0);
        return `${games} games`;
      },
      theater: async () => {
        const { libraries } = await shell.theaterSource.theater();
        const count = libraries.reduce((sum, library) => sum + (library.count || 0), 0);
        return libraries.length ? `${count} ${count === 1 ? 'item' : 'items'}` : 'No folders yet';
      },
      security: async () => {
        const { checks } = await shell.securitySource.security();
        const failing = checks.filter((c) => c.state === 'warn').length;
        return failing ? `${failing} to fix` : 'All good';
      },
      network: async () => {
        const reading = await shell.networkSource.network();
        return reading.local?.address || 'Connected';
      },
      contacts: async () => {
        const list = await shell.contactsSource.contacts(shell.user.id);
        return `${list.length} ${list.length === 1 ? 'person' : 'people'}`;
      },
      links: async () => {
        const list = await shell.linksSource.links(shell.user.id);
        return `${list.length} ${list.length === 1 ? 'link' : 'links'}`;
      },
      calendar: async () => {
        const list = await shell.calendarSource.calendarUpcoming(shell.user.id, 7, 3);
        upcoming = list;
        return list.length ? `Next: ${list[0].title}` : 'Nothing this week';
      },
      comms: async () => {
        const { conversations } = await shell.commsSource.comms(shell.user.id);
        return `${conversations.length} ${conversations.length === 1 ? 'thread' : 'threads'}`;
      },
    };
    const next = {};
    await Promise.all(
      Object.entries(readers).map(async ([id, read]) => {
        try {
          next[id] = await read();
        } catch {
          /* off, or the box did not answer: the tile keeps its tagline */
        }
      }),
    );
    statuses = next;
  }

  /** Keeps the newest entries of the box's global log on this device, for a later outage page. */
  async function keepLog(from) {
    if (store.isDemo || !from?.globalLog) return;
    try {
      const { entries, boot } = await from.globalLog({ limit: LOG_KEPT });
      heardLog(store.boxUrl, entries, boot);
      // Starts and stops only, so the last time off is found however busy the log is.
      const box = await from.globalLog({ limit: 12, group: 'box' });
      lastOff = lastDown(box.entries);
    } catch {
      /* not answering: what was kept stays */
    }
  }

  /** Once per connection: the box's Tailscale address, the way in when this one fails. */
  async function keepSpare(from) {
    if (store.isDemo || !from?.boxInfo) return;
    try {
      heardSpare(store.boxUrl, (await from.boxInfo())?.links?.tailscale);
    } catch {
      /* an older box, or not answering: nothing to keep */
    }
  }

  /** A member's Home has no vitals: a quick question to the box tells whether it answers. */
  async function checkIn() {
    try {
      await store.adapter.stats();
      problem = '';
      outage = null;
      firstMiss = 0;
      heardFrom(store.boxUrl);
    } catch (err) {
      problem = err?.message || 'The box did not answer';
      firstMiss ||= Date.now();
      outage = lastContact(store.boxUrl) || noContact(store.boxUrl, firstMiss);
    }
  }

  $effect(() => {
    const from = source;
    // The box's health and the sections' states are an admin's to read; a member's Home is
    // their own tiles only.
    if (!from || !glance) return;
    if (!shell.isAdmin) {
      if (store.isDemo) return;
      untrack(checkIn);
      return every('home.check-in', checkIn, STATUS_MS);
    }
    untrack(() => {
      vitals = null;
      statuses = {};
      clock = null;
      upMs = null;
      misses = 0;
      readVitals(from);
      readStatuses();
      keepLog(from);
      keepSpare(from);
    });
    const fast = every('home.vitals', () => readVitals(from), VITALS_MS);
    const slow = every('home.tiles', () => {
      if (!vitals) return; // down: the outage page needs no tiles, and the kept log must stay
      readStatuses();
      keepLog(from);
    }, STATUS_MS);
    const stopClock = runClock();
    return () => {
      fast();
      slow();
      stopClock();
    };
  });
</script>

<SectionFrame title={glance ? 'Home' : 'Specs'} {subtitle} tag={store.isDemo ? 'SAMPLE DATA' : ''} {items} active={view} onselect={pick}>
  {#if source && !glance}
    {#key source}
      <SpecsView {source} {view} onview={pick} bind:reports />
    {/key}
  {:else if !source}
    <!-- no box: the way in comes first -->
    <div class="py-2 md:py-6"><ConnectPanel /></div>
    <UpdatesCard />
  {:else if down && outage}
    <!-- the box answered here before and now does not: Home is the outage page until it answers -->
    <OutageView record={outage} />
    <UpdatesCard />
  {:else}
    {#if down}
      <!-- the box this device remembers does not answer: say so, with the ways to reach one -->
      <p class="micro mb-3 border border-chiral/40 bg-chiral-dim px-4 py-3 text-chiral" role="alert">THE BOX THIS DEVICE IS CONNECTED TO IS NOT ANSWERING</p>
      <div class="mb-4"><ConnectPanel down /></div>
    {/if}
    <!-- first thing on Home for an admin: the box's own screen and terminal, one tap away -->
    <div class="mb-3"><BoxDoors wide /></div>
    {#if shell.appTiles.length}<div class="mb-3"><AppTiles /></div>{/if}
    <!-- The box's uptime and meters are an admin's to read: a member's Home is their tiles. -->
    {#if shell.isAdmin}
    <div class="mb-3 grid gap-3 md:grid-cols-2">
      {#if up}
        <div class="uptime hud-corners glass flex flex-wrap items-end justify-between gap-x-6 gap-y-2 px-5 py-4">
          <div class="min-w-0">
            <p class="micro flex items-center gap-2 text-text-faint"><span class="pulse"></span> UPTIME</p>
            <!-- The digits change every frame, so screen readers get the line in words instead. -->
            <p class="clock mt-1" aria-hidden="true">
              {#if up.days}<span class="days">{up.days}<span class="unit">D</span></span>{/if}
              <span>{up.hours}</span><span class="colon">:</span><span>{up.minutes}</span><span class="colon">:</span><span>{up.seconds}</span><span class="millis">.{up.millis}</span>
            </p>
            <p class="sr-only" role="timer">{upSpoken}</p>
          </div>
          <p class="micro pb-1 text-right text-text-faint">RUNNING SINCE {since.toUpperCase()}</p>
          {#if lastOff}
            <!-- Red only for a recent stop it did not choose (power, a freeze); a clean restart is just history. -->
            {@const recent = Date.now() - lastOff.to < RECENT_OFF_MS}
            <p class="micro w-full border-t border-hairline pt-2 {recent && !lastOff.clean ? 'text-down' : 'text-text-faint'}">
              LAST DOWN {spanWords(lastOff.ms).toUpperCase()} · {offWhen(lastOff.from)} TO {offWhen(lastOff.to)} · {lastOff.clean ? 'SHUT DOWN CLEANLY' : 'LOST POWER OR FROZE'}
            </p>
          {/if}
        </div>
      {/if}

      <!-- The machine's meters: one card, one line each. -->
      <div class="glass flex flex-col justify-center gap-3 px-5 py-4">
        {#each gauges as gauge (gauge.id)}
          {@const busy = gauge.percent >= BUSY_PERCENT}
          <div class="grid grid-cols-[4.25rem_1fr_2.75rem] items-center gap-3" role="img" aria-label={`${gauge.label} ${Math.round(gauge.percent)} percent, ${gauge.detail}`}>
            <span class="micro text-text-faint">{gauge.label}</span>
            <span class="min-w-0">
              <span class="block h-1.5 overflow-hidden bg-hairline">
                <span class="meter block h-full {busy ? 'bg-chiral' : 'bg-bridge'}" style="width: {Math.min(PERCENT, gauge.percent)}%"></span>
              </span>
              <span class="micro mt-1 block truncate text-text-dim">{gauge.detail}</span>
            </span>
            <span class="text-right text-[18px] font-black leading-none tabular-nums {busy ? 'text-chiral' : 'text-white'}">{Math.round(gauge.percent)}<span class="micro text-text-faint">%</span></span>
          </div>
        {:else}
          <p class="micro text-text-faint">{problem ? `VITAL SIGNS UNAVAILABLE: ${problem}` : 'READING THE BOX'}</p>
        {/each}
      </div>
    </div>
    {/if}

    {#if upcoming.length}
      <!-- What is on next, from the calendar: the coming week, three at most. -->
      <button class="glass expo t-ui mb-3 flex w-full flex-wrap items-center gap-x-6 gap-y-2 px-5 py-3 text-left hover:border-chiral/60" onclick={() => shell.setSection('calendar')}>
        <span class="micro flex items-center gap-2 text-text-faint"><CalendarDays class="h-3.5 w-3.5" />COMING UP</span>
        {#each upcoming as o (o.id + o.start)}
          {@const on = o.start.slice(0, 10) < today() ? today() : o.start.slice(0, 10)}
          <span class="min-w-0 max-w-full truncate text-[13px] text-text-dim"><span class="micro mr-1.5 {on === today() ? 'text-chiral' : 'text-text-faint'}">{dayWord(on).toUpperCase()} · {whenOn(o, on).split(' to ')[0].toUpperCase()}</span><span class="text-white">{o.title}</span></span>
        {/each}
      </button>
    {/if}

    <!-- The app on this phone: which build, and a newer one to install (Android app only). -->
    <UpdatesCard />

    <ul class="grid grid-cols-3 gap-2 sm:grid-cols-4 sm:gap-3 lg:grid-cols-6">
      {#each tiles as tile, i (tile.id)}
        <li in:fly={itemIn(i)}>
          <button
            class="expo t-ui group flex aspect-square w-full flex-col justify-between border border-hairline bg-white/[0.02] p-3 text-left hover:border-chiral/60 hover:bg-white/[0.04] active:scale-[0.97]"
            onclick={() => shell.setSection(tile.id)}
            data-tour={`tile-${tile.id}`}
          >
            <tile.icon class="h-7 w-7 text-text-faint transition-colors group-hover:text-chiral" strokeWidth={1.25} />
            <span class="min-w-0">
              <span class="block truncate text-[14px] font-bold text-white">{tile.label}</span>
              <span class="mt-0.5 block truncate text-[11px] text-text-dim">{statuses[tile.id] || SHORT[tile.id] || tile.tagline}</span>
            </span>
          </button>
        </li>
      {/each}
      {#if shell.isAdmin}
        <!-- Not a section: the machine itself, Home's Specs views. -->
        <li in:fly={itemIn(tiles.length)}>
          <button
            class="expo t-ui group flex aspect-square w-full flex-col justify-between border border-bridge/40 bg-bridge/[0.05] p-3 text-left hover:border-bridge hover:bg-bridge/[0.1] active:scale-[0.97]"
            onclick={() => pick('overview')}
          >
            <Server class="h-7 w-7 text-bridge" strokeWidth={1.25} />
            <span class="min-w-0">
              <span class="block truncate text-[14px] font-bold text-white">Specs</span>
              <span class="mt-0.5 block truncate text-[11px] text-bridge">Screen, terminal, everything</span>
            </span>
          </button>
        </li>
      {/if}
      <!-- Not a section either: the pointer becomes arrow keys, for a TV's remote. -->
      <li in:fly={itemIn(tiles.length + 1)}>
        <button
          class="expo t-ui group flex aspect-square w-full flex-col justify-between border p-3 text-left active:scale-[0.97] {tv.on ? 'border-chiral bg-chiral/[0.12]' : 'border-hairline bg-white/[0.02] hover:border-chiral/60 hover:bg-white/[0.04]'}"
          aria-pressed={tv.on}
          onclick={() => setTv(!tv.on, tv.on ? 'TV remote off' : 'TV remote on: nudge the cursor to move')}
        >
          <Tv class="h-7 w-7 transition-colors {tv.on ? 'text-chiral' : 'text-text-faint group-hover:text-chiral'}" strokeWidth={1.25} />
          <span class="min-w-0">
            <span class="block truncate text-[14px] font-bold text-white">TV remote</span>
            <span class="mt-0.5 block truncate text-[11px] {tv.on ? 'text-chiral' : 'text-text-dim'}">{tv.on ? 'On' : 'Off'}</span>
          </span>
        </button>
      </li>
    </ul>
  {/if}
</SectionFrame>

<style>
  /* The uptime clock: fixed-width digits so nothing shifts as they run. Hours, minutes and
     seconds are the reading; the thousandths are the motion, smaller and in the accent. */
  .clock {
    display: flex;
    align-items: baseline;
    font-family: ui-monospace, 'Cascadia Mono', 'SF Mono', Menlo, Consolas, monospace;
    font-variant-numeric: tabular-nums;
    font-size: clamp(34px, 7.2vw, 68px);
    font-weight: 800;
    line-height: 1;
    letter-spacing: 0.02em;
    color: #fff;
    text-shadow: 0 0 28px color-mix(in srgb, var(--color-bridge) 30%, transparent);
  }
  .clock .days {
    margin-right: 0.35em;
    color: var(--color-bridge);
  }
  .clock .unit {
    margin-left: 0.08em;
    font-size: 0.42em;
    font-weight: 700;
    letter-spacing: 0.12em;
    color: var(--color-text-faint);
  }
  .clock .colon {
    padding: 0 0.04em;
    color: var(--color-text-faint);
    animation: colon-beat 1s steps(2, jump-none) infinite;
  }
  .clock .millis {
    margin-left: 0.06em;
    font-size: 0.5em;
    font-weight: 700;
    color: var(--color-chiral);
    text-shadow: 0 0 18px color-mix(in srgb, var(--color-chiral) 55%, transparent);
  }
  @keyframes colon-beat { 50% { opacity: 0.35; } }
  .pulse {
    width: 6px;
    height: 6px;
    border-radius: 50%;
    background: var(--color-live);
    box-shadow: 0 0 10px var(--color-live);
  }
  .uptime {
    background-image: linear-gradient(90deg, color-mix(in srgb, var(--color-bridge) 7%, transparent), transparent 55%);
  }
  :global([data-motion='reduced']) .clock .colon { animation: none; }
  @media (prefers-reduced-motion: reduce) {
    .clock .colon { animation: none; }
  }

  /* A meter glides to each new reading instead of jumping. */
  .meter {
    transition:
      width 900ms var(--ease-expo),
      background-color 250ms var(--ease-expo);
  }
</style>
