<!-- MullvadView: Links and Downloads > Mullvad. The owner's own Mullvad account, inside Castle
     (castle-net, tunnel/mullvad.go): no Mullvad app. Sign in once with the account number,
     which goes to castle-net to register the box as one of the account's devices and is
     then forgotten; choose where to come out; connect or disconnect. Only downloads that ask
     for Mullvad use it, and Castle works the same with no Mullvad at all. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { ShieldCheck, ShieldOff, LoaderCircle, KeyRound, LogOut, Power, MapPin, Atom } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';

  let { source } = $props();

  let status = $state(null);
  let account = $state('');
  let busy = $state('');
  let devices = $state(null); // the account is full: which device to replace
  let places = $state([]);
  let place = $state('');
  let problem = $state('');

  const countries = $derived.by(() => {
    const seen = new Map();
    for (const p of places) {
      const code = p.code.split('-')[0];
      if (!seen.has(code)) seen.set(code, { code, country: p.country, cities: [] });
      seen.get(code).cities.push(p);
    }
    return [...seen.values()];
  });
  const since = (ms) => (ms ? new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }) : '');

  async function refresh(from = source) {
    try {
      status = await from.mullvad();
      problem = '';
    } catch (err) {
      problem = err?.message || 'Mullvad could not be read';
    }
  }

  async function run(op, body = {}) {
    busy = op;
    try {
      const answer = await source.mullvadAsk({ op, ...body });
      if (answer.status) status = { ...status, ...answer.status };
      if (answer.error) {
        if (answer.devices) devices = answer.devices;
        store.toast(answer.error);
        return null;
      }
      return answer.result ?? true;
    } catch (err) {
      store.toast(err?.message || 'castle-net did not answer');
      return null;
    } finally {
      busy = '';
    }
  }

  async function signIn(replace = '') {
    const done = await run('login', { account, replace });
    if (done) {
      account = '';
      devices = null;
      store.toast(`Signed in: this box is "${done.deviceName}" on your Mullvad account`);
      loadPlaces();
    }
  }

  async function signOut() {
    const remove = await ask('Sign this box out of Mullvad? To also remove it from your account, type the account number below first; otherwise remove "' + (status?.deviceName || 'this device') + '" on mullvad.net.', { yes: 'Sign out' });
    if (!remove) return;
    await run('logout', { account });
    account = '';
  }

  async function loadPlaces() {
    const list = await run('relays');
    if (Array.isArray(list)) places = list;
  }

  $effect(() => {
    const from = source;
    if (!from?.mullvad) return;
    untrack(() => refresh(from));
    return every('links.mullvad', () => refresh(from), 5000);
  });
  $effect(() => {
    if (status?.setUp && !places.length) untrack(loadPlaces);
  });
  $effect(() => {
    if (status && !place) place = status.place || '';
  });
</script>

