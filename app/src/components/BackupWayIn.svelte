<!-- Backup way in (notes/self-host.md): Tailscale, so the owner still reaches this castle when
     castle.dogs.red is down. The desktop app installs Tailscale (Windows), signs in, names the
     machine "castle" and serves the box on the tailnet (src-tauri/src/way_in.rs). Used by the
     wizard's step and by Settings. -->
<script>
  import { onMount, onDestroy } from 'svelte';
  import { LoaderCircle, Check, X, ExternalLink, CircleAlert } from '@lucide/svelte';
  import { openLink } from '../lib/outside.js';
  import { TAILSCALE_APPS, wayInStep } from '../lib/host-setup.js';

  let { onnext = null, nextLabel = 'Next' } = $props();

  let way = $state(null);
  let error = $state('');
  let timer = null;
  const step = $derived(wayInStep(way));

  const invoke = async (cmd, args) => (await import('@tauri-apps/api/core')).invoke(cmd, args);

  async function call(cmd) {
    error = '';
    try {
      way = await invoke(cmd);
      if (way?.error) error = way.error;
    } catch (e) {
      error = e?.message || String(e);
    }
    clearTimeout(timer);
    // Keep looking while something runs or the browser has a page open for it.
    if (way?.busy || way?.open || cmd !== 'way_in_state') timer = setTimeout(() => call('way_in_state'), 2000);
  }

  onMount(() => call('way_in_state'));
  onDestroy(() => clearTimeout(timer));

  const BUSY = { installing: 'Installing Tailscale', 'signing-in': 'Sign in in your browser', serving: 'Turning it on' };
</script>

<div>
  <p class="mb-3 text-[14px] text-text-dim">If castle.dogs.red is ever down, you still get in through Tailscale.</p>

  {#if error}
    <p class="mb-3 flex gap-2 border border-chiral/40 bg-chiral-dim px-4 py-3 text-[13px] leading-relaxed text-chiral" role="alert"><CircleAlert size={15} class="mt-0.5 shrink-0" />{error}</p>
  {/if}

  {#if !way}
    <p class="flex items-center gap-2 py-6 text-[14px] text-text-dim"><LoaderCircle size={16} class="animate-spin text-chiral" /> Looking…</p>
  {:else}
    <ul class="border border-hairline">
      {#each [['Tailscale on this computer', way.installed, ''], ['Signed in', way.on, way.login], ['Reachable as castle', way.on && way.serving, way.name]] as [label, ok, detail] (label)}
        <li class="flex items-center gap-3 border-b border-hairline-faint px-4 py-3 last:border-0">
          {#if ok}<Check size={16} class="shrink-0 text-live" />{:else}<X size={16} class="shrink-0 text-chiral" />{/if}
          <p class="min-w-0 flex-1 text-[14px] text-white">{label}{#if ok && detail}<span class="block truncate font-mono text-[11px] text-text-dim">{detail}</span>{/if}</p>
        </li>
      {/each}
    </ul>

    {#if step === 'wait'}
      <p class="mt-4 flex items-center gap-2 text-[14px] text-text-dim" aria-live="polite"><LoaderCircle size={16} class="animate-spin text-chiral" /> {BUSY[way.busy] || 'Finish in your browser'}…</p>
      {#if way.open}
        <button class="micro expo t-hover mt-2 flex items-center gap-1 text-chiral" onclick={() => openLink(way.open)}><ExternalLink size={11} /> OPEN THE PAGE AGAIN</button>
      {/if}
    {:else if step === 'install'}
      <button class="action mt-4" onclick={() => call('way_in_install')}>Get Tailscale</button>
    {:else if step === 'signin' || step === 'serve'}
      <p class="mt-3 text-[12px] text-text-dim">Sign in with the same Google or Apple account as Castle.</p>
      <button class="action mt-3" onclick={() => call('way_in_start')}>{step === 'signin' ? 'Sign in to Tailscale' : 'Turn it on'}</button>
    {/if}

    <p class="mt-4 text-[12px] leading-relaxed text-text-dim">Your phone and laptop need Tailscale too, signed in to the same account.</p>
    <div class="mt-2 flex flex-wrap gap-1.5">
      {#each TAILSCALE_APPS as app (app.label)}
        <button class="micro expo t-hover flex items-center gap-1 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => openLink(app.url)}><ExternalLink size={11} /> {app.label}</button>
      {/each}
    </div>
  {/if}

  {#if onnext}
    <button class="primary expo t-hover mt-5" onclick={onnext}>{step === 'done' ? nextLabel : 'Skip for now'}</button>
    {#if step !== 'done'}<p class="micro mt-2 text-center text-text-faint">RECOMMENDED. ADD IT LATER IN SETTINGS.</p>{/if}
  {/if}
</div>

<style>
  .action {
    display: flex;
    height: 2.75rem;
    width: 100%;
    align-items: center;
    justify-content: center;
    border: 1px solid color-mix(in srgb, var(--color-chiral) 60%, transparent);
    font-size: 14px;
    font-weight: 700;
    color: var(--color-chiral);
  }
  .action:hover {
    background: var(--color-chiral);
    color: #000;
  }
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
  }
</style>
