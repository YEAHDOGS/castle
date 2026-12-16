<!-- DropZone: files and folders dragged from the computer onto any part of Castle are
     uploaded into the folder open in Storage, folders and all (lib/dropped.js). While
     something is held over the window, a panel says where it will go. When the open folder
     cannot take new files (none is open, or it is sealed), the drop opens Storage and says
     so; nothing is sent anywhere unasked.

     One folder dropped on a box opens the backup dialog first (components/BackupDialog.svelte):
     Back up, Copy, or Just upload as before.

     Comms and Contacts read dropped files themselves (an export, a backup): there this
     steps aside, and a drop their own area took is left alone. So it does in Storage's Locked,
     whose files must only ever arrive encrypted (LockedView). -->
<script>
  import { Upload, FolderOpen } from '@lucide/svelte';
  import { fade } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { shell } from '../lib/shell.svelte.js';
  import { carriesFiles, readDrop } from '../lib/dropped.js';
  import { backupFlow } from '../lib/backup-flow.svelte.js';
  import { SHOWCASE, refused } from '../lib/showcase.js';
  import { reducedMotion } from '../lib/motion.js';

  const OWN_DROPS = new Set(['comms', 'contacts']);
  const mine = () => !OWN_DROPS.has(shell.section) && !(shell.section === 'storage' && store.atLocked);

  function enter(e) {
    if (!carriesFiles(e.dataTransfer) || !mine()) return;
    e.preventDefault();
    store.dragDepth++;
  }

  function over(e) {
    if (!carriesFiles(e.dataTransfer) || !mine()) return;
    // Without this the window does not take the drop, and the browser opens the file instead.
    e.preventDefault();
    if (e.dataTransfer) e.dataTransfer.dropEffect = store.uploadPlace ? 'copy' : 'none';
  }

  function leave(e) {
    if (!carriesFiles(e.dataTransfer)) return;
    store.dragDepth = Math.max(0, store.dragDepth - 1);
  }

  function drop(e) {
    store.dragDepth = 0;
    if (!carriesFiles(e.dataTransfer) || e.defaultPrevented || !mine()) return;
    e.preventDefault();
    if (SHOWCASE) return refused();
    if (!store.uploadPlace) {
      shell.setSection('storage');
      store.toast(store.atComputerTop ? 'Open a drive first, then drop again' : 'Open a folder that takes new files, then drop again');
      return;
    }
    // The folders are read now, while the drop is still being handled; walking them is after.
    readDrop(e.dataTransfer)
      .then((items) => {
        if (!oneFolder(items) || !backupFlow.boxCall) return store.uploadItems(items);
        // Storage has the folder picker the dialog's "where" opens.
        if (shell.section !== 'storage') shell.setSection('storage');
        return backupFlow.fromItems(items);
      })
      .catch((err) => store.toast(err?.message || 'The dropped files could not be read'));
  }

  /** One folder and nothing else: what a backup is made of. */
  function oneFolder(items) {
    const tops = new Set(items.map((i) => i.path.split('/')[0]));
    return tops.size === 1 && items.some((i) => i.path.includes('/'));
  }

  // A drag that leaves the window without a dragleave (Esc, a drop elsewhere) ends here.
  function reset() {
    store.dragDepth = 0;
  }
</script>

<svelte:window ondragenter={enter} ondragover={over} ondragleave={leave} ondrop={drop} ondragend={reset} onblur={reset} />

{#if store.dragDepth > 0}
  <div class="pointer-events-none fixed inset-0 z-[60] grid place-items-center bg-black/50 p-6" transition:fade={{ duration: reducedMotion() ? 0 : 120 }}>
    <div class="hud-corners hud-breathe glass max-w-md px-10 py-8 text-center">
      {#if store.uploadPlace}
        <Upload class="mx-auto h-8 w-8 text-chiral" strokeWidth={1.5} />
        <p class="micro mt-3 text-chiral">DROP TO UPLOAD</p>
        <p class="mt-2 break-words text-[14px] text-white">Into {store.uploadPlace}</p>
        <p class="micro mt-2 text-text-faint">FOLDERS KEEP THEIR FOLDERS · NOTHING IS OVERWRITTEN</p>
      {:else}
        <FolderOpen class="mx-auto h-8 w-8 text-text-dim" strokeWidth={1.5} />
        <p class="micro mt-3 text-text-dim">OPEN A FOLDER IN STORAGE FIRST</p>
        <p class="mt-2 text-[13px] text-text-faint">Then drop here again: it goes into the folder that is open.</p>
      {/if}
    </div>
  </div>
{/if}