{#if !source?.mullvad}
  <p class="glass p-4 text-[13px] text-text-dim">Mullvad runs on a real box: connect one to use it.</p>
{:else if problem && !status}
  <p class="glass p-4 text-[13px] text-chiral">{problem}</p>
{:else if status && !status.available && !status.setUp}
  <p class="glass p-4 text-[13px] text-text-dim">castle-net is not running on this box yet, so Mullvad is not available here. Everything else works without it.</p>
{:else if status}
  <div class="glass p-5">
    <div class="flex items-start gap-3">
      {#if status.up}<ShieldCheck class="h-6 w-6 shrink-0 text-live" />{:else}<ShieldOff class="h-6 w-6 shrink-0 text-text-faint" />{/if}
      <div class="min-w-0 flex-1">
        <p class="text-[18px] font-bold text-white">{status.up ? 'Connected' : status.connecting ? 'Connecting' : status.setUp ? 'Not connected' : 'Not signed in'}</p>
        <p class="mt-0.5 text-[13px] text-text-dim">
          {#if status.up}Coming out in {status.location || status.relay}{status.exitIp ? ` as ${status.exitIp}` : ''}, since {since(status.since)}.{:else if status.setUp}This box is "{status.deviceName}" on your Mullvad account.{:else}Sign in with your Mullvad account number to use it for downloads you choose.{/if}
        </p>
        {#if status.up && status.quantum}<p class="micro mt-2 flex items-center gap-1.5 text-live"><Atom class="h-3.5 w-3.5" />QUANTUM-RESISTANT · ML-KEM-1024 + CLASSIC MCELIECE</p>{/if}
        {#if status.problem}<p class="mt-2 text-[13px] text-chiral">{status.problem}</p>{/if}
        {#if status.expiry}<p class="micro mt-2 text-text-faint">SUBSCRIPTION RUNS TO {new Date(status.expiry).toLocaleDateString().toUpperCase()}</p>{/if}
      </div>
    </div>

    {#if status.setUp}
      <div class="mt-5 grid gap-3 sm:grid-cols-[1fr_auto]">
        <label class="relative">
          <MapPin class="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-text-faint" />
          <select bind:value={place} class="h-11 w-full border border-hairline bg-panel-solid pl-9 pr-3 text-[14px] text-white" aria-label="Where to come out">
            <option value="">Anywhere (Mullvad chooses)</option>
            {#each countries as c (c.code)}
              <option value={c.code}>{c.country}</option>
              {#each c.cities as city (city.code)}<option value={city.code}>&nbsp;&nbsp;{city.city}, {c.country} ({city.relays})</option>{/each}
            {/each}
          </select>
        </label>
        {#if status.up}
          <div class="flex gap-2">
            <button class="micro expo t-hover flex h-11 items-center gap-2 border border-hairline px-4 text-white hover:border-chiral/60 disabled:opacity-40" onclick={() => run('connect', { place: place || 'any' })} disabled={!!busy}>
              {#if busy === 'connect'}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<MapPin class="h-4 w-4" />{/if}MOVE
            </button>
            <button class="micro expo t-hover flex h-11 items-center gap-2 border border-hairline px-4 text-text-dim hover:text-white disabled:opacity-40" onclick={() => run('disconnect')} disabled={!!busy}><Power class="h-4 w-4" />DISCONNECT</button>
          </div>
        {:else}
          <button class="micro expo t-hover flex h-11 items-center justify-center gap-2 bg-chiral px-5 font-bold text-black disabled:opacity-40" onclick={() => run('connect', { place: place || 'any' })} disabled={!!busy || status.connecting}>
            {#if busy === 'connect' || status.connecting}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Power class="h-4 w-4" />{/if}CONNECT
          </button>
        {/if}
      </div>
    {/if}
  </div>

  <div class="glass mt-3 p-5">
    <p class="micro mb-2 text-text-faint">{status.setUp ? 'ACCOUNT' : 'SIGN IN TO MULLVAD'}</p>
    <form class="flex flex-wrap gap-2" onsubmit={(e) => { e.preventDefault(); if (!status.setUp) signIn(); }}>
      <label class="relative min-w-0 flex-1">
        <KeyRound class="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-text-faint" />
        <input type="password" inputmode="numeric" autocomplete="off" bind:value={account} placeholder="Mullvad account number" class="h-11 w-full border border-hairline bg-white/[0.03] pl-9 pr-3 font-mono text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" aria-label="Mullvad account number" />
      </label>
      {#if status.setUp}
        <button type="button" class="micro expo t-hover flex h-11 items-center gap-2 border border-hairline px-4 text-text-dim hover:text-white disabled:opacity-40" onclick={signOut} disabled={!!busy}><LogOut class="h-4 w-4" />SIGN OUT</button>
      {:else}
        <button type="submit" class="micro expo t-hover flex h-11 items-center gap-2 bg-chiral px-5 font-bold text-black disabled:opacity-40" disabled={!!busy || account.replace(/\D/g, '').length < 10}>
          {#if busy === 'login'}<LoaderCircle class="h-4 w-4 animate-spin" />{/if}SIGN IN
        </button>
      {/if}
    </form>
    <p class="mt-2 text-[12px] leading-relaxed text-text-faint">
      The number goes to castle-net on the box, which registers the box as one of your account's five devices and keeps only the box's own WireGuard key. The number itself is not kept or logged.
    </p>
    {#if devices}
      <p class="mt-4 text-[13px] text-white">Your account already has five devices. Replace one with this box:</p>
      <ul class="mt-2">
        {#each devices as d (d.id)}
          <li class="flex items-center gap-3 border-b border-hairline-faint py-2 text-[13px] last:border-0">
            <span class="flex-1 text-white">{d.name}</span>
            <span class="text-text-faint">{d.created ? new Date(d.created).toLocaleDateString() : ''}</span>
            <button class="micro text-chiral hover:text-white" onclick={() => signIn(d.id)} disabled={!!busy}>REPLACE</button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
{/if}
