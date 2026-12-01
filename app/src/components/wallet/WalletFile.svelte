<!-- WalletFile: a receipt's or coupon's picture or PDF, fetched from the box only while it is on
     screen. The address made for it is let go when it leaves, so nothing of it stays in memory. -->
<script>
  import { FileText } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';

  let { source, owner, file } = $props();
  let url = $state('');
  let failed = $state(false);

  $effect(() => {
    const from = source;
    const id = owner;
    let made = '';
    let gone = false;
    failed = false;
    url = '';
    from.walletFile(id).then(
      (u) => {
        if (gone) {
          if (!store.isDemo) URL.revokeObjectURL(u);
          return;
        }
        made = u;
        url = u;
      },
      () => (failed = true),
    );
    return () => {
      gone = true;
      // The demo's pictures are its own to keep; a box's are made for this view alone.
      if (made && !store.isDemo) URL.revokeObjectURL(made);
    };
  });
</script>

{#if failed}
  <p class="text-[12px] text-chiral">The file could not be opened.</p>
{:else if !url}
  <p class="text-[12px] text-text-faint">Opening the file…</p>
{:else if file?.mime === 'application/pdf'}
  <a class="expo t-hover micro inline-flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60" href={url} target="_blank" rel="noopener">
    <FileText class="h-4 w-4" /> OPEN THE PDF
  </a>
{:else}
  <img src={url} alt="Kept for this receipt or coupon" class="max-h-[60dvh] w-auto max-w-full border border-hairline object-contain" />
{/if}
