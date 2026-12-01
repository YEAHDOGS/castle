<!-- OneTimeCode: a login's six-digit sign-in code, as an authenticator app shows it. Hidden until
     tapped; the box works it out from the saved secret (the secret stays on the box), and a
     new one is asked for when the 30 seconds run out. It stops after two minutes, or when this
     goes off screen. -->
<script>
  import { onDestroy } from 'svelte';
  import { Eye, EyeOff, Copy } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { copyAndClear } from '../../lib/wallet.js';

  let { source, id } = $props();

  const SHOWN_FOR_MS = 120_000;

  let code = $state(null); // { code, secondsLeft, period, at }
  let left = $state(0);
  let busy = $state(false);
  let tick = null;
  let stopAt = 0;

  function hide() {
    code = null;
    clearInterval(tick);
    tick = null;
  }

  async function fetchCode() {
    const answer = await source.walletCode(id);
    code = { ...answer, at: Date.now() };
    left = answer.secondsLeft;
  }

  async function step() {
    if (Date.now() > stopAt) return hide();
    left = Math.max(0, code.secondsLeft - Math.floor((Date.now() - code.at) / 1000));
    if (left === 0 && !busy) {
      busy = true;
      try {
        await fetchCode();
      } catch (err) {
        hide();
        store.toast(err?.message || 'The code could not be made');
      }
      busy = false;
    }
  }

  async function toggle() {
    if (code) return hide();
    busy = true;
    try {
      await fetchCode();
      stopAt = Date.now() + SHOWN_FOR_MS;
      clearInterval(tick);
      tick = setInterval(step, 500);
    } catch (err) {
      store.toast(err?.message || 'The code could not be made');
    }
    busy = false;
  }

  async function copy() {
    busy = true;
    try {
      const text = code ? code.code : (await source.walletCode(id)).code;
      await copyAndClear(text);
      store.toast('Code copied. Castle empties the clipboard in 30 seconds while this page stays open.');
    } catch (err) {
      store.toast(err?.message || 'This device did not let Castle copy');
    }
    busy = false;
  }

  onDestroy(hide);
  $effect(() => {
    void id;
    return hide;
  });

  // "123 456", as authenticator apps group it.
  const shown = $derived(code ? code.code.replace(/^(\d{3})(\d{3})$/, '$1 $2') : '••• •••');
</script>

<div class="border-b border-hairline-faint py-2.5 last:border-0">
  <p class="micro text-text-faint">SIGN-IN CODE</p>
  <div class="mt-1 flex items-center gap-2">
    <button class="min-w-0 flex-1 text-left font-mono text-[18px] tracking-wider {code ? 'text-white' : 'text-text-dim'}" onclick={toggle} disabled={busy} aria-label={code ? 'Hide the sign-in code' : 'Show the sign-in code'}>
      {shown}
      {#if code}<span class="ml-2 align-middle text-[12px] tracking-normal tabular-nums {left <= 5 ? 'text-chiral' : 'text-text-faint'}">{left}s</span>{/if}
    </button>
    <button class="expo t-hover shrink-0 p-1.5 text-text-dim transition-colors hover:text-white" onclick={toggle} disabled={busy} aria-label={code ? 'Hide the sign-in code' : 'Show the sign-in code'}>
      {#if code}<EyeOff class="h-4 w-4" />{:else}<Eye class="h-4 w-4" />{/if}
    </button>
    <button class="expo t-hover shrink-0 p-1.5 text-text-dim transition-colors hover:text-white" onclick={copy} disabled={busy} aria-label="Copy the sign-in code">
      <Copy class="h-4 w-4" />
    </button>
  </div>
  {#if code}
    <span class="mt-2 block h-0.5 w-full bg-white/[0.08]"><span class="block h-full transition-[width] duration-500 {left <= 5 ? 'bg-chiral' : 'bg-bridge'}" style:width="{(left / (code.period || 30)) * 100}%"></span></span>
  {/if}
</div>
