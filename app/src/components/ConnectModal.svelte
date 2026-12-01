<!-- ConnectModal: the box this device is signed in to, with Sign out; or, with none, the
     ways to connect to one (ConnectPanel). -->
<script>
  import { X, Server } from '@lucide/svelte';
  import { scale, fade } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { modalIn, reducedMotion } from '../lib/motion.js';
  import ConnectPanel from './ConnectPanel.svelte';
</script>

{#if store.connectOpen}
  <div class="fixed inset-0 z-50 grid place-items-center p-4" role="dialog" aria-modal="true" aria-label="Connect to a Castle box">
    <div
      transition:fade={{ duration: reducedMotion() ? 0 : 200 }}
      class="absolute inset-0 bg-black/70"
      onclick={() => (store.connectOpen = false)}
      onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') store.connectOpen = false; }}
      role="button"
      tabindex="-1"
      aria-label="Close"
    ></div>
    <div transition:scale={modalIn()} class="hud-corners scanlines glass relative z-10 w-full max-w-md" style="transform-origin: center">
      <div class="flex items-center gap-3 border-b border-hairline px-5 py-3.5">
        <Server class="h-5 w-5 text-chiral" strokeWidth={1.75} />
        <p class="min-w-0 flex-1 text-[15px] font-semibold text-white">Castle box</p>
        <button class="expo t-hover p-2 text-text-dim transition-colors hover:text-white" onclick={() => (store.connectOpen = false)} aria-label="Close">
          <X class="h-5 w-5" strokeWidth={1.75} />
        </button>
      </div>

      {#if store.boxUrl}
        <div class="space-y-4 p-5">
          <p class="micro text-text-faint">CONNECTED TO</p>
          <p class="break-all text-[14px] text-bridge">{store.boxUrl}</p>
          <p class="text-[13px] text-text-dim">Files you see are on this box. Signing out ends this device's session on the box itself, so nothing left on this device, not even Back, opens it again. The box stays in your list by its address; connecting again needs the box token.</p>
          <button class="expo t-hover micro h-10 w-full border border-hairline font-bold text-white transition-colors hover:border-chiral/60" onclick={() => store.signOut()}>
            SIGN OUT
          </button>
        </div>
      {:else}
        <div class="max-h-[75dvh] overflow-y-auto p-5"><ConnectPanel /></div>
      {/if}
    </div>
  </div>
{/if}
