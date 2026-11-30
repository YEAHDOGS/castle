<!-- UpdateNotice: a newer build of the app is out. One tap downloads it inside the app, with
     how far it is, and hands it to Android's installer, which may ask once. If that fails
     the notice says why and offers the phone's browser instead. Shown only in the
     installed Android app. -->
<script>
  import { onMount } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Download, X, LoaderCircle } from '@lucide/svelte';
  import { update } from '../lib/update.svelte.js';
  import { reducedMotion, DUR, expoOut } from '../lib/motion.js';

  onMount(() => update.watch());

  const MB = 1024 * 1024;
  const going = $derived(update.progress);
  const percent = $derived(going?.total > 0 ? Math.min(100, Math.round((going.got / going.total) * 100)) : 0);
  const says = $derived(
    !going
      ? ''
      : going.state === 'downloading'
        ? going.total > 0
          ? `DOWNLOADING ${percent}% · ${(going.got / MB).toFixed(0)} OF ${(going.total / MB).toFixed(0)} MB`
          : 'DOWNLOADING'
        : going.state === 'installing'
          ? 'INSTALLING. CASTLE WILL CLOSE: OPEN IT AGAIN'
          : going.state === 'confirm'
            ? 'ANDROID IS ASKING: TAP UPDATE'
            : '',
  );
</script>

{#if update.ready}
  <div
    transition:fly={reducedMotion() ? { duration: 0 } : { duration: DUR.UI, easing: expoOut, y: -12, opacity: 0 }}
    class="glass fixed inset-x-3 top-3 z-[70] flex items-center gap-2 border-chiral/50 p-2 md:left-auto md:w-96"
    role="status"
  >
    {#if going?.state === 'failed'}
      <div class="min-w-0 flex-1 px-1">
        <p class="micro truncate text-chiral">THE UPDATE DID NOT INSTALL</p>
        <p class="truncate text-[11px] text-text-dim">{going.why}</p>
      </div>
      <button class="micro expo t-hover h-10 shrink-0 border border-hairline px-3 font-bold text-white" onclick={() => update.installOutside()}>USE THE BROWSER</button>
    {:else if going}
      <div class="min-w-0 flex-1 px-1">
        <p class="micro flex items-center gap-2 truncate text-white"><LoaderCircle class="h-3.5 w-3.5 shrink-0 animate-spin text-chiral" />{says}</p>
        <div class="mt-2 h-0.5 w-full bg-white/[0.1]"><div class="h-full bg-chiral" style:width="{going.state === 'downloading' ? percent : 100}%"></div></div>
      </div>
    {:else}
      <button class="expo t-hover flex h-10 min-w-0 flex-1 items-center gap-2 bg-chiral px-3 font-semibold text-black" onclick={() => update.install()}>
        <Download class="h-4 w-4 shrink-0" strokeWidth={2.25} />
        <span class="micro truncate font-bold">A NEWER CASTLE IS OUT. INSTALL</span>
      </button>
    {/if}
    <button class="p-2.5 text-text-faint hover:text-white" onclick={() => update.dismiss()} aria-label="Not now">
      <X class="h-4 w-4" />
    </button>
  </div>
{/if}
