<!-- StorageSection: the drive. Views in the rail, search and New in the bar, files below.
     On a phone the rail is one row under the bar: the view in use, which opens the list of
     all of them, with the box, layout and sort controls beside it. -->
<script>
  import { onMount } from 'svelte';
  import { HardDrive, Users, History, Star, Trash2, Monitor, Usb, Disc3, MemoryStick, Cloud, ChevronDown } from '@lucide/svelte';
  import { attachShortcuts } from '../../lib/keys.js';
  import { store } from '../../lib/store.svelte.js';
  import { fmtSize } from '../../lib/format.js';
  import Sidebar from '../Sidebar.svelte';
  import TopBar from '../TopBar.svelte';
  import Breadcrumbs from '../Breadcrumbs.svelte';
  import FileBrowser from '../FileBrowser.svelte';
  import ComputerView from '../ComputerView.svelte';
  import BucketDoor from '../BucketDoor.svelte';
  import BucketBar from '../BucketBar.svelte';
  import DriveControls from '../DriveControls.svelte';
  import SelectionBar from '../SelectionBar.svelte';
  import FolderPicker from '../FolderPicker.svelte';
  import { backStep } from '../../lib/back.js';
  import { hostId } from '../../lib/computer.js';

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

  // This computer and Bucket appear only on a backend that has them (a box, not the demo).
  const offered = $derived(VIEWS.filter((v) => (v.id !== 'computer' || store.computer) && (v.id !== 'bucket' || store.bucket)));
  const inBucket = $derived(store.view === 'bucket' && !!store.bucket?.connected);

  // Each plugged-in drive gets its own row under This computer.
  const views = $derived.by(() => {
    const list = offered;
    if (!store.computer) return list;
    const plugged = store.computer.drives
      .filter((d) => d.removable)
      .map((d) => ({ id: DRIVE_ITEM + d.path, label: d.name, short: d.name, icon: driveIcon(d), indent: true }));
    const at = list.findIndex((v) => v.id === 'computer');
    return [...list.slice(0, at + 1), ...plugged, ...list.slice(at + 1)];
  });

  // Inside a plugged-in drive, its own row is the one lit.
  const active = $derived.by(() => {
    if (store.view !== 'computer') return store.view;
    const top = store.path[1]?.id;
    const drive = store.computer?.drives.find((d) => d.removable && hostId(d.path) === top);
    return drive ? DRIVE_ITEM + drive.path : 'computer';
  });

  function pick(id) {
    viewsOpen = false;
    if (id.startsWith(DRIVE_ITEM)) store.openHost(id.slice(DRIVE_ITEM.length));
    else store.setView(id);
  }

  // The phone's list of views: closed until its row is tapped, and Back closes it.
  let viewsOpen = $state(false);
  const current = $derived(views.find((v) => v.id === active) || views[0]);
  $effect(() =>
    backStep(() => {
      if (!viewsOpen) return false;
      viewsOpen = false;
      return true;
    }),
  );

  let stats = $state({ used: 0, quota: 1 });
  let bucketUsage = $state(null); // { used, objects, quota, complete } while the bucket is open
  // In the bucket the meter reads the bucket: how much of what was rented is used.
  const meterStats = $derived(inBucket ? bucketUsage || { used: 0, quota: 0 } : stats);
  const usedPercent = $derived(meterStats.quota ? Math.min(FULL, (meterStats.used / meterStats.quota) * FULL) : 0);

  // Drive shortcuts (Delete, type-ahead, arrows) belong to this section only.
  onMount(attachShortcuts);

  onMount(() => {
    const timer = setInterval(() => store.loadComputer(), DRIVE_POLL_MS);
    return () => clearInterval(timer);
  });

  $effect(() => {
    store.items; // refresh the meter whenever the drive changes
    if (inBucket) store.adapter.bucketUsage().then((u) => (bucketUsage = u)).catch(() => {});
    else store.adapter.stats().then((s) => (stats = s)).catch(() => {}); // unreachable box: keep the last reading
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
    <Sidebar items={views} {active} onselect={pick} footer={meter} />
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
        {#each views as item (item.id)}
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
    <Breadcrumbs />
    {#if store.atComputerTop}
      <ComputerView />
    {:else if store.atBucketDoor}
      <BucketDoor />
    {:else}
      {#if inBucket}<BucketBar usage={bucketUsage} />{/if}
      <FileBrowser />
    {/if}
  </div>
</div>

<SelectionBar />
<FolderPicker />
