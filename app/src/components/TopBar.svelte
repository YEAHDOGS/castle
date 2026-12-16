<!-- TopBar: search and New, and on a wide screen the box, layout and sort controls too.
     Minimal words, HUD chrome. -->
<script>
  import { Search, Plus, X, ArrowUpDown } from '@lucide/svelte';
  import { scale } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { pop } from '../lib/motion.js';
  import NewMenu from './NewMenu.svelte';
  import DriveControls from './DriveControls.svelte';
  import Avatar from './Avatar.svelte';
  import { shell } from '../lib/shell.svelte.js';
  import { backupFlow } from '../lib/backup-flow.svelte.js';
  import { fromPicked } from '../lib/dropped.js';

  let searchEl = $state(null);
  let newButton = $state(null);
  const going = $derived(store.transfers.filter((t) => t.state === 'waiting' || t.state === 'running').length);
  // The file pickers stay here, not in the menu: the menu is gone by the time a pick comes back.
  let fileInput = $state(null);
  let folderInput = $state(null);
  let backupInput = $state(null);

  function onFiles(e) {
    store.uploadFiles(e.target.files);
    e.target.value = '';
  }

  // "Back up a folder": the folder is looked at and sampled first (components/BackupDialog.svelte).
  function onBackup(e) {
    const items = fromPicked(e.target.files);
    e.target.value = '';
    if (items.length) backupFlow.fromItems(items);
  }
  let debounce = null;

  function onSearch(e) {
    clearTimeout(debounce);
    const v = e.target.value;
    debounce = setTimeout(() => store.setQuery(v), 160);
  }

  // Opening a folder or another view ends a search: the box must not keep its words.
  $effect(() => {
    if (!store.query && searchEl && searchEl !== document.activeElement) searchEl.value = '';
  });

  function clearSearch() {
    if (searchEl) searchEl.value = '';
    store.setQuery('');
  }
</script>

<!-- pr-16 keeps the bar clear of the section wheel button in the corner. On a phone the bar
     is at the bottom, under the thumb, beside the wheel button (WheelMenu). -->
<header class="order-last flex min-h-16 shrink-0 items-center gap-2 border-t border-hairline bg-black/40 pb-[var(--music,0px)] pl-3 pr-16 md:order-none md:h-16 md:gap-3 md:border-b md:border-t-0 md:pb-0 md:pl-5" data-tour="topbar">
  <button class="md:hidden" onclick={() => (shell.userMenuOpen = true)} aria-label={`Signed in as ${shell.user.name}. Change person`}>
    <Avatar person={shell.user} />
  </button>
  <!-- search -->
  <div class="group relative min-w-0 flex-1 md:max-w-md">
    <Search class="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-text-faint transition-colors group-focus-within:text-chiral" strokeWidth={1.75} />
    <input
      bind:this={searchEl}
      type="text"
      placeholder="SEARCH"
      oninput={onSearch}
      class="micro expo t-hover h-10 w-full border border-hairline bg-white/[0.03] pl-9 pr-8 text-white placeholder:text-text-faint focus:border-chiral/60 focus:bg-white/[0.05] focus:outline-none"
      aria-label="Search files"
    />
    {#if store.query}
      <button
        transition:scale={pop()}
        class="absolute right-2 top-1/2 -translate-y-1/2 p-1 text-text-faint hover:text-white"
        onclick={clearSearch}
        aria-label="Clear search"
      >
        <X class="h-3.5 w-3.5" />
      </button>
    {/if}
  </div>

  <!-- box, layout and sort: here on a wide screen, on their own row under the bar on a phone -->
  <div class="hidden items-center gap-2 md:flex md:gap-3">
    <DriveControls />
  </div>

  <!-- uploads and downloads: the drawer, with how many this device has going -->
  <button
    class="expo t-hover relative grid h-10 w-10 shrink-0 place-items-center border border-hairline text-text-dim hover:border-chiral/60 hover:text-white"
    onclick={() => (store.transfersOpen = true)}
    aria-label={going ? `Uploads and downloads, ${going} going` : 'Uploads and downloads'}
    title="Uploads and downloads"
  >
    <ArrowUpDown class="h-4 w-4" strokeWidth={1.75} />
    {#if going}<span class="micro absolute -right-1.5 -top-1.5 grid h-4 min-w-4 place-items-center bg-chiral px-1 text-[10px] font-bold text-black">{going > 99 ? '99+' : going}</span>{/if}
  </button>

  <!-- new -->
  <div class="relative">
    <button
      bind:this={newButton}
      aria-label="New"
      disabled={(store.inFolders || store.atLocked) && !store.canAdd}
      title={store.atFolders ? 'Open a folder first' : store.atLocked ? 'Add files with the button in Locked' : undefined}
      class="expo t-hover hud-corners flex h-10 items-center gap-2 bg-chiral px-3 font-semibold text-black transition-all disabled:opacity-40 hover:brightness-110 active:scale-[0.97] md:px-4"
      onclick={() => (store.newMenuOpen = !store.newMenuOpen)}
      aria-haspopup="menu"
      aria-expanded={store.newMenuOpen}
    >
      <Plus class="h-4 w-4" strokeWidth={2.5} />
      <span class="micro hidden font-bold md:block">NEW</span>
    </button>
    {#if store.newMenuOpen}
      <NewMenu anchor={newButton} onclose={() => (store.newMenuOpen = false)} pickFiles={() => fileInput?.click()} pickFolder={() => folderInput?.click()} pickBackup={store.adapter?.isBox ? () => backupInput?.click() : null} />
    {/if}
    <input bind:this={fileInput} type="file" multiple class="hidden" onchange={onFiles} />
    <input bind:this={folderInput} type="file" webkitdirectory class="hidden" onchange={onFiles} />
    <input bind:this={backupInput} type="file" webkitdirectory class="hidden" onchange={onBackup} />
  </div>
</header>
