<!-- NewMenu: the menu of the NEW button, placed against the button itself: under it when
     the bar is at the top, above it when the bar is at the bottom (a phone). Uploads use the
     top bar's file inputs, which outlive the menu. A click anywhere else lands on the backdrop and closes it. (It used
     to listen on the window too, which heard the very click that opened it and closed it
     again at once.) -->
<script>
  import { FolderPlus, FileUp, FolderUp, ShieldCheck } from '@lucide/svelte';
  import { scale, fade } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { pop, reducedMotion } from '../lib/motion.js';
  import { SHOWCASE, refused } from '../lib/showcase.js';
  import { portal } from '../lib/portal.js';

  let { onclose, anchor = null, pickFiles, pickFolder, pickBackup = null } = $props();

  const GAP = 6;
  const MENU_HEIGHT = 190; // up to four rows and their padding, near enough to choose a side
  // Where the menu goes: its right edge on the button's, under it or above it.
  let place = $state(spot());
  function spot() {
    const r = anchor?.getBoundingClientRect?.();
    if (!r || typeof window === 'undefined') return { style: 'right: 12px; top: 56px', origin: 'top right' };
    const right = Math.max(8, window.innerWidth - r.right);
    const below = window.innerHeight - r.bottom >= MENU_HEIGHT + GAP || r.top < MENU_HEIGHT + GAP;
    return below
      ? { style: `right: ${right}px; top: ${r.bottom + GAP}px`, origin: 'top right' }
      : { style: `right: ${right}px; bottom: ${window.innerHeight - r.top + GAP}px`, origin: 'bottom right' };
  }

  function pick(kind) {
    onclose();
    if (SHOWCASE) return refused(); // no file picker in the read-only demo
    if (kind === 'folder') store.newFolder();
    else if (kind === 'file') pickFiles?.();
    else if (kind === 'backup') pickBackup?.();
    else pickFolder?.();
  }

  const ROWS = $derived([
    { kind: 'folder', label: 'New folder', hint: 'CTRL+SHIFT+N', icon: FolderPlus },
    { kind: 'file', label: 'Upload files', hint: '', icon: FileUp },
    { kind: 'dir', label: 'Upload folder', hint: '', icon: FolderUp },
    // On a box: a folder backed up or copied, checked on the box file by file (BackupDialog).
    ...(pickBackup ? [{ kind: 'backup', label: 'Back up a folder', hint: '', icon: ShieldCheck }] : []),
  ]);
</script>

<svelte:window onresize={() => (place = spot())} />

<div class="fixed inset-0 z-40" data-newmenu use:portal>
  <div
    transition:fade={{ duration: reducedMotion() ? 0 : 150 }}
    class="absolute inset-0"
    onclick={onclose}
    onkeydown={(e) => { if (e.key === 'Enter' || e.key === ' ') onclose(); }}
    role="button"
    tabindex="-1"
    aria-label="Dismiss menu"
  ></div>
  <div
    transition:scale={pop()}
    role="menu"
    class="glass fixed z-50 w-60 py-1.5"
    style="{place.style}; transform-origin: {place.origin}"
  >
    {#each ROWS as row (row.kind)}
      {@const Icon = row.icon}
      <button
        role="menuitem"
        class="expo t-hover flex w-full items-center gap-3 px-4 py-2.5 text-left transition-colors hover:bg-white/[0.05]"
        onclick={() => pick(row.kind)}
      >
        <Icon class="h-4 w-4 text-chiral" strokeWidth={1.75} />
        <span class="flex-1 text-[13px] text-white">{row.label}</span>
        {#if row.hint}
          <span class="micro text-text-faint">{row.hint}</span>
        {/if}
      </button>
    {/each}
  </div>
</div>

