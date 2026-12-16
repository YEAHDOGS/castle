<!-- TransfersPanel: uploads and downloads at a glance, from the top bar's arrows button.
     A drawer on the right on a wide screen; the whole screen on a phone. What this device is
     sending or saving now, then what the box says is moving and its kept history
     (TransferHistory). The Transfers section has the same and the box's copies and disks. -->
<script>
  import { X, Upload, Download, LoaderCircle, ArrowUpRight } from '@lucide/svelte';
  import { fly, fade } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { shell } from '../lib/shell.svelte.js';
  import { backStep } from '../lib/back.js';
  import { reducedMotion } from '../lib/motion.js';
  import { fmtSize } from '../lib/format.js';
  import { portal } from '../lib/portal.js';
  import TransferHistory from './TransferHistory.svelte';
  import BackupJobs from './BackupJobs.svelte';

  const close = () => (store.transfersOpen = false);
  // This device's, still going: the ones the page is sending or saving.
  const going = $derived(store.transfers.filter((t) => t.state === 'waiting' || t.state === 'running'));
  // Grouped by what was sent together (a dropped folder is one line).
  const batches = $derived.by(() => {
    const out = new Map();
    for (const t of going) {
      const key = t.batch || t.id;
      if (!out.has(key)) out.set(key, { key, name: t.batch ? t.batchName : t.name, to: t.to, kind: t.kind, n: 0, size: 0, running: false });
      const b = out.get(key);
      b.n++;
      b.size += t.size || 0;
      b.running ||= t.state === 'running';
    }
    return [...out.values()];
  });
  const source = $derived(store.boxUrl ? store.adapter : null);

  $effect(() => {
    if (!store.transfersOpen) return;
    return backStep(() => {
      if (!store.transfersOpen) return false;
      close();
      return true;
    });
  });

  function openSection() {
    close();
    shell.setSection('transfers');
  }
</script>

<svelte:window onkeydown={(e) => { if (store.transfersOpen && e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); close(); } }} />

{#if store.transfersOpen}
  <div class="fixed inset-0 z-50" use:portal>
    <div class="absolute inset-0 bg-black/50" transition:fade={{ duration: reducedMotion() ? 0 : 150 }} onclick={close} role="presentation"></div>
    <aside
      class="glass absolute inset-0 flex flex-col bg-void/95 md:inset-y-0 md:left-auto md:right-0 md:w-[30rem] md:border-l md:border-hairline"
      transition:fly={{ x: reducedMotion() ? 0 : 40, duration: reducedMotion() ? 0 : 200 }}
      aria-label="Uploads and downloads"
    >
      <header class="flex h-14 shrink-0 items-center gap-2 border-b border-hairline px-4">
        <p class="micro flex-1 text-white">UPLOADS AND DOWNLOADS</p>
        <button class="micro expo t-hover flex items-center gap-1 px-2 py-1.5 text-text-dim hover:text-white" onclick={openSection}>
          ALL TRANSFERS<ArrowUpRight class="h-3.5 w-3.5" />
        </button>
        <button class="p-1.5 text-text-dim hover:text-white" onclick={close} aria-label="Close"><X class="h-5 w-5" /></button>
      </header>
      <div class="min-h-0 flex-1 overflow-y-auto px-4 py-4 pb-[calc(1rem+env(safe-area-inset-bottom))]">
        <section class="mb-6">
          <p class="micro text-text-faint">THIS DEVICE</p>
          {#if !batches.length}
            <p class="mt-2 text-[13px] text-text-dim">Nothing is being sent or saved from here. Drop files or folders anywhere in Castle to upload them into the open folder.</p>
          {:else}
            <ul class="glass mt-2 divide-y divide-hairline-faint">
              {#each batches as b (b.key)}
                {@const Kind = b.kind === 'upload' ? Upload : Download}
                <li class="flex items-start gap-3 px-3 py-2.5">
                  <Kind class="mt-0.5 h-4 w-4 shrink-0 text-chiral" />
                  <div class="min-w-0 flex-1">
                    <p class="truncate text-[14px] font-medium text-white">{b.name}{#if b.n > 1}<span class="text-text-faint"> · {b.n} files left</span>{/if}</p>
                    <p class="break-words text-[12px] text-text-dim">{b.kind === 'upload' ? `Into ${b.to}` : 'To this device'}{b.size ? ` · ${fmtSize(b.size)}` : ''}</p>
                  </div>
                  <LoaderCircle class="h-4 w-4 shrink-0 text-chiral {b.running ? 'animate-spin' : ''}" />
                </li>
              {/each}
            </ul>
          {/if}
        </section>
        {#if store.adapter?.isBox}
          <section class="mb-6">
            <p class="micro mb-2 text-text-faint">YOUR BACKUPS</p>
            <BackupJobs compact />
          </section>
        {/if}
        <TransferHistory {source} compact />
      </div>
    </aside>
  </div>
{/if}
