<!-- LinkOut: an address to hand to someone, with Copy, Share (where the device can) and a QR
     code to scan from another phone. Dark on white whatever the theme: a code is read by
     contrast. The code is drawn by lib/qr.js, here on this device; nothing is fetched. -->
<script>
  import { Check, Copy, Share2, ExternalLink } from '@lucide/svelte';
  import { qrSvg } from '../../lib/qr.js';
  import { openOutside } from '../../lib/outside.js';
  import { store } from '../../lib/store.svelte.js';

  /** url: the address. caption: said under the code. note: a line under the address. open: offer Open (for the Owner's own links). */
  let { url, caption = '', note = '', shareTitle = 'Castle', open = false } = $props();

  const COPIED_MS = 1600;
  let copied = $state(false);
  const canShare = typeof navigator !== 'undefined' && typeof navigator.share === 'function';

  const svg = $derived.by(() => {
    try {
      return qrSvg(url, { title: caption || 'QR code for the link' });
    } catch {
      return ''; // too long for a code: the link is still there to copy
    }
  });

  async function copy() {
    try {
      await navigator.clipboard.writeText(url);
      copied = true;
      setTimeout(() => (copied = false), COPIED_MS);
    } catch {
      store.toast('Select the link and copy it');
    }
  }

  async function share() {
    try {
      await navigator.share({ title: shareTitle, text: caption || shareTitle, url });
    } catch {
      /* closed without sharing */
    }
  }

  async function openIt() {
    if (!(await openOutside(url))) store.toast('Copy the link and open it in your browser');
  }
</script>

<div class="mt-3 border border-chiral/50 p-3">
  <div class="flex flex-wrap items-center gap-2">
    <input readonly value={url} class="min-w-0 flex-1 bg-transparent px-1 text-[13px] text-white focus:outline-none" onfocus={(e) => e.currentTarget.select()} aria-label="Link" />
    <div class="flex gap-2">
      <button class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:text-white" onclick={copy}>
        {#if copied}<Check size={13} /> COPIED{:else}<Copy size={13} /> COPY{/if}
      </button>
      {#if canShare}
        <button class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:text-white" onclick={share}><Share2 size={13} /> SHARE</button>
      {/if}
      {#if open}
        <button class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:text-white" onclick={openIt}><ExternalLink size={13} /> OPEN</button>
      {/if}
    </div>
  </div>
  {#if note}<p class="mt-2 text-[12px] leading-relaxed text-text-dim">{note}</p>{/if}
  {#if svg}
    <figure class="mt-3 flex flex-col items-center gap-2">
      <!-- qrSvg escapes everything it is given; the markup is its own -->
      <div class="qr w-44 bg-white p-1">{@html svg}</div>
      {#if caption}<figcaption class="text-[13px] font-semibold text-white">{caption}</figcaption>{/if}
    </figure>
  {/if}
</div>

<style>
  .qr :global(svg) {
    display: block;
    width: 100%;
    height: auto;
  }
</style>
