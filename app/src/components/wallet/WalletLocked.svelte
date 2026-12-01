<!-- WalletLocked: the wallet's first screen when it cannot open. It is encrypted with a key made
     from the person's own password, so it opens only on a device that signed in with their name
     and password. The box token alone, or an admin, cannot open it. The person can sign in here. -->
<script>
  import { LockKeyhole } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { shell } from '../../lib/shell.svelte.js';
  import { INPUT, LABEL, BTN_PRIMARY } from './ui.js';

  let { reason = '', onopened } = $props();

  let name = $state(shell.me?.name || '');
  let password = $state('');
  let busy = $state(false);
  let error = $state('');

  const firstPassword = $derived(!!shell.me?.firstPassword || /choose your own password/i.test(reason));

  async function signIn(e) {
    e.preventDefault();
    if (busy) return;
    error = '';
    if (!name.trim() || !password) return (error = 'Type your name and password.');
    busy = true;
    try {
      await store.signInAs(store.boxUrl, name.trim(), password);
      password = '';
      await shell.loadPeople();
      onopened?.();
    } catch (err) {
      error = err?.message || 'That name and password do not match';
    }
    busy = false;
  }
</script>

<div class="wiregrid grid min-h-[50dvh] place-items-center p-2 sm:p-6">
  <div class="hud-corners-faint hud-corners w-full max-w-md bg-panel-solid/80 p-6">
    <LockKeyhole class="mx-auto h-8 w-8 text-text-faint" strokeWidth={1.25} />
    <p class="micro mt-3 text-center text-white">YOUR WALLET IS LOCKED</p>
    {#if firstPassword}
      <p class="mt-2 text-center text-[13px] leading-relaxed text-text-dim">
        Choose your own password first. Your wallet is made, encrypted with it, once you have.
      </p>
    {:else}
      <p class="mt-2 text-center text-[13px] leading-relaxed text-text-dim">
        Sign in with your name and password to open your wallet. It is encrypted with your own password, so it opens only on a device you
        signed in on yourself. The box token and the box's admins cannot open it.
      </p>
      <form class="mt-5 space-y-3" onsubmit={signIn}>
        <label class="block">
          <span class={LABEL}>NAME</span>
          <input class={INPUT} bind:value={name} autocomplete="username" spellcheck="false" />
        </label>
        <label class="block">
          <span class={LABEL}>PASSWORD</span>
          <input class={INPUT} type="password" bind:value={password} autocomplete="current-password" />
        </label>
        {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}
        <button class="{BTN_PRIMARY} w-full" disabled={busy}>{busy ? 'SIGNING IN' : 'SIGN IN AND OPEN'}</button>
      </form>
    {/if}
  </div>
</div>
