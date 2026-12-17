<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { CalendarDays, House, Server, SlidersHorizontal } from '@lucide/svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { tv, setTv } from '../../lib/tv.svelte.js';
  import RemoteIcon from '../RemoteIcon.svelte';
  import { homeArtwork, homePrefsKey, homeTiles, loadHomePrefs, saveHomePrefs, shouldShowPersonalHomeContent } from '../../lib/home-prefs.js';
  import { verifiedHome } from '../../lib/home-prefs-media.js';
  import HomeCustomize from '../home/HomeCustomize.svelte';
  import MyActivity from '../home/MyActivity.svelte';
  import { fmtSize } from '../../lib/format.js';
  import { today, addDays, weekday, WEEKDAYS, whenOn } from '../../lib/calendar.js';
  import { itemIn } from '../../lib/motion.js';
  import SectionFrame from '../SectionFrame.svelte';
  import HomeBanner from '../home/HomeBanner.svelte';
  import ConnectPanel from '../ConnectPanel.svelte';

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

  const source = $derived.by(() => {
    store.accountRun; // the adapter itself isn't reactive, even on a same-box switch
    return shell.boxSource;
  });
  let active = $state(false);
  let checked = $state.raw(null);
  let editing = $state(false);
  let picker = $state(false);
  const session = $derived.by(() => {
    const personId = shell.access?.person?.id;
    const boxUrl = store.boxUrl;
    const key = homePrefsKey(boxUrl, personId);
    store.accountRun;
    if (!key || !source || store.isDemo || !glance || !shell.peopleKnown || shell.access.unknown ||
        shell.me?.id !== personId || shell.userMenuOpen || tv.on !== false || !active || problem) return null;
    return {
      key, boxUrl, personId, box: source,
      access: $state.snapshot(shell.access),
      files: $state.snapshot(store.files),
    };
  });
  const authorized = $derived(!!session && session === checked?.session);
  let prefs = $derived(loadHomePrefs(session?.boxUrl, session?.personId));
  const personal = $derived(shouldShowPersonalHomeContent({
    tvMode: tv.on, presentationMode: prefs.presentationMode, optedIn: true, authorized,
  }));
  const root = $derived(personal ? checked.pictures : '');
  const approvals = $derived(root && homeArtwork(prefs, { tvMode: tv.on, authorized }) === 'personal' ? prefs.memoriesAlbums : null);
  function save(patch) {
    if (authorized) prefs = saveHomePrefs(session.boxUrl, session.personId, { ...prefs, ...patch });
  }
  function customize(photos = false) {
    if (!authorized) return;
    picker = photos;
    editing = true;
  }
  function invalidate(err) {
    if (err?.unreachable || err?.signedOut || [401, 403].includes(err?.status)) checked = null;
  }

  $effect(() => {
    const update = () => { active = navigator.onLine && document.visibilityState === 'visible'; };
    const changed = (event) => {
      if (session && (event.key === session.key || event.key === null)) {
        editing = false;
        prefs = loadHomePrefs(session.boxUrl, session.personId);
      }
    };
    update();
    document.addEventListener('visibilitychange', update);
    window.addEventListener('online', update);
    window.addEventListener('offline', update);
    window.addEventListener('storage', changed);
    return () => {
      document.removeEventListener('visibilitychange', update);
      window.removeEventListener('online', update);
      window.removeEventListener('offline', update);
      window.removeEventListener('storage', changed);
    };
  });

  $effect(() => {
    if (!authorized) editing = false;
  });

  $effect(() => {
    const owner = session;
    checked = null;
    showStats = false;
    if (!owner) return;
    let stopped = false;
    let pending = false;
    let expiry;
    async function verify() {
      if (pending || stopped) return;
      pending = true;
      try {
        const me = await owner.box.me();
        if (stopped || owner !== session) return;
        const permission = verifiedHome(owner.access, me, owner.files);
        clearTimeout(expiry);
        checked = permission && store.checkSession() ? { ...permission, session: owner, at: Date.now() } : null;
        // Expire independently even if live updates are paused or a request hangs.
        expiry = setTimeout(() => { checked = null; }, 90_000);
      } catch {
        if (!stopped) checked = null;
      } finally {
        pending = false;
      }
    }
    untrack(verify);
    const stop = every('home.permissions', verify, STATUS_MS);
    return () => { stopped = true; clearTimeout(expiry); stop(); };
  });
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
  const subtitle = $derived(glance ? (shell.isAdmin ? vitals?.host : '') || 'Castle' : SPEC_SUBTITLES[view] || reports.find((r) => r.id === view)?.about || '');
  const greetingName = $derived(personal ? session.access.person.name || '' : '');

  // Another part of the app can open a view of Specs (the monitor window's buttons).
  $effect(() => {
    const focus = shell.focus;
    if (focus?.section === HOME && focus.view)
      untrack(() => {
        pick(focus.view);
        shell.focus = null;
      });
  });
  const available = $derived([
    ...shell.sections.filter((s) => s.id !== HOME),
    ...(shell.isAdmin ? [{ id: 'specs', label: 'Specs', icon: Server, tagline: 'Screen, terminal, everything' }] : []),
  ]);
  const tiles = $derived(personal ? homeTiles(available, prefs) : available);
  const canTransfer = $derived(available.some((tile) => tile.id === 'transfers'));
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

  /** The clock's digits: days apart, then hours, minutes, seconds. */
  const up = $derived.by(() => {
    if (upMs == null) return null;
    const ms = Math.max(0, Math.floor(upMs));
    return {
      days: Math.floor(ms / DAY_MS),
      hours: two(Math.floor((ms % DAY_MS) / HOUR_MS)),
      minutes: two(Math.floor((ms % HOUR_MS) / MINUTE_MS)),
      seconds: two(Math.floor((ms % MINUTE_MS) / SECOND_MS)),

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

  let reading = null; // a vitals reading is on its way: a slow box is not asked again meanwhile
  let misses = 0; // readings in a row the box did not answer
  async function readVitals(from) {
    if (reading === from) return;
    reading = from;
    try {
      const reading = await from.system();
      if (from !== source || !shell.isAdmin) return;
      const base = uptimeOf(reading);
      const now = performance.now();
      if (!clock || Math.abs(clock.base + (now - clock.at) - base) > CLOCK_DRIFT_MS) clock = { base, at: now };
      vitals = reading;
      problem = '';
      outage = null;
      misses = 0;
      firstMiss = 0;
      heardVitals(store.boxUrl, reading, false, shell.isAdmin);
    } catch (err) {
      if (from !== source || !shell.isAdmin) return;
      problem = err?.message || 'The box did not answer';
      // A box that stops answering for a few readings in a row (one slow reading is not an
      // outage) gets its outage page, if it ever answered on this device.
      misses += 1;
      firstMiss ||= Date.now();
      if (vitals && misses < DOWN_AFTER_MISSES) return;
      vitals = null;
      outage = lastContact(store.boxUrl, { admin: shell.isAdmin }) || noContact(store.boxUrl, firstMiss);
    } finally {
      if (reading === from) reading = null;
    }
  }

  let showStats = $state(false);
  $effect(() => {
    if (!showStats || (personal && !prefs.showBanner) || !shell.isAdmin || !glance || !source) return;
    const tick = () => {
      if (clock) upMs = clock.base + (performance.now() - clock.at);
    };
    tick();
    const timer = setInterval(tick, SECOND_MS);
    return () => clearInterval(timer);
  });

  /** One short line per section. A section that is off or unreachable keeps its tagline. */
  async function readStatuses(owner) {
    let events = [];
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
        const list = await shell.contactsSource.contacts(owner.personId);
        return `${list.length} ${list.length === 1 ? 'person' : 'people'}`;
      },
      links: async () => {
        const list = await shell.linksSource.links(owner.personId);
        return `${list.length} ${list.length === 1 ? 'link' : 'links'}`;
      },
      calendar: async () => {
        const list = await shell.calendarSource.calendarUpcoming(owner.personId, 7, 3);
        events = list;
        return list.length ? `Next: ${list[0].title}` : 'Nothing this week';
      },
      comms: async () => {
        const { conversations } = await shell.commsSource.comms(owner.personId);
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
    if (owner === session && personal) {
      statuses = next;
      upcoming = events;
    }
  }

  /** Keeps the newest entries of the box's global log on this device, for a later outage page. */
  async function keepLog(from) {
    if (store.isDemo || !shell.isAdmin || !from?.globalLog) return;
    try {
      const { entries, boot } = await from.globalLog({ limit: LOG_KEPT });
      if (from !== source || !shell.isAdmin) return;
      // Outage history survives offline. Keep event types and times, never private detail.
      heardLog(store.boxUrl, entries.map(({ at, action }) => ({ at, action })), boot, true);
      // Starts and stops only, so the last time off is found however busy the log is.
      const box = await from.globalLog({ limit: 12, group: 'box' });
      if (from === source && shell.isAdmin) lastOff = lastDown(box.entries);
    } catch {
      /* not answering: what was kept stays */
    }
  }

  /** Once per connection: the box's Tailscale address, the way in when this one fails. */
  async function keepSpare(from) {
    if (store.isDemo || !shell.isAdmin || !from?.boxInfo) return;
    try {
      const info = await from.boxInfo();
      if (from === source) heardSpare(store.boxUrl, info?.links?.tailscale, shell.isAdmin);
    } catch {
      /* an older box, or not answering: nothing to keep */
    }
  }

  /** A member's Home has no vitals: a quick question to the box tells whether it answers. */
  async function checkIn() {
    const from = store.adapter;
    try {
      await from.stats();
      if (from !== source || shell.isAdmin) return;
      problem = '';
      outage = null;
      firstMiss = 0;
      heardFrom(store.boxUrl);
    } catch (err) {
      if (from !== source || shell.isAdmin) return;
      problem = err?.message || 'The box did not answer';
      firstMiss ||= Date.now();
      outage = lastContact(store.boxUrl, { admin: false }) || noContact(store.boxUrl, firstMiss);
    }
  }

  $effect(() => {
    const from = source;
    // The box's health and the sections' states are an admin's to read; a member's Home is
    // their own tiles only.
    if (!from || !glance) return;
    problem = '';
    outage = null;
    firstMiss = 0;
    lastOff = null;
    if (!shell.isAdmin) {
      untrack(() => {
        vitals = null;
        clock = null;
        upMs = null;
        showStats = false;
      });
      if (store.isDemo) return;
      untrack(checkIn);
      return every('home.check-in', checkIn, STATUS_MS);
    }
    untrack(() => {
      vitals = null;
      clock = null;
      upMs = null;
      misses = 0;
      readVitals(from);
      keepLog(from);
      keepSpare(from);
    });
    return every('home.vitals', () => readVitals(from), VITALS_MS);
  });
  $effect(() => {
    const owner = session;
    upcoming = [];
    statuses = {};
    if (!personal || !shell.isAdmin) return;
    untrack(() => readStatuses(owner));
    return every('home.tiles', () => {
      if (owner !== session || !personal) return;
      keepLog(owner.box);
      return readStatuses(owner);
    }, STATUS_MS);
  });
</script>

<SectionFrame title={glance ? 'Home' : 'Specs'} {subtitle} tag={store.isDemo ? 'SAMPLE DATA' : ''} {items} active={view} onselect={pick}>
  {#snippet actions()}
    {#if glance}
      {#if authorized}
        <button class="flex h-9 items-center gap-2 rounded-full border border-hairline px-2.5 text-xs hover:border-chiral"
          aria-label="Customize Home" title="Customize Home" onclick={() => customize()}>
          <SlidersHorizontal size={16}/><span class="hidden sm:inline">Customize</span>
        </button>
      {/if}
      <button class="grid h-9 w-9 place-items-center rounded-full border {tv.on ? 'border-chiral bg-chiral/10 text-chiral' : 'border-hairline text-white hover:border-chiral'}"
        aria-label="TV remote" title={tv.on ? 'TV remote: on' : 'TV remote: off'} aria-pressed={tv.on}
        onclick={() => setTv(!tv.on, tv.on ? 'TV remote off' : 'TV remote on: nudge the cursor to move')}>
        <RemoteIcon size={18} />
      </button>
    {/if}
  {/snippet}
  {#if source && !glance}
    {#key source}
      <SpecsView {source} {view} onview={pick} bind:reports />
    {/key}
  {:else if !source}
    <!-- no box: the way in comes first -->
    <div class="py-2 md:py-6"><ConnectPanel /></div>
    <UpdatesCard />
  {:else if down && outage && shell.isAdmin}
    <!-- the box answered here before and now does not: Home is the outage page until it answers -->
    <OutageView record={{ ...outage, entries: (outage.entries || []).map(({ at, action }) => ({ at, action })) }} />
    <UpdatesCard />
  {:else if down && !shell.isAdmin}
    <section class="glass mb-3 border border-down/40 px-5 py-4" role="alert" aria-labelledby="member-outage-title">
      <p id="member-outage-title" class="micro text-down">CASTLE IS NOT ANSWERING</p>
      <p class="mt-2 text-[14px] text-text-dim">This box is currently unreachable. It may be restarting or offline — check back in a moment.</p>
    </section>
    <UpdatesCard />
  {:else}
    {#if down}
      <!-- the box this device remembers does not answer: say so, with the ways to reach one -->
      <p class="micro mb-3 border border-chiral/40 bg-chiral-dim px-4 py-3 text-chiral" role="alert">THE BOX THIS DEVICE IS CONNECTED TO IS NOT ANSWERING</p>
      <div class="mb-4"><ConnectPanel down /></div>
    {/if}
    {#if authorized && editing}
      <HomeCustomize bind:picker {prefs} tiles={homeTiles(available, prefs, true)} {save} close={() => editing = false}
        {root} box={source} accountKey={session.key} {invalidate}/>
    {/if}
    {#if !personal || prefs.showBanner}
      <HomeBanner admin={shell.isAdmin} handle={greetingName} box={source} accountKey={session?.key} {root}
        {approvals} checkedAt={checked?.at} choose={() => customize(true)} {invalidate} bind:showStats>
    <div class="grid gap-3 md:grid-cols-2">
      {#if up}
        <div class="uptime hud-corners glass flex flex-wrap items-end justify-between gap-x-6 gap-y-2 px-5 py-4">
          <div class="min-w-0">
            <p class="micro flex items-center gap-2 text-text-faint"><span class="pulse"></span> UPTIME</p>

            <p class="clock mt-1" aria-hidden="true">
              {#if up.days}<span class="days">{up.days}<span class="unit">D</span></span>{/if}
              <span>{up.hours}</span><span class="colon">:</span><span>{up.minutes}</span><span class="colon">:</span><span>{up.seconds}</span>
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
      </HomeBanner>
    {/if}

    {#if personal && upcoming.length}
      <!-- What is on next, from the calendar: the coming week, three at most. -->
      <button class="glass expo t-ui mb-3 flex w-full flex-wrap items-center gap-x-6 gap-y-2 px-5 py-3 text-left hover:border-chiral/60" onclick={() => shell.setSection('calendar')}>
        <span class="micro flex items-center gap-2 text-text-faint"><CalendarDays class="h-3.5 w-3.5" />COMING UP</span>
        {#each upcoming as o (o.id + o.start)}
          {@const on = o.start.slice(0, 10) < today() ? today() : o.start.slice(0, 10)}
          <span class="min-w-0 max-w-full truncate text-[13px] text-text-dim"><span class="micro mr-1.5 {on === today() ? 'text-chiral' : 'text-text-faint'}">{dayWord(on).toUpperCase()} · {whenOn(o, on).split(' to ')[0].toUpperCase()}</span><span class="text-white">{o.title}</span></span>
        {/each}
      </button>
    {/if}

    {#if personal}
      <div class="mb-3 flex items-center justify-between">
        <h2 class="micro text-text-dim">FAVORITES</h2>
        <button class="px-2 py-1 text-xs text-text-dim hover:text-chiral" onclick={() => customize()}>Edit favorites</button>
      </div>
    {/if}
    <ul class="grid grid-cols-3 gap-2 sm:grid-cols-4 sm:gap-3 lg:grid-cols-6">
      {#each tiles as tile, i (tile.id)}
        {@const specs = tile.id === 'specs'}
        <li in:fly={itemIn(i)}>
          <button
            class="expo t-ui group flex aspect-square w-full flex-col justify-between border p-3 text-left active:scale-[0.97] {specs
              ? 'border-bridge/40 bg-bridge/[0.05] hover:border-bridge hover:bg-bridge/[0.1]'
              : 'border-hairline bg-white/[0.02] hover:border-chiral/60 hover:bg-white/[0.04]'}"
            onclick={() => specs ? pick('overview') : shell.setSection(tile.id)}
            data-tour={`tile-${tile.id}`}
          >
            <tile.icon class="h-7 w-7 transition-colors {specs ? 'text-bridge' : 'text-text-faint group-hover:text-chiral'}" strokeWidth={1.25} />
            <span class="min-w-0 max-w-full">
              <span class="block truncate text-[14px] font-bold text-white">{tile.label}</span>
              <span class="mt-0.5 block truncate text-[11px] {specs ? 'text-bridge' : 'text-text-dim'}">{(personal && statuses[tile.id]) || SHORT[tile.id] || tile.tagline}</span>
            </span>
          </button>
        </li>
      {/each}
    </ul>

    <!-- Under the tiles, so the way into each part of Castle comes first. -->
    <div class="mt-3">
      {#if personal && prefs.showActivity}
        {#key session}
          <MyActivity box={source} account={session} checkedAt={checked.at} {invalidate}
            openTransfers={canTransfer ? () => shell.setSection('transfers') : null}/>
        {/key}
      {/if}

      <!-- The app on this phone: which build, and a newer one to install (Android app only). -->
      <UpdatesCard />
    </div>
  {/if}
</SectionFrame>

<style>
  .clock { font-size: clamp(1.5rem, 3vw, 3rem); font-variant-numeric: tabular-nums; font-weight: 600; }
  .days { margin-right: .35em; }
  .unit { font-size: .55em; }
  .colon { opacity: .45; }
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
  /* A meter glides to each new reading instead of jumping. */
  .meter {
    transition:
      width 900ms var(--ease-expo),
      background-color 250ms var(--ease-expo);
  }
</style>
