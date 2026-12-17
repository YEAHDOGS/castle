<!-- SelectionBar: what to do with the files that are picked. On a phone, a long press on a
     file starts picking and every tap after that adds or removes one; this bar sits along
     the bottom while that is on. Each button is offered only where the folder's type allows
     it: a sealed folder lets you copy out of it, star and download, and nothing else. The
     buttons are one row that scrolls sideways (about four show on a phone), the ones that
     can be used first.

     Running copies show in a line above it, each with how far it is and a way to stop it. -->
<script>
  import { X, FolderInput, Copy, PenLine, Star, Download, FileArchive, Trash2, CheckCheck, LoaderCircle, RefreshCw } from '@lucide/svelte';
  import { fly } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { isBucketId } from '../lib/bucket.js';
  import { fmtSize } from '../lib/format.js';
  import { reducedMotion } from '../lib/motion.js';
  import { canConvert, openConvert } from '../lib/convert/open.svelte.js';

  const count = $derived(store.selected.size);
  const picked = $derived(store.items.filter((i) => store.selected.has(i.id)));
  const inBucket = $derived(picked.some((i) => isBucketId(i.id)));
  const canCopy = $derived(typeof store.adapter.copy === 'function' && !inBucket && !store.coreFiles);
  // A box gives download links: folders and zips. A bucket's files come one at a time.
  const canZip = $derived(typeof store.adapter.downloadLink === 'function' && !inBucket);
  // In a view that is not one folder (Recent, a search) the box decides, item by item.
  const canChange = $derived(!store.browsing || store.canChange);
  const canMake = $derived(typeof store.adapter.convertLook === 'function' && !inBucket && !store.isTrash);
  const allStarred = $derived(picked.length > 0 && picked.every((i) => i.starred));
  const running = $derived(store.jobs.filter((j) => j.state === 'running'));

  const actions = $derived([
    { id: 'move', label: 'MOVE', icon: FolderInput, allowed: canChange, on: canChange && count > 0, fn: () => store.openPicker('move') },
    { id: 'copy', label: 'COPY', icon: Copy, allowed: canCopy, on: canCopy && count > 0, fn: () => store.openPicker('copy') },
    { id: 'rename', label: 'RENAME', icon: PenLine, allowed: canChange, on: canChange && count === 1, fn: () => store.startRename(picked[0]?.id) },
    { id: 'convert', label: 'CONVERT', icon: RefreshCw, allowed: canMake, on: canMake && count === 1 && canConvert(picked[0]), fn: () => openConvert(picked[0]) },
    { id: 'star', label: allStarred ? 'UNSTAR' : 'STAR', icon: Star, allowed: !inBucket, on: !inBucket && count > 0, fn: () => store.starSelection() },
    { id: 'download', label: 'DOWNLOAD', icon: Download, allowed: true, on: picked.some((i) => i.kind === 'file') || (canZip && count > 0), fn: () => store.downloadSelection() },
    { id: 'zip', label: 'ZIP', icon: FileArchive, allowed: canZip, on: canZip && count > 0, fn: () => store.downloadSelection({ zip: true }) },
    { id: 'bin', label: store.coreFiles ? 'DELETE' : 'BIN', icon: Trash2, allowed: canChange, on: canChange && count > 0, danger: true, fn: () => store.trashSelection() },
  ]);
  // What this folder allows comes first; what it does not waits at the end. (By the folder,
  // not by how many are picked: picking a second file does not move RENAME away.)
  const shown = $derived(store.coreFiles
    ? actions.filter((a) => a.allowed && a.id !== 'star')
    : [...actions.filter((a) => a.allowed), ...actions.filter((a) => !a.allowed)]);

  // A row that scrolls sideways, about four at a time on a phone: its edges fade where there
  // is more, and a mouse wheel turns it.
  let row = $state();
  let atStart = $state(true);
  let atEnd = $state(true);
  function edges() {
    if (!row) return;
    atStart = row.scrollLeft < 4;
    atEnd = row.scrollLeft + row.clientWidth >= row.scrollWidth - 4;
  }
  const fade = $derived(
    atStart && atEnd ? 'none' : `linear-gradient(to right, ${atStart ? '#000' : 'transparent'}, #000 2rem, #000 calc(100% - 2rem), ${atEnd ? '#000' : 'transparent'})`,
  );
  $effect(() => {
    if (!row) return;
    void shown.length;
    edges();
    const observer = new ResizeObserver(edges);
    observer.observe(row);
    const wheel = (e) => {
      if (row.scrollWidth <= row.clientWidth || Math.abs(e.deltaY) <= Math.abs(e.deltaX)) return;
      e.preventDefault();
      row.scrollBy({ left: e.deltaY, behavior: 'auto' });
    };
    const bar = row; // gone from `row` by the time this is undone
    bar.addEventListener('wheel', wheel, { passive: false });
    return () => {
      observer.disconnect();
      bar.removeEventListener('wheel', wheel);
    };
  });
