<!-- StorageRootPanel: Settings > Storage, "Storage root". Where everyone's files live on the
     box (castled/src/storage.rs): each person's eight folders under user/<name>, and shared/.
     Castle's own state and each person's Private space stay in the vault. The Owner picks a
     folder on This computer; later, a move copies everything there in the background, checks
     the copy, switches, and keeps the old copy until the Owner removes it. -->
<script>
  import { FolderTree, LoaderCircle, Users, DatabaseBackup } from '@lucide/svelte';
  import { ask } from '../../lib/ask.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { hostPath } from '../../lib/computer.js';
  import FolderPicker from '../FolderPicker.svelte';

  /** The box (or the demo) to ask. */
  let { from = null } = $props();

  const POLL_MS = 2000;
  let view = $state(null); // what /storage/root answered, or null on a box without it
  let busy = $state(false);
  let jobId = $state('');

  async function load(source) {
    if (!source || typeof source.storageRoot !== 'function') {
      if (source === from) view = null;
      return;
    }
    try {
      const next = await source.storageRoot();
      if (source === from) view = next;
    } catch {
      if (source === from) view = null;
    }
  }

  // Another box (or the demo, or nobody): nothing said about the last one is kept, its move
  // is not followed here, and a question still open about it goes nowhere.
  $effect(() => {
    const source = from;
    view = null;
    jobId = '';
    busy = false;
    load(source);
  });

  // While a move runs, look again every few seconds: the box switches when the copy is
  // checked. The timer belongs to the box it was started for, and stops with it.
  // Whether to keep asking: a boolean, so each fresh answer does not start the timer over.
  const polling = $derived(!!view?.moving || !!jobId);
  $effect(() => {
    const source = from;
    const following = jobId;
    if (!source || !polling) return;
    let stopped = false;
    const timer = setInterval(async () => {
      await load(source);
      if (stopped || source !== from || !following || jobId !== following) return;
      const job = store.jobs.find((j) => j.id === following);
      if (job && job.state !== 'running') {
        if (job.state === 'done') store.toast(`Everyone's files now live in ${view?.root}`);
        else store.toast(job.error || 'The move did not finish: nothing was switched');
        jobId = '';
      } else if (!job && view && !view.moving) {
        jobId = ''; // the box no longer knows the job and nothing is moving: stop asking
      }
    }, POLL_MS);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
  });

  const job = $derived(jobId ? store.jobs.find((j) => j.id === jobId) : null);
  const percent = $derived(job?.bytesTotal ? Math.min(100, Math.round((job.bytes / job.bytesTotal) * 100)) : 0);

  async function pick() {
    await store.loadComputer?.();
    if (!store.computer) return store.toast('This computer is not open from here: turn Master on first');
    store.picker = { mode: 'download', ids: [], start: null, title: 'STORAGE ROOT', verb: 'USE THIS FOLDER', onpick: (id) => choose(hostPath(id)) };
  }

  async function choose(path) {
    const source = from;
    if (!path || !source) return;
    const moving = !!view?.root;
    const question = moving
      ? `Move everyone's files from ${view.root} to ${path}? Castle copies everything there in the background, checks that every file arrived, and only then switches. The old copy stays where it is until you remove it.`
      : `Keep everyone's files in ${path} from now on? Castle makes each person's folders there (user/<name>: Documents, Music, Videos, Pictures, Games, Projects, Downloads, Backups) and shared/.

` +
        `Nothing in the vault is moved by this. From now on My Drive shows the new folders, which start empty, and Shared opens the new shared folder: ` +
        `what is in the vault's Shared folder, its Backups and any loose files at its top stay in the vault, out of sight, until they are moved over ` +
        `with "castled storage migrate-old" on the box (it prints a plan first; --apply runs with Castle stopped).

` +
        `Castle's own state, everyone's Private space and the shared spaces stay in the vault and keep working. ` +
        `Folder permissions given on the vault's Shared folder now name the new shared folder.`;
    if (!(await ask(question, { yes: moving ? 'Move them' : 'Use this folder' }))) return;
    if (source !== from) return; // the box changed while the question was open
    busy = true;
    try {
      const answer = await source.storageRootSet(path, moving);
      if (source !== from) return;
      if (answer?.root) view = answer.root;
      if (answer?.job?.id) {
        jobId = answer.job.id;
        store.followJobs?.();
        store.toast('Moving everyone’s files: the copy runs in the background');
      } else {
        store.toast(`Everyone's files now live in ${answer?.root?.root || path}`);
      }
    } catch (err) {
      if (source === from) store.toast(err?.message || 'That folder could not be used');
    } finally {
      if (source === from) busy = false;
    }
  }

  async function forget(path) {
    const source = from;
    const question = `Stop listing the old copy at ${path}? Nothing on the disk is removed: delete it from This computer when you are sure the move is good.`;
    if (!source || !(await ask(question, { yes: 'Stop listing it' })) || source !== from) return;
    try {
      const next = await source.storageRootForget(path);
      if (source === from) view = next;
    } catch (err) {
      if (source === from) store.toast(err?.message || 'That could not be changed');
    }
  }
