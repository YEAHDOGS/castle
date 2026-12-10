<!-- SelectionBar: what to do with the files that are picked. On a phone, a long press on a
     file starts picking and every tap after that adds or removes one; this bar sits along
     the bottom while that is on. Each button is offered only where the folder's type allows
     it: a sealed folder lets you copy out of it, star and download, and nothing else.

     Running copies show in a line above it, each with how far it is and a way to stop it. -->
<script>
  import { X, FolderInput, Copy, PenLine, Star, Download, FileArchive, Trash2, CheckCheck, LoaderCircle } from '@lucide/svelte';
  import { fly } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { isBucketId } from '../lib/bucket.js';
  import { fmtSize } from '../lib/format.js';
  import { reducedMotion } from '../lib/motion.js';

  const count = $derived(store.selected.size);
  const picked = $derived(store.items.filter((i) => store.selected.has(i.id)));
  const inBucket = $derived(picked.some((i) => isBucketId(i.id)));
  const canCopy = $derived(typeof store.adapter.copy === 'function' && !inBucket);
  // A box gives download links: folders and zips. A bucket's files come one at a time.
  const canZip = $derived(typeof store.adapter.downloadLink === 'function' && !inBucket);
  // In a view that is not one folder (Recent, a search) the box decides, item by item.
  const canChange = $derived(!store.browsing || store.canChange);
  const allStarred = $derived(picked.length > 0 && picked.every((i) => i.starred));
  const running = $derived(store.jobs.filter((j) => j.state === 'running'));

  const actions = $derived([
    { id: 'move', label: 'MOVE', icon: FolderInput, on: canChange && count > 0, fn: () => store.openPicker('move') },
    { id: 'copy', label: 'COPY', icon: Copy, on: canCopy && count > 0, fn: () => store.openPicker('copy') },
    { id: 'rename', label: 'RENAME', icon: PenLine, on: canChange && count === 1, fn: () => store.startRename(picked[0]?.id) },
    { id: 'star', label: allStarred ? 'UNSTAR' : 'STAR', icon: Star, on: !inBucket && count > 0, fn: () => store.starSelection() },
    { id: 'download', label: 'DOWNLOAD', icon: Download, on: picked.some((i) => i.kind === 'file') || (canZip && count > 0), fn: () => store.downloadSelection() },
    { id: 'zip', label: 'ZIP', icon: FileArchive, on: canZip && count > 0, fn: () => store.downloadSelection({ zip: true }) },
    { id: 'bin', label: 'BIN', icon: Trash2, on: canChange && count > 0, danger: true, fn: () => store.trashSelection() },
  ]);
</script>

{#if running.length || store.selecting}
  <div class="fixed inset-x-0 bottom-[calc(var(--strip)+var(--music,0px))] z-[54] border-t border-hairline bg-panel-solid" transition:fly={{ y: 80, duration: reducedMotion() ? 0 : 220 }}>
    {#each running as job (job.id)}
      <div class="flex items-center gap-3 border-b border-hairline-faint px-4 py-2" role="status">
        <LoaderCircle class="h-4 w-4 shrink-0 animate-spin text-chiral" strokeWidth={2} />
        <div class="min-w-0 flex-1">
          {#if job.what === 'convert'}
            <p class="micro truncate text-text-dim">CONVERTING {job.name.toUpperCase()} → {job.to.toUpperCase()}</p>
            <div class="mt-1.5 h-0.5 w-full bg-white/[0.08]"><div class="h-full bg-chiral" style:width="{job.bytesTotal ? Math.min(100, (job.bytes / job.bytesTotal) * 100) : 0}%"></div></div>
            <p class="micro mt-1 text-text-faint">{job.bytesTotal ? `${Math.floor(Math.min(100, (job.bytes / job.bytesTotal) * 100))}%` : 'WORKING'} · ONE AT A TIME, THE ORIGINAL STAYS AS IT IS</p>
          {:else}
            <p class="micro truncate text-text-dim">COPYING {job.name.toUpperCase()} TO {job.to.toUpperCase()}</p>
            <div class="mt-1.5 h-0.5 w-full bg-white/[0.08]"><div class="h-full bg-chiral" style:width="{job.bytesTotal ? Math.min(100, (job.bytes / job.bytesTotal) * 100) : 0}%"></div></div>
            <p class="micro mt-1 text-text-faint">{fmtSize(job.bytes)} OF {fmtSize(job.bytesTotal)} · {job.files} OF {job.filesTotal} {job.filesTotal === 1 ? 'FILE' : 'FILES'}</p>
          {/if}
        </div>
        <button class="micro expo t-hover shrink-0 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => store.stopJob(job.id)}>STOP</button>
      </div>
    {/each}
    {#if store.selecting}
      <div class="mx-auto max-w-3xl px-2 pb-1.5 pt-2">
        <div class="flex items-center gap-2 px-1">
          <button class="expo t-hover p-2 text-text-dim hover:text-white" onclick={() => store.clearSelection()} aria-label="Stop picking"><X class="h-4 w-4" /></button>
          <p class="micro flex-1 text-white">{count} PICKED</p>
          <button class="micro expo t-hover flex items-center gap-1.5 px-2 py-2 text-text-dim hover:text-white" onclick={() => { store.selectAll(); store.selecting = true; }}><CheckCheck class="h-4 w-4" />ALL</button>
        </div>
        <div class="grid grid-cols-7 gap-1" role="toolbar" aria-label="What to do with what is picked">
          {#each actions as action (action.id)}
            {@const Icon = action.icon}
            <button
              class="expo t-hover flex flex-col items-center gap-1.5 px-1 py-2.5 transition-colors disabled:opacity-25 {action.danger ? 'text-red-400' : 'text-white'} enabled:hover:bg-white/[0.06]"
              onclick={action.fn}
              disabled={!action.on}
              aria-label={action.label}
            >
              <Icon class="h-5 w-5" strokeWidth={1.75} fill={action.id === 'star' && allStarred ? 'currentColor' : 'none'} />
              <span class="micro text-[9px]">{action.label}</span>
            </button>
          {/each}
        </div>
        {#if store.browsing && !store.canChange}
          <p class="micro px-2 pb-1.5 pt-0.5 text-center text-text-faint">{store.rule.change && store.pickedKept ? `${store.pickedKept.name.toUpperCase()} STAYS WHERE IT IS: ${store.pickedKept.rule === 'system' ? 'SYSTEM FILES' : store.pickedKept.rule === 'add' ? 'ADD ONLY' : 'SEALED'}` : store.rule.rule === 'add' ? 'THIS FOLDER ONLY TAKES NEW FILES' : store.rule.rule === 'system' ? 'SYSTEM FILES: VIEW ONLY' : 'THIS FOLDER IS SEALED: VIEW, COPY OUT, STAR AND DOWNLOAD ONLY'}</p>
        {/if}
      </div>
    {/if}
  </div>
{/if}
