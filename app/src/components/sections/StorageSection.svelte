<!-- Storage opens on the categories (lib/core-folders.js), in the same frame as its other views:
     the rail, the bar, and the folders where the files would be. The Owner also has Locked
     (LockedView), their encrypted folder.
     On a phone the rail is one row under the bar: the view in use, which opens the list of
     all of them, with the box, layout and sort controls beside it. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { onMount } from 'svelte';
  import { Files, Gamepad2, Music, Images, Film, FolderKanban, Smartphone, Download, AppWindow, LayoutGrid, HardDrive, Users, History, Star, Trash2, Monitor, Usb, Disc3, MemoryStick, Cloud, ChevronDown, Folder, FolderLock, Lock, LockKeyhole, DatabaseBackup, UsersRound } from '@lucide/svelte';
  import { railFor, SPACE_ROW } from '../../lib/storage-root.js';
  import { attachShortcuts } from '../../lib/keys.js';
  import { store } from '../../lib/store.svelte.js';
  import { fmtSize } from '../../lib/format.js';
  import Sidebar from '../Sidebar.svelte';
  import TopBar from '../TopBar.svelte';
  import Breadcrumbs from '../Breadcrumbs.svelte';
  import FileBrowser from '../FileBrowser.svelte';
  import LockedView from '../LockedView.svelte';
  import ComputerView from '../ComputerView.svelte';
  import BucketDoor from '../BucketDoor.svelte';
  import BucketBar from '../BucketBar.svelte';
  import DriveControls from '../DriveControls.svelte';
  import SelectionBar from '../SelectionBar.svelte';
  import FolderPicker from '../FolderPicker.svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { backStep } from '../../lib/back.js';
  import { hostId } from '../../lib/computer.js';

  import { categories } from '../../lib/core-folders.js';

  const artwork = {
    Documents: { icon: Files, color: '#63c8ff' },
    Games: { icon: Gamepad2, color: '#ac94ff' },
    Music: { icon: Music, color: 'var(--color-chiral)' },
    Photos: { icon: Images, color: '#5ee0ae' },
    Videos: { icon: Film, color: '#ff8fa3' },
    Projects: { icon: FolderKanban, color: '#ffb86b' },
    Devices: { icon: Smartphone, color: '#7fd6e8' },
    Downloads: { icon: Download, color: '#9db4ff' },
    'App Data': { icon: AppWindow, color: '#b8c0cc' },
  };
  const PLAIN_TILE = { icon: Folder, color: 'var(--color-chiral)' };
  const folders = { id: 'folders', label: 'Storage', short: 'Storage', icon: LayoutGrid };
  let ready = $state(false);
  const tiles = $derived(!ready || store.atFolders);

  const VIEWS = [
    { id: 'drive', label: 'My Drive', short: 'Drive', icon: HardDrive },
    { id: 'computer', label: 'This computer', short: 'Computer', icon: Monitor },
    { id: 'bucket', label: 'Bucket', short: 'Bucket', icon: Cloud },
    { id: 'shared', label: 'Shared', short: 'Shared', icon: Users },
    { id: 'recent', label: 'Recent', short: 'Recent', icon: History },
    { id: 'starred', label: 'Starred', short: 'Starred', icon: Star },
    { id: 'trash', label: 'Trash', short: 'Trash', icon: Trash2 },
  ];
  const FULL = 100;
  // How often the drive list is asked for while Storage is open, so a drive plugged in shows up.
  const DRIVE_POLL_MS = 4000;
  const DRIVE_ITEM = 'drive:';

  const driveIcon = (drive) => (drive.kind === 'optical' ? Disc3 : drive.bus === 'SD' || drive.bus === 'MMC' ? MemoryStick : Usb);

  // With a storage root (lib/storage-root.js) the Private space and Backups have their own
  // rows under My Drive, and each shared space the person is in its own row under Shared,
  // which opens Shared in one place (the shared folder, the spaces, the share links).
  const PRIVATE_VIEW = { id: 'private', label: 'Private', short: 'Private', icon: Lock, indent: true };
  const BACKUPS_VIEW = { id: 'backups', label: 'Backups', short: 'Backups', icon: DatabaseBackup, indent: true };
  // This computer and Bucket appear only on a backend that has them (a box, not the demo).
  const offered = $derived.by(() => {
    const list = VIEWS.filter((v) => (v.id !== 'computer' || store.computer) && (v.id !== 'bucket' || store.bucket));
    const files = store.files;
    if (!files) return list;
    const underDrive = [files.private && PRIVATE_VIEW, files.backups && !files.hidden?.includes('Backups') && BACKUPS_VIEW].filter(Boolean);
    const spaces = (files.spaces || []).map((s) => ({ id: SPACE_ROW + s.id, label: s.name, short: s.name, icon: UsersRound, indent: true }));
    const out = [];
    for (const v of list) {
      out.push(v);
      if (v.id === 'drive') out.push(...underDrive);
      if (v.id === 'shared') out.push(...spaces);
    }
    return out;
  });
  const inBucket = $derived(store.view === 'bucket' && !!store.bucket?.connected);

  // Someone held to what they were given (a member with permissions, anyone through the
  // public door) sees those places and nothing else: Shared, their own folder, any folders
  // given to them, then Recent and Starred, which the box fills from the same places.
  const PLACE_ITEM = 'place:';
  const PLACE_ICONS = { shared: Users, home: HardDrive, space: UsersRound, folder: Folder };
  const held = $derived(!!store.places);
  const placeViews = $derived(
    (store.places || []).map((p) => ({ id: PLACE_ITEM + p.id, label: p.name, short: p.name, icon: p.mode === 'read' ? FolderLock : PLACE_ICONS[p.kind] || Folder })),
  );

  // Each plugged-in drive gets its own row under This computer.
  const views = $derived.by(() => {
    if (held) return [...placeViews, ...VIEWS.filter((v) => v.id === 'recent' || v.id === 'starred')];
    const list = offered;
    if (!store.computer) return list;
    const plugged = store.computer.drives
      .filter((d) => d.removable)
      .map((d) => ({ id: DRIVE_ITEM + d.path, label: d.name, short: d.name, icon: driveIcon(d), indent: true }));
    const at = list.findIndex((v) => v.id === 'computer');
    return [...list.slice(0, at + 1), ...plugged, ...list.slice(at + 1)];
  });

  // Locked is the Owner's alone, whatever else anyone was granted (castled/src/lock.rs).
  const LOCKED_VIEW = { id: 'locked', label: 'Locked', short: 'Locked', icon: LockKeyhole };
  const hasLocked = $derived(!!store.adapter?.isBox && !store.isDemo && shell.me?.id === 'owner');
  const rows = $derived([folders, ...(hasLocked ? [LOCKED_VIEW] : []), ...views]);
  // Someone else signed in here, or another castle was opened: Locked is not theirs to look at.
  $effect(() => {
    if (store.atLocked && !hasLocked) store.showFolders();
  });

  // Inside a plugged-in drive, its own row is the one lit.
  const active = $derived.by(() => {
    if (tiles || store.inFolders) return 'folders';
    if (held && store.view === 'drive') return PLACE_ITEM + (store.path[0]?.id || '');
    if (store.view === 'drive') return railFor(store.files, store.path);
    if (store.view === 'shared') return 'shared';
    if (store.view !== 'computer') return store.view;
    const top = store.path[1]?.id;
    const drive = store.computer?.drives.find((d) => d.removable && hostId(d.path) === top);
    return drive ? DRIVE_ITEM + drive.path : 'computer';
  });

  function pick(id) {
    viewsOpen = false;
    if (id === 'folders') store.showFolders();
    else if (id.startsWith(PLACE_ITEM)) store.openPlace(id.slice(PLACE_ITEM.length));
    else if (id.startsWith(DRIVE_ITEM)) store.openHost(id.slice(DRIVE_ITEM.length));
    else if (id === 'private' && store.files?.private) store.openBeside(store.files.private, 'Private');
    else if (id === 'backups' && store.files?.backups) store.openBeside(store.files.backups, 'Backups');
    else if (id.startsWith(SPACE_ROW)) {
      const space = store.files?.spaces?.find((s) => SPACE_ROW + s.id === id);
      if (space) store.openBeside(space.id, space.name);
    } else store.setView(id);
  }

  // The phone's list of views: closed until its row is tapped, and Back closes it.
  let viewsOpen = $state(false);
  const current = $derived(rows.find((v) => v.id === active) || rows[0]);
  $effect(() =>
    backStep(() => {
      if (viewsOpen) {
        viewsOpen = false;
        return true;
      }
      if (!store.inFolders && !store.query && store.view === 'drive' && store.path.length <= store.homeTrail().length) {
        store.showFolders();
        return true;
      }
      return false;
    }),
  );

  const stats = $derived(store.stats || { used: 0, quota: 0 });
  let bucketUsage = $state(null); // { used, objects, quota, complete } while the bucket is open
  // In the bucket the meter reads the bucket: how much of what was rented is used.
  const meterStats = $derived(inBucket ? bucketUsage || { used: 0, quota: 0 } : stats);
  const usedPercent = $derived(meterStats.quota ? Math.min(FULL, (meterStats.used / meterStats.quota) * FULL) : 0);

  // Drive shortcuts (Delete, type-ahead, arrows) belong to this section only.
  onMount(() => {
    store.showFolders();
    ready = true;
  });
  $effect(() => {
    if (!tiles && !store.atLocked) return attachShortcuts();
  });

  $effect(() => {
    if (!ready) return;
    return every('storage.drives', () => store.loadComputer(), DRIVE_POLL_MS);
  });

  $effect(() => {
    if (!ready) return;
    store.items; // refresh the meter whenever the drive changes
    if (inBucket) store.adapter.bucketUsage().then((u) => (bucketUsage = u)).catch(() => {});
    else store.loadStats();
  });
