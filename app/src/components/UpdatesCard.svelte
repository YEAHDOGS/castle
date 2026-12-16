<!-- UpdatesCard: Home's place for updates to the app on this device. It always says which
     build this is and whether a newer one is out, even after the notice at the top was
     closed with Not now, and installs it from here with how far it is. Only in the installed
     Android and Windows apps: elsewhere Castle is updated another way. -->
<script>
  import { RefreshCw, Download, LoaderCircle } from '@lucide/svelte';
  import { update, updateKind, progressWords, progressPercent } from '../lib/update.svelte.js';

  const kind = updateKind();
  const shown = kind !== '';
  const here = kind === 'windows' || kind === 'desktop' ? 'this PC' : kind === 'web' ? 'this site' : 'this phone';
  const going = $derived(update.progress);
  const says = $derived(progressWords(going));
  /** Waiting on Android's switch for installing apps: no spinner, a button instead. */
  const asking = $derived(going?.state === 'blocked' || going?.state === 'permission');
  const checked = $derived(
    update.checkedAt ? new Date(update.checkedAt).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }).toUpperCase() : '',
  );
</script>

{#if shown}
  <section class="glass mb-3 flex flex-wrap items-center gap-x-6 gap-y-2 px-5 py-3" aria-label="Updates">
    <div class="min-w-0 flex-1">
      <p class="micro flex items-center gap-2 text-text-faint"><RefreshCw class="h-3.5 w-3.5" />UPDATES</p>
      {#if going?.state === 'failed'}
        <p class="mt-1 text-[13px] text-chiral">The update did not install</p>
        <p class="truncate text-[11px] text-text-dim">{going.why}</p>
      {:else if going}
        <p class="micro mt-1 flex items-center gap-2 text-white">
          {#if !asking}<LoaderCircle class="h-3.5 w-3.5 shrink-0 animate-spin text-chiral" />{/if}{says}
        </p>
        {#if asking}
          <p class="text-[11px] text-text-dim">Android asks once. The download is kept.</p>
        {:else}
          <div class="mt-2 h-0.5 w-full bg-white/[0.1]"><div class="h-full bg-chiral" style:width="{progressPercent(going)}%"></div></div>
        {/if}
      {:else if update.latest?.kind === 'reload'}
        <p class="mt-1 text-[13px] text-white">A newer web build is ready <span class="text-text-dim">· reload to switch</span></p>
      {:else if update.latest?.kind === 'box'}
        <p class="mt-1 text-[13px] text-white">Build {update.latest.published} is out <span class="text-text-dim">· {here} has {update.built || 'older'}</span></p>
      {:else if update.latest}
        <p class="mt-1 text-[13px] text-white">Build {update.latest.published} is out <span class="text-text-dim">· {here} has {update.built || 'older'}</span></p>
      {:else}
        <p class="mt-1 text-[13px] text-white">Up to date {#if update.built}<span class="text-text-dim">· build {update.built}</span>{/if}</p>
        {#if update.problem}
          <p class="micro mt-0.5 text-text-faint">{update.problem.toUpperCase()}</p>
        {:else if checked}
          <p class="micro mt-0.5 text-text-faint">CHECKED {checked}</p>
        {/if}
      {/if}
    </div>
    {#if going?.state === 'failed'}
      <button class="micro expo t-hover h-10 shrink-0 border border-hairline px-3 font-bold text-white" onclick={() => update.installOutside()}>USE THE BROWSER</button>
      <button class="micro expo t-hover h-10 shrink-0 bg-chiral px-3 font-bold text-black" onclick={() => update.install()}>TRY AGAIN</button>
    {:else if asking}
      <button class="micro expo t-hover h-10 shrink-0 bg-chiral px-3 font-bold text-black" onclick={() => update.install()}>{going.state === 'blocked' ? 'ALLOW' : 'CONTINUE'}</button>
    {:else if !going && update.latest?.kind === 'reload'}
      <button class="expo t-hover flex h-10 shrink-0 items-center gap-2 bg-chiral px-3 font-semibold text-black" onclick={() => update.reload()}>
        <RefreshCw class="h-4 w-4" strokeWidth={2.25} /><span class="micro font-bold">RELOAD</span>
      </button>
    {:else if !going && update.latest?.kind === 'box'}
      <button class="micro expo t-hover h-10 shrink-0 border border-hairline px-3 font-bold text-white" onclick={() => update.reload()}>RELOAD</button>
      <button class="expo t-hover flex h-10 shrink-0 items-center gap-2 bg-chiral px-3 font-semibold text-black" onclick={() => update.install()}>
        <Download class="h-4 w-4" strokeWidth={2.25} /><span class="micro font-bold">VIEW UPDATE</span>
      </button>
    {:else if !going && update.latest}
      <button class="expo t-hover flex h-10 shrink-0 items-center gap-2 bg-chiral px-3 font-semibold text-black" onclick={() => update.install()}>
        <Download class="h-4 w-4" strokeWidth={2.25} /><span class="micro font-bold">{kind === 'desktop' ? 'DOWNLOAD' : 'INSTALL'}</span>
      </button>
    {:else if !going}
      <button class="micro expo t-hover h-10 shrink-0 border border-hairline px-3 font-bold text-white disabled:opacity-50" disabled={update.checking} onclick={() => update.check()}>
        {update.checking ? 'CHECKING' : 'CHECK NOW'}
      </button>
    {/if}
  </section>
{/if}
