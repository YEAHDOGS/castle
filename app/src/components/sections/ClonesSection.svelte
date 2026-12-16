<!-- ClonesSection: a workbench of machines. Boxes is the home: one click starts a container
     of a Linux system or an Android phone (up in seconds), and below it every machine there is,
     running ones first. Automations are recipes with any number of bots, each on its own
     machine. Systems is the whole catalogue (containers, VMs, emulators, Docker desktops):
     click a tile to start a disk that exists, make a new machine, or run a temporary one.
     Benchmarks shows how long launches took.

     Where machines run (lib/clones-modes.js): on this computer when this is the desktop app
     (its own box, here), on the connected box (its screens come here, with controls), both
     side by side when both can, or neither, and then the section says how to get one. The
     place picked stays picked: when it cannot run machines, the section says why and offers
     the other one, and nothing starts there until that is pressed. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { Boxes, Bot, Monitor, Play, Square, Power, Plus, Trash2, Pencil, Search, Timer, LayoutGrid, ScrollText, Container, Smartphone, Zap, FileCode, CalendarClock, BookOpen, ListChecks, Laptop, Server, Plug, WifiOff, RefreshCw, OctagonX } from '@lucide/svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { backStep } from '../../lib/back.js';
  import { fmtSize, uid } from '../../lib/format.js';
  import { isDesktopApp, localBox, HttpAdapter, knownBoxes } from '../../lib/box.js';
  import { deviceKind, clonesModes, pickMode, otherWays, startKeys, guideSteps } from '../../lib/clones-modes.js';
  import { prefs } from '../../lib/prefs.svelte.js';
  import { STATE_LABEL, STATE_TONE, INPUT, BTN, BTN_PRIMARY, BTN_STOP, FAMILIES, fmtSeconds } from '../../lib/clones-ui.js';
  import SectionFrame from '../SectionFrame.svelte';
  import Notice from '../Notice.svelte';
  import DockedPhones from '../clones/DockedPhones.svelte';
  import Deployments from '../clones/Deployments.svelte';
  import VmScreen from '../VmScreen.svelte';
  import BotPanel from '../clones/BotPanel.svelte';
  import LaunchDialog from '../clones/LaunchDialog.svelte';
  import AutomationEditor from '../clones/AutomationEditor.svelte';
  import ResultsPanel from '../clones/ResultsPanel.svelte';
  import { stableWaiting } from '../../lib/stable-waiting.svelte.js';
  import { NOT_HOSTED } from '../../lib/hosted.js';
  /** The guide carries the language's pages and a Markdown reader: loaded when it is opened. */
  const loadGuide = () => import('../clones/ScriptGuide.svelte');

  const SECOND_MS = 1000;
  const CONFIRM_MS = 4000;
  const NO_CLONES = 'not started with --clonewars';
  const ADMIN = 'Admin';
  const VIEWS = [
    { id: 'boxes', label: 'Boxes', icon: Container },
    { id: 'docked', label: 'Docked phones', icon: Smartphone },
    { id: 'deployments', label: 'Deployments', icon: ListChecks },
    { id: 'automations', label: 'Automations', icon: Bot },
    { id: 'systems', label: 'Systems', icon: LayoutGrid },
    { id: 'guide', label: 'Castle script', icon: BookOpen },
    { id: 'benchmarks', label: 'Benchmarks', icon: Timer },
  ];
  const KIND_LABEL = { main: 'MAIN DISK', instance: 'OWN DISK', temporary: 'TEMPORARY' };
  const ENGINE_LABEL = { container: 'CONTAINER', vm: 'VIRTUAL MACHINE', emulator: 'EMULATOR' };
  /** Catalogue filter by how a system runs. */
  const ENGINES = [
    { id: '', label: 'All' },
    { id: 'container', label: 'Containers' },
    { id: 'vm', label: 'Virtual machines' },
    { id: 'other', label: 'Emulators & desktops' },
  ];
  const engineOf = (t) => (t.runtime === 'container' ? 'container' : t.runtime ? 'other' : 'vm');
  /** The one-click boxes, in this order; a short name for each. */
  const QUICK = [
    { target: 'container-debian', label: 'Debian', hint: 'Browser bots (Firefox)' },
    { target: 'container-ubuntu', label: 'Ubuntu', hint: '24.04 LTS' },
    { target: 'container-arch', label: 'Arch', hint: 'Rolling, pacman' },
    { target: 'container-fedora', label: 'Fedora', hint: 'dnf' },
    { target: 'container-android', label: 'Android', hint: 'Google emulator' },
  ];
  const MODE_LABEL = { existing: 'EXISTING DISK', new: 'NEW MACHINE', temporary: 'TEMPORARY', automation: 'AUTOMATION' };

  // ?view=deployments (or another view) opens straight on it, so a link can point at it.
  const askedView = new URLSearchParams(location.search).get('view');
  let view = $state(VIEWS.some((v) => v.id === askedView) ? askedView : 'boxes');
  let automations = $state([]);
  let lab = $state({ targets: [], machines: [], bench: [] });
  let problem = $state('');
  let loaded = $state(false);
  let busy = $state(false);
  let turningOn = $state(false);
  let query = $state('');
  let family = $state('');
  let engineFilter = $state('');
  let throwaway = $state(false); // quick boxes: removed when they stop
  let picked = $state(null); // the system whose launch dialog is open
  let editing = $state(null); // { initial, draft } while the automation editor is open
  let openMachine = $state(''); // id of the machine whose log and screen are shown

  // Back closes a machine's screen and log. The launch dialog and the editor close on Escape.
  $effect(() =>
    backStep(() => {
      if (!openMachine) return false;
      openMachine = '';
      return true;
    }),
  );
  let confirming = $state(''); // id of the thing whose delete button was pressed once

  // ANSWER IT on a waiting automation (StableCall): its card, with the bot's screen in Take Control.
  let calledAt = 0; // the call already acted on: the view moves once per ANSWER IT, never again
  $effect(() => {
    const call = stableWaiting.call;
    if (!call || call.at === calledAt || !automations.some((a) => a.id === call.automation)) return; // acted on once the list is read
    calledAt = call.at;
    view = 'automations';
    requestAnimationFrame(() => document.getElementById(`automation-${call.automation}`)?.scrollIntoView({ block: 'start', behavior: 'smooth' }));
    // A bot whose screen never shows (it stopped meanwhile) does not keep the call.
    setTimeout(() => stableWaiting.call?.at === call.at && (stableWaiting.call = null), 30_000);
  });
  const calledBot = (a, bot) => stableWaiting.call?.automation === a.id && stableWaiting.call?.bot === bot.id;

  // ---- Where machines run ----

  const MODE_KEY = 'castle.clones.mode';
  const device = deviceKind({ app: isDesktopApp(), ua: typeof navigator === 'undefined' ? '' : navigator.userAgent });
  let online = $state(typeof navigator === 'undefined' || navigator.onLine !== false);
  let local = $state(null); // the desktop app's own box: { state, url, host } (clones-modes.js)
  let localSource = $state.raw(null); // and the way to reach it
  let boxFacts = $state(null); // the connected box: { state, url, name, host }
  let asked = $state(readAsked()); // the place picked, remembered from the last visit
  let rechecking = $state(false);

  function readAsked() {
    try {
      return localStorage.getItem(MODE_KEY) || '';
    } catch {
      return '';
    }
  }

  function choose(id) {
    asked = id;
    try {
      localStorage.setItem(MODE_KEY, id);
    } catch {
      /* storage blocked: the choice lasts while the section is open */
    }
  }

  /** What a box says it has for running machines. `again`: its tools are asked anew, not its last answer. */
  async function hostOf(from, again) {
    if (again && typeof from.call === 'function') {
      try {
        return await (await from.call('/clones/host/recheck', { method: 'POST' })).json();
      } catch (err) {
        if (err?.status !== 404 && err?.status !== 405) throw err; // an older box only answers the plain question
      }
    }
    return typeof from.cloneHost === 'function' ? from.cloneHost() : null;
  }

  /** The reading as facts. An answer that is an error (an older box, or one that signed this
   *  device out) still answered: the sections below say what is wrong. No answer at all is
   *  unreachable, and 503 is a box that says why it runs no machines now. */
  async function factsOf(from, again) {
    try {
      return { state: 'ok', host: await hostOf(from, again) };
    } catch (err) {
      if (err?.status === 503) return { state: 'paused', host: null, problem: err.message };
      return { state: err?.status ? 'ok' : 'unreachable', host: null, problem: err?.message };
    }
  }

  /** The desktop app's own box: started if it is not running, then asked what it has.
   *  `quiet`: what the screen says now stays until the answer is here. */
  async function readLocal({ again = false, quiet = false } = {}) {
    if (device !== 'desktop' || store.isDemo) {
      local = null;
      return;
    }
    if (!quiet) local = { state: 'checking' };
    try {
      const own = await localBox();
      if (own.tunnel) {
        local = { state: 'none', problem: 'This app reaches its box through the tunnel, so it runs no box on this computer.' };
        return;
      }
      localSource = store.boxUrl === own.url ? store.adapter : new HttpAdapter({ url: own.url, token: own.token });
      const facts = await factsOf(localSource, again);
      local = facts.state === 'unreachable' ? { ...facts, state: 'none' } : { ...facts, url: own.url };
    } catch (err) {
      local = { state: 'none', problem: typeof err === 'string' ? err : err?.message || 'The Castle app could not start its box on this computer.' };
    }
  }

  /** The connected box: what it has for running machines, or that it does not answer. */
  async function readBoxFacts(from, { again = false, quiet = false } = {}) {
    if (!from) {
      boxFacts = null;
      return;
    }
    const url = from.url || 'demo';
    const name = knownBoxes().find((b) => b.url === url)?.name || '';
    if (!quiet) boxFacts = { state: 'checking', url, name };
    const facts = await factsOf(from, again);
    if (shell.clonesSource === from) boxFacts = { ...facts, url, name };
  }

  /** Check again: both places are asked what they have now. */
  async function recheck() {
    rechecking = true;
    await Promise.all([readLocal({ again: true, quiet: true }), readBoxFacts(shell.clonesSource, { again: true, quiet: true })]);
    rechecking = false;
    await refresh();
  }

  readLocal();
  $effect(() => {
    const from = shell.clonesSource;
    untrack(() => readBoxFacts(from));
  });
  $effect(() => {
    const seen = () => {
      online = navigator.onLine !== false;
      readBoxFacts(shell.clonesSource);
    };
    window.addEventListener('online', seen);
    window.addEventListener('offline', seen);
    return () => {
      window.removeEventListener('online', seen);
      window.removeEventListener('offline', seen);
    };
  });

  const wanted = $derived(store.isDemo ? '' : asked); // the demo has one pretend box, whatever was picked
  const ways = $derived(clonesModes({ device, online, local, box: boxFacts, asked: wanted }));
  const mode = $derived(pickMode(ways.modes, wanted));
  const current = $derived(ways.modes.find((m) => m.id === mode) || null);
  const others = $derived(otherWays(ways.modes, mode));
  // Nothing picked yet: the place the section opened on is the one, so it does not move to the
  // other machine when this one stops answering.
  $effect(() => {
    if (!asked && !store.isDemo && current?.ready && !ways.modes.some((m) => m.checking)) asked = mode;
  });
  /** The machines' box: this computer's own, or the connected one. */
  const onConnected = $derived(mode === 'box' || (mode === 'here' && !!local?.url && local.url === store.boxUrl));
  const source = $derived(current?.gone ? null : mode === 'here' && !onConnected ? (local?.state === 'ok' || local?.state === 'paused' ? localSource : null) : mode ? shell.clonesSource : null);
  const place = $derived(mode === 'here' ? 'this computer' : 'this box');
  // This computer's own box answers to its token: whoever sits here is its owner.
  const allowed = $derived(!onConnected || shell.user.role === ADMIN);
  /** The box runs as the Windows service: machines and phones are off there (lib/hosted.js). */
  const offHere = $derived(!!source && problem === NOT_HOSTED);
  const running = $derived(new Set(lab.machines.filter((m) => m.state === 'running' || m.state === 'launching').map((m) => m.target)));
  const shown = $derived.by(() => {
    const q = query.trim().toLowerCase();
    return lab.targets
      .filter((t) => (!family || t.family === family) && (!engineFilter || engineOf(t) === engineFilter))
      .filter((t) => !q || `${t.id} ${t.name} ${t.description} ${t.family} ${t.runtime}`.toLowerCase().includes(q))
      .sort((a, b) => Number(b.built) - Number(a.built) || Number(engineOf(b) === 'container') - Number(engineOf(a) === 'container'));
  });
  const quick = $derived(QUICK.map((q) => ({ ...q, system: lab.targets.find((t) => t.id === q.target) })).filter((q) => q.system));
  /** Running and starting machines first, then the rest by name. */
  const machines = $derived(
    [...lab.machines].sort((a, b) => {
      const up = (m) => (m.state === 'running' || m.state === 'launching' ? 0 : 1);
      return up(a) - up(b) || a.name.localeCompare(b.name);
    }),
  );
  const liveCount = $derived(lab.machines.filter((m) => m.state === 'running' || m.state === 'launching').length);
  /** Fastest good launch per system, apart for first builds and for ordinary boots. */
  const records = $derived.by(() => {
    const best = new Map();
    for (const b of lab.bench) {
      if (!b.ok) continue;
      const entry = best.get(b.target) || { target: b.target, build: null, boot: null };
      const slot = b.firstBoot ? 'build' : 'boot';
      if (entry[slot] == null || b.readySeconds < entry[slot]) entry[slot] = b.readySeconds;
      best.set(b.target, entry);
    }
    return [...best.values()];
  });
  const targetName = (id) => lab.targets.find((t) => t.id === id)?.name || id;

  /** Automation Stable is off on this box: ask the box to find its clonewars folder and turn it on. */
  async function turnOn() {
    turningOn = true;
    try {
      await source.clonesEnable();
      await refresh();
      if (onConnected) readBoxFacts(shell.clonesSource);
      if (local?.state === 'ok') {
        const host = await localSource.cloneHost().catch(() => local.host);
        local = { ...local, host };
      }
      store.toast('Automation Stable is on');
    } catch (err) {
      store.toast(err?.message || 'Automation Stable could not be turned on');
    } finally {
      turningOn = false;
    }
  }

  /** Starts carry a key, so one sent again after its answer was lost does not start twice. */
  const once = startKeys(uid);
  const startMachine = (body) => once(`${mode} ${JSON.stringify(body)}`, (idempotencyKey) => source.cloneMachineStart({ ...body, idempotencyKey }));
  /** The same for a bot's START: its panel's source, with the key added to that one call. */
  const botSource = $derived.by(() => {
    const [from, where] = [source, mode];
    if (typeof from?.post !== 'function') return from;
    const cloneStart = (id, bot = '') => once(`${where} ${id}/${bot}`, async (idempotencyKey) => (await from.post('/clones/start', { id, bot, idempotencyKey })).json());
    return new Proxy(from, {
      get(target, name) {
        if (name === 'cloneStart') return cloneStart;
        const value = target[name];
        return typeof value === 'function' ? value.bind(target) : value;
      },
    });
  });

  /** The emergency stop: everything that runs or is starting there. It waits for nothing else. */
  let stoppingAll = $state(false);
  async function stopAll() {
    stoppingAll = true;
    try {
      const { stopped, failed } = await (await source.call('/clones/stop-all', { method: 'POST' })).json();
      if (failed.length) store.toast(`Not everything stopped. ${failed.join('; ')}`);
      else store.toast(stopped.length ? `Stopped ${stopped.length} machine${stopped.length === 1 ? '' : 's'}` : 'Nothing was running');
    } catch (err) {
      store.toast(err?.message || 'The machines could not be stopped');
    } finally {
      stoppingAll = false;
      refresh();
    }
  }

  async function refresh(from = source) {
    if (!from) {
      automations = [];
      loaded = true;
      return;
    }
    try {
      const [list, machines] = await Promise.all([from.clones(), from.cloneMachines()]);
      if (from !== source) return; // another place was picked meanwhile: this is not its list
      automations = list;
      lab = machines;
      problem = '';
    } catch (err) {
      if (from !== source) return;
      problem = err?.message || 'Automation Stable could not be read';
      // It went away or was paused since it was last asked: say so in its own words.
      if (current?.ready && (err?.status === 503 || err?.unreachable)) readAgain();
    }
    loaded = true;
  }

  /** Reads the picked place again without changing the screen until the answer is here. */
  function readAgain() {
    if (!onConnected) return readLocal({ quiet: true });
    return readBoxFacts(shell.clonesSource, { quiet: true });
  }

  /** Runs one box call, hands its answer to `apply`, and resolves true when it worked. */
  async function act(call, done, apply) {
    busy = true;
    try {
      apply(await call());
      if (done) store.toast(done);
      return true;
    } catch (err) {
      store.toast(err?.message || 'That did not work');
      return false;
    } finally {
      busy = false;
    }
  }

  /** The box answers an automation call with that automation, or with the whole list. */
  function applyAutomation(result) {
    if (Array.isArray(result)) automations = result;
    else if (automations.some((a) => a.id === result.id)) automations = automations.map((a) => (a.id === result.id ? result : a));
    else automations = [...automations, result];
  }
  const applyLab = (result) => (lab = result);
  const actAutomation = (call, done) => act(call, done, applyAutomation);

  /** The editor's Clear its results: the list is read again, so its card shows no runs. */
  const clearResults = (id) => act(() => source.cloneClearResults(id), 'Its results are cleared', () => refresh());

  async function launch(body) {
    const ok = await act(() => startMachine(body), 'Starting the machine', applyLab);
    if (!ok) return;
    picked = null;
    view = 'boxes';
  }

  /** The next free name for a quick box: debian-1, debian-2, ... */
  function nextName(label) {
    const base = label.toLowerCase();
    const taken = new Set(lab.machines.map((m) => m.id));
    let n = 1;
    while (taken.has(`${base}-${n}`)) n++;
    return `${base}-${n}`;
  }

  /** One click: a new container of that system, started at once, with its screen open. */
  async function quickBox(q) {
    const name = nextName(q.label);
    const body = throwaway ? { mode: 'temporary', target: q.target } : { mode: 'new', target: q.target, name };
    const before = new Set(lab.machines.map((m) => m.id));
    const ok = await act(() => startMachine(body), `Starting ${throwaway ? 'a throwaway ' + q.label : name}`, applyLab);
    if (!ok) return;
    // The machine this click made: a throwaway gets a name of the box's choosing, so it is the new one.
    const made = throwaway ? lab.machines.find((m) => m.target === q.target && !before.has(m.id)) : lab.machines.find((m) => m.id === name);
    if (made) openMachine = made.id;
  }

  async function saveAutomation(def) {
    if (await actAutomation(() => source.cloneAutomationSave(def), def.id ? 'Saved' : 'Automation created')) {
      editing = null;
      if (view === 'guide') view = 'automations';
    }
  }

  /** Deleting takes two presses: the first arms the button for a few seconds. */
  function twice(id, run) {
    if (confirming !== id) {
      confirming = id;
      setTimeout(() => confirming === id && (confirming = ''), CONFIRM_MS);
      return;
    }
    confirming = '';
    run();
  }

  $effect(() => {
    const from = source;
    untrack(() => {
      loaded = false;
      openMachine = ''; // a machine of the other place is not here
      refresh(from);
    });
  });

  // Re-read states and logs on the interval chosen in Settings > Automation Stable.
  $effect(() => {
    return every('stable.machines', () => {
      if (busy) return;
      // A place that cannot run machines now is asked again: it may have come back.
      if (current && !current.ready && !current.checking && !current.gone && (onConnected || local?.state === 'paused')) readAgain();
      return refresh();
    }, prefs.get('clones.pollSeconds') * SECOND_MS);
  });
