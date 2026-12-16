<!-- FileBrowser: grid/list, selection, inline rename. Files dropped from the computer are
     taken by DropZone, over the whole window.
     Keyed by view+folder+grid/list so opening a folder and going up slide opposite ways
     (the old view slides out as the new one comes in) and grid/list crossfade.

     With a mouse: a click picks, a double click opens, a right click is the menu.
     With a finger: a tap opens, and a long press starts picking; after that every tap adds
     or removes one, and the bar along the bottom (SelectionBar) says what can be done.

     A folder shows its type when it is not open to everything: a lock for sealed, a page
     with a plus for add only. -->
<script>
  import { Folder, File, FileText, Image as ImageIcon, Music, Film, Archive, Star, CloudOff, CornerLeftUp, Link2, Play, Lock, FilePlus2, Check, FolderCog, ShieldCheck, Users, DatabaseBackup, Gamepad2, Download, FolderKanban } from '@lucide/svelte';
  import { tileOf, placeOf, TILE_WORDS } from '../lib/storage-root.js';
  import { fly } from 'svelte/transition';
  import { flip } from 'svelte/animate';
  import { store } from '../lib/store.svelte.js';
  import { shell } from '../lib/shell.svelte.js';
  import { isHostId, hostPath } from '../lib/computer.js';
  import { handleDriveKey } from '../lib/keys.js';
  import { fmtSize, fmtDate } from '../lib/format.js';
  import { itemIn, viewSwap, viewSwapOut, expoOut, reducedMotion } from '../lib/motion.js';

  let root = $state(null);
  let renameInput = $state(null);

  // keyboard nav needs to know grid columns
  $effect(() => {
    store.columnsProvider = () => {
      if (!root || store.viewMode !== 'grid') return 1;
      return Math.max(2, Math.floor(root.clientWidth / 190));
    };
  });

  // the just-created folder lands editable in the same beat
  $effect(() => {
    if (store.renamingId && renameInput) {
      renameInput.focus();
      renameInput.select();
    }
  });

  // My Drive's top with a storage root (lib/storage-root.js): each of the eight folders has its
  // own picture, Backups and Shared their own colour.
  const TILE_ICONS = { Documents: FileText, Music, Videos: Film, Pictures: ImageIcon, Games: Gamepad2, Projects: FolderKanban, Downloads: Download };
  const TILE_TEXT = { shared: 'text-shared', backups: 'text-backups', folder: 'text-chiral' };
  const TILE_PLACE = { shared: 'text-shared/80', backups: 'text-backups/80', folder: 'text-text-faint' };
  const TILE_BORDER = { shared: 'border-shared/40', backups: 'border-backups/40' };

  /** The colour of a folder's icon: a tile's own, yellow for system files, orange for the rest. */
  function folderTone(node) {
    const tile = tileOf(node);
    if (tile) return TILE_TEXT[tile];
    return node.rule === 'system' && node.kind === 'folder' ? 'text-system' : node.kind === 'folder' ? 'text-chiral' : 'text-text-dim';
  }

  // My Drive's top: the folders of the eight this person hid, each a tap from coming back.
  const hiddenHere = $derived(store.view === 'drive' && store.path.length === 1 && !store.query && typeof store.adapter.hideFolder === 'function' ? store.files?.hidden || [] : []);

  // Inside the person's Backups (storage-root.js): the ways Castle already backs things up,
  // a tap away. Each opens its own section, and only the ones this person has.
  const BACKUP_WAYS = [
    { section: 'comms', label: 'PHONE TEXTS AND CALLS', title: 'Comms: import a backup of your phone, email or chats' },
    { section: 'contacts', label: 'CONTACTS', title: 'Contacts: bring in a phone, Google or iCloud backup, or a copy kept before a change', focus: { view: 'backup' } },
    { section: 'settings', label: 'THE BOX ITSELF', title: 'Settings > Updates and backup: sealed copies of the vault', focus: { group: 'updates' }, admin: true },
  ];
  const inBackups = $derived(store.view === 'drive' && !store.query && !!store.files?.backups && store.cwd?.id === store.files.backups);
  const backupWays = $derived(inBackups ? BACKUP_WAYS.filter((w) => (!w.admin || shell.isAdmin) && shell.sections.some((s) => s.id === w.section)) : []);

  function iconFor(node) {
    const tile = tileOf(node);
    if (tile === 'shared') return Users;
    if (tile === 'backups') return DatabaseBackup;
    if (tile && TILE_ICONS[node.name]) return TILE_ICONS[node.name];
    if (node.group) return FolderCog;
    if (node.kind === 'folder') return Folder;
    const m = node.mime || '';
    if (m.startsWith('image/')) return ImageIcon;
    if (m.startsWith('audio/')) return Music;
    if (m.startsWith('video/')) return Film;
    if (m.startsWith('text/') || m.includes('pdf') || m.includes('markdown')) return FileText;
    if (m.includes('zip') || m.includes('archive')) return Archive;
    return File;
  }

  const folderKey = $derived(`${store.view}:${store.cwd.id}:${store.query}`);
  const viewKey = $derived(`${folderKey}:${store.viewMode}`);

  // Which way the view moves: into a folder slides left, going up slides right, and
  // switching between grid and list in the same folder only crossfades (0).
  let shownFolder = folderKey;
  const swapDir = $derived.by(() => {
    const key = folderKey;
    void store.viewMode;
    const dir = key === shownFolder ? 0 : store.slideDir;
    shownFolder = key;
    return dir;
  });

  function commitRename(node, value) {
    store.commitRename(node.id, value);
  }

  // ---- a finger: tap to open, long press to start picking ----
  const LONG_PRESS_MS = 450;
  const MOVED_PX = 10;
  let byTouch = false; // what the last press was made with
  let press = null; // { timer, x, y, long } while a finger is down on a file

  function pressDown(e, node) {
    byTouch = e.pointerType === 'touch';
    endPress();
    if (!byTouch || store.renamingId) return;
    const held = { x: e.clientX, y: e.clientY, long: false, timer: 0 };
    held.timer = setTimeout(() => {
      held.long = true;
      if (store.selecting) store.select(node.id, true);
      else store.startSelecting(node.id);
      navigator.vibrate?.(12);
    }, LONG_PRESS_MS);
    press = held;
  }

  function pressMove(e) {
    if (press && !press.long && Math.hypot(e.clientX - press.x, e.clientY - press.y) > MOVED_PX) endPress();
  }

  function endPress() {
    if (!press) return;
    clearTimeout(press.timer);
    if (!press.long) press = null; // a long press is remembered until its click arrives
  }

  function tap(e, node) {
    e.stopPropagation();
    if (byTouch) {
      const wasLong = press?.long;
      press = null;
      if (wasLong) return; // the long press already picked it
      if (store.selecting) store.select(node.id, true);
      else store.openNode(node);
      return;
    }
    e.currentTarget.focus({ preventScroll: true });
    // With picking on (from the menu), a plain click adds or removes, as a tap does.
    store.select(node.id, store.selecting || e.ctrlKey || e.metaKey, e.shiftKey);
  }

  function menuFor(e, node) {
    e.preventDefault();
    e.stopPropagation();
    if (byTouch) return; // a long press is picking, not the menu
    store.openMenu(e.clientX, e.clientY, node.id);
  }

  function climb(e) {
    e.stopPropagation();
    store.climb();
  }
