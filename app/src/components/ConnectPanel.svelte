<!-- ConnectPanel: the ways into a box that need nothing typed, for when the Castle account
     (castle.dogs.red) cannot be used or the connected box stopped answering through it.

     - Your boxes: the ones this device has been in, each with whether it answers right now
       and one tap to go in again.
     - On your Tailscale: the installed apps ask Tailscale for a box named "castle"
       (lib/tailnet.js). One tap goes in: the box asks Tailscale whose device this is and
       lets its owner in, with no password (castled/src/tailnet.rs).

     Nothing here takes an address, a name, a password or a token: there are no text boxes.
     Shown on Welcome, on Home with no box, in the box dialog and on the outage page. -->
<script>
  import { every } from '../lib/poll.svelte.js';
  import { onMount } from 'svelte';
  import { Server, X, LoaderCircle, RefreshCw, Network } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';
  import { knownBoxes, forgetKnownBox, probeBox, secretOf, isDesktopApp } from '../lib/box.js';
  import { fmtDate } from '../lib/format.js';
  import { findOnTailnet } from '../lib/tailnet.js';

  /** down: the connected box has stopped answering (Home says so above the list).
   *  spare: the box's Tailscale address, learned while it answered (lib/outage.js heardSpare).
   *  tailnet: false where Continue with Tailscale is on the page already (Welcome). */
  let { down = false, spare = '', tailnet = true } = $props();

  const CHECK_EVERY_MS = 15000;
  const isTailnet = (url) => /^https:\/\/[^/]+\.ts\.net\/?$/i.test(url || '');

  let boxes = $state(knownBoxes());
  // url -> 'checking' | 'up' | 'down'
  let states = $state({});
  let connecting = $state('');
  let error = $state('');
  // Castle boxes on this device's tailnet: null where it cannot look, then what it found.
  let onTailnet = $state(null);
  let looking = $state(false);

  const nameOf = (box) => box.name || box.url.replace(/^https?:\/\//, '');
  const short = (url) => url.replace(/^https?:\/\//, '');

  // What the Tailscale list shows: the boxes found, and the spare address when it was not found
  // (it is listed even when Tailscale is off, so the person knows that is the way in).
  const tailnetRows = $derived.by(() => {
    const rows = (onTailnet || []).map((f) => ({ ...f }));
    if (spare && !rows.some((r) => r.url === spare)) rows.unshift({ url: spare, name: 'castle', answers: states[spare] === 'up' });
    return rows.filter((r) => !boxes.some((b) => b.url === r.url && secretOf(b)) || (down && r.url === spare));
  });

  async function check() {
    boxes = knownBoxes();
    const urls = new Set(boxes.map((b) => b.url));
    if (spare) urls.add(spare);
    for (const url of urls) if (!states[url]) states[url] = 'checking';
    if (tailnet) lookOnTailnet();
    await Promise.all([...urls].map(async (url) => (states[url] = (await probeBox(url)) ? 'up' : 'down')));
  }

  async function lookOnTailnet() {
    if (looking) return;
    looking = true;
    try {
      onTailnet = await findOnTailnet();
    } finally {
      looking = false;
    }
  }

  onMount(() => {
    check();
    return every('connect.boxes', check, CHECK_EVERY_MS);
  });

  /** In over Tailscale, nothing typed. */
  async function viaTailnet(url) {
    if (connecting) return;
    connecting = url;
    error = '';
    try {
      await store.signInTailnet(url);
    } catch (err) {
      error = err?.message || 'Could not get in over Tailscale';
    }
    connecting = '';
  }

  async function connectTo(box) {
    if (connecting) return;
    if (!secretOf(box)) {
      // Signed out of: the desktop app's own box lets it back in; a box on the tailnet lets its owner in.
      if (isTailnet(box.url)) return viaTailnet(box.url);
      connecting = box.url;
      const back = await store.signInLocal(box.url);
      connecting = '';
      if (!back) error = `${nameOf(box)}: signed out. Come in with your Castle account, or over Tailscale.`;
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
</script>

<div class="mx-auto w-full max-w-xl space-y-4">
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
              <p class="truncate text-[11px] text-text-faint">{#if box.name}{short(box.url)}{/if}{#if box.name && box.last}{' · '}{/if}{#if box.last}last connected {fmtDate(box.last).toLowerCase()}{/if}</p>
            </div>
            {#if store.boxUrl === box.url && !down}
              <span class="micro shrink-0 text-bridge">CONNECTED</span>
            {:else}
              <button class="micro expo t-hover h-10 shrink-0 bg-chiral px-3.5 font-bold text-black hover:brightness-110 disabled:opacity-40" onclick={() => connectTo(box)} disabled={!!connecting}>
                {connecting === box.url ? 'CONNECTING' : 'CONNECT'}
              </button>
            {/if}
            <button class="expo t-hover shrink-0 p-2 text-text-faint hover:text-white" onclick={() => forget(box)} aria-label="Forget {nameOf(box)}" title="Sign out of this box and take it off this device"><X class="h-4 w-4" /></button>
          </li>
        {/each}
      </ul>
    </section>
  {/if}

  {#if tailnet && (onTailnet !== null || spare)}
    <section aria-label="On your Tailscale">
      <div class="mb-2 flex items-center justify-between">
        <p class="micro text-text-faint">ON YOUR TAILSCALE</p>
        {#if looking}<LoaderCircle class="h-3.5 w-3.5 animate-spin text-text-faint" aria-label="Looking" />{/if}
      </div>
      {#if tailnetRows.length}
        <ul class="border border-chiral/40">
          {#each tailnetRows as found (found.url)}
            <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-3 last:border-0">
              <span class="grid h-9 w-9 shrink-0 place-items-center border border-hairline {found.answers ? 'text-live' : 'text-text-faint'}"><Network class="h-4 w-4" strokeWidth={1.75} /></span>
              <div class="min-w-0 flex-1">
                <p class="truncate text-[14px] font-semibold text-white">{found.name}</p>
                <p class="micro truncate {found.answers ? 'text-live' : 'text-chiral'}">{found.answers ? 'FOUND · ANSWERING' : 'FOUND · NOT ANSWERING THIS DEVICE'}</p>
                <p class="truncate text-[11px] text-text-faint">{short(found.url)}</p>
              </div>
              <button class="micro expo t-hover h-10 shrink-0 bg-chiral px-3.5 font-bold text-black hover:brightness-110 disabled:opacity-40" onclick={() => viaTailnet(found.url)} disabled={!!connecting}>
                {connecting === found.url ? 'CONNECTING' : 'CONNECT'}
              </button>
            </li>
          {/each}
        </ul>
        {#if tailnetRows.some((r) => !r.answers)}
          <p class="mt-2 text-[12px] leading-relaxed text-text-dim">Tailscale knows your box, but lets nothing from this device through to it. Your tailnet's access rules (Tailscale's website, Access controls) must let your own devices reach each other. If Tailscale is off on this device, switch it on. This page looks again by itself.</p>
        {:else}
          <p class="mt-2 text-[12px] leading-relaxed text-text-dim">One tap: your box asks Tailscale whose device this is and lets you in. Nothing to type.</p>
        {/if}
      {:else if looking}
        <p class="flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle class="h-4 w-4 animate-spin" />Asking Tailscale for your box…</p>
      {:else}
        <p class="border border-hairline p-3 text-[13px] leading-relaxed text-text-dim">
          No Castle on Tailscale from this device. Open the Tailscale app and switch it on; this page looks again by itself.
        </p>
      {/if}
    </section>
  {:else if tailnet && !isDesktopApp() && !boxes.length}
    <p class="text-[12px] leading-relaxed text-text-faint">Over Tailscale, without castle.dogs.red, needs the Castle app.</p>
  {/if}

  {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}
</div>
