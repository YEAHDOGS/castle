<!-- Sheet: the Wallet's editors and details, over the view. Full screen on a phone, a panel on
     wider screens. Back, Escape and the dimmed edge close it. -->
<script>
  import { fade, scale } from 'svelte/transition';
  import { X } from '@lucide/svelte';
  import { modalIn } from '../../lib/motion.js';
  import { backStep } from '../../lib/back.js';

  let { title, onclose, wide = false, children } = $props();

  $effect(() =>
    backStep(() => {
      onclose();
      return true;
    }),
  );
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<div class="fixed inset-0 z-[60] grid place-items-center bg-black/75 sm:p-4" transition:fade={{ duration: 150 }}>
  <button class="absolute inset-0 cursor-default" aria-label="Close" tabindex="-1" onclick={onclose}></button>
  <div
    transition:scale={modalIn()}
    class="glass relative flex h-[100dvh] w-full flex-col sm:h-auto sm:max-h-[90dvh] {wide ? 'sm:max-w-2xl' : 'sm:max-w-lg'}"
    role="dialog"
    aria-modal="true"
    aria-label={title}
  >
    <div class="flex shrink-0 items-center gap-3 border-b border-hairline px-4 py-3">
      <h2 class="min-w-0 flex-1 truncate text-[15px] font-bold text-white">{title}</h2>
      <button class="expo t-hover p-2 text-text-dim transition-colors hover:text-white" onclick={onclose} aria-label="Close"><X class="h-5 w-5" /></button>
    </div>
    <div class="min-h-0 flex-1 overflow-y-auto p-4">
      {@render children()}
    </div>
  </div>
</div>
