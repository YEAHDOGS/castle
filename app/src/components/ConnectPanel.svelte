<!-- ConnectPanel: the way in when no box is connected, or the one that is does not answer.
     It leads with the boxes this device has connected to before, each with whether it
     answers right now and one tap to connect again. Under them: connect to another by its
     address and token, and a look around the home network for a Castle. On a phone with
     Tailscale, boxes named "castle" on the tailnet are found by themselves and listed first:
     one tap and the person's name and password (lib/tailnet.js).

     Shown on Home with no box, and in the box dialog (ConnectModal). -->
<script>
  import { every } from '../lib/poll.svelte.js';
  import { onMount } from 'svelte';
  import { Server, Plus, Radar, X, LoaderCircle, RefreshCw } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';
  import { DEFAULT_BOX_URL, knownBoxes, forgetKnownBox, probeBox, scanForBoxes, canScan, secretOf, recoverPerson } from '../lib/box.js';
  import { fmtDate } from '../lib/format.js';
  import { findOnTailnet } from '../lib/tailnet.js';

  /** down: the connected box has stopped answering (Home says so above the list).
   *  spare: another address of that box this device learned while it answered (its Tailscale
   *  address, lib/outage.js heardSpare): offered first as the way back in. */
  let { down = false, spare = '' } = $props();
  // 'checking' | 'up' | 'down' for the spare address.
  let spareState = $state('checking');
  const spareKnown = $derived(!!spare && knownBoxes().some((b) => b.url === spare && secretOf(b)));

  const CHECK_EVERY_MS = 15000;
  const NOT_ANSWERING = 'Not answering at the saved address. A Tailscale address needs Tailscale connected on this device, even on your home Wi-Fi.';

  let boxes = $state(knownBoxes());
  // url -> 'checking' | 'up' | 'down'
  let states = $state({});
  let connecting = $state('');
  let error = $state('');

  // Opened by the desktop app's tunnel with its door's address: the form is ready for the token.
  let formOpen = $state(!!store.connectUrl);
  // A page the box itself serves (over Tailscale, say) connects to that box by default.
  const servedByBox = typeof location !== 'undefined' && /^https?:$/.test(location.protocol) && !['localhost', '127.0.0.1', 'tauri.localhost'].includes(location.hostname) && !location.pathname.startsWith('/demo');
  let url = $state(store.connectUrl || (servedByBox ? location.origin : DEFAULT_BOX_URL));
  let token = $state('');
  // Signing in as a person (name and password), or with the box token.
  let byName = $state(true);
  let name = $state('');
  let password = $state('');
  // A forgotten password: the recovery key sets a new one.
  let forgot = $state(false);
  let recoveryKey = $state('');
  let busy = $state(false);
  let tokenInput = $state(null);

  let scan = $state(null); // { checked, total, found, done } while and after a look around
  // Castle boxes on this device's tailnet: null where it cannot look, then what it found.
  let onTailnet = $state(null);
  let lookingOnTailnet = $state(false);
  let nameInput = $state(null);
  let scanStop = null;

  const nameOf = (box) => box.name || box.url.replace(/^https?:\/\//, '');

  async function check() {
    if (spare) probeBox(spare).then((ok) => (spareState = ok ? 'up' : 'down'));
    boxes = knownBoxes();
    for (const box of boxes) if (!states[box.url]) states[box.url] = 'checking';
    await Promise.all(
      boxes.map(async (box) => {
        states[box.url] = (await probeBox(box.url)) ? 'up' : 'down';
      }),
    );
  }

  async function lookOnTailnet() {
    lookingOnTailnet = true;
    const found = await findOnTailnet();
    lookingOnTailnet = false;
    onTailnet = found ? found.filter((f) => !boxes.some((b) => b.url === f.url && secretOf(b))) : null;
  }

  /** A box found on the tailnet: its address goes in the form, which asks for name and password. */
  function signInTo(found) {
    url = found.url;
    byName = true;
    forgot = false;
    formOpen = true;
    requestAnimationFrame(() => nameInput?.focus());
  }

  onMount(() => {
    check();
    lookOnTailnet();
    const stopChecking = every('connect.boxes', check, CHECK_EVERY_MS);
    return () => {
      stopChecking();
      scanStop?.abort();
    };
  });

  async function connectTo(box) {
    if (connecting) return;
    // Signed out of: connecting again needs the box token (the desktop app has its own box's).
    if (!secretOf(box)) {
      connecting = box.url;
      const back = await store.signInLocal(box.url);
      connecting = '';
      if (back) return;
      url = box.url;
      formOpen = true;
      requestAnimationFrame(() => tokenInput?.focus());
      return;
    }
    connecting = box.url;
    error = '';
    try {
      await store.connect(box.url, null);
    } catch (err) {
      error = `${nameOf(box)}: ${err?.message || 'could not connect'}`;
      states[box.url] = 'down';
    }
    connecting = '';
  }

  function forget(box) {
    forgetKnownBox(box.url);
    boxes = knownBoxes();
  }

  async function submit(e) {
    e.preventDefault();
    if (busy) return;
    busy = true;
    error = '';
    try {
      if (byName && forgot) {
        await recoverPerson(url, name, recoveryKey, password);
        await store.signInAs(url, name, password);
        password = '';
        recoveryKey = '';
        forgot = false;
      } else if (byName) {
        await store.signInAs(url, name, password);
        password = '';
      } else {
        await store.connect(url, token);
        token = '';
      }
    } catch (err) {
      error = err?.message || 'Could not connect';
    }
    busy = false;
  }

  async function look() {
    scanStop?.abort();
    const stop = new AbortController();
    scanStop = stop;
    scan = { checked: 0, total: 0, found: [], done: false };
    const found = await scanForBoxes((checked, total, soFar) => {
      if (!stop.signal.aborted) scan = { checked, total, found: soFar, done: false };
    }, stop.signal);
    if (scanStop === stop) scan = { ...scan, found, done: true };
  }

  function stopLooking() {
    scanStop?.abort();
    scan = scan ? { ...scan, done: true } : null;
  }

  /** A found box needs its token: put its address in the form and wait there. */
  function use(found) {
    const known = boxes.find((b) => b.url === found);
    if (known) return connectTo(known);
    url = found;
    formOpen = true;
    requestAnimationFrame(() => tokenInput?.focus());
  }
</script>

<div class="mx-auto w-full max-w-xl space-y-4">
  {#if down}
    <p class="micro text-text-faint">OTHER WAYS IN</p>
    {#if spare && !spareKnown}
      <section class="border {spareState === 'up' ? 'border-live/50' : 'border-hairline'} p-4" aria-label="Over Tailscale">
        <div class="flex items-center gap-3">
          <span class="grid h-9 w-9 shrink-0 place-items-center border border-hairline {spareState === 'up' ? 'text-live' : 'text-text-faint'}">
            {#if spareState === 'checking'}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Server class="h-4 w-4" strokeWidth={1.75} />{/if}
          </span>
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-semibold text-white">Over Tailscale</p>
            <p class="truncate text-[11px] text-text-faint">{spare.replace(/^https:\/\//, '')}</p>
            <p class="micro {spareState === 'up' ? 'text-live' : 'text-text-faint'}">{spareState === 'up' ? 'ANSWERING' : spareState === 'down' ? 'NOT ANSWERING' : 'CHECKING'}</p>
          </div>
          <button class="micro expo t-hover h-10 shrink-0 bg-chiral px-3.5 font-bold text-black hover:brightness-110" onclick={() => signInTo({ url: spare })}>SIGN IN</button>
        </div>
        <p class="mt-3 text-[12px] leading-relaxed text-text-dim">
          {#if spareState === 'up'}
            Your box answers here without castle.dogs.red. Sign in once with your name and password; next time it is one tap in the list.
          {:else}
            This reaches your box without castle.dogs.red, but only while Tailscale is on on this device. Open the Tailscale app, switch it on, then come back: this page checks again by itself.
          {/if}
        </p>
      </section>
    {/if}
  {/if}

  {#if boxes.length}
    <section aria-label="Your boxes">
      <div class="mb-2 flex items-center justify-between">
        <p class="micro text-text-faint">YOUR BOXES</p>
        <button class="micro expo t-hover flex items-center gap-1.5 text-text-faint hover:text-white" onclick={check} aria-label="Check again"><RefreshCw class="h-3.5 w-3.5" />CHECK AGAIN</button>
      </div>
      <ul class="border border-hairline">
        {#each boxes as box (box.url)}
          {@const state = states[box.url] || 'checking'}
          <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-3 last:border-0">
            <span class="grid h-9 w-9 shrink-0 place-items-center border border-hairline {state === 'up' ? 'text-live' : 'text-text-faint'}">
              {#if state === 'checking'}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Server class="h-4 w-4" strokeWidth={1.75} />{/if}
            </span>
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">{nameOf(box)}</p>
              <p class="micro truncate {state === 'up' ? 'text-live' : 'text-text-faint'}">{state === 'up' ? 'ANSWERING' : state === 'down' ? 'NOT ANSWERING' : 'CHECKING'}{secretOf(box) ? '' : ' · SIGNED OUT'}</p>
              <p class="truncate text-[11px] text-text-faint">{#if box.name}{box.url.replace(/^https?:\/\//, '')}{/if}{#if box.name && box.last}{' · '}{/if}{#if box.last}last connected {fmtDate(box.last).toLowerCase()}{/if}</p>
            </div>
            {#if store.boxUrl === box.url && !down}
              <span class="micro shrink-0 text-bridge">CONNECTED</span>
            {:else}
              <button class="micro expo t-hover h-10 shrink-0 bg-chiral px-3.5 font-bold text-black hover:brightness-110 disabled:opacity-40" onclick={() => connectTo(box)} disabled={!!connecting}>
                {connecting === box.url ? 'CONNECTING' : secretOf(box) ? 'CONNECT' : 'SIGN IN'}
              </button>
            {/if}
            <button class="expo t-hover shrink-0 p-2 text-text-faint hover:text-white" onclick={() => forget(box)} aria-label="Forget {nameOf(box)}" title="Sign out of this box and take it off this device"><X class="h-4 w-4" /></button>
          </li>
        {/each}
      </ul>
      {#if boxes.some((b) => states[b.url] === 'down')}
        <p class="mt-2 text-[12px] leading-relaxed text-text-dim">{NOT_ANSWERING}</p>
      {/if}
    </section>
  {/if}

  {#if lookingOnTailnet || onTailnet?.length}
    <section aria-label="Found on your Tailscale">
      <p class="micro mb-2 text-text-faint">{lookingOnTailnet ? 'LOOKING ON YOUR TAILSCALE' : 'FOUND ON YOUR TAILSCALE'}</p>
      {#if lookingOnTailnet}
        <p class="flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle class="h-4 w-4 animate-spin" />Looking for a box named castle…</p>
      {:else}
        <ul class="border border-chiral/40">
          {#each onTailnet as found (found.url)}
            <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-3 last:border-0">
              <span class="grid h-9 w-9 shrink-0 place-items-center border border-hairline text-live"><Server class="h-4 w-4" strokeWidth={1.75} /></span>
              <div class="min-w-0 flex-1">
                <p class="truncate text-[14px] font-semibold text-white">{found.name}</p>
                <p class="truncate text-[11px] text-text-faint">{found.url.replace(/^https:\/\//, '')}</p>
              </div>
              <button class="micro expo t-hover h-10 shrink-0 bg-chiral px-3.5 font-bold text-black hover:brightness-110" onclick={() => signInTo(found)}>SIGN IN</button>
            </li>
          {/each}
        </ul>
      {/if}
    </section>
  {/if}

  {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}

  <div class="grid gap-2 sm:grid-cols-2">
    <button
      class="expo t-hover flex h-12 items-center justify-center gap-2 font-bold {boxes.length ? 'border border-hairline text-white hover:border-chiral/60' : 'bg-chiral text-black hover:brightness-110'}"
      onclick={() => (formOpen = !formOpen)}
      aria-expanded={formOpen}
    >
      <Plus class="h-4 w-4" strokeWidth={2.25} /><span class="micro font-bold">{boxes.length ? 'CONNECT TO ANOTHER CASTLE' : 'CONNECT TO A CASTLE'}</span>
    </button>
    {#if canScan()}
      <button class="expo t-hover flex h-12 items-center justify-center gap-2 border border-hairline text-white hover:border-bridge/60 disabled:opacity-40" onclick={look} disabled={!!scan && !scan.done}>
        <Radar class="h-4 w-4 text-bridge" strokeWidth={1.75} /><span class="micro font-bold">LOOK FOR A CASTLE ON THIS NETWORK</span>
      </button>
    {/if}
  </div>

  {#if formOpen}
    <form class="space-y-3 border border-hairline p-4" onsubmit={submit}>
      <label class="block">
        <span class="micro mb-1.5 block text-text-faint">BOX ADDRESS</span>
        <input bind:value={url} type="text" inputmode="url" autocomplete="off" autocapitalize="off" spellcheck="false" class="expo t-hover h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white focus:border-chiral/60 focus:outline-none" />
      </label>
      <div class="grid grid-cols-2 border border-hairline" role="tablist" aria-label="How to sign in">
        <button type="button" role="tab" aria-selected={byName} class="micro h-9 {byName ? 'bg-chiral text-black' : 'text-text-dim'}" onclick={() => (byName = true)}>NAME AND PASSWORD</button>
        <button type="button" role="tab" aria-selected={!byName} class="micro h-9 {!byName ? 'bg-chiral text-black' : 'text-text-dim'}" onclick={() => (byName = false)}>BOX TOKEN</button>
      </div>
      {#if byName}
        <label class="block">
          <span class="micro mb-1.5 block text-text-faint">YOUR NAME</span>
          <input bind:this={nameInput} bind:value={name} type="text" autocomplete="username" autocapitalize="words" spellcheck="false" class="expo t-hover h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white focus:border-chiral/60 focus:outline-none" />
        </label>
        {#if forgot}
          <label class="block">
            <span class="micro mb-1.5 block text-text-faint">YOUR RECOVERY KEY</span>
            <input bind:value={recoveryKey} type="text" autocomplete="off" autocapitalize="characters" spellcheck="false" placeholder="XXXX-XXXX-…" class="expo t-hover h-11 w-full border border-hairline bg-white/[0.03] px-3 font-mono text-[13px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
          </label>
        {/if}
        <label class="block">
          <span class="micro mb-1.5 block text-text-faint">{forgot ? 'A NEW PASSWORD (8 OR MORE)' : 'PASSWORD'}</span>
          <input bind:value={password} type="password" autocomplete={forgot ? 'new-password' : 'current-password'} class="expo t-hover h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white focus:border-chiral/60 focus:outline-none" />
        </label>
        <button type="button" class="text-[12px] text-bridge underline" onclick={() => (forgot = !forgot)}>{forgot ? 'I remember my password' : 'Forgot your password?'}</button>
      {:else}
        <label class="block">
          <span class="micro mb-1.5 block text-text-faint">BOX TOKEN</span>
          <input bind:this={tokenInput} bind:value={token} type="password" autocomplete="off" spellcheck="false" placeholder="printed when the box starts" class="expo t-hover h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
        </label>
      {/if}
      <button type="submit" disabled={busy} class="expo t-hover micro h-11 w-full bg-chiral font-bold text-black hover:brightness-110 disabled:opacity-50">{busy ? 'SIGNING IN' : byName && forgot ? 'SET MY NEW PASSWORD' : byName ? 'SIGN IN' : 'CONNECT'}</button>
    </form>
  {/if}

  {#if scan}
    <div class="border border-hairline p-4" role="status">
      {#if !scan.done}
        <div class="flex items-center gap-3">
          <LoaderCircle class="h-4 w-4 shrink-0 animate-spin text-bridge" />
          <p class="micro flex-1 text-text-dim">ASKED {scan.checked} OF {scan.total} ADDRESSES</p>
          <button class="micro expo t-hover border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={stopLooking}>STOP</button>
        </div>
        <div class="mt-3 h-0.5 w-full bg-white/[0.08]"><div class="h-full bg-bridge" style:width="{scan.total ? (scan.checked / scan.total) * 100 : 0}%"></div></div>
      {/if}
      {#each scan.found as found (found)}
        <div class="mt-3 flex items-center gap-3">
          <Server class="h-4 w-4 shrink-0 text-live" strokeWidth={1.75} />
          <p class="min-w-0 flex-1 truncate text-[13px] text-white">A Castle at {found.replace(/^https?:\/\//, '')}</p>
          <button class="micro expo t-hover h-9 shrink-0 border border-chiral/60 px-3 font-bold text-chiral hover:bg-chiral hover:text-black" onclick={() => use(found)}>USE</button>
        </div>
      {/each}
      {#if scan.done && !scan.found.length}
        <p class="text-[13px] leading-relaxed text-text-dim">
          No Castle answered on the local web port. This does not mean your Castle is offline. A Castle available only through Tailscale will not appear in this scan. Enable Tailscale and use its saved HTTPS address. The scan checks common home-network ranges, not every network.
        </p>
      {/if}
    </div>
  {/if}

  {#if !store.isDemo}
    <p class="text-center text-[12px] text-text-faint">No box yet? <button class="text-bridge underline" onclick={() => store.setDemo(true)}>Look around with sample data</button>.</p>
  {/if}
</div>
