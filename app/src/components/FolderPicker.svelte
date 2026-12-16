<!-- FolderPicker: "where to?" for a move, a copy, a download or a backup. It starts in the folder you are in and
     walks like Storage does: tap a folder to go in, the arrow to go up, up from the top to
     the list of places (My Drive and each drive of the computer). Every folder shows its
     type, and the button at the bottom works only where new things may be put: never in a
     sealed folder. -->
<script>
  import { X, Folder, CornerLeftUp, HardDrive, Monitor, Lock, FilePlus2, LoaderCircle } from '@lucide/svelte';
  import { fade, fly } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { isHostId, hostPath, hostId, hostParent, hostTrail, HOST_ROOT } from '../lib/computer.js';
  import { isBucketId } from '../lib/bucket.js';
  import { reducedMotion } from '../lib/motion.js';

  import { categories, categoryOf, categoryParent, moveTargets } from '../lib/core-folders.js';

  const ROOT = 'root';
  const PLACES = null; // above every top: the list of places
  const OPEN = { rule: 'open', add: true, change: true };

  const picker = $derived(store.picker);
  let at = $state(PLACES);
  let folders = $state([]);
  let rule = $state(OPEN);
  let loading = $state(false);
  let run = 0;

  // 'download': where a download goes, on the computer the box runs on (Links and Downloads).
  const downloading = $derived(picker?.mode === 'download');
  // 'backup': where a dropped folder is backed up or copied to (components/BackupDialog.svelte).
  const backingUp = $derived(picker?.mode === 'backup');
  // Another question about a folder on the computer (Settings > Storage: the storage root)
  // brings its own words.
  const title = $derived(picker?.title || (picker?.mode === 'move' ? 'MOVE TO' : downloading ? 'DOWNLOAD TO' : backingUp ? 'BACK UP TO' : 'COPY TO'));
  const verb = $derived(picker?.verb || (picker?.mode === 'move' ? 'MOVE HERE' : downloading ? 'DOWNLOAD HERE' : backingUp ? 'PUT IT IN HERE' : 'COPY HERE'));
  // A move stays on one side for now: within My Drive, or within the computer.
  const sameSideOnly = $derived(picker?.mode === 'move');
  const fromHost = $derived(!!picker && (picker.mode === 'download' || isHostId(picker.ids[0])));
  const core = $derived(!!picker?.ids[0]?.startsWith('core:'));
  const name = $derived(at === PLACES ? (core ? 'Storage' : 'Places') : core && !at.includes('/') ? categoryOf(at) : at === ROOT ? 'My Drive' : isHostId(at) ? hostTrail(hostPath(at)).at(-1).name : at.split('/').pop());
  // Not into itself, and not into the folder it is already in (a move there does nothing).
  const intoItself = $derived(!!picker && at !== PLACES && picker.ids.some((id) => at === id || at.startsWith(`${id}/`) || at.startsWith(`${id}\\`)));
  const alreadyHere = $derived(!!picker && picker.mode === 'move' && at === store.cwd.id);
  // `any`: a folder is picked to be looked at, not put into (a backup checked where it is), so
  // a sealed one will do; My Drive's top is not a folder of anyone's.
  const allowed = $derived(at !== PLACES && (picker?.any ? at !== ROOT : rule.add) && !intoItself && !alreadyHere);
  const why = $derived(
    at === PLACES ? (core ? '' : 'CHOOSE A PLACE') : picker?.any ? (at === ROOT ? 'OPEN THE FOLDER TO CHECK' : '') : intoItself ? 'A FOLDER CANNOT GO INSIDE ITSELF' : alreadyHere ? 'IT IS ALREADY HERE' : !rule.add ? 'THIS FOLDER IS SEALED' : rule.rule === 'add' ? 'THIS FOLDER ONLY TAKES NEW FILES: A COPY STAYS FOR GOOD' : '',
  );

  const places = $derived.by(() => {
    if (core) return categories.map((name) => ({ id: 'core:' + name, name, icon: Folder }));
    const list = [];
    if (!downloading && (!sameSideOnly || !fromHost)) list.push({ id: ROOT, name: 'My Drive', icon: HardDrive });
    if (store.computer && (!sameSideOnly || fromHost)) {
      for (const drive of store.computer.drives) list.push({ id: hostId(drive.path), name: drive.name || drive.path, icon: Monitor });
    }
    return list;
  });

  async function open(id) {
    at = id;
    folders = [];
    rule = OPEN;
    const mine = ++run;
    if (id === PLACES) {
      loading = false;
      return;
    }
    loading = true;
    try {
      const [items, found] = await Promise.all([
        store.adapter.listChildren(id),
        typeof store.adapter.folderRule === 'function' ? store.adapter.folderRule(id).catch(() => OPEN) : OPEN,
      ]);
      if (mine !== run || !picker) return;
      folders = items.filter((i) => i.kind === 'folder' && !i.trashed && !i.hidden).sort((a, b) => a.name.localeCompare(b.name, undefined, { sensitivity: 'base' }));
      if (core) folders = moveTargets(picker.ids, folders);
      // The merged root preserves each item's source when moving between categories.
      rule = core && !id.includes('/') ? OPEN : found;
    } catch (err) {
      if (mine === run) store.toast(err?.message || 'That folder could not be opened');
    } finally {
      if (mine === run) loading = false;
    }
  }

  function up() {
    if (at === PLACES) return;
    if (core) return open(categoryParent(at));
    if (at === ROOT) return open(PLACES);
    if (isHostId(at)) {
      const parent = hostParent(hostPath(at));
      return open(parent ? hostId(parent) : PLACES);
    }
    open(at.includes('/') ? at.slice(0, at.lastIndexOf('/')) : ROOT);
  }

  // Opens where you are; the bucket and the drive list are not places to drop into.
  $effect(() => {
    if (!picker) return;
    const here = picker.mode === 'download' || picker.mode === 'backup' || picker.mode === 'adopt' ? picker.start || PLACES : store.browsing && !isBucketId(store.cwd.id) && store.cwd.id !== HOST_ROOT ? store.cwd.id : fromHost ? PLACES : ROOT;
    open(here);
  });
