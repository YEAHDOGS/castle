<!-- SecretField: one secret (a card number, a password, a key, a coupon code), masked until it is
     tapped. Showing it asks the box for that one field; it hides again after 30 seconds, and
     when this goes off screen the value is dropped from memory. Copy fetches it without
     showing it and empties the clipboard 30 seconds later where the device allows. -->
<script>
  import { onDestroy } from 'svelte';
  import { Eye, EyeOff, Copy } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { copyAndClear, HIDE_AFTER_MS, groupsOfFour } from '../../lib/wallet.js';

  /** source: the wallet source. id, field: what to reveal. mask: what shows while hidden. */
  let { source, id, field, label, mask = '••••••••', multiline = false, card = false } = $props();

  let value = $state(null);
  let busy = $state(false);
  let timer = null;

  function hide() {
    value = null;
    clearTimeout(timer);
    timer = null;
  }

  async function fetchValue() {
    const answer = await source.walletReveal(id, field);
    return answer.value || '';
  }

  async function toggle() {
    if (value != null) return hide();
    busy = true;
    try {
      value = await fetchValue();
      clearTimeout(timer);
      timer = setTimeout(hide, HIDE_AFTER_MS);
    } catch (err) {
      store.toast(err?.message || 'That could not be shown');
    }
    busy = false;
  }

  async function copy() {
    busy = true;
    try {
      const text = value ?? (await fetchValue());
      await copyAndClear(text);
      store.toast('Copied. Castle empties the clipboard in 30 seconds while this page stays open.');
    } catch (err) {
      store.toast(err?.message || 'This device did not let Castle copy');
    }
    busy = false;
  }

  onDestroy(hide);
  // A different item in the same place: never show the last one's secret.
  $effect(() => {
    void id;
    void field;
    return hide;
  });

  const shown = $derived(value == null ? mask : card ? groupsOfFour(value) : value);
</script>

<div class="border-b border-hairline-faint py-2.5 last:border-0">
  <p class="micro text-text-faint">{label}</p>
  <div class="mt-1 flex items-start gap-2">
    <button
      class="min-w-0 flex-1 text-left font-mono text-[14px] {value == null ? 'text-text-dim' : 'text-white'} {multiline && value != null ? 'whitespace-pre-wrap break-all' : 'truncate'}"
      onclick={toggle}
      disabled={busy}
      aria-label={value == null ? `Show ${label}` : `Hide ${label}`}
    >{shown}</button>
    <button class="expo t-hover shrink-0 p-1.5 text-text-dim transition-colors hover:text-white" onclick={toggle} disabled={busy} aria-label={value == null ? `Show ${label}` : `Hide ${label}`}>
      {#if value == null}<Eye class="h-4 w-4" />{:else}<EyeOff class="h-4 w-4" />{/if}
    </button>
    <button class="expo t-hover shrink-0 p-1.5 text-text-dim transition-colors hover:text-white" onclick={copy} disabled={busy} aria-label={`Copy ${label}`}>
      <Copy class="h-4 w-4" />
    </button>
  </div>
</div>