</script>

{#if view}
  <section class="glass mb-4 p-5" aria-label="Storage root">
    <h2 class="flex items-center gap-2 text-[15px] font-bold text-white"><FolderTree class="h-4 w-4 text-chiral" />Storage root</h2>
    {#if view.root}
      <p class="mt-1 break-all font-mono text-[12px] text-bridge">{view.root}</p>
      {#if !view.there}
        <p class="mt-2 text-[13px] leading-relaxed text-bridge">That folder is not there just now (is the drive plugged in?).</p>
      {/if}
      <dl class="mt-3 grid gap-1.5 text-[12px]">
        <div class="flex flex-wrap gap-x-2"><dt class="micro text-text-faint">EACH PERSON</dt><dd class="break-all font-mono text-text-dim">{view.user}/&lt;name&gt;</dd></div>
        <div class="flex flex-wrap items-center gap-x-2"><dt class="micro flex items-center gap-1 text-shared"><Users class="h-3 w-3" />SHARED</dt><dd class="break-all font-mono text-text-dim">{view.shared}</dd></div>
      </dl>
      <p class="mt-3 text-[12px] leading-relaxed text-text-dim">
        Everyone has {view.folders.slice(0, -1).join(', ')} and <span class="inline-flex items-center gap-1 text-backups"><DatabaseBackup class="h-3 w-3" />{view.folders.at(-1)}</span>, made
        when missing. Castle's own state and each person's encrypted Private space stay in the vault, {view.vault}.
      </p>
    {:else}
      <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
        Not chosen yet: everyone's files are in the vault, {view.vault}. Choose a folder (a big drive is a good place) and Castle makes each
        person's folders there and a shared folder for everyone.
      </p>
    {/if}

    {#if job && job.state === 'running'}
      <div class="mt-4" aria-live="polite">
        <p class="micro flex items-center gap-2 text-text-dim"><LoaderCircle class="h-3.5 w-3.5 animate-spin" />MOVING · {job.files} OF {job.filesTotal} FILES</p>
        <div class="mt-2 h-[3px] overflow-hidden rounded-full bg-white/[0.07]"><div class="h-full rounded-full bg-chiral" style="width: {percent}%"></div></div>
      </div>
    {:else if view.moving}
      <p class="micro mt-4 flex items-center gap-2 text-text-dim" aria-live="polite"><LoaderCircle class="h-3.5 w-3.5 animate-spin" />A MOVE IS RUNNING</p>
    {:else if view.canSet}
      <button
        class="micro expo t-hover mt-4 border border-chiral/60 px-3 py-2 font-bold text-chiral transition-colors hover:bg-chiral hover:text-black disabled:opacity-40"
        onclick={pick}
        disabled={busy}
      >{view.root ? 'MOVE TO ANOTHER FOLDER' : 'CHOOSE A FOLDER'}</button>
      <p class="mt-2 text-[12px] leading-relaxed text-text-dim">
        It must be an open folder on a drive that is mounted, outside the vault. On a box with folder types, the box's administrator types it open first.
      </p>
    {:else}
      <p class="mt-3 text-[12px] leading-relaxed text-text-dim">Only the Owner chooses where everyone's files live.</p>
    {/if}

    {#if view.old?.length}
      <p class="micro mt-5 text-text-faint">OLD COPIES A MOVE LEFT BEHIND</p>
      <ul class="mt-2 grid gap-2">
        {#each view.old as path (path)}
          <li class="flex flex-wrap items-center gap-x-4 gap-y-2 border border-hairline px-3 py-2.5">
            <p class="min-w-[12rem] flex-1 break-all font-mono text-[11px] text-text-dim">{path}</p>
            {#if view.canSet}
              <button class="micro expo t-hover shrink-0 border border-hairline px-3 py-2 text-text-dim transition-colors hover:text-white" onclick={() => forget(path)}>STOP LISTING</button>
            {/if}
          </li>
        {/each}
      </ul>
      <p class="mt-2 text-[12px] leading-relaxed text-text-dim">Kept until you remove them from This computer.</p>
    {/if}
  </section>
  <FolderPicker />
{/if}