</script>

{#if running.length || store.selecting}
  <div class="fixed inset-x-0 bottom-[calc(var(--strip)+var(--music,0px))] z-[54] border-t border-hairline bg-panel-solid" transition:fly={{ y: 80, duration: reducedMotion() ? 0 : 220 }}>
    {#each running as job (job.id)}
      <div class="flex items-center gap-3 border-b border-hairline-faint px-4 py-2 max-md:pr-16" role="status">
        <LoaderCircle class="h-4 w-4 shrink-0 animate-spin text-chiral" strokeWidth={2} />
        <div class="min-w-0 flex-1">
          {#if job.what === 'convert'}
            <p class="micro truncate text-text-dim">CONVERTING {job.name.toUpperCase()} → {job.to.toUpperCase()}</p>
            <div class="mt-1.5 h-0.5 w-full bg-white/[0.08]"><div class="h-full bg-chiral" style:width="{job.bytesTotal ? Math.min(100, (job.bytes / job.bytesTotal) * 100) : 0}%"></div></div>
            <p class="micro mt-1 text-text-faint">{job.bytesTotal ? `${Math.floor(Math.min(100, (job.bytes / job.bytesTotal) * 100))}%` : 'WORKING'} · {job.replaces ? 'THE ORIGINAL GOES TO THE BIN AFTER' : 'THE ORIGINAL STAYS AS IT IS'}</p>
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
        <div
          bind:this={row}
          onscroll={edges}
          class="flex snap-x snap-mandatory gap-1 overflow-x-auto [scrollbar-width:none]"
          style="mask-image: {fade}; -webkit-mask-image: {fade}"
          role="toolbar"
          aria-label="What to do with what is picked"
        >
          {#each shown as action (action.id)}
            {@const Icon = action.icon}
            <button
              class="expo t-hover flex w-[calc((100%-1rem)/4.5)] shrink-0 snap-start flex-col items-center gap-1.5 px-1 py-2.5 transition-colors disabled:opacity-25 sm:w-auto sm:min-w-[5.5rem] sm:flex-1 {action.danger ? 'text-red-400' : 'text-white'} enabled:hover:bg-white/[0.06]"
              onclick={action.fn}
              disabled={!action.on}
              aria-label={action.label}
            >
              <Icon class="h-5 w-5" strokeWidth={1.75} fill={action.id === 'star' && allStarred ? 'currentColor' : 'none'} />
              <span class="micro text-[9px]">{action.label}</span>
            </button>
          {/each}
        </div>
        {#if store.coreFiles && !store.canChange}
          <p class="micro px-2 pb-1.5 text-center text-text-faint">READ ONLY</p>
        {:else if store.browsing && !store.canChange}
          <p class="micro px-2 pb-1.5 pt-0.5 text-center text-text-faint">{store.rule.change && store.pickedKept ? `${store.pickedKept.name.toUpperCase()} STAYS WHERE IT IS: ${store.pickedKept.rule === 'system' ? 'SYSTEM FILES' : store.pickedKept.rule === 'add' ? 'ADD ONLY' : 'SEALED'}` : store.rule.rule === 'add' ? 'THIS FOLDER ONLY TAKES NEW FILES' : store.rule.rule === 'system' ? 'SYSTEM FILES: VIEW ONLY' : 'THIS FOLDER IS SEALED: VIEW, COPY OUT, STAR AND DOWNLOAD ONLY'}</p>
        {/if}
      </div>
    {/if}
  </div>
{/if}
