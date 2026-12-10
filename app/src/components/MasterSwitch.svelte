<!-- MasterSwitch: turns Master on or off for this device (castled/src/master.rs).
     Off, the box shows everyone, the Owner included, only their own files and what is shared
     with them. On, it also shows its administrative storage: the rest of the vault, This
     computer and the bucket. Turning it on takes the person's own password; the box checks it,
     and checks on every call that the person still may. Shown only to someone who may. -->
<script>
  import { ShieldAlert, ShieldCheck } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';

  let asking = $state(false); // the password box is open
  let password = $state('');
  let busy = $state(false);
  let error = $state('');

  const master = $derived(store.master);
  const until = $derived(master?.on && master.until ? new Date(master.until).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' }) : '');

  async function set(on) {
    if (busy) return;
    busy = true;
    error = '';
    try {
      await store.setMaster(on, password);
      asking = false;
    } catch (err) {
      error = err?.message || 'That did not work';
    }
    password = '';
    busy = false;
  }

  function turnOn() {
    error = '';
    // An Owner with no password yet, at the box's own computer, has nothing to give.
    if (master?.needsPassword) asking = !asking;
    else set(true);
  }

  function submit(e) {
    e.preventDefault();
    if (password) set(true);
  }
</script>

{#if master?.may && !master.always}
  <div>
    <div class="flex items-center gap-3">
      {#if master.on}
        <ShieldAlert class="h-[18px] w-[18px] shrink-0 text-chiral" strokeWidth={1.75} />
      {:else}
        <ShieldCheck class="h-[18px] w-[18px] shrink-0 text-text-faint" strokeWidth={1.75} />
      {/if}
      <div class="min-w-0 flex-1">
        <p class="text-[14px] font-semibold text-white">Master</p>
        <p class="micro text-text-faint" role="status">
          {master.on ? `ON FOR THIS DEVICE${until ? ` · UNTIL ${until}` : ''}` : 'OFF · ONLY YOUR OWN AND SHARED FILES'}
        </p>
      </div>
      {#if master.on}
        <button class="micro expo t-hover h-8 shrink-0 border border-chiral/60 px-3 font-bold text-chiral hover:bg-chiral hover:text-black disabled:opacity-40" disabled={busy} onclick={() => set(false)} aria-pressed="true">TURN OFF</button>
      {:else}
        <button class="micro expo t-hover h-8 shrink-0 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-chiral disabled:opacity-40" disabled={busy} onclick={turnOn} aria-pressed="false" aria-expanded={asking}>TURN ON</button>
      {/if}
    </div>
    {#if asking && !master.on}
      <form class="mt-2 flex items-center gap-2" onsubmit={submit}>
        <!-- svelte-ignore a11y_autofocus -->
        <input
          bind:value={password}
          type="password"
          autocomplete="current-password"
          autofocus
          placeholder="Your password"
          aria-label="Your password, to turn Master on"
          class="expo h-9 min-w-0 flex-1 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none"
        />
        <button type="submit" disabled={busy || !password} class="micro h-9 shrink-0 bg-chiral px-3 font-bold text-black disabled:opacity-40">{busy ? 'CHECKING' : 'TURN ON'}</button>
      </form>
    {/if}
    {#if error}
      <p class="mt-2 text-[12px] text-chiral" role="alert">{error}</p>
    {/if}
  </div>
{/if}
