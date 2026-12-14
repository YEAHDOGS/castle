<!-- SecuritySection: Castle Security. What protects the box and what does not yet, the
     tamper-evident record of everything that changed, who holds the key, read-only audits of
     the box itself, Machines (what was installed and changed on the box and every PC that
     reports to it: when, where, how and why), the Global log (the box's own starts, shutdowns,
     power cuts, network, updates and sign-ins), Through castle.dogs.red (the devices the box
     lets in that way, and what came through), and Presence: radar nodes that say which rooms have someone in
     them, with no camera. Protections that are not built are listed as such. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { ask } from '../../lib/ask.svelte.js';
  import { ShieldCheck, ScrollText, KeyRound, ScanSearch, Hammer, Check, TriangleAlert, Minus, CircleHelp, RefreshCw, Play, Link2, Radar, MonitorSmartphone, LogOut, History, Footprints, MonitorCog, Globe, DoorOpen } from '@lucide/svelte';
  import ChainBreaks from '../security/ChainBreaks.svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { itemIn, viewIn } from '../../lib/motion.js';
  import { PLANNED_PROTECTIONS } from '../../lib/demo-shell.js';
  import SectionFrame from '../SectionFrame.svelte';
  import Notice from '../Notice.svelte';
  import PresenceView from '../security/PresenceView.svelte';
  import AccessLogView from '../security/AccessLogView.svelte';
  import GlobalLogView from '../security/GlobalLogView.svelte';
  import MachinesView from '../security/MachinesView.svelte';
  import DoorAccessView from '../security/DoorAccessView.svelte';

  const ADMIN = 'Admin';
  const VIEWS = [
    { id: 'overview', label: 'Overview', icon: ShieldCheck },
    { id: 'global', label: 'Global log', icon: Globe },
    { id: 'activity', label: 'Activity record', icon: ScrollText },
    { id: 'changes', label: 'What changed', icon: History },
    { id: 'access', label: 'Access', icon: KeyRound },
    { id: 'log', label: 'Access log', icon: Footprints },
    { id: 'door', label: 'Through castle.dogs.red', icon: DoorOpen },
    { id: 'machines', label: 'Machines', icon: MonitorCog },
    { id: 'audits', label: 'Audits', icon: ScanSearch },
    { id: 'presence', label: 'Presence', icon: Radar, wip: true },
    { id: 'planned', label: 'Not built yet', icon: Hammer },
  ];
  const REFRESH_MS = 10_000;
  const LOG_LIMIT = 500;
  const HASH_SHOWN = 12; // leading characters of a hash, enough to compare by eye
  const STATES = {
    ok: { icon: Check, tone: 'text-live', label: 'OK' },
    warn: { icon: TriangleAlert, tone: 'text-chiral', label: 'NEEDS ATTENTION' },
    idle: { icon: Minus, tone: 'text-text-dim', label: 'NOT SET UP' },
    off: { icon: Minus, tone: 'text-text-faint', label: 'NOT BUILT' },
    unknown: { icon: CircleHelp, tone: 'text-bridge', label: 'UNKNOWN' },
  };
  const STATE_ORDER = ['warn', 'unknown', 'ok', 'idle', 'off'];
  // The record stores short action names; these are the words shown for them.
  const ACTION_WORDS = {
    'box.start': 'Box started',
    'access.denied': 'Refused a call with a wrong token',
    upload: 'Uploaded',
    mkdir: 'Made a folder',
    rename: 'Renamed',
    move: 'Moved',
    star: 'Starred or unstarred',
    trash: 'Moved to Trash',
    restore: 'Restored from Trash',
    delete: 'Deleted for good',
    settings: 'Changed settings',
    'clones.login': 'Saved an automation login',
    'clones.start': 'Started an automation',
    'clones.stop': 'Stopped an automation',
    'arcade.play': 'Launched a game',
    'network.speedtest': 'Ran a speed test',
    'security.token.rotate': 'Replaced the box token',
    'session.start': 'Signed a device in',
    'session.end': 'A device signed out',
    'sessions.end': 'Signed a device out from Security',
    'security.audits.run': 'Ran an audit',
    'presence.node.add': 'Added a presence node',
    'presence.node.update': 'Changed a presence node',
    'presence.node.remove': 'Removed a presence node',
    'presence.node.rekey': "Replaced a presence node's key",
    'watch.check': 'Looked for installs and changes on the box',
    'watch.verify': "Checked a machine's chain",
    'watch.machine.add': 'Started watching a computer',
    'watch.machine.remove': 'Stopped watching a computer',
    'watch.machine.rekey': "Replaced a computer's key",
  };

  // An address may open a view directly (?section=security&view=machines).
  const linked = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('view');
  let view = $state(VIEWS.some((v) => v.id === linked) ? linked : 'overview');
  let overview = $state(null);
  let entries = $state([]);
  let verdict = $state(null); // result of the last explicit re-check
  let verifying = $state(false);
  let rotating = $state(false);
  let audits = $state(null); // { available, reason, audits }
  let report = $state(null); // the audit shown
  let running = $state(''); // id of the audit in flight
  let problem = $state('');
  let devices = $state(null); // the devices signed in to the box, or null until read (or a box without sessions)
  let newToken = $state(''); // the token just made, shown once so another device can connect with it
  let signingOut = $state(''); // id of the device being signed out, or 'others'
  let currentToken = $state('');
  let changes = $state(null); // { folders, running, reports } from the box, or null (a box without it)
  let openReport = $state(null); // `${at}:${folder}` of the report whose list is open
  const KIND_TONE = { added: 'text-live', removed: 'text-red-400', changed: 'text-chiral' }; // the box token in use now: a device with a session needs it to replace it

  const source = $derived(shell.securitySource);
  const allowed = $derived(shell.user.role === ADMIN);
  const checks = $derived([...(overview?.checks || [])].sort((a, b) => STATE_ORDER.indexOf(a.state) - STATE_ORDER.indexOf(b.state)));
  const counts = $derived(Object.fromEntries(STATE_ORDER.map((state) => [state, checks.filter((c) => c.state === state).length])));
  const record = $derived(verdict || overview?.record || null);
  const subtitle = $derived(
    !overview ? 'What protects this box' : counts.warn ? `${counts.warn} ${counts.warn === 1 ? 'check needs' : 'checks need'} attention` : `${counts.ok} checks pass, none need attention`,
  );

  const when = (ms) => new Date(ms).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'medium' });
  const actionWords = (action) => ACTION_WORDS[action] || action;
  /** "204 id=notes.txt" -> { failed, what }: the status decides the tone, the rest says what it touched. */
  function detailOf(entry) {
    const [first, ...rest] = entry.detail.split(' ');
    const status = Number(first);
    if (!Number.isInteger(status) || first.length !== 3) return { failed: false, what: entry.detail };
    return { failed: status >= 400, what: decodeSafely(rest.join(' ')) };
  }
  function decodeSafely(text) {
    try {
      return decodeURIComponent(text.replaceAll('+', ' '));
    } catch {
      return text;
    }
  }

  async function load(from) {
    if (!from) return;
    try {
      const [nextOverview, nextEntries, nextDevices] = await Promise.all([
        from.security(),
        from.securityLog(LOG_LIMIT),
        from.sessions ? from.sessions().catch(() => null) : null,
      ]);
      if (from.changes) from.changes().then((c) => (changes = c)).catch(() => (changes = null));
      overview = nextOverview;
      entries = nextEntries;
      devices = nextDevices;
      problem = '';
    } catch (err) {
      problem = err?.message || 'Security is unavailable';
    }
  }

  async function verifyNow() {
    verifying = true;
    try {
      verdict = await source.securityVerify();
      store.toast(verdict.intact ? `Record intact: ${verdict.entries} entries` : `Record: ${verdict.summary || `broken at entry ${verdict.brokenAt}`}`);
    } catch (err) {
      store.toast(err?.message || 'Could not check the record');
    } finally {
      verifying = false;
    }
  }

  async function rotateToken() {
    const question = 'Replace the box token? Every other device connected to this box is signed out and needs the new token.';
    if (!(await ask(question, { yes: 'Replace the token', danger: true }))) return;
    rotating = true;
    try {
      newToken = (await source.securityRotate(currentToken.trim())) || '';
      currentToken = '';
      store.toast('Token replaced. Every other device is signed out; this one stays.');
      await load(source);
    } catch (err) {
      store.toast(err?.message || 'Could not replace the token');
    } finally {
      rotating = false;
    }
  }

  async function checkChangesNow() {
    try {
      await source.changesCheck();
      changes = { ...(changes || { reports: [], folders: [] }), running: true };
      store.toast('Looking now. A big drive takes a few minutes; the report appears here.');
    } catch (err) {
      store.toast(err?.message || 'Could not start the look');
    }
  }

  /** Signs one device out of the box, or every device but this one. */
  async function signOutDevice(device) {
    const question = device
      ? `Sign out ${device.device}? It needs the box token to connect again.`
      : 'Sign out every other device? Each needs the box token to connect again. This one stays signed in.';
    if (!(await ask(question, { yes: 'Sign out', danger: true }))) return;
    signingOut = device ? device.id : 'others';
    try {
      const { ended } = await source.sessionsEnd(device ? { id: device.id } : { others: true });
      store.toast(device ? `${device.device} signed out` : `${ended} ${ended === 1 ? 'device' : 'devices'} signed out`);
      await load(source);
    } catch (err) {
      store.toast(err?.message || 'Could not sign that device out');
    } finally {
      signingOut = '';
    }
  }

  async function runAudit(id) {
    running = id;
    try {
      report = await source.securityAudit(id);
    } catch (err) {
      store.toast(err?.message || 'The audit did not run');
    } finally {
      running = '';
    }
  }

  // Load when the box changes, then keep the checks and the record fresh.
  $effect(() => {
    const from = source;
    if (!from || !allowed) return;
    untrack(() => {
      overview = null;
      entries = [];
      verdict = null;
      audits = null;
      report = null;
      devices = null;
      newToken = '';
      load(from);
      from.securityAudits().then((list) => (audits = list)).catch(() => (audits = { available: false, reason: 'The audit list could not be read.', audits: [] }));
    });
    return every('security.checks', () => load(from), REFRESH_MS);
  });
