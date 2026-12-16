<!-- ContextMenu: right-click actions. Pops at the cursor, expo-out. -->
<script>
  import { FolderOpen, PenLine, Star, StarOff, Download, FileArchive, Trash2, RotateCcw, XOctagon, Link2, FolderInput, Copy, CheckCheck, Clapperboard, ShieldCheck, ShieldOff, EyeOff } from '@lucide/svelte';
  import { canHide } from '../lib/storage-root.js';
  import { scale, fade } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { shell } from '../lib/shell.svelte.js';
  import { isHostId } from '../lib/computer.js';
  import { isBucketId } from '../lib/bucket.js';
  import { pop, reducedMotion } from '../lib/motion.js';

  const menu = $derived(store.menu);
  const node = $derived(menu ? store.items.find((i) => i.id === menu.id) : null);

  let el = $state(null);
  let pos = $state({ x: 0, y: 0 });

  $effect(() => {
    if (menu && el) {
      const r = el.getBoundingClientRect();
      pos = {
        x: Math.min(menu.x, window.innerWidth - r.width - 8),
        y: Math.min(menu.y, window.innerHeight - r.height - 8),
      };
    }
  });

  /** A link that opens this file for anyone who has it and can reach the box. */
  async function shareLink(id) {
    try {
      const url = await store.adapter.shareLink(id);
      await copyLink(url);
    } catch (err) {
      store.toast(err?.message || 'That file could not be shared');
    }
  }

  async function copyLink(url) {
    try {
      await navigator.clipboard.writeText(url);
      store.toast('Link copied');
    } catch {
      store.toast(url); // no clipboard here (plain http on the home network): show it instead
    }
  }

  const rows = $derived.by(() => {
    if (!node) return [];
    if (store.isTrash) {
      return [
        { label: 'Restore', icon: RotateCcw, fn: () => store.restoreSelection() },
        { label: 'Delete forever', icon: XOctagon, danger: true, fn: () => store.deleteForeverSelection() },
      ];
    }
    // A file in a bucket: no stars and no trash, and a public link when the bucket has an address.
    if (isBucketId(node.id)) {
      const rows = [
        { label: node.kind === 'folder' ? 'Open' : 'Preview', icon: FolderOpen, fn: () => store.openNode(node) },
        { label: 'Rename', hint: 'F2', icon: PenLine, fn: () => store.startRename(node.id) },
      ];
      if (node.kind === 'file') rows.push({ label: 'Download', icon: Download, fn: () => store.download(node.id) });
      if (node.url) rows.push({ label: 'Copy public link', icon: Link2, fn: () => copyLink(node.url) });
      rows.push({ label: 'Delete forever', hint: 'DEL', icon: XOctagon, danger: true, fn: () => store.deleteForeverSelection() });
      return rows;
    }
    // What the folder's type allows: a sealed one offers no rename, move or delete.
    const canChange = !store.browsing || store.canChange;
    const canCopy = !store.coreFiles && typeof store.adapter.copy === 'function';
    const many = store.selected.size > 1 ? ` ${store.selected.size}` : '';
    const rows = [{ label: node.kind === 'folder' ? 'Open' : 'Preview', icon: FolderOpen, fn: () => store.openNode(node) }];
    if (canChange) rows.push({ label: 'Rename', hint: 'F2', icon: PenLine, fn: () => store.startRename(node.id) });
    if (!store.coreFiles) rows.push(node.starred ? { label: 'Unstar', icon: StarOff, fn: () => store.toggleStar(node.id) } : { label: 'Star', icon: Star, fn: () => store.toggleStar(node.id) });
    if (canCopy) rows.push({ label: `Copy${many} to…`, icon: Copy, fn: () => store.openPicker('copy') });
    if (canChange) rows.push({ label: `Move${many} to…`, icon: FolderInput, fn: () => store.openPicker('move') });
    const zips = typeof store.adapter.downloadLink === 'function';
    if (node.kind === 'file' || zips) rows.push({ label: node.kind === 'folder' ? 'Download as zip' : `Download${many}`, icon: Download, fn: () => (store.selected.size > 1 ? store.downloadSelection() : store.download(node.id)) });
    if (zips && (node.kind === 'file' || store.selected.size > 1)) rows.push({ label: `Download${many} as zip`, icon: FileArchive, fn: () => store.downloadSelection({ zip: true }) });
    if (!store.coreFiles && node.kind === 'file' && typeof store.adapter.convert === 'function' && /\.(mkv|avi|wmv|flv|mov|m4v|mpg|mpeg|ts|m2ts|webm|vob|divx|3gp|ogv|mp4)$/i.test(node.name)) {
      rows.push({ label: 'Convert to MP4 (720p)', icon: Clapperboard, fn: () => store.convert(node.id, '720') });
      rows.push({ label: 'Convert to MP4 (full size)', icon: Clapperboard, fn: () => store.convert(node.id, '') });
    }
    if (!store.coreFiles && node.kind === 'file' && typeof store.adapter.shareLink === 'function' && !isHostId(node.id)) {
      rows.push({ label: 'Copy a share link', icon: Link2, fn: () => shareLink(node.id) });
    }
    rows.push({ label: 'Pick several', icon: CheckCheck, fn: () => store.startSelecting(node.id) });
    // The Owner can make any folder on the computer a system folder, for everyone.
    if (node.kind === 'folder' && !node.group && isHostId(node.id) && shell.me?.id === 'owner') {
      rows.push(node.rule === 'system'
        ? { label: 'Unmark system folder', icon: ShieldOff, fn: () => store.markSystem(node, false) }
        : { label: 'Mark as system folder', icon: ShieldCheck, fn: () => store.markSystem(node, true) });
    }
    // One of the eight at My Drive's top: a person hides the ones they do not use.
    if (canHide(node) && store.files && typeof store.adapter.hideFolder === 'function') {
      rows.push({ label: 'Hide from My Drive', icon: EyeOff, fn: () => store.setFolderHidden(node.name, true) });
    }
    if (!canChange) return rows;
    // A file on the computer goes to the system's bin; one in My Drive to Castle's Trash.
    if (isHostId(node.id)) {
      rows.push({ label: `Move to ${store.binName.replace(/^the /, '')}`, hint: 'DEL', icon: Trash2, danger: true, fn: () => store.trashSelection() });
      rows.push({ label: 'Delete forever', icon: XOctagon, danger: true, fn: () => store.deleteForeverSelection() });
      return rows;
    }
    rows.push({ label: store.coreFiles ? 'Delete forever' : 'Move to Trash', hint: 'DEL', icon: Trash2, danger: true, fn: () => store.trashSelection() });
    return rows;
  });
