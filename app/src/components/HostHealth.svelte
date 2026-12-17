<!-- Health: one line of what works on the computer that hosts this castle (host-setup.js
     healthParts). From the desktop app (host_health), the box's link to castle.dogs.red
     (/door/pair) and its updates (/updates). A problem a button can fix has a FIX. -->
<script>
  import { onMount } from 'svelte';
  import { LoaderCircle } from '@lucide/svelte';
  import { localBox } from '../lib/box.js';
  import { boxApi, healthParts, healthSettling } from '../lib/host-setup.js';

  const SETTLE_POLL_MS = 2000;
  const MAX_SETTLE_POLLS = 20;

  let { onwayin = () => {} } = $props();

  let parts = $state(null);
  let updates = $state(null);
  let fixing = $state(false);
  let error = $state('');
  let timer = null;
  let alive = true;
  let polls = 0;

  const invoke = async (cmd, args) => (await import('@tauri-apps/api/core')).invoke(cmd, args);

  function stopPolling() {
    if (timer) {
      clearTimeout(timer);
      timer = null;
    }
  }

  export async function refresh(fromPoll = false) {
    stopPolling();
    if (!fromPoll) polls = 0;
    try {
      const api = boxApi(await localBox());
      const [health, pair, said] = await Promise.all([invoke('host_health'), api.get('/door/pair').catch(() => null), api.get('/updates').catch(() => null)]);
      if (!alive) return;
      error = '';
      updates = said;
      parts = healthParts({ health, pair, updates: said });
      if (healthSettling({ health, pair }) && polls < MAX_SETTLE_POLLS) {
        polls += 1;
        timer = setTimeout(() => refresh(true), SETTLE_POLL_MS);
      }
    } catch (e) {
      if (!alive) return;
      error = e?.message || String(e);
      parts = [];
      if (polls < MAX_SETTLE_POLLS) {
        polls += 1;
        timer = setTimeout(() => refresh(true), SETTLE_POLL_MS);
      }
    }
  }

  async function fix(what) {
    if (what === 'wayin') return onwayin();
    fixing = true;
    error = '';
    try {
      await invoke('host_here', { on: true });
    } catch (e) {
      error = e?.message || String(e);
    }
    fixing = false;
    await refresh();
  }

  onMount(() => {
    alive = true;
    refresh();
    return () => {
      alive = false;
      stopPolling();
    };
  });
</script>

<div class="text-[13px]" aria-label="Health">
  {#if !parts}
    <p class="flex items-center gap-2 text-text-dim"><LoaderCircle size={13} class="animate-spin text-chiral" /> Health…</p>
  {:else}
    <p class="leading-relaxed">
      <span class="micro mr-1 text-text-faint">HEALTH</span>
      {#each parts as part, i (part.text)}
        <span class={part.ok ? 'text-live' : 'text-chiral'}>{part.text}</span>{#if part.fix}<button class="micro expo t-hover ml-1 border border-chiral/60 px-1.5 py-0.5 text-chiral hover:bg-chiral hover:text-black" onclick={() => fix(part.fix)} disabled={fixing}>FIX</button>{/if}{#if i < parts.length - 1}<span class="text-text-faint"> · </span>{/if}
      {/each}
    </p>
    {#if updates?.ready}
      <p class="mt-2 text-[12px] text-text-dim">Update ready: <span class="text-white">{updates.ready.tag}</span>, signed by {updates.ready.signer}. {updates.auto ? 'Installs tonight.' : 'Updates are off.'}</p>
      {#if updates.ready.notes}<pre class="mt-1 max-h-32 overflow-y-auto whitespace-pre-wrap font-mono text-[11px] text-text-faint">{updates.ready.notes}</pre>{/if}
    {:else if updates?.problem}
      <p class="mt-2 text-[12px] text-chiral">{updates.problem}</p>
    {/if}
    {#if updates?.droppedPath?.length}
      <p class="mt-2 text-[12px] text-text-dim">Not on the service's PATH (others can change them): <span class="font-mono text-[11px] text-text-faint">{updates.droppedPath.join('; ')}</span></p>
    {/if}
    {#if error}<p class="mt-2 text-[12px] text-chiral" role="alert">{error}</p>{/if}
  {/if}
</div>