</script>

<SectionFrame
  title="Automation Stable"
  subtitle="Machines, docked phones, deployments and automations"
  tag={store.isDemo ? 'SAMPLE DATA' : ''}
  items={VIEWS}
  active={view}
  onselect={(id) => (view = id)}
>
  {#if ways.modes.length && !ways.guide && view !== 'guide' && allowed}
    {#if ways.modes.length > 1}
      <div class="mb-2 grid gap-2 sm:grid-cols-2" role="group" aria-label="Where machines run">
        {#each ways.modes as m (m.id)}
          {@const Icon = m.id === 'here' ? Laptop : Server}
          <button
            aria-pressed={mode === m.id}
            onclick={() => choose(m.id)}
            class="expo t-hover glass flex items-center gap-3 border px-3 py-2.5 text-left transition-colors hover:border-chiral/60 {mode === m.id ? '!border-chiral/70' : 'border-hairline'}"
          >
            <Icon class="h-5 w-5 shrink-0 {mode === m.id ? 'text-chiral' : 'text-text-faint'}" strokeWidth={1.5} />
            <span class="min-w-0">
              <span class="block truncate text-[14px] font-bold text-white">{m.title}</span>
              <span class="micro block truncate {m.ready ? 'text-text-faint' : 'text-chiral'}">
                {m.checking ? 'CHECKING' : m.ready ? [...m.engines, m.off ? 'OFF' : ''].filter(Boolean).join(' · ').toUpperCase() || 'READY' : m.paused ? 'PAUSED' : 'NOT READY'}
              </span>
            </span>
          </button>
        {/each}
      </div>
    {/if}
    {#if current?.ready && !current.off && typeof source?.call === 'function'}
      <div class="mb-2 flex flex-wrap items-center justify-end gap-2">
        <button class={BTN} disabled={rechecking} onclick={recheck} title="Asks Docker, QEMU and PowerShell again">
          <RefreshCw class="h-3.5 w-3.5 {rechecking ? 'animate-spin' : ''}" /> CHECK AGAIN
        </button>
        <!-- never waits for another call (busy): this is the way out when one hangs -->
        <button class={BTN_STOP} disabled={stoppingAll} onclick={() => twice('stop-all', stopAll)} title="Stops every machine and bot that runs or is starting on {place}">
          <OctagonX class="h-4 w-4" /> {stoppingAll ? 'STOPPING' : confirming === 'stop-all' ? 'STOP ALL OF IT?' : 'EMERGENCY STOP'}
        </button>
      </div>
      {#each current.cautions || [] as said (said)}
        <p class="mb-2 text-[12px] leading-relaxed text-chiral" role="status">{said}</p>
      {/each}
    {/if}
    {#if current && !current.checking && current.note}
      <p class="mb-4 flex flex-wrap items-center gap-x-2 text-[12px] leading-relaxed text-text-dim">
        {#if ways.modes.length === 1}
          <span class="micro text-white">{current.title.toUpperCase()}{current.engines.length ? ` · ${current.engines.join(' · ').toUpperCase()}` : ''}</span>
        {/if}
        <span>{current.note}</span>
        {#if ways.offline}<span class="text-chiral">Offline: machines already made still start. A new system needs the internet once, to download.</span>{/if}
      </p>
    {/if}
  {/if}
  {#if view === 'guide'}
    {#await loadGuide()}
      <p class="micro text-text-faint">OPENING THE GUIDE</p>
    {:then { default: ScriptGuide }}
      <ScriptGuide ontry={allowed && source && loaded && !problem ? (draft) => (editing = { initial: null, draft }) : null} />
    {/await}
  {:else if !allowed}
    <Notice icon={Boxes} title="ADMINS ONLY">
      Automation Stable starts virtual machines on the box, so only an admin can use this section. Switch person from the Castle mark, top left.
    </Notice>
  {:else if offHere && view !== 'deployments'}
    <p class="text-[13px] text-text-dim">{NOT_HOSTED}</p>
  {:else if ways.guide && !(source && (view === 'docked' || view === 'deployments'))}
    <Notice icon={ways.offline ? WifiOff : Boxes} title="NOTHING HERE CAN RUN MACHINES YET">
      {#each ways.modes as m (m.id)}
        <p class="mb-2"><span class="text-white">{m.title}:</span> {m.reason}</p>
      {/each}
      <ol class="mt-3 list-decimal space-y-2 pl-5 text-left">
        {#each guideSteps(device) as step, i (i)}<li>{step}</li>{/each}
      </ol>
      <button class="{BTN} mx-auto mt-4" disabled={rechecking} onclick={recheck}><RefreshCw class="h-3.5 w-3.5 {rechecking ? 'animate-spin' : ''}" /> CHECK AGAIN</button>
      <button class="{BTN_PRIMARY} mx-auto mt-4" onclick={() => (store.connectOpen = true)}><Plug class="h-4 w-4" /> CONNECT TO A BOX</button>
      <p class="mt-3">Or open the <a class="text-bridge underline" href="/demo">demo</a> to try it with a pretend launch.</p>
    </Notice>
  {:else if current?.checking}
    <p class="micro text-text-faint">CHECKING WHERE MACHINES CAN RUN</p>
  {:else if current && !current.ready && (current.gone || !(view === 'deployments' || (view === 'docked' && !current.paused)))}
    <!-- The place picked cannot run machines now. Nothing moves to the other one by itself. -->
    <Notice icon={ways.offline ? WifiOff : Boxes} title="{current.title.toUpperCase()}: {current.paused ? 'PAUSED' : 'UNAVAILABLE'}">
      <p role="status">{current.reason}</p>
      {#if others.length}<p class="mt-2">Nothing starts anywhere else unless you switch.</p>{/if}
      <div class="mt-4 flex flex-wrap justify-center gap-2">
        {#if !current.gone}
          <button class={BTN} disabled={rechecking} onclick={recheck}><RefreshCw class="h-3.5 w-3.5 {rechecking ? 'animate-spin' : ''}" /> CHECK AGAIN</button>
        {/if}
        {#each others as other (other.id)}
          <button class={BTN_PRIMARY} onclick={() => choose(other.id)}>{other.label}</button>
        {/each}
      </div>
    </Notice>
  {:else if !source}
    <Notice icon={Boxes} title="NO BOX CONNECTED">
      Automation Stable runs on a Castle box. Connect to one from Storage, or open the
      <a class="text-bridge underline" href="/demo">demo</a> to try it with a pretend launch.
    </Notice>
  {:else if view === 'docked'}
    <!-- before the checks below: phones are read on their own, with or without the clonewars folder -->
    <DockedPhones {source} />
  {:else if view === 'deployments'}
    <!-- also before the checks below: deployments are the box's own, with or without clonewars -->
    <Deployments {source} />
  {:else if !loaded}
    <p class="micro text-text-faint">CHECKING THE BOX</p>
  {:else if problem.includes(NO_CLONES)}
    <Notice icon={Boxes} title="AUTOMATION STABLE IS OFF ON THIS BOX">
      This box was started without its <span class="text-white">clonewars</span> folder, so it cannot run machines yet. Turn it
      on here and the box finds the folder itself. No restart needed.
      <button disabled={turningOn} onclick={turnOn} class="{BTN_PRIMARY} mx-auto mt-4">
        <Power class="h-4 w-4" strokeWidth={2} /> {turningOn ? 'TURNING ON' : 'TURN ON AUTOMATION STABLE'}
      </button>
    </Notice>
  {:else if problem}
    <Notice icon={Boxes} title="AUTOMATION STABLE UNAVAILABLE">{problem}</Notice>
  {:else if view === 'boxes'}
    <section class="hud-corners glass mb-5 p-4">
      <div class="mb-3 flex flex-wrap items-center gap-3">
        <Zap class="h-4 w-4 text-chiral" />
        <h2 class="micro flex-1 text-white">NEW BOX IN SECONDS</h2>
        <label class="micro flex items-center gap-2 text-text-faint" title="A throwaway box is removed, with everything in it, when it stops">
          <input type="checkbox" bind:checked={throwaway} class="accent-chiral" /> THROWAWAY
        </label>
      </div>
      {#if quick.length}
        <div class="grid grid-cols-2 gap-2 sm:grid-cols-3 xl:grid-cols-5">
          {#each quick as q (q.target)}
            {@const Icon = q.system.family === 'android' ? Smartphone : Container}
            <button disabled={busy || lab.docker === false} onclick={() => quickBox(q)} title={q.system.description}
              class="expo t-hover flex items-center gap-3 border border-hairline bg-white/[0.02] px-3 py-3 text-left transition-colors hover:border-chiral/60 disabled:opacity-40">
              <Icon class="h-6 w-6 shrink-0 text-chiral" strokeWidth={1.5} />
              <span class="min-w-0">
                <span class="block text-[14px] font-bold text-white">{q.label}</span>
                <span class="micro block truncate text-text-faint">{q.hint.toUpperCase()}</span>
              </span>
            </button>
          {/each}
        </div>
        <p class="mt-2 text-[12px] leading-relaxed text-text-dim">
          {#if lab.docker === false}
            Boxes are Docker containers, and Docker is not installed on {place}. Install Docker Desktop, then press Check again.
          {:else}
            A container, not a VM: no kernel to boot, only the memory its programs use. The first box of a system builds its image once (a minute or two{quick.some((q) => q.system.family === 'android') ? ', a few for Android' : ''}); after that a box is up in seconds. {throwaway ? 'Throwaway: it is removed when it stops.' : 'It is kept when it stops, with what was installed in it.'}
          {/if}
        </p>
      {:else}
        <p class="text-[12px] text-text-dim">This box's Clonewars has no container systems yet.</p>
      {/if}
    </section>

    <div class="mb-3 flex items-center gap-3">
      <h2 class="micro flex-1 text-text-faint">{lab.machines.length} MACHINE{lab.machines.length === 1 ? '' : 'S'}{liveCount ? ` · ${liveCount} RUNNING` : ''}</h2>
      <button class={BTN} onclick={() => (view = 'systems')}><LayoutGrid class="h-3.5 w-3.5" /> ALL SYSTEMS</button>
    </div>
    {#if !machines.length}
      <Notice icon={Monitor} title="NO MACHINES YET">Start a box above, or pick any system under All systems.</Notice>
    {/if}
    <ul class="grid gap-3 xl:grid-cols-2">
      {#each machines as m (m.id)}
        {@const live = m.state === 'running' || m.state === 'launching'}
        {@const open = openMachine === m.id}
        {@const sys = lab.targets.find((t) => t.id === m.target)}
        {@const Icon = sys?.family === 'android' ? Smartphone : m.engine === 'container' ? Container : Monitor}
        <li class="glass p-4 {open ? 'xl:col-span-2' : ''}">
          <div class="flex flex-wrap items-center gap-3">
            <Icon class="h-7 w-7 shrink-0 {m.state === 'running' ? 'text-live' : 'text-text-faint'}" strokeWidth={1.25} />
            <div class="min-w-0 flex-1">
              <p class="truncate text-[15px] font-semibold text-white">{m.name}</p>
              <p class="micro mt-1 flex flex-wrap gap-x-3 text-text-faint">
                {#if m.engine}<span class={m.engine === 'container' ? 'text-chiral' : ''}>{ENGINE_LABEL[m.engine] || m.engine.toUpperCase()}</span>{/if}
                {#if m.kind !== 'main'}<span>{targetName(m.target)}</span>{/if}
                {#if m.kind === 'temporary'}<span>THROWAWAY</span>{:else if m.engine !== 'container'}<span>{KIND_LABEL[m.kind]}</span>{/if}
                {#if m.diskBytes}<span>{fmtSize(m.diskBytes)}</span>{/if}
              </p>
            </div>
            <p class="micro flex items-center gap-2 {STATE_TONE[m.state]}" role="status">
              <span class="h-2 w-2 rounded-full bg-current {m.state === 'launching' ? 'animate-pulse' : ''}"></span>
              {STATE_LABEL[m.state] || m.state}
            </p>
            {#if live}
              <button disabled={busy} class={BTN_STOP} onclick={() => act(() => source.cloneMachineStop(m.id), m.engine === 'container' ? 'Stopping the container' : 'Shutting the machine down', applyLab)}>
                <Square class="h-3.5 w-3.5 fill-current" /> STOP
              </button>
            {:else if m.kind !== 'temporary'}
              <button disabled={busy} class={BTN} onclick={() => { openMachine = m.id; act(() => startMachine({ mode: 'existing', machine: m.id }), 'Starting the machine', applyLab); }}>
                <Play class="h-3.5 w-3.5 fill-current" /> START
              </button>
            {/if}
            <button class={BTN} aria-pressed={open} title="Screen and log" onclick={() => (openMachine = open ? '' : m.id)}><ScrollText class="h-4 w-4" /></button>
            {#if m.kind !== 'main' && !live}
              <button disabled={busy} class={BTN} title="Delete this machine and its disk" onclick={() => twice(m.id, () => act(() => source.cloneMachineDelete(m.id), 'Machine deleted', applyLab))}>
                <Trash2 class="h-4 w-4" />{#if confirming === m.id}DELETE IT AND ITS DISK?{/if}
              </button>
            {/if}
          </div>
          {#if open}
            {#if m.state === 'running' && source.cloneScreen}<VmScreen {source} id={m.key} controllable={m.controllable} local={mode === 'here'} android={sys?.family === 'android'} name={m.name} />{/if}
            <details class="mt-3" open={m.state !== 'running'}>
              <summary class="micro cursor-pointer text-text-faint hover:text-white">WHAT THE BOX DID</summary>
              <pre class="mt-2 max-h-56 overflow-auto border border-hairline bg-black/60 p-3 font-mono text-[11px] leading-relaxed text-text-dim">{m.log.length ? m.log.join('\n') : m.state === 'running' ? 'Running. It was started outside this screen, so there is no launch log here.' : 'Nothing yet.'}</pre>
            </details>
          {/if}
        </li>
      {/each}
    </ul>
  {:else if view === 'systems'}
    <div class="mb-3 flex flex-wrap items-center gap-3">
      <label class="relative min-w-[14rem] flex-1">
        <Search class="pointer-events-none absolute left-3 top-3 h-4 w-4 text-text-faint" />
        <input bind:value={query} type="search" placeholder="Search {lab.targets.length} systems" spellcheck="false" class="{INPUT} pl-9" />
      </label>
    </div>
    <div class="mb-4 flex flex-wrap gap-x-5 gap-y-2">
      <div class="flex flex-wrap gap-1" role="group" aria-label="How it runs">
        {#each ENGINES as e (e.id)}
          <button class="{BTN} {engineFilter === e.id ? '!border-chiral/70 !text-chiral' : ''}" aria-pressed={engineFilter === e.id} onclick={() => (engineFilter = e.id)}>{e.label.toUpperCase()}</button>
        {/each}
      </div>
      <div class="flex flex-wrap gap-1" role="group" aria-label="Kind of system">
        {#each FAMILIES as f (f.id)}
          <button class="{BTN} {family === f.id ? '!border-chiral/70 !text-chiral' : ''}" aria-pressed={family === f.id} onclick={() => (family = f.id)}>{f.label.toUpperCase()}</button>
        {/each}
      </div>
    </div>
    <ul class="grid gap-3 sm:grid-cols-2 xl:grid-cols-3 2xl:grid-cols-4">
      {#each shown as t (t.id)}
        {@const kind = engineOf(t)}
        <li>
          <button onclick={() => (picked = t)} class="expo t-hover hud-corners glass flex h-full w-full flex-col p-4 text-left transition-colors hover:border-chiral/60">
            <span class="flex w-full items-start gap-2">
              <span class="min-w-0 flex-1 text-[15px] font-bold leading-snug text-white">{t.name}</span>
              {#if running.has(t.id)}<span class="mt-1.5 h-2 w-2 shrink-0 animate-pulse rounded-full bg-live" title="Running"></span>{/if}
            </span>
            <span class="mt-1 line-clamp-2 flex-1 text-[12px] leading-relaxed text-text-dim">{t.description}</span>
            <span class="micro mt-3 flex flex-wrap gap-x-3 gap-y-1 text-text-faint">
              <span class={kind === 'container' ? 'text-chiral' : ''}>{kind === 'container' ? 'CONTAINER' : kind === 'vm' ? 'VM' : t.runtime === 'avd' ? 'EMULATOR' : 'DOCKER DESKTOP'}</span>
              <span>{(t.family || 'other').toUpperCase()}</span>
              {#if t.built}<span class="text-live">{kind === 'container' ? 'MADE' : 'BUILT'}</span>{/if}
              {#if t.disks > 1}<span>{t.disks} DISKS</span>{/if}
              {#if t.automatable ?? t.inject}<span>AUTOMATABLE</span>{/if}
            </span>
          </button>
        </li>
      {/each}
    </ul>
    {#if !shown.length}
      <p class="mt-6 text-[13px] leading-relaxed text-text-dim">
        Nothing matches. The catalogue is Clonewars' own target list (clonewars/modules/targets.ps1): a system added there shows up here.
      </p>
    {/if}
  {:else if view === 'automations'}
    <div class="mb-4 flex items-center gap-3">
      <p class="flex-1 text-[13px] text-text-dim">A recipe and its bots. Write one as a <button type="button" class="text-bridge underline" onclick={() => (view = 'guide')}>Castle script</button>, or bring a project of your own. Each bot signs in as itself and runs on its own machine, so several can run at once.</p>
      <button class={BTN_PRIMARY} onclick={() => (editing = { initial: null })}><Plus class="h-4 w-4" /> NEW AUTOMATION</button>
    </div>
    <div class="space-y-4">
      {#each automations as a (a.id)}
        <article class="hud-corners glass min-w-0 scroll-mt-4" id="automation-{a.id}">
          <header class="flex flex-wrap items-center gap-3 border-b border-hairline px-5 py-4">
            <span class="grid h-10 w-10 shrink-0 place-items-center border border-chiral/60 bg-chiral-dim">
              {#if a.kind === 'script'}<FileCode class="h-5 w-5 text-chiral" strokeWidth={1.5} />{:else}<Bot class="h-5 w-5 text-chiral" strokeWidth={1.5} />{/if}
            </span>
            <div class="min-w-0 flex-1">
              <h2 class="text-[17px] font-bold text-white">{a.name}</h2>
              <p class="text-[13px] text-text-dim">{a.description}</p>
              <p class="micro mt-1 flex flex-wrap gap-x-3 text-text-faint">
                {#if a.kind === 'script'}<span class="text-chiral">CASTLE SCRIPT</span>{/if}
                <span>{targetName(a.target)}</span>
                <span>{a.cores} CORES · {a.memoryGb} GB</span>
                {#if a.schedule}<span class="flex items-center gap-1 text-live"><CalendarClock class="h-3 w-3" /> EVERY DAY {a.schedule}</span>{/if}
                {#if a.builtin}<span>EXAMPLE</span>{/if}
                {#if a.temporary}<span>TEMPORARY</span>{/if}
                {#if a.restart}<span>LOOPS</span>{/if}
                {#if a.stopAfterMinutes}<span>STOPS AFTER {a.stopAfterMinutes} MIN</span>{/if}
              </p>
            </div>
            <button class={BTN} onclick={() => (editing = { initial: a })}><Pencil class="h-3.5 w-3.5" /> CHANGE</button>
            {#if !a.builtin}
              <button disabled={busy} class={BTN} onclick={() => twice(a.id, () => actAutomation(() => source.cloneAutomationDelete(a.id), 'Automation removed'))}>
                <Trash2 class="h-3.5 w-3.5" />{#if confirming === a.id}REMOVE IT?{/if}
              </button>
            {/if}
          </header>
          <div class="min-w-0 p-3 sm:p-5">
            {#if a.kind === 'script'}
              <div class="mb-4"><ResultsPanel {source} automation={a} /></div>
            {/if}
            {#if !a.repoPresent}
              <p class="mb-3 text-[12px] text-text-dim">Its project is not on the box yet. It is fetched on the first start when the project is a git address; a folder has to be put there by hand.</p>
            {/if}
            <div class="grid gap-3 {a.bots.length > 1 ? 'xl:grid-cols-2' : ''}">
              {#each a.bots as bot (bot.id)}
                <BotPanel source={botSource} automation={a} {bot} {busy} onact={actAutomation} control={calledBot(a, bot)} oncontrolled={() => (stableWaiting.call = null)} local={mode === 'here'} android={lab.targets.find((t) => t.id === a.target)?.family === 'android'} />
              {/each}
            </div>
            <button disabled={busy} class="{BTN} mt-3" onclick={() => actAutomation(() => source.cloneBotSave(a.id, '', '', {}), 'Bot added')}>
              <Plus class="h-3.5 w-3.5" /> ADD ANOTHER BOT
            </button>
          </div>
        </article>
      {/each}
    </div>
  {:else}
    {#if !lab.bench.length}
      <Notice icon={Timer} title="NO LAUNCHES TIMED YET">Every launch from this screen is timed. Start a machine and it shows up here.</Notice>
    {:else}
      <ul class="mb-5 grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
        {#each records as r (r.target)}
          <li class="glass p-4">
            <p class="truncate text-[13px] font-semibold text-white">{targetName(r.target)}</p>
            <p class="mt-2 text-[22px] font-bold text-live">{fmtSeconds(r.boot)}</p>
            <p class="micro text-text-faint">FASTEST START</p>
            {#if r.build != null}<p class="micro mt-2 text-text-faint">FIRST BUILD {fmtSeconds(r.build)}</p>{/if}
          </li>
        {/each}
      </ul>
      <div class="overflow-auto border border-hairline">
        <table class="w-full text-left text-[13px]">
          <thead class="micro text-text-faint">
            <tr class="border-b border-hairline">
              <th class="p-3 font-normal">WHEN</th><th class="p-3 font-normal">WHAT</th><th class="p-3 font-normal">HOW</th>
              <th class="p-3 font-normal" title="From pressing Start until the machine is handed to QEMU: downloads, checks and disk work">PREPARED</th>
              <th class="p-3 font-normal" title="From pressing Start until the launcher finished: the system is up and anything put into it has run">READY</th>
              <th class="p-3 font-normal">RESULT</th>
            </tr>
          </thead>
          <tbody>
            {#each lab.bench as b (b.at + b.key)}
              <tr class="border-b border-hairline/60 text-text-dim">
                <td class="whitespace-nowrap p-3">{new Date(b.at).toLocaleString()}</td>
                <td class="p-3 text-white">{b.label}</td>
                <td class="micro p-3">{MODE_LABEL[b.mode] || b.mode}{b.firstBoot ? ' · FIRST BUILD' : ''}</td>
                <td class="p-3">{fmtSeconds(b.prepSeconds)}</td>
                <td class="p-3 text-white">{fmtSeconds(b.readySeconds)}</td>
                <td class="micro p-3 {b.ok ? 'text-live' : 'text-chiral'}">{b.ok ? 'OK' : 'FAILED'}</td>
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <p class="mt-3 text-[12px] leading-relaxed text-text-dim">
        Prepared is the time until the machine is handed to QEMU. Ready is the time until the launcher finished: for a scriptable system that includes installing and running what was put into it.
      </p>
    {/if}
  {/if}
</SectionFrame>

{#if picked}
  <LaunchDialog target={picked} machines={lab.machines.filter((m) => m.target === picked.id && m.kind !== 'temporary')} {busy} onstart={launch} onclose={() => (picked = null)} />
{/if}
{#if editing}
  <AutomationEditor initial={editing.initial} draft={editing.draft} targets={lab.targets} examples={automations.filter((a) => a.builtin)} check={(script) => source.cloneScriptCheck(script)} {busy} onsave={saveAutomation} onclose={() => (editing = null)} onclear={editing.initial ? () => clearResults(editing.initial.id) : null} />
{/if}