</script>

{#if menu}
  <!-- modal for the keyboard and a controller: focus goes into the menu, and back to the file after -->
  <div class="fixed inset-0 z-50" role="dialog" aria-modal="true" aria-label="Actions">
    <div transition:fade={{ duration: reducedMotion() ? 0 : 120 }} class="absolute inset-0" onclick={() => store.closeMenu()} onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') store.closeMenu(); }} role="button" tabindex="-1" aria-label="Dismiss menu"></div>
    <div
      bind:this={el}
      transition:scale={pop()}
      role="menu"
      class="glass absolute z-50 w-56 py-1.5"
      style="left: {pos.x}px; top: {pos.y}px; transform-origin: top left;"
    >
      {#if node}
        <p class="micro truncate px-4 pb-1.5 pt-1 text-text-faint">{node.name.toUpperCase()}</p>
      {/if}
      {#each rows as row (row.label)}
        {@const Icon = row.icon}
        <button
          role="menuitem"
          class="expo t-hover flex w-full items-center gap-3 px-4 py-2.5 text-left transition-colors hover:bg-white/[0.05] {row.danger ? 'text-red-400' : 'text-white'}"
          onclick={() => { row.fn(); store.closeMenu(); }}
        >
          <Icon class="h-4 w-4 {row.danger ? '' : 'text-text-dim'}" strokeWidth={1.75} />
          <span class="flex-1 text-[13px]">{row.label}</span>
          {#if row.hint}<span class="micro text-text-faint">{row.hint}</span>{/if}
        </button>
      {/each}
    </div>
  </div>
{/if}
