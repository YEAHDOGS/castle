<!-- LockedView: Storage > Locked, the Owner's encrypted folder (castled/src/lock.rs, through
     lib/lock-client.js). Set it up, open it with its passphrase, and then everything in it:
     folders, files, adding, opening, saving, renaming, deleting.

     What this keeps to:
     - a passphrase or recovery key is in its own field only until it is sent;
     - files come in only through here, encrypted. Castle's own drop and New stand aside
       (DropZone, TopBar), so nothing meant for Locked lands readable in another folder;
     - leaving the page, or Locked shutting, drops everything it showed. -->
<script>
  import { onMount, tick } from 'svelte';
  import { LockKeyhole, LockKeyholeOpen, LoaderCircle, Folder, File as FileIcon, FileImage, FileVideo, FileAudio, FileText, Upload, FolderPlus, FolderUp, Download, Pencil, Trash2, X, Copy, ShieldCheck, ChevronRight } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';
  import { createLockClient } from '../lib/lock-client.js';
  import { every } from '../lib/poll.svelte.js';
  import { backStep } from '../lib/back.js';
  import { ask } from '../lib/ask.svelte.js';
  import { fmtSize, fmtDate } from '../lib/format.js';
  import { carriesFiles, readDrop, fromPicked, planFolders } from '../lib/dropped.js';
  import { DOOR_LIMIT, MIN_PASSPHRASE, freeName, joinPath, passphraseProblem, viewerOf } from '../lib/locked.js';

  const FIELD = 'expo t-hover h-11 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';
  const MAIN = 'expo t-hover micro flex h-11 w-full items-center justify-center gap-2 bg-chiral font-bold text-black transition-all hover:brightness-110 disabled:opacity-50';
  const TOOL = 'micro expo t-hover flex h-10 items-center gap-2 border border-hairline px-3 text-text-dim transition-colors hover:border-chiral/60 hover:text-white disabled:opacity-40';
  const ROW_BUTTON = 'expo t-hover grid h-9 w-9 shrink-0 place-items-center text-text-dim transition-colors hover:text-white';
  const STATUS_MS = 15_000;
  const TITLES = { new: 'Set up Locked', key: 'Your recovery key', recover: 'Use your recovery key', closed: 'Locked' };

  // One castle, one client: the page is made again when the castle or the account changes.
  const box = store.adapter;
  const lock = createLockClient({ box, onLocked: shut });

  /** loading | off (no answer) | new | key (the recovery key, once) | closed | recover | open */
  let stage = $state('loading');
  let status = $state(null);
  let error = $state('');
  let busy = $state(false);
  let pass = $state('');
  let again = $state('');
  let typedKey = $state('');
  let pending = $state(null);
  let path = $state('');
  let items = $state([]);
  let reading = $state(false);
  let adding = $state(null); // { done, total, name }
  let naming = $state(null); // { path: '' for a new folder, value }
  let viewing = $state(null); // { item, kind, url, text }
  let fileInput = $state(null);
  let folderInput = $state(null);
  let gone = false;

  const trail = $derived(path ? path.split('/') : []);
  const shown = $derived.by(() => {
    const q = store.query.trim().toLowerCase();
    return items.filter((i) => !q || i.name.toLowerCase().includes(q)).sort(store.compareNodes.bind(store));
  });
  const minutesLeft = $derived(status?.unlocked ? Math.max(1, Math.ceil(Math.min(status.idleLeftSecs ?? 0, status.longestLeftSecs ?? 0) / 60)) : 0);

  function clearFields() {
    pass = '';
    again = '';
    typedKey = '';
    error = '';
  }

  function closeView() {
    if (viewing?.url) URL.revokeObjectURL(viewing.url);
    viewing = null;
  }

  /** It is shut here: nothing it showed stays on screen. */
  function shut() {
    if (gone) return;
    closeView();
    items = [];
    path = '';
    naming = null;
    stage = 'closed';
    if (status) status = { ...status, unlocked: false, holds: null };
  }

  async function look() {
    const said = await lock.status();
    if (gone) return;
    const wasOpen = stage === 'open';
    status = said;
    // A box from before the PIN would set Locked up in the old place, the old way: it waits.
    if (said.pinDigits === undefined) {
      stage = 'old';
      return;
    }
    if (said.unlocked) {
      if (!wasOpen) {
        stage = 'open';
        await open('');
      }
    } else if (wasOpen) shut();
    else if (stage === 'loading' || stage === 'off') stage = said.setUp ? 'closed' : 'new';
  }

  /** Runs one thing at a time, its refusal in words beside the form or as a toast. */
  async function run(work, { toast = false } = {}) {
    if (busy) return false;
    busy = true;
    error = '';
    try {
      await work();
      return true;
    } catch (err) {
      const words = err?.message || 'Locked could not do that. Try again.';
      const said = words.charAt(0).toUpperCase() + words.slice(1);
      if (toast) store.toast(said);
      else error = said;
      return false;
    } finally {
      busy = false;
    }
  }

  async function firstLook() {
    stage = 'loading';
    if (!(await run(look))) stage = 'off';
  }

  onMount(() => {
    firstLook();
    return () => {
      gone = true;
      closeView();
      clearFields();
      pending = null;
      items = [];
      lock.wipeMemory();
    };
  });

  // Asking is not using it: this does not keep Locked open.
  $effect(() => {
    if (stage !== 'open') return;
    return every('storage.locked', () => look().catch(() => {}), STATUS_MS);
  });

  $effect(() =>
    backStep(() => {
      if (viewing) closeView();
      else if (naming) naming = null;
      else if (stage === 'recover') toPassphrase();
      else if (stage === 'open' && path) open(trail.slice(0, -1).join('/'));
      else return false;
      return true;
    }),
  );

  // ---- setting up and opening ----

  function begin(e) {
    e.preventDefault();
    const wrong = passphraseProblem(pass, again);
    if (wrong) {
      error = wrong;
      return;
    }
    run(async () => {
      pending = await lock.beginSetup(pass);
      clearFields();
      stage = 'key';
    });
  }

  function confirm(e) {
    e.preventDefault();
    run(async () => {
      try {
        await lock.confirmSetup(pending.pendingId, typedKey.trim());
      } catch (err) {
        if (err.kind === 'setup-expired') {
          pending = null;
          typedKey = '';
          stage = 'new';
        }
        throw err;
      }
      pending = null;
      clearFields();
      stage = 'loading';
      await look();
      if (stage === 'closed') store.toast('Locked is ready. Open it with your passphrase.');
    });
  }

  function unlock(e) {
    e.preventDefault();
    run(async () => {
      const given = pass;
      pass = '';
      const said = await lock.unlock(given);
      if (gone) return;
      status = said;
      stage = 'open';
      await open('');
    });
  }

  function recover(e) {
    e.preventDefault();
    const wrong = passphraseProblem(pass, again);
    if (wrong) {
      error = wrong;
      return;
    }
    run(async () => {
      await lock.recover(typedKey.trim(), pass);
      toPassphrase();
      store.toast('New passphrase set. Open Locked with it.');
    });
  }

  function toPassphrase() {
    clearFields();
    stage = 'closed';
  }

  function toRecovery() {
    clearFields();
    stage = 'recover';
  }

  async function close() {
    shut();
    await run(() => lock.close(), { toast: true });
  }

  async function copyKey() {
    try {
      await navigator.clipboard.writeText(pending.recoveryKey);
      store.toast('Recovery key copied. Keep it somewhere safe, then clear your clipboard.');
    } catch {
      store.toast('Could not copy. Write it down instead.');
    }
  }

  // ---- what is in it ----

  async function open(where) {
    reading = true;
    try {
      const got = await lock.list(where);
      if (gone || stage !== 'open') return;
      if (path !== where && store.query) store.query = '';
      path = where;
      items = got;
      naming = null;
    } catch (err) {
      if (err.kind !== 'locked' && !gone) store.toast(err.message);
    } finally {
      reading = false;
    }
  }

  async function reread() {
    await open(path);
    if (stage === 'open') await look();
  }

  async function add(list) {
    if (!list.length) return;
    if (stage !== 'open') return store.toast('Open Locked first. Nothing was uploaded.');
    if (adding) return store.toast('Files are still going in. Wait for them to finish.');
    const into = path;
    const total = list.length;
    let kept = 0;
    let why = '';
    const taken = new Set(items.map((i) => i.name));
    // What was dropped goes in beside what is there, never over it: a taken name gets a number.
    // A folder keeps one name for everything in it; loose files each get their own.
    const tops = new Map();
    const free = (name) => {
      const made = freeName(name, taken);
      taken.add(made);
      return made;
    };
    const placed = (where) => {
      const [top, ...rest] = where.split('/');
      if (!rest.length) return joinPath(into, free(top));
      return joinPath(into, tops.get(top), ...rest);
    };
    adding = { done: 0, total, name: list[0].file.name };
    try {
      for (const dir of planFolders(list)) {
        const [top, ...rest] = dir.split('/');
        if (!tops.has(top)) tops.set(top, free(top));
        await lock.mkdir(joinPath(into, tops.get(top), ...rest));
      }
      for (const [i, item] of list.entries()) {
        if (gone) return;
        adding = { done: i, total, name: item.file.name };
        if (box.door && item.file.size > DOOR_LIMIT) {
          why = `${item.file.name} is over ${fmtSize(DOOR_LIMIT)}, too large to send through castle.dogs.red. Add it at home or over Tailscale.`;
          continue;
        }
        await lock.upload(placed(item.path), item.file);
        kept += 1;
      }
    } catch (err) {
      why = err.message;
    } finally {
      adding = null;
    }
    if (gone) return;
    if (stage === 'open') await reread().catch(() => {});
    if (kept === total) store.toast(`${kept === 1 ? '1 file is' : `${kept} files are`} locked. The originals are still where they were.`, 7000);
    else store.toast(`${kept} of ${total} went in. ${why}`, 9000);
  }

  function picked(e) {
    const list = fromPicked(e.target.files);
    e.target.value = '';
    add(list);
  }

  // The whole window takes a drop while this page is open, so none can miss and go elsewhere.
  function over(e) {
    if (!carriesFiles(e.dataTransfer)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = stage === 'open' ? 'copy' : 'none';
  }

  function drop(e) {
    if (!carriesFiles(e.dataTransfer)) return;
    e.preventDefault();
    readDrop(e.dataTransfer)
      .then(add)
      .catch(() => store.toast('The dropped files could not be read'));
  }

  async function startNaming(item = null) {
    naming = { path: item?.path || '', value: item?.name || '' };
    await tick();
    const field = document.querySelector('[data-locked-name]');
    field?.focus();
    field?.select();
  }

  async function keepName(e) {
    e.preventDefault();
    const from = naming.path;
    const name = naming.value.trim();
    if (!name || /[/\\]/.test(name)) return store.toast('A name needs some letters, and no slashes');
    const to = joinPath(path, name);
    if (from === to) {
      naming = null;
      return;
    }
    if (await run(() => (from ? lock.rename(from, to) : lock.mkdir(to)), { toast: true })) await reread().catch(() => {});
  }

  async function remove(item) {
    const what = item.kind === 'folder' ? `the folder “${item.name}” and everything in it` : `“${item.name}”`;
    if (!(await ask(`Delete ${what}? Locked has no Trash: this is for good.`, { yes: 'Delete', danger: true }))) return;
    if (await run(() => lock.remove(item.path), { toast: true })) await reread().catch(() => {});
  }

  async function view(item) {
    if (item.kind === 'folder') return open(item.path);
    const kind = viewerOf(item);
    if (!kind) return store.toast('Castle cannot show this file here. Save a copy to open it.');
    await run(
      async () => {
        const { ticket } = await lock.ticket(item.path);
        const { blob } = await lock.openBlob(ticket);
        const text = kind === 'text' ? await blob.text() : '';
        if (gone || stage !== 'open') return;
        closeView();
        viewing = { item, kind, url: kind === 'text' ? '' : URL.createObjectURL(blob), text };
      },
      { toast: true },
    );
  }

  async function save(item) {
    if (!(await ask(`Save a copy of “${item.name}” to this device? The copy is an ordinary file: it is not locked.`, { yes: 'Save' }))) return;
    await run(
      async () => {
        const given = await lock.ticket(item.path, { download: true });
        // Through castle.dogs.red the file stays inside the sealed channel, so it comes through
        // this page; on a direct connection the browser saves it straight to the disk.
        const href = box.door ? URL.createObjectURL((await lock.openBlob(given.ticket, { download: true })).blob) : given.url;
        const a = document.createElement('a');
        a.href = href;
        a.download = item.name;
        a.rel = 'noopener';
        document.body.appendChild(a);
        a.click();
        a.remove();
        if (box.door) setTimeout(() => URL.revokeObjectURL(href), 60_000);
      },
      { toast: true },
    );
  }

  const ICONS = { image: FileImage, video: FileVideo, audio: FileAudio, text: FileText };
  const iconOf = (item) => (item.kind === 'folder' ? Folder : ICONS[viewerOf({ mime: item.mime })] || FileIcon);

  // First, and alone: Escape shuts the file on screen and nothing behind it.
  function onKey(e) {
    if (e.key !== 'Escape' || !viewing) return;
    e.preventDefault();
    e.stopPropagation();
    closeView();
  }
</script>

<svelte:window ondragover={over} ondrop={drop} onkeydowncapture={onKey} />

{#snippet spinner()}{#if busy}<LoaderCircle class="h-4 w-4 animate-spin" strokeWidth={2} />{/if}{/snippet}

{#snippet said()}
  {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}
{/snippet}

{#snippet twice(label, hint = '')}
  <label class="block min-w-0">
    <span class="micro mb-1.5 block text-text-faint">{label}</span>
    <input type="password" bind:value={pass} required autocomplete="new-password" autocapitalize="off" spellcheck="false" class={FIELD} />
    {#if hint}<span class="mt-1.5 block text-[12px] text-text-faint">{hint}</span>{/if}
  </label>
  <label class="block min-w-0">
    <span class="micro mb-1.5 block text-text-faint">AGAIN</span>
    <input type="password" bind:value={again} required autocomplete="new-password" autocapitalize="off" spellcheck="false" class={FIELD} />
  </label>
{/snippet}

{#snippet nameForm(Icon, label, yes)}
  <form class="flex items-center gap-3 px-2 py-1.5" onsubmit={keepName}>
    <Icon class="h-5 w-5 shrink-0 text-chiral" strokeWidth={1.5} />
    <input data-locked-name bind:value={naming.value} placeholder={label} aria-label={label} autocomplete="off" class="{FIELD} max-w-sm" />
    <button type="submit" class={TOOL} disabled={busy}>{yes}</button>
    <button type="button" class={ROW_BUTTON} aria-label="Cancel" onclick={() => (naming = null)}><X class="h-4 w-4" /></button>
  </form>
{/snippet}

<div class="flex min-h-0 flex-1 flex-col" data-locked={stage}>
  {#if stage === 'loading'}
    <div class="grid flex-1 place-items-center" role="status" aria-label="Opening Locked"><LoaderCircle class="h-6 w-6 animate-spin text-chiral" strokeWidth={2} /></div>
  {:else if stage === 'off'}
    <div class="grid flex-1 place-items-center p-8 text-center">
      <div class="max-w-sm">
        <LockKeyhole class="mx-auto h-8 w-8 text-text-faint" strokeWidth={1.5} />
        <p class="mt-3 text-[15px] font-semibold text-white">Locked cannot be reached</p>
        <p class="mt-1 text-[13px] leading-relaxed text-text-dim">{error}</p>
        <button class="{TOOL} mx-auto mt-4" onclick={firstLook}>TRY AGAIN</button>
      </div>
    </div>
  {:else if stage === 'old'}
    <div class="grid flex-1 place-items-center p-8 text-center">
      <div class="max-w-sm">
        <LockKeyhole class="mx-auto h-8 w-8 text-chiral" strokeWidth={1.5} />
        <p class="mt-3 text-[15px] font-semibold text-white">Locked comes with your box's next update</p>
        <p class="mt-1 text-[13px] leading-relaxed text-text-dim">Your castle computer needs the newest Castle first. After that you set your PIN here.</p>
        <button class="{TOOL} mx-auto mt-4" onclick={firstLook}>LOOK AGAIN</button>
      </div>
    </div>
  {:else if stage !== 'open'}
    <div class="min-h-0 flex-1 overflow-y-auto px-4 py-6 md:px-6 md:py-10">
      <div class="mx-auto grid w-full max-w-4xl gap-6 lg:grid-cols-2 lg:gap-10">
        <div class="min-w-0 space-y-4">
          <LockKeyhole class="h-9 w-9 text-chiral" strokeWidth={1.25} />
          <h1 class="text-[22px] font-semibold text-white">{TITLES[stage]}</h1>
          {#if stage === 'key'}
            <p class="text-[13px] leading-relaxed text-text-dim">This is the only other way in if you forget your passphrase. It is shown once, now, and kept nowhere. Write it on paper or put it in a password manager, then type it back.</p>
            <p class="text-[13px] leading-relaxed text-system">Lose both the passphrase and this key, and what is in Locked is gone for good. Nobody can reset it.</p>
          {:else}
            <ul class="space-y-2.5 text-[13px] leading-relaxed text-text-dim">
              <li class="flex gap-2.5"><ShieldCheck class="mt-0.5 h-4 w-4 shrink-0 text-live" strokeWidth={1.75} /><span>Names, folders and contents are encrypted on your castle's drive. Nobody else with an account here can open it, admins included.</span></li>
              <li class="flex gap-2.5"><ShieldCheck class="mt-0.5 h-4 w-4 shrink-0 text-live" strokeWidth={1.75} /><span>While it is shut, someone who took the drive would need your passphrase or recovery key.</span></li>
              <li class="flex gap-2.5"><LockKeyholeOpen class="mt-0.5 h-4 w-4 shrink-0 text-system" strokeWidth={1.75} /><span>While it is open, the castle computer itself holds the key. Whoever fully controls that computer could read it then, so shut it when you are done.</span></li>
            </ul>
          {/if}
        </div>

        {#if stage === 'new'}
          <form class="hud-corners glass min-w-0 space-y-4 p-5" onsubmit={begin}>
            {@render twice('PASSPHRASE', `At least ${MIN_PASSPHRASE} characters. Four or five random words is far stronger. Do not reuse your sign-in password.`)}
            {@render said()}
            <button type="submit" disabled={busy} class={MAIN}>{@render spinner()}NEXT: YOUR RECOVERY KEY</button>
          </form>
        {:else if stage === 'key'}
          <form class="hud-corners glass min-w-0 space-y-4 p-5" onsubmit={confirm}>
            <div>
              <p class="micro mb-1.5 text-text-faint">RECOVERY KEY</p>
              <p class="break-words border border-chiral/40 bg-black/40 p-3 font-mono text-[15px] leading-relaxed text-white" data-selectable data-recovery-key>{pending?.recoveryKey}</p>
              <button type="button" class="{TOOL} mt-2" onclick={copyKey}><Copy class="h-3.5 w-3.5" />COPY</button>
            </div>
            <label class="block min-w-0">
              <span class="micro mb-1.5 block text-text-faint">TYPE IT BACK</span>
              <input type="text" bind:value={typedKey} required autocomplete="off" autocapitalize="off" spellcheck="false" class="{FIELD} font-mono" />
            </label>
            {@render said()}
            <button type="submit" disabled={busy} class={MAIN}>{@render spinner()}I HAVE KEPT IT SAFE</button>
          </form>
        {:else if stage === 'recover'}
          <form class="hud-corners glass min-w-0 space-y-4 p-5" onsubmit={recover}>
            <label class="block min-w-0">
              <span class="micro mb-1.5 block text-text-faint">RECOVERY KEY</span>
              <input type="text" bind:value={typedKey} required autocomplete="off" autocapitalize="off" spellcheck="false" class="{FIELD} font-mono" />
            </label>
            {@render twice('NEW PASSPHRASE')}
            {@render said()}
            <button type="submit" disabled={busy} class={MAIN}>{@render spinner()}SET THE NEW PASSPHRASE</button>
            <button type="button" class="micro w-full py-2 text-text-faint hover:text-white" onclick={toPassphrase}>BACK</button>
          </form>
        {:else}
          <form class="hud-corners glass min-w-0 space-y-4 p-5" onsubmit={unlock}>
            <label class="block min-w-0">
              <span class="micro mb-1.5 block text-text-faint">PASSPHRASE</span>
              <input type="password" bind:value={pass} required autocomplete="current-password" autocapitalize="off" spellcheck="false" class={FIELD} />
            </label>
            {@render said()}
            <button type="submit" disabled={busy} class={MAIN}>{@render spinner()}OPEN</button>
            <button type="button" class="micro w-full py-2 text-text-faint hover:text-white" onclick={toRecovery}>FORGOT IT? USE YOUR RECOVERY KEY</button>
          </form>
        {/if}
      </div>
    </div>
  {:else}
    <nav class="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-hairline-faint px-4 py-2.5 md:px-6" aria-label="Breadcrumb">
      {#each ['Locked', ...trail] as name, i (i)}
        {@const last = i === trail.length}
        {#if i > 0}<ChevronRight class="h-3.5 w-3.5 shrink-0 text-text-faint" strokeWidth={1.75} />{/if}
        <button class="expo t-hover micro whitespace-nowrap px-1 py-0.5 {last ? 'text-chiral' : 'text-text-dim hover:text-white'}" disabled={last} aria-current={last ? 'page' : undefined} onclick={() => open(trail.slice(0, i).join('/'))}>{name}</button>
      {/each}
    </nav>
    <div class="flex shrink-0 flex-wrap items-center gap-2 border-b border-hairline-faint px-4 py-2.5 md:px-6">
      <button class="{TOOL} border-chiral/60 text-chiral" onclick={() => fileInput?.click()} disabled={!!adding}><Upload class="h-4 w-4" strokeWidth={1.75} />ADD FILES</button>
      <button class={TOOL} onclick={() => folderInput?.click()} disabled={!!adding}><FolderUp class="h-4 w-4" strokeWidth={1.75} /><span class="max-sm:sr-only">ADD A FOLDER</span></button>
      <button class={TOOL} onclick={() => startNaming()}><FolderPlus class="h-4 w-4" strokeWidth={1.75} /><span class="max-sm:sr-only">NEW FOLDER</span></button>
      <button class="{TOOL} ml-auto" onclick={close} title="Shut Locked on this device"><LockKeyhole class="h-4 w-4" strokeWidth={1.75} />LOCK NOW</button>
      <p class="w-full truncate text-[12px] text-text-faint" role="status">
        {#if adding}Encrypting {adding.done + 1} of {adding.total}: {adding.name}
        {:else if status?.holds}{status.holds.files} {status.holds.files === 1 ? 'file' : 'files'} locked · {fmtSize(status.holds.bytes)} · shuts by itself in {minutesLeft} min{/if}
      </p>
      <input bind:this={fileInput} type="file" multiple class="hidden" onchange={picked} />
      <input bind:this={folderInput} type="file" webkitdirectory class="hidden" onchange={picked} />
    </div>

    <div class="min-h-0 flex-1 overflow-y-auto px-2 py-2 md:px-4" aria-busy={reading}>
      {#if naming && !naming.path}{@render nameForm(Folder, 'Folder name', 'MAKE')}{/if}
      {#each shown as item (item.path)}
        {@const Icon = iconOf(item)}
        {#if naming?.path === item.path}
          {@render nameForm(Icon, 'New name', 'RENAME')}
        {:else}
          <div class="flex items-center gap-1 border-b border-hairline-faint transition-colors hover:bg-white/[0.03]">
            <button class="flex min-w-0 flex-1 items-center gap-3 px-2 py-3 text-left" onclick={() => view(item)}>
              <Icon class="h-5 w-5 shrink-0 {item.kind === 'folder' ? 'text-chiral' : 'text-text-dim'}" strokeWidth={1.5} />
              <span class="min-w-0 flex-1 truncate text-[14px] text-white">{item.name}</span>
              <span class="hidden w-24 shrink-0 text-right text-[12px] text-text-faint sm:block">{item.kind === 'folder' ? '' : fmtSize(item.size)}</span>
              <span class="hidden w-32 shrink-0 text-right text-[12px] text-text-faint md:block">{fmtDate(item.modified)}</span>
            </button>
            {#if item.kind === 'file'}<button class={ROW_BUTTON} title="Save a copy" aria-label={`Save a copy of ${item.name}`} onclick={() => save(item)}><Download class="h-4 w-4" strokeWidth={1.75} /></button>{/if}
            <button class={ROW_BUTTON} title="Rename" aria-label={`Rename ${item.name}`} onclick={() => startNaming(item)}><Pencil class="h-4 w-4" strokeWidth={1.75} /></button>
            <button class={ROW_BUTTON} title="Delete" aria-label={`Delete ${item.name}`} onclick={() => remove(item)}><Trash2 class="h-4 w-4" strokeWidth={1.75} /></button>
          </div>
        {/if}
      {:else}
        {#if !reading && !naming}
          <div class="grid place-items-center px-6 py-16 text-center">
            <LockKeyhole class="h-9 w-9 text-text-faint" strokeWidth={1.25} />
            <p class="mt-3 text-[15px] font-semibold text-white">{store.query ? 'Nothing here by that name' : path ? 'This folder is empty' : 'Nothing is locked yet'}</p>
            {#if !store.query}<p class="mt-1 max-w-sm text-[13px] leading-relaxed text-text-dim">Drop files here, or add them above. A locked copy is made; the original stays where it is until you delete it yourself.</p>{/if}
          </div>
        {/if}
      {/each}
    </div>
  {/if}
</div>

{#if viewing}
  <div class="fixed inset-0 z-[70] flex flex-col bg-black/95" role="dialog" aria-modal="true" aria-label={viewing.item.name}>
    <div class="flex shrink-0 items-center gap-2 px-4 py-3">
      <LockKeyhole class="h-4 w-4 shrink-0 text-chiral" strokeWidth={1.75} />
      <p class="min-w-0 flex-1 truncate text-[14px] text-white">{viewing.item.name}</p>
      <button class={ROW_BUTTON} aria-label="Close" onclick={closeView}><X class="h-5 w-5" /></button>
    </div>
    <div class="grid min-h-0 flex-1 place-items-center overflow-auto p-4">
      {#if viewing.kind === 'image'}
        <img src={viewing.url} alt={viewing.item.name} class="max-h-full max-w-full object-contain" />
      {:else if viewing.kind === 'video'}
        <!-- svelte-ignore a11y_media_has_caption -->
        <video src={viewing.url} controls autoplay class="max-h-full max-w-full"></video>
      {:else if viewing.kind === 'audio'}
        <audio src={viewing.url} controls autoplay class="w-full max-w-lg"></audio>
      {:else}
        <pre class="max-h-full w-full max-w-4xl overflow-auto whitespace-pre-wrap break-words text-[13px] leading-relaxed text-white">{viewing.text}</pre>
      {/if}
    </div>
  </div>
{/if}
