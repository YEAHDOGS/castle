<!-- Use this as a Castle: the setup wizard (notes/self-host.md). Desktop app only.
     Storage → Access → Checks → Backup way in → Name → Done. On Windows, Checks' FIX installs the
     Castle service (one Windows permission prompt): the castle then runs with nobody signed in. In Settings (mode 'settings') the same screens
     without Name: Save restarts the box with the new choices.

     The box on this computer keeps the choices (setup.json) and enforces them itself (castled
     setup.rs); the desktop app sets where a new castle lives and keeps the computer awake (host_here.rs);
     castle.dogs.red names the castle (castled door/pair.rs, approved with this device's account). -->
<script>
  import { onMount } from 'svelte';
  import { fade } from 'svelte/transition';
  import { LoaderCircle, Check, X, HardDrive, ChevronLeft, ExternalLink, CircleAlert } from '@lucide/svelte';
  import { deviceKey } from '../lib/device-key.js';
  import { localBox } from '../lib/box.js';
  import { createCloud, CLOUD_URL } from '../lib/cloud.js';
  import { tokens } from '../lib/account-store.js';
  import { openLink } from '../lib/outside.js';
  import BackupWayIn from './BackupWayIn.svelte';
  import HostHealth from './HostHealth.svelte';
  import { fmtSize } from '../lib/format.js';
  import { PLACE_WORDS, ACCESS_ROWS, usableDrives, recommendDrive, castleFolderOn, startingSetup, isOn, flip, summary, castleName, boxApi, waitFor } from '../lib/host-setup.js';

  let { mode = 'new', onclose = () => {}, ondone = () => {} } = $props();

  const STEPS = $derived(mode === 'settings' ? ['storage', 'access', 'checks'] : ['storage', 'access', 'checks', 'wayin', 'name']);
  const LABELS = { storage: 'Storage', access: 'Access', checks: 'Checks', wayin: 'Backup way in', name: 'Name' };
  /** The backup way in was opened from Done (Health's FIX): it goes back there. */
  let wayInFromDone = $state(false);
  const DOCKER_PAGE = 'https://docs.docker.com/get-started/get-docker/';

  let step = $state('loading');
  let error = $state('');
  let working = $state('');
  let api = null;
  let drives = $state([]);
  let separator = $state('/');
  let host = $state(null);
  let checks = $state({ docker: false });
  /** Whether the Stable can run here now: Docker's engine answers and PowerShell 7 is there. An older box only says Docker. */
  const stableCan = $derived(checks.stable ?? checks.docker);
  let setup = $state(startingSetup({}));
  /** The drive the castle lives on (its path), and the other drives also used: path → name. */
  let mainDrive = $state('');
  let extra = $state({});
  let defaultPlace = $state('main');
  let title = $state('');
  let made = $state('');
  const slug = $derived(castleName(title));

  const invoke = async (cmd, args) => (await import('@tauri-apps/api/core')).invoke(cmd, args);

  onMount(load);

  async function load() {
    error = '';
    step = 'loading';
    try {
      const box = await localBox();
      api = boxApi(box);
      const [listed, saved, state, paired] = await Promise.all([api.get('/host/drives'), api.get('/setup'), invoke('host_state'), api.get('/door/pair').catch(() => null)]);
      if (mode === 'new' && paired?.state === 'paired' && !paired.problem && !paired.restart) {
        made = paired.castle;
        step = 'done';
        return;
      }
      if (paired?.problem) error = paired.problem;
      drives = usableDrives(listed.drives);
      separator = listed.separator || '/';
      host = state;
      checks = saved.checks || checks;
      setup = startingSetup(saved);
      const onVault = drives.filter((d) => state.vault.startsWith(d.path)).sort((a, b) => b.path.length - a.path.length)[0];
      mainDrive = (saved.saved ? onVault : recommendDrive(drives) || onVault)?.path || '';
      extra = Object.fromEntries(setup.places.map((p) => [driveOf(p.path)?.path || p.path, p.name]));
      defaultPlace = setup.places.find((p) => p.default)?.path ? driveOf(setup.places.find((p) => p.default).path)?.path || 'main' : 'main';
      step = 'storage';
    } catch (e) {
      error = e?.message || String(e);
      step = 'failed';
    }
  }

  function driveOf(path) {
    return drives.filter((d) => String(path).startsWith(d.path)).sort((a, b) => b.path.length - a.path.length)[0];
  }

  /** Where the vault goes: the home folder's Castle when the main drive is the one it is on now. */
  const vaultPath = $derived.by(() => {
    if (!host) return '';
    const drive = drives.find((d) => d.path === mainDrive);
    if (!drive || host.vault.startsWith(drive.path)) return host.vault;
    return castleFolderOn(drive, separator);
  });

  /** The setup as it will be saved: the other drives used become places, Theater kept to them. */
  const finalSetup = $derived.by(() => {
    const places = Object.entries(extra)
      .filter(([path]) => path !== mainDrive)
      .map(([path, name]) => ({ name: name || 'Drive', path: castleFolderOn({ path }, separator), default: defaultPlace === path }));
    const known = [vaultPath, ...places.map((p) => p.path)];
    return { ...setup, places, theater: setup.theater.filter((t) => known.includes(t)) };
  });

  function toggleExtra(drive) {
    const next = { ...extra };
    if (drive.path in next) {
      delete next[drive.path];
      if (defaultPlace === drive.path) defaultPlace = 'main';
    } else {
      next[drive.path] = drive.label || drive.name || 'Drive';
    }
    extra = next;
  }

  function setMain(drive) {
    mainDrive = drive.path;
    const next = { ...extra };
    delete next[drive.path];
    extra = next;
    if (defaultPlace === drive.path) defaultPlace = 'main';
  }

  function toggleTheater(path) {
    setup = { ...setup, theater: setup.theater.includes(path) ? setup.theater.filter((t) => t !== path) : [...setup.theater, path] };
  }

  const at = $derived(STEPS.indexOf(step));
  const next = () => (step = STEPS[at + 1]);
  const back = () => (at > 0 ? (step = STEPS[at - 1]) : onclose());

  async function fixHost() {
    working = 'fix';
    error = '';
    try {
      // Set the new vault with the first Windows service install so a cancelled prompt rolls back cleanly.
      const installWithVault = host.os === 'windows' && !host.service;
      if (mode === 'new') await placeVault(installWithVault);
      if (host.os === 'windows' && !host.service) working = 'Windows asks once. Setting up';
      host = await invoke('host_here', { on: true });
    } catch (e) {
      error = e?.message || String(e);
    }
    working = '';
  }

  async function go(url) {
    await openLink(url);
  }

  /** Sets where a new castle lives when its place changed (never moves existing files). */
  async function placeVault(install = false) {
    if (vaultPath === host.vault) return;
    working = install ? 'Windows asks once. Setting up' : 'Setting castle folder to ' + vaultPath;
    const box = await invoke('set_vault', { path: vaultPath, install });
    api = boxApi(box);
    host = { ...host, vault: vaultPath };
  }

  async function backAgain() {
    let pairProblem = '';
    let pairFailed = false;
    const ok = await waitFor(async () => {
      api = boxApi(await localBox());
      const said = await api.get('/door/pair');
      if (said?.problem) {
        pairProblem = said.problem;
        error = said.problem;
      }
      if (mode === 'settings') return true;
      if (said?.state === 'expired') {
        pairFailed = true;
        return true;
      }
      return said?.state === 'paired' && !said.restart && !said.problem;
    });
    if (pairFailed) throw new Error(pairProblem || 'Pairing ended before this computer saved it. Try again.');
    if (!ok) throw new Error(pairProblem || 'The box did not come back. Open Castle again in a minute.');
    return true;
  }

  async function save() {
    error = '';
    try {
      await placeVault();
      working = 'Saving';
      await api.put('/setup', { setup: finalSetup, restart: true });
      working = 'Restarting';
      await new Promise((r) => setTimeout(r, 2500));
      await backAgain();
      error = '';
      step = 'done';
    } catch (e) {
      error = e?.message || String(e);
    }
    working = '';
  }

  /** Runs day and night: Windows needs the service; elsewhere the app starts at sign-in and stays. */
  const hostReady = (h) => (h?.os === 'windows' ? h.service && h.keepAwake : h?.startAtSignIn && h?.keepRunning && h?.keepAwake);

  async function make() {
    if (slug.problem) return;
    error = '';
    try {
      const token = tokens.read()?.token;
      if (!token) throw new Error('Sign in first.');
      // Set the new vault with the first Windows service install so a cancelled prompt rolls back cleanly.
      await placeVault(host.os === 'windows' && !host.service);
      if (!hostReady(host)) host = await invoke('host_here', { on: true });
      working = 'Saving your choices';
      await api.put('/setup', { setup: finalSetup, restart: false });
      working = 'Linking to your account';
      const started = await api.post('/door/pair', { publicKey: (await deviceKey()).publicKey });
      if (started?.problem) throw new Error(started.problem);
      if (!started?.code) throw new Error('castle.dogs.red gave no code. Try again.');
      const done = await createCloud().pair(token, { code: started.code, name: slug.name, title: title.trim() || slug.name });
      made = done.castle || slug.name;
      working = 'Starting your castle';
      await backAgain();
      error = '';
      step = 'done';
    } catch (e) {
      error = e?.message || String(e);
    }
    working = '';
  }
</script>

<div class="wizard mx-auto w-full max-w-md" in:fade={{ duration: 160 }}>
  <div class="mb-5 flex items-center gap-3">
    {#if step !== 'done' && !working}
      <button class="micro expo t-hover flex h-8 items-center gap-1 text-text-faint hover:text-white" onclick={back} aria-label="Back"><ChevronLeft size={15} /> BACK</button>
    {/if}
    <h2 class="flex-1 text-[19px] font-bold text-white">{mode === 'settings' ? 'Castle setup' : 'Use this as a Castle'}</h2>
    {#if at >= 0}<p class="micro text-text-faint">{at + 1} / {STEPS.length}</p>{/if}
  </div>
  {#if at >= 0}
    <ol class="mb-5 grid gap-1" style="grid-template-columns: repeat({STEPS.length}, 1fr)" aria-label="Steps">
      {#each STEPS as s, i (s)}
        <li class="h-1 {i <= at ? 'bg-chiral' : 'bg-white/10'}" aria-current={s === step ? 'step' : undefined} title={LABELS[s]}></li>
      {/each}
    </ol>
  {/if}

  {#if error}
    <p class="mb-4 flex gap-2 border border-chiral/40 bg-chiral-dim px-4 py-3 text-[13px] leading-relaxed text-chiral" role="alert"><CircleAlert size={15} class="mt-0.5 shrink-0" />{error}</p>
  {/if}

  {#if working && working !== 'fix'}
    <p class="flex items-center gap-2 py-8 text-[14px] text-text-dim" aria-live="polite"><LoaderCircle size={16} class="animate-spin text-chiral" /> {working}…</p>
  {:else if step === 'loading'}
    <p class="flex items-center gap-2 py-8 text-[14px] text-text-dim"><LoaderCircle size={16} class="animate-spin text-chiral" /> Looking at this computer…</p>
  {:else if step === 'failed'}
    <button class="primary expo t-hover" onclick={load}>Try again</button>
  {:else if step === 'storage'}
    <p class="mb-3 text-[14px] text-text-dim">Where Castle keeps everything.</p>
    <ul class="grid gap-2">
      {#each drives as drive (drive.path)}
        {@const main = drive.path === mainDrive}
        {@const used = main || drive.path in extra}
        <li class="border p-3 {used ? 'border-chiral/50' : 'border-hairline'}">
          <div class="flex items-center gap-3">
            <HardDrive size={18} class="shrink-0 {used ? 'text-chiral' : 'text-text-faint'}" />
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">{drive.label || drive.name} <span class="font-mono text-[11px] font-normal text-text-faint">{drive.path}</span></p>
              <p class="micro text-text-dim">{fmtSize(drive.free)} FREE{drive.removable ? ' · USB' : ''}</p>
            </div>
            {#if main}
              <span class="micro text-chiral">MAIN</span>
            {:else}
              <button class="micro expo t-hover border px-2.5 py-1.5 {drive.path in extra ? 'border-chiral/60 text-chiral' : 'border-hairline text-text-dim hover:text-white'}" onclick={() => toggleExtra(drive)}>{drive.path in extra ? 'ADDED' : 'ADD'}</button>
              <button class="micro expo t-hover border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => setMain(drive)}>MAIN</button>
            {/if}
          </div>
          {#if main}
            <p class="mt-2 text-[12px] leading-relaxed text-text-dim">{PLACE_WORDS.main}</p>
            <p class="mt-1 break-all font-mono text-[11px] text-text-faint">{vaultPath}</p>
          {:else if drive.path in extra}
            <label class="mt-2 flex items-center gap-2">
              <span class="micro text-text-faint">NAME</span>
              <input class="min-w-0 flex-1 border border-hairline bg-white/[0.03] px-2 py-1 text-[13px] text-white focus:border-chiral/60 focus:outline-none" maxlength="40" bind:value={extra[drive.path]} />
            </label>
            <p class="mt-1.5 text-[12px] text-text-dim">{PLACE_WORDS.extra}</p>
          {/if}
          {#if used && Object.keys(extra).length}
            <label class="micro mt-2 flex items-center gap-2 text-text-dim">
              <input type="radio" name="default-place" class="accent-[var(--color-chiral)]" checked={defaultPlace === (main ? 'main' : drive.path)} onchange={() => (defaultPlace = main ? 'main' : drive.path)} />
              NEW FILES GO HERE
            </label>
          {/if}
        </li>
      {/each}
    </ul>
    {#if vaultPath !== host?.vault}
      <p class="mt-3 text-[12px] text-text-faint">
        {mode === 'settings'
          ? 'Sets where a new castle lives; existing files are not moved. If this castle already has files, keep its current Main drive and add extra drives instead.'
          : 'Sets where this new castle will live. Existing files are not moved.'}
      </p>
    {/if}
    <button class="primary expo t-hover mt-5" onclick={next} disabled={!mainDrive}>Next</button>
  {:else if step === 'access'}
    <p class="mb-3 text-[14px] text-text-dim">What Castle may touch.</p>
    <ul class="border border-hairline">
      {#each ACCESS_ROWS as row (row.key)}
        {@const on = isOn(setup, row.key)}
        {@const stable = row.key === 'stable'}
        {@const blocked = stable && !stableCan && !on}
        <li class="flex items-center gap-3 border-b border-hairline-faint px-4 py-3 last:border-0">
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-semibold text-white">{row.label}</p>
            <p class="text-[12px] text-text-dim">{row.key === 'remote' && on && title ? `castle.dogs.red/${slug.name}` : row.line}</p>
            {#if stable && checks.stableNote}<p class="text-[12px] text-text-faint">{checks.stableNote}</p>{/if}
            {#if stable && !stableCan && checks.stableProblem}<p class="text-[12px] text-chiral">{checks.stableProblem}</p>{/if}
            {#if blocked && !checks.docker}<button class="micro expo t-hover mt-1 flex items-center gap-1 text-chiral" onclick={() => go(DOCKER_PAGE)}><ExternalLink size={11} /> GET DOCKER</button>{/if}
          </div>
          <button
            role="switch"
            aria-checked={on}
            aria-label={row.label}
            disabled={row.fixed || blocked}
            class="switch shrink-0"
            class:on
            onclick={() => (setup = flip(setup, row.key))}><span></span></button
          >
        </li>
      {/each}
      <li class="px-4 py-3">
        <p class="text-[14px] font-semibold text-white">Theater</p>
        <p class="text-[12px] text-text-dim">Films and shows from:</p>
        <div class="mt-2 flex flex-wrap gap-1.5">
          {#each [{ name: 'Main', path: vaultPath }, ...finalSetup.places] as place (place.path)}
            <button class="micro expo t-hover border px-2.5 py-1.5 {setup.theater.includes(place.path) ? 'border-chiral/60 text-chiral' : 'border-hairline text-text-dim hover:text-white'}" onclick={() => toggleTheater(place.path)}>{place.name.toUpperCase()}</button>
          {/each}
        </div>
      </li>
    </ul>
    <p class="mt-3 text-[12px] text-text-faint">Change any of it later in Settings.</p>
    <button class="primary expo t-hover mt-5" onclick={next}>Next</button>
  {:else if step === 'checks'}
    {@const hostOk = hostReady(host)}
    {@const windows = host.os === 'windows'}
    <p class="mb-3 text-[14px] text-text-dim">So it runs day and night.</p>
    <ul class="border border-hairline">
      {#each windows ? [['Runs with nobody signed in, after restarts too', host.service], ['Never sleeps on power, lid closed too', host.keepAwake]] : [['Starts with this computer', host.startAtSignIn], ['Runs with the window closed', host.keepRunning], ['Never sleeps on power, lid closed too', host.keepAwake]] as [label, ok] (label)}
        <li class="flex items-center gap-3 border-b border-hairline-faint px-4 py-3">
          {#if ok}<Check size={16} class="shrink-0 text-live" />{:else}<X size={16} class="shrink-0 text-chiral" />{/if}
          <p class="flex-1 text-[14px] text-white">{label}</p>
        </li>
      {/each}
      {#if !hostOk}
        <li class="border-b border-hairline-faint px-4 py-3">
          <button class="micro expo t-hover flex h-9 w-full items-center justify-center gap-2 border border-chiral/60 font-bold text-chiral hover:bg-chiral hover:text-black" onclick={fixHost} disabled={working === 'fix'}>
            {#if working === 'fix'}<LoaderCircle size={13} class="animate-spin" />{/if} FIX
          </button>
          {#if windows && !host.service}<p class="micro mt-1.5 text-center text-text-faint">WINDOWS ASKS ONCE</p>{/if}
        </li>
      {/if}
      {#if setup.stable}
        <li class="flex items-center gap-3 border-b border-hairline-faint px-4 py-3">
          {#if stableCan}<Check size={16} class="shrink-0 text-live" />{:else}<X size={16} class="shrink-0 text-chiral" />{/if}
          <p class="flex-1 text-[14px] text-white">Docker and PowerShell 7, for the Stable {#if checks.stableProblem || checks.stableNote}<span class="block text-[12px] text-text-dim">{checks.stableProblem || checks.stableNote}</span>{/if}</p>
          {#if !checks.docker}<button class="micro expo t-hover flex items-center gap-1 text-chiral" onclick={() => go(DOCKER_PAGE)}><ExternalLink size={11} /> GET IT</button>{/if}
        </li>
      {/if}
      <li class="flex items-center gap-3 border-b border-hairline-faint px-4 py-3">
        <Check size={16} class="shrink-0 text-live" />
        <p class="flex-1 text-[14px] text-white">Firewall: nothing to open <span class="block text-[12px] text-text-dim">Castle calls out to castle.dogs.red.</span></p>
      </li>
      {#if !windows}
        <li class="flex items-center gap-3 px-4 py-3">
          <CircleAlert size={16} class="shrink-0 text-text-faint" />
          <p class="flex-1 text-[14px] text-white">Stay signed in to this computer <span class="block text-[12px] text-text-dim">Castle runs while you are.</span></p>
        </li>
      {/if}
    </ul>
    {#if mode === 'settings'}
      <button class="primary expo t-hover mt-5" onclick={save}>Save</button>
    {:else}
      <button class="primary expo t-hover mt-5" onclick={next}>Next</button>
    {/if}
  {:else if step === 'wayin'}
    <BackupWayIn
      nextLabel={wayInFromDone ? 'Done' : 'Next'}
      onnext={() => {
        if (wayInFromDone) {
          wayInFromDone = false;
          step = 'done';
        } else next();
      }}
    />
  {:else if step === 'name'}
    <p class="mb-3 text-[14px] text-text-dim">Name your castle.</p>
    <!-- svelte-ignore a11y_autofocus -->
    <input class="h-12 w-full border border-hairline bg-white/[0.03] px-3 text-[16px] text-white outline-none placeholder:text-text-faint focus:border-chiral/60" placeholder="Sam's Place" maxlength="60" autofocus bind:value={title} onkeydown={(e) => e.key === 'Enter' && make()} />
    <p class="mt-2 font-mono text-[12px] {slug.problem && title ? 'text-chiral' : 'text-text-dim'}">{slug.problem && title ? slug.problem : `castle.dogs.red/${slug.name || '…'}`}</p>
    <button class="primary expo t-hover mt-5" onclick={make} disabled={!!slug.problem}>Make it</button>
  {:else if step === 'done'}
    <div class="glass p-5">
      <p class="flex items-center gap-2 text-[17px] font-bold text-white"><Check size={18} class="text-chiral" /> {mode === 'settings' ? 'Saved' : 'Done'}</p>
      {#if made}
        <p class="mt-1 text-[14px] text-text-dim">Open it from any device: <span class="font-mono text-white">castle.dogs.red/{made}</span></p>
      {/if}
      {#if host}
        <ul class="mt-4 grid gap-1 text-[13px] text-text-dim">
          {#each summary(finalSetup, { vault: vaultPath, name: made }) as line (line)}<li>{line}</li>{/each}
        </ul>
      {/if}
      <div class="mt-4 border-t border-hairline-faint pt-3">
        <HostHealth
          onwayin={() => {
            wayInFromDone = true;
            step = 'wayin';
          }}
        />
      </div>
    </div>
    <button class="primary expo t-hover mt-5" onclick={() => ondone(made)}>{mode === 'settings' || !made ? 'Close' : 'Open it'}</button>
    {#if made}<button class="micro expo t-hover mt-3 flex w-full items-center justify-center gap-1.5 text-text-faint hover:text-white" onclick={() => go(`${CLOUD_URL}/${made}`)}><ExternalLink size={12} /> IN THE BROWSER</button>{/if}
  {/if}
</div>

<style>
  .primary {
    display: flex;
    height: 3rem;
    width: 100%;
    align-items: center;
    justify-content: center;
    background: var(--color-chiral);
    font-size: 15px;
    font-weight: 700;
    color: #000;
    transition-property: opacity;
  }
  .primary:disabled {
    opacity: 0.4;
  }
  .switch {
    position: relative;
    height: 1.5rem;
    width: 2.75rem;
    border: 1px solid var(--color-hairline);
    background: rgba(255, 255, 255, 0.06);
    transition: background-color 0.15s;
  }
  .switch span {
    position: absolute;
    top: 2px;
    left: 2px;
    height: calc(1.5rem - 6px);
    width: calc(1.5rem - 6px);
    background: var(--color-text-faint);
    transition: transform 0.15s, background-color 0.15s;
  }
  .switch.on {
    border-color: color-mix(in srgb, var(--color-chiral) 60%, transparent);
    background: color-mix(in srgb, var(--color-chiral) 25%, transparent);
  }
  .switch.on span {
    transform: translateX(1.25rem);
    background: var(--color-chiral);
  }
  .switch:disabled {
    opacity: 0.6;
  }
</style>