</script>

{#if picker}
  <div class="fixed inset-0 z-[75] flex items-end justify-center md:items-center" role="dialog" aria-modal="true" aria-label={title}>
    <div class="absolute inset-0 bg-black/70" transition:fade={{ duration: reducedMotion() ? 0 : 160 }} onclick={() => (store.picker = null)} role="presentation"></div>
    <div class="relative flex max-h-[85dvh] w-full flex-col border border-hairline bg-panel-solid md:max-w-lg" transition:fly={{ y: 60, duration: reducedMotion() ? 0 : 240 }}>
      <div class="flex shrink-0 items-center gap-2 border-b border-hairline px-3 py-2.5">
        <p class="micro flex-1 px-1 text-chiral">{title}{#if picker.ids.length} · {picker.ids.length} {picker.ids.length === 1 ? 'ITEM' : 'ITEMS'}{/if}</p>
        <button class="expo t-hover p-2 text-text-dim hover:text-white" onclick={() => (store.picker = null)} aria-label="Cancel"><X class="h-4 w-4" /></button>
      </div>

      <div class="flex shrink-0 items-center gap-3 border-b border-hairline-faint px-4 py-3">
        <button class="expo t-hover -m-2 p-2 text-bridge hover:text-white disabled:opacity-25" onclick={up} disabled={at === PLACES} aria-label="Up a folder"><CornerLeftUp class="h-[18px] w-[18px]" /></button>
        <p class="min-w-0 flex-1 truncate text-[14px] font-semibold text-white">{name}</p>
        {#if at !== PLACES && rule.rule !== 'open'}
          <span class="micro flex shrink-0 items-center gap-1.5 text-text-dim">{#if rule.rule === 'sealed'}<Lock class="h-3.5 w-3.5" />SEALED{:else}<FilePlus2 class="h-3.5 w-3.5" />ADD ONLY{/if}</span>
        {/if}
      </div>

      <div class="min-h-[30dvh] flex-1 overflow-y-auto">
        {#if at === PLACES}
          {#each places as place (place.id)}
            {@const Icon = place.icon}
            <button class="expo t-hover flex w-full items-center gap-3 border-b border-hairline-faint px-4 py-3.5 text-left hover:bg-white/[0.04]" onclick={() => open(place.id)}>
              <Icon class="h-[18px] w-[18px] shrink-0 text-chiral" strokeWidth={1.75} />
              <span class="truncate text-[14px] text-white">{place.name}</span>
            </button>
          {/each}
        {:else if loading}
          <div class="grid h-[30dvh] place-items-center"><LoaderCircle class="h-6 w-6 animate-spin text-text-faint" /></div>
        {:else if !folders.length}
          <p class="micro grid h-[30dvh] place-items-center text-text-faint">NO FOLDERS IN HERE</p>
        {:else}
          {#each folders as folder (folder.id)}
            <button class="expo t-hover flex w-full items-center gap-3 border-b border-hairline-faint px-4 py-3.5 text-left hover:bg-white/[0.04]" onclick={() => open(folder.id)}>
              <Folder class="h-[18px] w-[18px] shrink-0 text-chiral" strokeWidth={1.75} />
              <span class="min-w-0 flex-1 truncate text-[14px] text-white">{folder.name}</span>
              {#if folder.shared}<span class="micro text-bridge">SHARED</span>{/if}
              {#if folder.rule === 'sealed'}<Lock class="h-3.5 w-3.5 shrink-0 text-text-faint" aria-label="Sealed" />{:else if folder.rule === 'add'}<FilePlus2 class="h-3.5 w-3.5 shrink-0 text-text-faint" aria-label="Add only" />{/if}
            </button>
          {/each}
        {/if}
      </div>

      <div class="shrink-0 border-t border-hairline p-3">
        {#if why}<p class="micro mb-2 text-center text-text-faint">{why}</p>{/if}
        <button class="micro expo t-hover hud-corners flex h-12 w-full items-center justify-center bg-chiral font-bold text-black disabled:opacity-30" onclick={() => store.pickedFolder(at)} disabled={!allowed}>{verb}</button>
      </div>
    </div>
  </div>
{/if}