</script>

{#snippet meter()}
  <div class="hidden border-t border-hairline-faint px-6 py-4 lg:block">
    <div class="micro mb-2 flex justify-between text-text-faint">
      <span>{inBucket ? 'BUCKET' : 'STORAGE'}</span>
      {#if meterStats.quota}<span class="text-text-dim">{Math.round(usedPercent)}%</span>{/if}
    </div>
    <div class="h-[3px] overflow-hidden rounded-full bg-white/[0.07]">
      <div
        class="expo t-ui h-full rounded-full transition-[width]"
        style="width: {usedPercent}%; background: linear-gradient(90deg, var(--color-chiral), var(--color-bridge));"
      ></div>
    </div>
    <div class="micro mt-2 text-text-faint">{fmtSize(meterStats.used)}{#if meterStats.quota}{' / '}{fmtSize(meterStats.quota)}{/if}</div>
  </div>
{/snippet}

<div class="flex h-app overflow-hidden bg-void text-white">
  <div class="hidden h-full shrink-0 md:block">
    <Sidebar items={rows} {active} onselect={pick} footer={meter} />
  </div>

  <div class="flex min-w-0 flex-1 flex-col">
    <TopBar />
    <!-- phone: the view in use, which opens the list of views; then box, layout and sort -->
    <div class="flex shrink-0 items-center gap-2 border-b border-hairline-faint px-3 py-2 md:hidden" data-tour="tabs">
      <button
        class="expo t-hover flex h-10 min-w-0 flex-1 items-center gap-2 border px-3 transition-colors {viewsOpen ? 'border-chiral/70' : 'border-hairline'}"
        onclick={() => (viewsOpen = !viewsOpen)}
        aria-expanded={viewsOpen}
        aria-controls="drive-views"
      >
        {#if current}
          {@const Icon = current.icon}
          <Icon class="h-4 w-4 shrink-0 text-chiral" strokeWidth={1.75} />
          <span class="micro truncate text-white">{current.label.toUpperCase()}</span>
        {/if}
        <ChevronDown class="ml-auto h-4 w-4 shrink-0 text-text-faint transition-transform {viewsOpen ? 'rotate-180' : ''}" strokeWidth={1.75} />
      </button>
      <DriveControls />
    </div>
    {#if viewsOpen}
      <nav id="drive-views" class="max-h-[60vh] shrink-0 overflow-y-auto border-b border-hairline bg-black/60 md:hidden" aria-label="Drive views">
        {#each rows as item (item.id)}
          {@const Icon = item.icon}
          <button
            class="expo t-hover flex w-full items-center gap-3 py-3.5 pr-4 text-left transition-colors {item.indent ? 'pl-10' : 'pl-4'} {active === item.id ? 'text-chiral' : 'text-text-dim'}"
            onclick={() => pick(item.id)}
            aria-current={active === item.id ? 'page' : undefined}
          >
            <Icon class="h-4 w-4 shrink-0" strokeWidth={1.75} />
            <span class="micro truncate">{item.label.toUpperCase()}</span>
          </button>
        {/each}
      </nav>
    {/if}
    {#if !store.atLocked}<Breadcrumbs />{/if}
    {#if store.view === 'shared' && !store.query && !store.atLocked && !held}
      <div class="shrink-0 border-b border-hairline-faint px-4 py-3 text-[13px] leading-relaxed text-text-dim md:px-6">
        <strong class="text-white">World</strong> is for members of this Castle.
        <strong class="text-white">Shared folders</strong> are for selected people.
        Anyone with a <strong class="text-white">share link</strong> can open its file.
      </div>
    {/if}
    {#if tiles}
      <div class="flex min-h-0 flex-1 flex-col overflow-y-auto p-4 md:p-6">
        <h1 class="sr-only">Storage</h1>
        <nav aria-label="Folders" class="m-auto grid w-full max-w-[1080px] grid-cols-2 gap-3 sm:grid-cols-3 sm:gap-5">
          {#each categories as name, i (name)}
            {@const art = artwork[name] || PLAIN_TILE}
            {@const Icon = art.icon}
            <button class="tile hud-corners group" style:--ink={art.color} data-autofocus={i === 0 ? '' : undefined}
              onclick={() => store.openCategory(name)}>
              <span class="folder-art" aria-hidden="true">
                <svg class="w-full" viewBox="0 0 112 88" fill="currentColor">
                  <path opacity=".52" d="M2 12Q2 4 10 4H40L54 15H101Q109 15 109 23V74Q109 82 101 82H10Q2 82 2 74Z"/>
                  <path fill="white" opacity=".6" d="M11 22H101V42H11Z"/>
                  <path d="M2 28H110V74Q110 83 101 83H11Q2 83 2 74Z"/>
                </svg>
                <Icon class="absolute left-1/2 top-[63%] h-[41%] w-[41%] -translate-x-1/2 -translate-y-1/2 text-black/80" strokeWidth={1.7} />
              </span>
              <span class="text-base font-semibold tracking-tight md:text-lg">{name}</span>
            </button>
          {/each}
        </nav>
      </div>
    {:else if store.atLocked}
      {#key store.adapter}<LockedView />{/key}
    {:else if held && !store.places.length}
      <!-- given nothing in Storage (yet): say so, rather than show a folder that would refuse -->
      <div class="grid flex-1 place-items-center p-8 text-center">
        <div class="max-w-sm">
          <FolderLock class="mx-auto h-8 w-8 text-text-faint" strokeWidth={1.5} />
          <p class="mt-3 text-[15px] font-semibold text-white">No folders are open to you here yet</p>
          <p class="mt-1 text-[13px] leading-relaxed text-text-dim">The castle's owner chooses what each person can open. Ask them to give you a folder.</p>
        </div>
      </div>
    {:else if store.atComputerTop}
      <ComputerView />
    {:else if store.atBucketDoor}
      <BucketDoor />
    {:else}
      {#if inBucket}<BucketBar usage={bucketUsage} />{/if}
      <FileBrowser />
    {/if}
  </div>
</div>

{#if !tiles && !store.atLocked}
  <SelectionBar />
  <FolderPicker />
{/if}

<style>
  .tile {
    display: flex;
    flex-direction: column;
    align-items: center;
    justify-content: center;
    gap: clamp(1rem, 3vh, 1.75rem);
    min-height: clamp(8.5rem, 22vh, 15rem);
    padding: 1.25rem .25rem;
    border: 1px solid color-mix(in srgb, var(--ink) 25%, transparent);
    background: linear-gradient(150deg, color-mix(in srgb, var(--ink) 12%, transparent), transparent 90%), #101115;
  }
  .folder-art {
    position: relative;
    width: clamp(4.25rem, 11vw, 6.5rem);
    color: var(--ink);
    transition: transform 180ms cubic-bezier(.16, 1, .3, 1);
  }
  .tile:is(:focus-visible, :hover) { border-color: var(--color-chiral); }
  @media (prefers-reduced-motion: no-preference) {
    .tile:is(:focus-visible, :hover) .folder-art { transform: translateY(-4px); }
    .tile:active .folder-art { transform: scale(.96); }
  }
</style>