</script>

<!-- "../": one folder up. At the top of My Drive it leads out into the computer. -->
{#snippet climbTile()}
  <button
    type="button"
    data-climb
    onclick={climb}
    ondblclick={(e) => e.stopPropagation()}
    class="expo t-hover group relative cursor-pointer border border-dashed border-bridge/40 bg-bridge/[0.03] text-left transition-all hover:border-bridge/80 hover:bg-bridge/[0.07]"
    aria-label={`Up to ${store.climbName}`}
    title={`Up to ${store.climbName}`}
  >
    <div class="relative grid aspect-[16/10] place-items-center overflow-hidden border-b border-dashed border-bridge/25 bg-black/40">
      <div class="flex items-center gap-2 text-bridge">
        <CornerLeftUp class="expo t-hover h-9 w-9 transition-transform group-hover:-translate-y-1" strokeWidth={1.25} />
        <span class="font-mono text-[26px] font-bold tracking-wider">../</span>
      </div>
    </div>
    <div class="px-3 py-2.5">
      <p class="truncate font-mono text-[13px] font-medium text-white">../</p>
      <p class="micro mt-1 truncate text-bridge/80">UP TO {store.climbName.toUpperCase()}</p>
    </div>
  </button>
{/snippet}

{#snippet climbRow()}
  <button
    type="button"
    data-climb
    onclick={climb}
    ondblclick={(e) => e.stopPropagation()}
    class="expo t-hover flex w-full items-center gap-3 border-b border-dashed border-bridge/30 px-3 py-2.5 text-left transition-colors hover:bg-bridge/[0.06]"
    aria-label={`Up to ${store.climbName}`}
  >
    <CornerLeftUp class="h-[18px] w-[18px] shrink-0 text-bridge" strokeWidth={1.75} />
    <span class="font-mono text-[13px] text-white">../</span>
    <span class="micro truncate text-bridge/80">UP TO {store.climbName.toUpperCase()}</span>
  </button>
{/snippet}

<div
  bind:this={root}
  data-kb
  tabindex="-1"
  onkeydown={handleDriveKey}
  class="relative min-h-0 flex-1 select-none overflow-y-auto px-4 pt-4 outline-none md:px-6 [&_input]:select-text {store.selecting ? 'pb-40' : 'pb-[calc(1rem+var(--music,0px))]'}"
  onclick={() => { if (!store.renamingId && !store.selecting) store.clearSelection(); }}
  role="listbox"
  aria-label="Files"
  aria-multiselectable="true"
>
  <!-- The old view and the new one share one grid cell, so the old one can leave while
       the new one arrives without the page jumping. -->
  <div class="grid">
  {#key viewKey}
    <div class="min-w-0" style="grid-area: 1 / 1" in:fly={viewSwap(swapDir)} out:fly={viewSwapOut(swapDir)}>
      {#if backupWays.length}
        <div class="mb-4 flex flex-wrap items-center gap-2 border border-backups/30 px-3 py-2.5" role="presentation" onclick={(e) => e.stopPropagation()}>
          <DatabaseBackup class="h-4 w-4 shrink-0 text-backups" strokeWidth={1.75} />
          <span class="micro mr-1 text-backups">ALSO BACKED UP IN CASTLE</span>
          {#each backupWays as way (way.section)}
            <button
              type="button"
              class="expo t-hover micro border border-hairline px-2 py-1 text-text-dim transition-colors hover:border-backups/60 hover:text-white"
              title={way.title}
              onclick={() => shell.openWith(way.section, way.focus || {})}
            >{way.label}</button>
          {/each}
        </div>
      {/if}
      {#if store.items.length === 0}
        {#if store.canClimb}
          <div class="mb-3 grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 2xl:grid-cols-6">
            {@render climbTile()}
          </div>
        {/if}
        <div class="wiregrid flex h-[50dvh] flex-col items-center justify-center gap-3">
          <CloudOff class="h-8 w-8 text-text-faint" strokeWidth={1.25} />
          <p class="micro text-text-faint">EMPTY SECTOR</p>
          <p class="micro text-text-faint opacity-60">DROP FILES OR PRESS CTRL+SHIFT+N</p>
        </div>
      {:else if store.viewMode === 'grid'}
        <div class="grid grid-cols-2 gap-3 sm:grid-cols-3 lg:grid-cols-4 xl:grid-cols-5 2xl:grid-cols-6">
          {#if store.canClimb}
            {@render climbTile()}
          {/if}
          {#each store.items as node, i (node.id)}
            {@const Icon = iconFor(node)}
            {@const selected = store.selected.has(node.id)}
            {@const focused = store.focusId === node.id}
            {@const renaming = store.renamingId === node.id}
            <div
              data-node={node.id}
              role="option"
              aria-selected={selected}
              aria-label={node.name}
              tabindex={focused || (!store.focusId && i === 0) ? 0 : -1}
              data-autofocus={focused || (!store.focusId && i === 0) ? '' : undefined}
              onfocus={() => { if (store.focusId !== node.id) store.focusId = node.id; }}
              onkeydown={(e) => { if (handleDriveKey(e)) e.stopPropagation(); }}
              in:fly={itemIn(i)}
              animate:flip={reducedMotion() ? { duration: 0 } : { duration: 320, easing: expoOut }}
              onpointerdown={(e) => pressDown(e, node)}
              onpointermove={pressMove}
              onpointerup={endPress}
              onpointercancel={() => { endPress(); press = null; }}
              onclick={(e) => tap(e, node)}
              ondblclick={() => { if (!byTouch && !store.selecting) store.openNode(node); }}
              oncontextmenu={(e) => menuFor(e, node)}
              class="expo t-hover group relative cursor-pointer border bg-white/[0.02] transition-all
                {selected ? 'border-chiral/70 bg-chiral-dim/40' : `${TILE_BORDER[tileOf(node)] || 'border-hairline'} hover:border-white/20 hover:bg-white/[0.04]`}
                {focused ? 'hud-focus' : ''} {node.hidden ? 'opacity-55' : ''}"
              style={selected ? 'box-shadow: 0 0 18px color-mix(in srgb, var(--color-chiral) 18%, transparent)' : ''}
            >
              <!-- thumb -->
              <div class="relative aspect-[16/10] overflow-hidden border-b border-hairline-faint bg-black/40">
                {#if node.thumb}
                  <img src={node.thumb} alt="" draggable="false" class="expo t-ui h-full w-full object-cover transition-transform group-hover:scale-[1.03]" loading="lazy" />
                  {#if (node.mime || '').startsWith('video/')}
                    <!-- the picture is a frame of the video: say it plays -->
                    <span class="pointer-events-none absolute bottom-1.5 left-1.5 grid h-6 w-6 place-items-center bg-black/70 text-white"><Play class="ml-px h-3 w-3" fill="currentColor" /></span>
                  {/if}
                {:else}
                  <div class="grid h-full w-full place-items-center">
                    <Icon
                      class="expo t-hover h-10 w-10 transition-transform group-hover:scale-110 {folderTone(node)}"
                      strokeWidth={1.25}
                    />
                  </div>
                {/if}
                {#if store.selecting}
                  <!-- picking: every file shows whether it is in -->
                  <span class="absolute right-2 top-2 grid h-5 w-5 place-items-center border {selected ? 'border-chiral bg-chiral text-black' : 'border-white/50 bg-black/50'}">{#if selected}<Check class="h-3.5 w-3.5" strokeWidth={3} />{/if}</span>
                {:else if node.starred}
                  <Star class="absolute right-2 top-2 h-3.5 w-3.5 fill-chiral text-chiral" />
                {/if}
                {#if node.kind === 'folder' && node.rule === 'system'}
                  <span class="micro absolute bottom-1.5 right-1.5 flex items-center gap-1 bg-black/70 px-1.5 py-0.5 text-system"><ShieldCheck class="h-3 w-3" />SYSTEM</span>
                {:else if node.kind === 'folder' && node.rule === 'sealed'}
                  <span class="micro absolute bottom-1.5 right-1.5 flex items-center gap-1 bg-black/70 px-1.5 py-0.5 text-text-dim"><Lock class="h-3 w-3" />SEALED</span>
                {:else if node.kind === 'folder' && node.rule === 'add'}
                  <span class="micro absolute bottom-1.5 right-1.5 flex items-center gap-1 bg-black/70 px-1.5 py-0.5 text-text-dim"><FilePlus2 class="h-3 w-3" />ADD ONLY</span>
                {/if}
                {#if node.shared}
                  <span class="micro absolute left-2 top-2 bg-black/60 px-1.5 py-0.5 text-bridge">SHARED</span>
                {/if}
                {#if node.link}
                  <span class="micro absolute left-2 top-2 flex items-center gap-1 bg-black/60 px-1.5 py-0.5 text-bridge"><Link2 class="h-3 w-3" />LINK</span>
                {/if}
              </div>
              <!-- label -->
              <div class="px-3 py-2.5">
                {#if renaming}
                  <input
                    bind:this={renameInput}
                    type="text"
                    value={node.name}
                    onclick={(e) => e.stopPropagation()}
                    onkeydown={(e) => {
                      // Enter commits; Escape + everything else bubbles to the
                      // browser's key handler (Escape cancels the rename)
                      if (e.key === 'Enter') { e.stopPropagation(); commitRename(node, e.target.value); }
                    }}
                    onblur={(e) => commitRename(node, e.target.value)}
                    class="micro h-6 w-full border border-bridge/60 bg-black/70 px-1 text-white focus:outline-none"
                    aria-label="Rename file"
                  />
                {:else}
                  <p class="truncate text-[13px] font-medium text-white">{node.name}</p>
                  <p class="micro mt-1 text-text-faint">
                    {node.group ? `${node.count} SYSTEM FOLDER${node.count === 1 ? '' : 'S'} · VIEW ONLY` : tileOf(node) ? TILE_WORDS[tileOf(node)] : node.kind === 'folder' ? 'FOLDER' : fmtSize(node.size)}{#if node.modified && !node.group && !tileOf(node)}{' · '}{fmtDate(node.modified)}{/if}
                  </p>
                  <!-- a search result: the folder it was found in -->
                  {#if node.where}<p class="mt-1 truncate text-[11px] text-bridge" title={node.where}>{node.where}</p>{/if}
                  <!-- a system folder is shown apart from where it is: say where it really lives on the disk -->
                  {#if node.rule === 'system' && !node.group && isHostId(node.id)}<p class="mt-1 truncate font-mono text-[10.5px] text-system/80" title={hostPath(node.id)} dir="rtl"><bdi>{hostPath(node.id)}</bdi></p>{/if}
                  <!-- a tile at My Drive's top: where that folder really lives on the disk -->
                  {#if placeOf(node)}<p class="mt-1 truncate font-mono text-[10.5px] {TILE_PLACE[tileOf(node)] || 'text-text-faint'}" title={placeOf(node)} dir="rtl"><bdi>{placeOf(node)}</bdi></p>{/if}
                {/if}
              </div>
            </div>
          {/each}
        </div>
      {:else}
        <!-- list mode -->
        <div class="overflow-hidden border border-hairline">
          {#if store.canClimb}
            {@render climbRow()}
          {/if}
          {#each store.items as node, i (node.id)}
            {@const Icon = iconFor(node)}
            {@const selected = store.selected.has(node.id)}
            {@const focused = store.focusId === node.id}
            {@const renaming = store.renamingId === node.id}
            <div
              data-node={node.id}
              role="option"
              aria-selected={selected}
              tabindex={focused || (!store.focusId && i === 0) ? 0 : -1}
              data-autofocus={focused || (!store.focusId && i === 0) ? '' : undefined}
              onfocus={() => { if (store.focusId !== node.id) store.focusId = node.id; }}
              onkeydown={(e) => { if (handleDriveKey(e)) e.stopPropagation(); }}
              in:fly={itemIn(Math.min(i, 8))}
              animate:flip={reducedMotion() ? { duration: 0 } : { duration: 320, easing: expoOut }}
              onpointerdown={(e) => pressDown(e, node)}
              onpointermove={pressMove}
              onpointerup={endPress}
              onpointercancel={() => { endPress(); press = null; }}
              onclick={(e) => tap(e, node)}
              ondblclick={() => { if (!byTouch && !store.selecting) store.openNode(node); }}
              oncontextmenu={(e) => menuFor(e, node)}
              class="expo t-hover flex cursor-pointer items-center gap-3 border-b border-hairline-faint px-3 py-2.5 transition-colors last:border-0
                {selected ? 'bg-chiral-dim/50' : 'hover:bg-white/[0.03]'}
                {focused ? 'hud-focus' : ''} {node.hidden ? 'opacity-55' : ''}"
              style={selected ? 'box-shadow: inset 2px 0 0 var(--color-chiral)' : ''}
            >
              {#if store.selecting}
                <span class="grid h-5 w-5 shrink-0 place-items-center border {selected ? 'border-chiral bg-chiral text-black' : 'border-white/40'}">{#if selected}<Check class="h-3.5 w-3.5" strokeWidth={3} />{/if}</span>
              {/if}
              <Icon class="h-[18px] w-[18px] shrink-0 {folderTone(node)}" strokeWidth={1.75} />
              <div class="min-w-0 flex-1">
                {#if renaming}
                  <input
                    bind:this={renameInput}
                    type="text"
                    value={node.name}
                    onclick={(e) => e.stopPropagation()}
                    onkeydown={(e) => {
                      // Enter commits; Escape + everything else bubbles to the
                      // browser's key handler (Escape cancels the rename)
                      if (e.key === 'Enter') { e.stopPropagation(); commitRename(node, e.target.value); }
                    }}
                    onblur={(e) => commitRename(node, e.target.value)}
                    class="micro h-6 w-full border border-bridge/60 bg-black/70 px-1 text-white focus:outline-none"
                    aria-label="Rename file"
                  />
                {:else}
                  <p class="truncate text-[13px] text-white">{node.name}</p>
                  {#if node.where}<p class="truncate text-[11px] text-bridge" title={node.where}>{node.where}</p>{/if}
                  {#if placeOf(node)}<p class="truncate font-mono text-[10.5px] {TILE_PLACE[tileOf(node)] || 'text-text-faint'}" title={placeOf(node)} dir="rtl"><bdi>{placeOf(node)}</bdi></p>{/if}
                {/if}
              </div>
              {#if node.kind === 'folder' && node.rule === 'system'}<ShieldCheck class="h-3.5 w-3.5 shrink-0 text-system" aria-label="System files" />{:else if node.kind === 'folder' && node.rule === 'sealed'}<Lock class="h-3.5 w-3.5 shrink-0 text-text-faint" aria-label="Sealed" />{:else if node.kind === 'folder' && node.rule === 'add'}<FilePlus2 class="h-3.5 w-3.5 shrink-0 text-text-faint" aria-label="Add only" />{/if}
              {#if node.shared}<span class="micro shrink-0 bg-bridge/10 px-1.5 py-1 text-bridge">SHARED</span>{/if}
              {#if node.starred}<Star class="h-3.5 w-3.5 shrink-0 fill-chiral text-chiral" />{/if}
              <span class="micro hidden w-24 shrink-0 text-right text-text-faint sm:block">{node.modified ? fmtDate(node.modified) : '—'}</span>
              <span class="micro hidden w-20 shrink-0 text-right text-text-faint md:block">
                {node.kind === 'folder' ? '—' : fmtSize(node.size)}
              </span>
            </div>
          {/each}
        </div>
      {/if}
      {#if hiddenHere.length}
        <div class="mt-4 flex flex-wrap items-center gap-2" role="presentation" onclick={(e) => e.stopPropagation()}>
          <span class="micro text-text-faint">HIDDEN</span>
          {#each hiddenHere as name (name)}
            <button
              type="button"
              class="expo t-hover micro border border-hairline px-2 py-1 text-text-dim transition-colors hover:border-white/30 hover:text-white"
              title={`Show ${name} in My Drive again`}
              onclick={() => store.setFolderHidden(name, false)}
            >{name.toUpperCase()} · SHOW</button>
          {/each}
        </div>
      {/if}
    </div>
  {/key}
  </div>
</div>
