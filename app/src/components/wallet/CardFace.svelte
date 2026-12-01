<!-- CardFace: a payment card drawn as a card, from what the list may show: its colour, network,
     the last four digits and the expiry. Never the full number. -->
<script>
  import { NETWORKS, expiryDays } from '../../lib/wallet.js';

  let { card, onclick = null, small = false } = $props();
  const days = $derived(expiryDays(card.expiry));
  const colour = $derived(/^#[0-9a-f]{6}$/i.test(card.colour || '') ? card.colour : '#334155');
</script>

<button
  type="button"
  {onclick}
  class="expo t-hover relative block aspect-[1.586] w-full overflow-hidden rounded-xl p-4 text-left text-white shadow-lg ring-1 ring-white/10 transition-transform hover:-translate-y-0.5 {small ? 'max-w-[220px]' : 'max-w-[340px]'}"
  style="background: linear-gradient(135deg, {colour}, color-mix(in srgb, {colour} 45%, #000));"
  aria-label={`${card.label}, ${NETWORKS[card.network] || 'card'} ending ${card.last4 || 'unknown'}`}
>
  <span class="pointer-events-none absolute -right-10 -top-10 h-36 w-36 rounded-full bg-white/10"></span>
  <span class="pointer-events-none absolute -bottom-16 right-6 h-36 w-36 rounded-full bg-white/5"></span>
  <span class="relative flex h-full flex-col justify-between">
    <span class="flex items-start justify-between gap-2">
      <span class="truncate text-[13px] font-semibold">{card.label}</span>
      <span class="shrink-0 text-[12px] font-black uppercase italic tracking-wide opacity-90">{NETWORKS[card.network] || 'Card'}</span>
    </span>
    <span class="font-mono {small ? 'text-[13px]' : 'text-[16px] sm:text-[18px]'} tracking-[0.12em]">•••• •••• •••• {card.last4 || '····'}</span>
    <span class="flex items-end justify-between text-[11px]">
      <span class="opacity-70">{card.has?.number ? 'Full number kept' : 'Last four only'}</span>
      {#if card.expiry}
        <span class="font-mono {days != null && days <= 60 ? 'rounded bg-black/40 px-1 text-chiral' : ''}">{card.expiry}</span>
      {/if}
    </span>
  </span>
</button>