</script>

{#snippet stat(label, value, tone)}
  <div class="glass p-4">
    <p class="micro text-text-faint">{label}</p>
    <p class="mt-2 text-[34px] font-black leading-none tabular-nums {tone}">{value}</p>
  </div>
{/snippet}

<SectionFrame title="Security" {subtitle} tag={store.isDemo ? 'SAMPLE DATA' : ''} items={VIEWS} active={view} onselect={(id) => (view = id)}>
  {#if !allowed}
    <Notice icon={ShieldCheck} title="ADMINS ONLY">
      Security shows who can reach the box and can replace its key, so only an admin can use this section. Switch person from the Castle
      mark, top left.
    </Notice>
  {:else if !source}
    <Notice icon={ShieldCheck} title="NO BOX CONNECTED">
      Security reports on a Castle box. Connect to one from Storage, or open the
      <a class="text-bridge underline" href="/demo">demo</a> to see it with sample data.
    </Notice>
  {:else if problem && !overview}
    <Notice icon={ShieldCheck} title="SECURITY UNAVAILABLE">{problem}</Notice>
  {:else}
        {#if view === 'overview'}
          <div class="grid gap-3 sm:grid-cols-3">
            {@render stat('NEED ATTENTION', counts.warn ?? 0, counts.warn ? 'text-chiral' : 'text-white')}
            {@render stat('PASS', counts.ok ?? 0, 'text-live')}
            {@render stat('NOT BUILT YET', counts.off ?? 0, 'text-text-dim')}
          </div>
          <ul class="mt-3 grid gap-3 lg:grid-cols-2">
            {#each checks as item, i (item.id)}
              {@const look = STATES[item.state] || STATES.unknown}
              <li in:fly={itemIn(i)} class="flex gap-3 border bg-white/[0.02] p-4 {item.state === 'warn' ? 'border-chiral/60' : 'border-hairline'}">
                <look.icon class="mt-0.5 h-5 w-5 shrink-0 {look.tone}" strokeWidth={2} />
                <div class="min-w-0 flex-1">
                  <div class="flex flex-wrap items-baseline justify-between gap-x-3">
                    <h2 class="text-[15px] font-bold text-white">{item.label}</h2>
                    <span class="micro {look.tone}">{look.label}</span>
                  </div>
                  <p class="mt-1 text-[13px] leading-relaxed text-text-dim">{item.detail}</p>
                </div>
              </li>
            {/each}
          </ul>
          <p class="mt-4 max-w-3xl text-[12px] leading-relaxed text-text-dim">
            These are the checks the box can make about itself today. It does not scan for malware or watch other devices. "Not built" means
            Castle does not have that protection yet.
          </p>
        {:else if view === 'activity'}
          <div class="glass flex flex-wrap items-center gap-x-6 gap-y-3 p-4">
            <div class="min-w-0 flex-1">
              <p class="micro flex items-center gap-2 {record?.intact ? 'text-live' : record?.explained ? 'text-chiral' : 'text-red-400'}">
                <Link2 class="h-3.5 w-3.5" />
                {record ? (record.intact ? `INTACT · ${record.entries} ENTRIES` : `${record.entries} ENTRIES CHECKED`) : 'READING'}
              </p>
              <p class="mt-1 truncate font-mono text-[12px] text-text-dim" title="The newest entry's fingerprint">
                {record?.head || ''}
              </p>
              <ChainBreaks verdict={record} />
            </div>
            <button
              disabled={verifying}
              onclick={verifyNow}
              class="expo t-hover micro flex h-10 items-center gap-2 border border-hairline px-4 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50"
            >
              <RefreshCw class="h-3.5 w-3.5 {verifying ? 'animate-spin' : ''}" /> {verifying ? 'CHECKING' : 'CHECK EVERY ENTRY'}
            </button>
          </div>
          <p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
            Every change made through Castle is written here. Each entry carries the fingerprint of the one before it, so changing or
            removing an old entry breaks every fingerprint after it. Someone with the disk could still rewrite the whole file; catching
            that needs a copy of the newest fingerprint on another device, which is not built yet.
          </p>
          <div class="glass mt-3 overflow-x-auto p-4">
            <table class="w-full text-left text-[13px]">
              <thead class="micro text-text-faint">
                <tr><th class="pb-2 pr-3 font-normal">#</th><th class="pb-2 pr-3 font-normal">WHEN</th><th class="pb-2 pr-3 font-normal">WHAT HAPPENED</th><th class="pb-2 pr-3 font-normal">ON</th><th class="pb-2 font-normal">FINGERPRINT</th></tr>
              </thead>
              <tbody>
                {#each entries as entry (entry.seq)}
                  {@const detail = detailOf(entry)}
                  <tr class="border-t border-hairline-faint align-top">
                    <td class="py-2 pr-3 tabular-nums text-text-faint">{entry.seq}</td>
                    <td class="whitespace-nowrap py-2 pr-3 text-text-dim">{when(entry.at)}</td>
                    <td class="py-2 pr-3 {entry.action === 'access.denied' || detail.failed ? 'text-chiral' : 'text-white'}">
                      {actionWords(entry.action)}{detail.failed ? ' (failed)' : ''}
                    </td>
                    <td class="max-w-[22rem] break-words py-2 pr-3 text-text-dim">{detail.what}</td>
                    <td class="py-2 font-mono text-[12px] text-text-faint" title={entry.hash}>{entry.hash.slice(0, HASH_SHOWN)}</td>
                  </tr>
                {:else}
                  <tr><td colspan="5" class="py-6 text-center text-text-dim">Nothing recorded yet.</td></tr>
                {/each}
              </tbody>
            </table>
            {#if entries.length >= LOG_LIMIT}
              <p class="micro mt-3 text-text-faint">SHOWING THE NEWEST {LOG_LIMIT}</p>
            {/if}
          </div>
        {:else if view === 'access'}
          <div class="grid gap-3 sm:grid-cols-3">
            {@render stat('REFUSED CALLS, 24 H', overview?.deniedLastDay ?? 0, overview?.deniedLastDay ? 'text-chiral' : 'text-white')}
            <div class="glass p-4 sm:col-span-2">
              <p class="micro text-text-faint">BOX TOKEN</p>
              <p class="mt-2 text-[15px] text-white">{overview?.tokenMadeAt ? `Made ${when(overview.tokenMadeAt)}` : 'Age unknown'}</p>
              <p class="micro mt-1 text-text-faint">BOX RUNNING SINCE {overview?.startedAt ? when(overview.startedAt).toUpperCase() : 'UNKNOWN'}</p>
            </div>
          </div>
          <div class="glass mt-3 p-4">
            <h2 class="text-[15px] font-bold text-white">Replace the token</h2>
            <p class="mt-1 max-w-2xl text-[13px] leading-relaxed text-text-dim">
              The token is the one key to this box: any device that has it can read and change everything. Replace it if a device that
              held it is lost or you no longer trust it. Every other device is signed out at once; this one stays connected.
            </p>
            {#if store.adapter.session}
              <label class="mt-4 block max-w-md">
                <span class="micro mb-1.5 block text-text-faint">THE BOX TOKEN IN USE NOW</span>
                <input bind:value={currentToken} type="password" autocomplete="off" spellcheck="false" placeholder="this device keeps only its session" class="expo t-hover h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
              </label>
            {/if}
            <button
              disabled={rotating || (!!store.adapter.session && !currentToken.trim())}
              onclick={rotateToken}
              class="expo t-hover hud-corners micro mt-4 flex h-11 items-center gap-2 bg-chiral px-5 font-bold text-black transition-all hover:brightness-110 active:scale-[0.98] disabled:opacity-50"
            >
              <KeyRound class="h-4 w-4" strokeWidth={2} /> {rotating ? 'REPLACING' : 'REPLACE THE TOKEN'}
            </button>
            {#if newToken}
              <div class="mt-4 border border-chiral/50 bg-chiral-dim p-3" role="status">
                <p class="micro text-chiral">THE NEW TOKEN, SHOWN THIS ONCE</p>
                <p class="mt-1 select-all break-all font-mono text-[13px] text-white">{newToken}</p>
                <p class="mt-1 text-[12px] text-text-dim">Another device connects with this. This device does not keep it: it stays signed in with its own session.</p>
              </div>
            {/if}
          </div>
          {#if devices}
            <div class="glass mt-3 p-4">
              <div class="flex flex-wrap items-center gap-3">
                <h2 class="flex-1 text-[15px] font-bold text-white">Devices signed in</h2>
                {#if devices.some((d) => !d.current)}
                  <button
                    disabled={!!signingOut}
                    onclick={() => signOutDevice(null)}
                    class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-40"
                  >
                    <LogOut class="h-3.5 w-3.5" /> {signingOut === 'others' ? 'SIGNING OUT' : 'SIGN OUT ALL OTHERS'}
                  </button>
                {/if}
              </div>
              <p class="mt-1 max-w-2xl text-[13px] leading-relaxed text-text-dim">
                Each device shows the box token once and gets a session of its own, which is all it keeps. The box checks it on every call, so
                a device signed out here opens nothing, whatever it still has on screen or in its history. Unused for 30 days, a device is signed
                out by itself; after 180 days it has to sign in again, however much it is used.
              </p>
              {#if devices.length}
                <ul class="mt-3 border border-hairline">
                  {#each devices as device (device.id)}
                    <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-3 last:border-0">
                      <MonitorSmartphone class="h-5 w-5 shrink-0 {device.current ? 'text-live' : 'text-text-faint'}" strokeWidth={1.75} />
                      <div class="min-w-0 flex-1">
                        <p class="truncate text-[14px] font-semibold text-white">{device.device}{#if device.current}<span class="micro ml-2 text-live">THIS DEVICE</span>{/if}</p>
                        <p class="truncate text-[11px] text-text-faint">Signed in {when(device.created)} · last used {when(device.lastSeen)}</p>
                        {#if device.from}<p class="truncate text-[11px] text-text-dim">From {device.from}</p>{/if}
                      </div>
                      {#if !device.current}
                        <button
                          disabled={!!signingOut}
                          onclick={() => signOutDevice(device)}
                          class="expo t-hover micro h-9 shrink-0 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-40"
                        >
                          {signingOut === device.id ? 'SIGNING OUT' : 'SIGN OUT'}
                        </button>
                      {/if}
                    </li>
                  {/each}
                </ul>
              {:else}
                <p class="mt-3 text-[13px] text-text-dim">No device is signed in with a session. This one uses the box token itself (the desktop app on the box's own computer does).</p>
              {/if}
            </div>
          {/if}
          <p class="mt-4 max-w-3xl text-[12px] leading-relaxed text-text-dim">
            Refused calls are counted since the box last started. There are no per-person accounts yet: every device signed in can do
            everything the token can, except sign another device in.
          </p>
        {:else if view === 'changes'}
          {#if !changes}
            <Notice icon={History} title="NOT ON THIS BOX YET">This box is older than What changed. Update it to see what changed on its drives, night by night.</Notice>
          {:else}
            <div class="glass flex flex-wrap items-start gap-3 p-4">
              <div class="min-w-[14rem] flex-1">
                <h2 class="text-[15px] font-bold text-white">Every night at 4, the box compares its drives with the night before</h2>
                <p class="mt-1 max-w-2xl text-[13px] leading-relaxed text-text-dim">
                  It lists every file's name, size and last change, without reading any file, and says what was added, removed or changed.
                  Going back to how a file was needs a kept copy of it, which the box does not make yet.
                </p>
                <p class="micro mt-2 break-all text-text-faint">WATCHING {changes.folders.join(' · ').toUpperCase() || 'NOTHING'}</p>
              </div>
              <button
                disabled={changes.running}
                onclick={checkChangesNow}
                class="expo t-hover micro flex h-10 shrink-0 items-center gap-2 border border-chiral/60 px-4 font-bold text-chiral transition-colors hover:bg-chiral hover:text-black disabled:opacity-50"
              >
                <RefreshCw class="h-4 w-4 {changes.running ? 'animate-spin' : ''}" /> {changes.running ? 'LOOKING' : 'LOOK NOW'}
              </button>
            </div>
            {#if !changes.reports.length}
              <p class="mt-4 text-[13px] text-text-dim">No report yet. The first look only writes down what is there; the next one says what changed.</p>
            {/if}
            <ul class="mt-3 space-y-2">
              {#each changes.reports as report (`${report.at}:${report.folder}`)}
                {@const key = `${report.at}:${report.folder}`}
                <li class="border border-hairline bg-white/[0.02]">
                  <button class="flex w-full flex-wrap items-center gap-x-4 gap-y-1 p-3 text-left" onclick={() => (openReport = openReport === key ? null : key)} aria-expanded={openReport === key}>
                    <span class="text-[13px] font-semibold text-white">{when(report.at)}</span>
                    <span class="micro min-w-0 flex-1 truncate text-text-faint">{report.folder}</span>
                    {#if report.first}
                      <span class="micro text-bridge">FIRST LOOK · {report.files.toLocaleString()} FILES WRITTEN DOWN</span>
                    {:else}
                      <span class="micro text-live">+{report.added}</span>
                      <span class="micro text-red-400">−{report.removed}</span>
                      <span class="micro text-chiral">~{report.changed}</span>
                    {/if}
                  </button>
                  {#if openReport === key && report.items.length}
                    <table class="w-full border-t border-hairline-faint text-left text-[12px]">
                      <tbody>
                        {#each report.items as item (item.kind + item.path)}
                          <tr class="border-b border-hairline-faint last:border-0">
                            <td class="micro w-20 px-3 py-1.5 {KIND_TONE[item.kind] || 'text-white'}">{item.kind.toUpperCase()}</td>
                            <td class="break-all py-1.5 pr-3 text-white">{item.path}</td>
                            <td class="whitespace-nowrap py-1.5 pr-3 text-right text-text-faint">{when(item.modified)}</td>
                          </tr>
                        {/each}
                      </tbody>
                    </table>
                    {#if report.added + report.removed + report.changed > report.items.length}
                      <p class="micro px-3 py-2 text-text-faint">SHOWING THE {report.items.length} MOST RECENT OF {report.added + report.removed + report.changed}</p>
                    {/if}
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        {:else if view === 'audits'}
          {#if audits && !audits.available}
            <div class="glass mb-3 flex gap-3 p-4">
              <TriangleAlert class="mt-0.5 h-5 w-5 shrink-0 text-chiral" />
              <p class="text-[13px] leading-relaxed text-text-dim">{audits.reason} The list below is what will run once the box is on Linux.</p>
            </div>
          {/if}
          <ul class="grid gap-3 sm:grid-cols-2 xl:grid-cols-3">
            {#each audits?.audits || [] as audit, i (audit.id)}
              <li in:fly={itemIn(i)} class="flex flex-col border bg-white/[0.02] p-4 {report?.id === audit.id ? 'border-chiral/60' : 'border-hairline'}">
                <h2 class="text-[15px] font-bold text-white">{audit.label}</h2>
                <p class="mt-1 flex-1 text-[13px] leading-relaxed text-text-dim">{audit.about}</p>
                <button
                  disabled={!audits.available || !!running}
                  onclick={() => runAudit(audit.id)}
                  class="expo t-hover micro mt-3 flex h-9 items-center justify-center gap-2 border border-hairline font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-40"
                >
                  <Play class="h-3.5 w-3.5" /> {running === audit.id ? 'RUNNING' : 'RUN'}
                </button>
              </li>
            {/each}
          </ul>
          {#if report}
            {#key `${report.id}:${report.at}`}
              <div in:fly={viewIn()} class="glass mt-3 overflow-x-auto p-4">
                <p class="micro mb-3 flex flex-wrap gap-x-4 text-text-faint">
                  <span class="text-white">{(audits?.audits.find((a) => a.id === report.id)?.label || report.id).toUpperCase()}</span>
                  <span>{report.rows.length} ROWS</span>
                  <span>{when(report.at).toUpperCase()}</span>
                  {#if report.limited}<span class="text-chiral">THE BOX IS NOT RUNNING AS ROOT, SO SOME DETAILS ARE HIDDEN</span>{/if}
                </p>
                <table class="w-full text-left text-[13px]">
                  <thead class="micro text-text-faint">
                    <tr>{#each report.columns as column (column)}<th class="pb-2 pr-4 font-normal">{column}</th>{/each}</tr>
                  </thead>
                  <tbody>
                    {#each report.rows as row, r (r)}
                      <tr class="border-t border-hairline-faint align-top">
                        {#each row as cell, c (c)}
                          <td class="max-w-[28rem] break-words py-1.5 pr-4 {c === 0 ? 'text-white' : 'text-text-dim'}">{cell}</td>
                        {/each}
                      </tr>
                    {:else}
                      <tr><td colspan={report.columns.length} class="py-6 text-center text-text-dim">Nothing found.</td></tr>
                    {/each}
                  </tbody>
                </table>
              </div>
            {/key}
          {/if}
          <p class="mt-4 max-w-3xl text-[12px] leading-relaxed text-text-dim">
            Audits only read; none changes the box. They list what is there and do not judge it: an unfamiliar entry is a prompt to look,
            not a verdict. They began as the Phoenix project's system listings, rewritten in bash for a Linux box.
          </p>
        {:else if view === 'global'}
          <GlobalLogView {source} />
        {:else if view === 'log'}
          <AccessLogView {source} />
        {:else if view === 'door'}
          <DoorAccessView />
        {:else if view === 'machines'}
          <MachinesView {source} />
        {:else if view === 'presence'}
          <PresenceView source={shell.presenceSource} />
        {:else}
          <ul class="grid gap-3 lg:grid-cols-2">
            {#each PLANNED_PROTECTIONS as item, i (item.title)}
              <li in:fly={itemIn(i)} class="border border-hairline bg-white/[0.02] p-4">
                <div class="flex items-baseline justify-between gap-3">
                  <h2 class="text-[15px] font-bold text-white">{item.title}</h2>
                  <span class="micro shrink-0 text-text-faint">NOT BUILT</span>
                </div>
                <p class="mt-1 text-[13px] leading-relaxed text-text-dim">{item.what}</p>
              </li>
            {/each}
          </ul>
        {/if}
  {/if}
</SectionFrame>
