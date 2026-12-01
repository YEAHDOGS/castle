<!-- YourPassword: a person's first sign-in, with the password an admin gave them. They choose
     their own here; that makes their private space, encrypted (castled/src/space.rs), and
     the box answers with its recovery key, which is shown here once and kept nowhere else.
     Then the device signs in again with the new password, so it can open the space. -->
<script>
  import { KeyRound, Copy, Check } from '@lucide/svelte';
  import { scale } from 'svelte/transition';
  import { modalIn } from '../lib/motion.js';
  import { store } from '../lib/store.svelte.js';
  import { shell } from '../lib/shell.svelte.js';

  let current = $state('');
  let next = $state('');
  let again = $state('');
  let saving = $state(false);
  let error = $state('');
  let recovery = $state('');
  let wroteDown = $state(false);
  let copied = $state(false);

  const open = $derived(!store.isDemo && !!store.boxUrl && (shell.me?.firstPassword || !!recovery));

  async function choose(e) {
    e.preventDefault();
    if (saving) return;
    error = '';
    if (next.length < 8) return (error = 'Your password needs at least 8 characters.');
    if (next !== again) return (error = 'The two new passwords are not the same.');
    saving = true;
    try {
      const answer = await store.adapter.peoplePassword(current, next);
      recovery = answer.recovery || '';
      // A new session, signed in with the new password: it can open the space just made.
      await store.signInAs(store.boxUrl, shell.me.id, next);
      await shell.loadPeople();
    } catch (err) {
      error = err?.message || 'That did not work';
    }
    saving = false;
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(recovery);
      copied = true;
    } catch {
      /* the clipboard is blocked: it can still be written down */
    }
  }

  function done() {
    recovery = '';
    current = next = again = '';
    wroteDown = false;
  }
</script>

{#if open}
  <div class="fixed inset-0 z-[80] grid place-items-center bg-black/85 p-4" role="dialog" aria-modal="true" aria-label="Your own password">
    <div transition:scale={modalIn()} class="glass hud-corners w-full max-w-md p-6">
      {#if !recovery}
        <div class="flex items-center gap-3">
          <KeyRound class="h-5 w-5 text-chiral" />
          <h2 class="text-[17px] font-bold text-white">Choose your own password</h2>
        </div>
        <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
          You signed in with the password you were given. Choose your own now: it locks your private space, so that only you can open
          it. Nobody else, not even the person who runs this box, will be able to.
        </p>
        <form class="mt-4 space-y-2" onsubmit={choose}>
          <input bind:value={current} type="password" placeholder="The password you were given" autocomplete="current-password" class="h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
          <input bind:value={next} type="password" placeholder="Your own password (8 or more)" autocomplete="new-password" class="h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
          <input bind:value={again} type="password" placeholder="Your own password again" autocomplete="new-password" class="h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
          {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}
          <button type="submit" disabled={saving} class="micro expo t-hover h-11 w-full bg-chiral font-bold text-black disabled:opacity-50">{saving ? 'LOCKING YOUR SPACE' : 'SAVE MY PASSWORD'}</button>
        </form>
      {:else}
        <h2 class="text-[17px] font-bold text-white">Write this down and keep it safe</h2>
        <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
          This is your recovery key. If you ever forget your password, it is the only way back into your private space: without both,
          your files there cannot be opened by anyone, ever. It is shown this once and kept nowhere.
        </p>
        <p class="mt-4 select-all break-all border border-chiral/50 bg-chiral-dim p-3 text-center font-mono text-[15px] leading-relaxed text-white">{recovery}</p>
        <button class="micro expo t-hover mt-2 flex h-9 items-center gap-2 border border-hairline px-3 text-text-dim hover:text-white" onclick={copy}>
          {#if copied}<Check class="h-4 w-4 text-live" />COPIED{:else}<Copy class="h-4 w-4" />COPY{/if}
        </button>
        <label class="mt-4 flex items-start gap-2 text-[13px] text-white">
          <input type="checkbox" bind:checked={wroteDown} class="mt-0.5 h-4 w-4 accent-chiral" />
          I wrote it down, or saved it somewhere only I can get to.
        </label>
        <button disabled={!wroteDown} onclick={done} class="micro expo t-hover mt-4 h-11 w-full bg-chiral font-bold text-black disabled:opacity-40">DONE</button>
      {/if}
    </div>
  </div>
{/if}
