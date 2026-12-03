<!-- BoxDoors: one tap to the box's own screen (its desktop, like VNC) and terminal (a login
     on the box, like SSH), both inside Castle (Home > Specs > Screen and Terminal, built on
     rfb.js and vt.js). For an admin with a box connected; nothing shows otherwise. -->
<script>
  import { Monitor, SquareTerminal } from '@lucide/svelte';
  import { shell } from '../lib/shell.svelte.js';
  import { store } from '../lib/store.svelte.js';

  let { onopen = () => {}, wide = false } = $props();

  const shown = $derived(shell.isAdmin && !!shell.boxSource && !store.isDemo);

  function open(view) {
    onopen();
    shell.openWith('home', { view });
  }
</script>

{#if shown}
  <div class="grid grid-cols-2 gap-2 {wide ? 'md:max-w-md' : ''}">
    <button class="expo t-hover hud-corners flex items-center gap-2.5 border border-hairline bg-white/[0.03] px-3 py-2.5 text-left hover:border-chiral/60" onclick={() => open('screen')}>
      <Monitor class="h-4 w-4 shrink-0 text-chiral" strokeWidth={1.75} />
      <span class="min-w-0">
        <span class="block text-[13px] font-semibold text-white">Box screen</span>
        <span class="micro block text-text-faint">ITS DESKTOP · VNC</span>
      </span>
    </button>
    <button class="expo t-hover hud-corners flex items-center gap-2.5 border border-hairline bg-white/[0.03] px-3 py-2.5 text-left hover:border-chiral/60" onclick={() => open('terminal')}>
      <SquareTerminal class="h-4 w-4 shrink-0 text-chiral" strokeWidth={1.75} />
      <span class="min-w-0">
        <span class="block text-[13px] font-semibold text-white">Box terminal</span>
        <span class="micro block text-text-faint">A LOGIN · SSH</span>
      </span>
    </button>
  </div>
{/if}
