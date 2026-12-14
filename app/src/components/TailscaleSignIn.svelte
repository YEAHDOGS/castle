<!-- TailscaleSignIn: "Continue with Tailscale" on Welcome. One tap: Castle asks Tailscale for
     the Castle boxes on the person's tailnet (lib/tailnet.js) and goes straight into the one it
     finds; the box asks Tailscale whose device this is and lets its owner in, nothing typed
     (castled/src/tailnet.rs). With Tailscale off, it opens the Tailscale app, then keeps
     looking until the person comes back with it on. Several boxes: they pick one. -->
<script>
  import { onDestroy } from 'svelte';
  import { LoaderCircle, Network, ExternalLink } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';
  import { findOnTailnet, openTailscale } from '../lib/tailnet.js';

  const LOOK_AGAIN_MS = 3000;
  // How long it keeps looking after opening Tailscale, before it waits for another tap.
  const LOOK_FOR_MS = 3 * 60_000;

  // idle | looking | opened (Tailscale was opened; looking until it is on) | pick | blocked | none | entering
  let phase = $state('idle');
  let found = $state([]);
  let error = $state('');
  let timer = null;
  let lookingSince = 0;

  const short = (url) => url.replace(/^https:\/\//, '');

  function stopLooking() {
    clearTimeout(timer);
    timer = null;
    document.removeEventListener('visibilitychange', onBack);
  }
  onDestroy(stopLooking);

  /** Back from the Tailscale app: look at once. */
  function onBack() {
    if (document.visibilityState === 'visible' && phase === 'opened') look(true);
  }

  async function enter(url) {
    stopLooking();
    phase = 'entering';
    error = '';
    try {
      await store.signInTailnet(url);
    } catch (err) {
      error = err?.message || 'Could not get in over Tailscale';
      phase = 'idle';
    }
  }

  /** again: a look while waiting for Tailscale to come on (opens nothing). */
  async function look(again = false) {
    if (!again) {
      phase = 'looking';
      error = '';
    }
    const named = await findOnTailnet();
    if (phase === 'entering' || (again && phase !== 'opened')) return;
    if (named === null) {
      phase = 'none';
      return;
    }
    found = named;
    const answering = named.filter((b) => b.answers);
    if (answering.length === 1) return enter(answering[0].url);
    if (answering.length > 1) {
      stopLooking();
      phase = 'pick';
      return;
    }
    if (named.length) {
      // Tailscale names the box but lets nothing through: its access rules, not something to open.
      if (!again) phase = 'blocked';
      else schedule();
      return;
    }
    if (again) return schedule();
    // Nothing on the tailnet from here: Tailscale is off or signed out on this device.
    const opened = await openTailscale();
    if (opened === null) {
      phase = 'none';
      return;
    }
    phase = 'opened';
    lookingSince = Date.now();
    document.addEventListener('visibilitychange', onBack);
    schedule();
  }

  function schedule() {
    clearTimeout(timer);
    if (Date.now() - lookingSince > LOOK_FOR_MS) {
      stopLooking();
      phase = 'idle';
      error = 'No Castle turned up on Tailscale. Switch Tailscale on, then tap Continue with Tailscale again.';
      return;
    }
    timer = setTimeout(() => look(true), LOOK_AGAIN_MS);
  }
</script>

<button class="provider expo t-hover" onclick={() => look()} disabled={phase === 'looking' || phase === 'entering'}>
  {#if phase === 'looking' || phase === 'entering'}
    <LoaderCircle size={16} class="animate-spin" />{phase === 'entering' ? 'Going in…' : 'Asking Tailscale…'}
  {:else}
    <Network size={16} />Continue with Tailscale
  {/if}
</button>

{#if phase === 'opened'}
  <p class="flex items-start gap-2 border border-hairline p-3 text-[13px] leading-relaxed text-text-dim" aria-live="polite">
    <LoaderCircle size={15} class="mt-0.5 shrink-0 animate-spin text-chiral" />
    <span>Switch Tailscale on (sign in if it asks), then come back. Castle finds your box and goes in by itself.</span>
  </p>
{:else if phase === 'pick'}
  <ul class="border border-chiral/40" aria-label="Castles on your Tailscale">
    {#each found.filter((b) => b.answers) as box (box.url)}
      <li>
        <button class="expo t-hover flex w-full items-center gap-3 border-b border-hairline-faint px-4 py-3 text-left last:border-0 hover:bg-white/[0.04]" onclick={() => enter(box.url)}>
          <Network size={16} class="shrink-0 text-live" />
          <span class="min-w-0 flex-1">
            <span class="block truncate text-[15px] font-semibold text-white">{box.name}</span>
            <span class="block truncate text-[11px] text-text-faint">{short(box.url)}</span>
          </span>
        </button>
      </li>
    {/each}
  </ul>
{:else if phase === 'blocked'}
  <p class="border border-chiral/40 p-3 text-[13px] leading-relaxed text-text-dim" role="alert">
    Tailscale found <span class="text-white">{short(found[0]?.url || '')}</span> but lets nothing from this device through to it. Your tailnet's access rules (Tailscale's website, Access controls) must let your own devices reach each other.
  </p>
{:else if phase === 'none'}
  <p class="border border-hairline p-3 text-[13px] leading-relaxed text-text-dim">
    Continue with Tailscale needs the Castle app. <a class="inline-flex items-center gap-1 text-bridge underline" href="https://tailscale.com/download" target="_blank" rel="noopener">Get Tailscale <ExternalLink size={12} /></a>
  </p>
{/if}
{#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}

<style>
  .provider {
    display: flex;
    height: 3rem;
    align-items: center;
    justify-content: center;
    gap: 0.5rem;
    border: 1px solid color-mix(in srgb, var(--color-chiral) 45%, transparent);
    background: rgba(255, 255, 255, 0.04);
    font-size: 15px;
    font-weight: 600;
    color: #fff;
    transition-property: border-color, background-color;
  }
  .provider:hover,
  .provider:focus-visible {
    border-color: color-mix(in srgb, var(--color-chiral) 80%, transparent);
    background: rgba(255, 255, 255, 0.07);
  }
  .provider:disabled {
    opacity: 0.7;
  }
</style>
