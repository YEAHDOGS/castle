<!-- UploadsPage: the desktop app's Uploads & Downloads window (the tray's entry; main.js mounts
     this for ?uploads=1 instead of the shell). Drop a folder from this computer on it, or type
     its path, and it is looked at and sampled here; Back up or Copy sends it from the disk with
     `castled backup-send`, which carries on after a restart. Below: your jobs, each a timeline
     (components/BackupJobs.svelte). Only ever yours. It reads the session the app keeps; it has
     no sign-in of its own. -->
<script>
  import { onMount } from 'svelte';
  import { FolderUp, LogIn } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';
  import { backupFlow, isDesktop } from '../lib/backup-flow.svelte.js';
  import { cleanFiles } from '../lib/storage-root.js';
  import BackupDialog from './BackupDialog.svelte';
  import BackupJobs from './BackupJobs.svelte';
  import FolderPicker from './FolderPicker.svelte';
  import Toasts from './Toasts.svelte';

  let path = $state('');
  let over = $state(false);
  const desktop = isDesktop();
  const signedIn = $derived(!!backupFlow.boxCall);

  function take(p) {
    const clean = (p || '').trim().replace(/^"(.*)"$/, '$1');
    if (!clean) return;
    path = '';
    backupFlow.fromPath(clean);
  }

  onMount(() => {
    document.title = 'Castle: Uploads & Downloads';
    // Where a backup goes by default (lib/backup.js defaultParent), and the computer's drives
    // for the picker: what this person is, and whether Master is on here.
    const adapter = store.adapter;
    if (adapter?.isBox) {
      adapter
        .me?.()
        .then((me) => {
          // With a storage root a backup goes into the person's Backups folder there (the
          // box says where in `files`); without one, into their own folder in the vault.
          const files = cleanFiles(me?.files);
          if (files && !store.files) store.files = files;
          const id = me?.person?.id || me?.id;
          if (id && !files && !store.myFolder) store.myFolder = { id: `People/${id}`, name: me?.person?.name || me?.name || 'My files' };
        })
        .catch(() => {});
      store.loadMaster?.();
    }
    if (!desktop) return;
    let unlisten = null;
    let gone = false;
    import('@tauri-apps/api/webview').then(({ getCurrentWebview }) =>
      getCurrentWebview()
        .onDragDropEvent((e) => {
          const kind = e.payload.type;
          if (kind === 'enter' || kind === 'over') over = true;
          else if (kind === 'leave') over = false;
          else if (kind === 'drop') {
            over = false;
            const first = e.payload.paths?.[0];
            if (first) take(first);
          }
        })
        .then((u) => (gone ? u() : (unlisten = u))),
    );
    return () => {
      gone = true;
      unlisten?.();
    };
  });
</script>

<div class="min-h-dvh bg-void px-4 py-4 text-white">
  <header class="mb-4 flex items-center gap-2">
    <FolderUp class="h-5 w-5 text-chiral" />
    <h1 class="micro flex-1 text-chiral">UPLOADS & DOWNLOADS</h1>
  </header>

  {#if !signedIn}
    <div class="flex items-start gap-3 border border-hairline px-4 py-4">
      <LogIn class="mt-0.5 h-5 w-5 shrink-0 text-text-dim" />
      <p class="text-[14px] text-text-dim">Sign in to your box in Castle first. This window uses the same sign-in.</p>
    </div>
  {:else}
    <section class="mb-5 border border-dashed px-4 py-5 text-center {over ? 'border-chiral bg-chiral-dim' : 'border-hairline'}">
      <p class="text-[14px] text-white">Drop a folder here to back it up or copy it to the box</p>
      <p class="mt-1 text-[12px] text-text-faint">It is checked on the box file by file before it counts as done.</p>
      <form class="mt-3 flex gap-2" onsubmit={(e) => (e.preventDefault(), take(path))}>
        <input class="min-w-0 flex-1 border border-hairline bg-transparent px-3 py-2 text-[13px] text-white outline-none focus:border-bridge" placeholder="or type a folder's path, like D:\Games\Setup" bind:value={path} spellcheck="false" />
        <button class="micro expo t-hover border border-hairline px-3 text-text-dim hover:text-white disabled:opacity-30" disabled={!path.trim()}>OPEN</button>
      </form>
    </section>

    <p class="micro mb-2 text-text-faint">YOUR BACKUPS AND COPIES</p>
    <BackupJobs />
  {/if}
</div>

<BackupDialog />
<FolderPicker />
<Toasts />
