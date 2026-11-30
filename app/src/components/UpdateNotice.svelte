<!-- UpdateNotice: a newer build of the app is out. One tap downloads it; Android then asks
     to install it over this one. Shown only in the installed Android app. -->
<script>
  import { onMount } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Download, X } from '@lucide/svelte';
  import { update } from '../lib/update.svelte.js';
  import { reducedMotion, DUR, expoOut } from '../lib/motion.js';

  onMount(() => update.watch());
</script>

{#if update.ready}
  <div
    transition:fly={reducedMotion() ? { duration: 0 } : { duration: DUR.UI, easing: expoOut, y: -12, opacity: 0 }}
    class="glass fixed inset-x-3 top-3 z-[70] flex items-center gap-2 border-chiral/50 p-2 md:left-auto md:w-96"
    role="status"
  >
    <button class="expo t-hover flex h-10 min-w-0 flex-1 items-center gap-2 bg-chiral px-3 font-semibold text-black" onclick={() => update.install()}>
      <Download class="h-4 w-4 shrink-0" strokeWidth={2.25} />
      <span class="micro truncate font-bold">A NEWER CASTLE IS OUT. INSTALL</span>
    </button>
    <button class="p-2.5 text-text-faint hover:text-white" onclick={() => update.dismiss()} aria-label="Not now">
      <X class="h-4 w-4" />
    </button>
  </div>
{/if}
