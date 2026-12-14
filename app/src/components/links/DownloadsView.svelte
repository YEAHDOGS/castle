<!-- DownloadsView: Links and Downloads > Downloads (castled/src/downloads.rs). The box downloads
     over its own connection, or through Mullvad (castle-net) when asked.

     Paste one address or many: the box reads them with nothing sent anywhere (where from, the
     name and kind, a size when the name says one, how long at the speeds it measured).
     "Ask the server" asks for the real size without downloading; archive.org also lists the
     item's other formats. Then Download: where on the box, which way out, what if Mullvad
     is down, everything in one zip, and what to do with each file once it is in.

     Below, every download, live: how far, how fast, how long to go, and what to do with it
     (pause, carry on, cancel, send it to this device, zip it, convert it). -->
<script>
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Download, Search, LoaderCircle, FolderOpen, ShieldCheck, Globe, Pause, Play, X, RotateCcw, Trash2, Smartphone, FileArchive, CircleAlert, Gauge, Info, ChevronDown, Puzzle } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { shell } from '../../lib/shell.svelte.js';
  import { hostId, hostPath } from '../../lib/computer.js';
  import FolderPicker from '../FolderPicker.svelte';

  let { source, incoming = '', onincoming = () => {} } = $props();

  const CONVERTS = [
    { id: '', label: 'Keep as it is' },
    { id: 'mp3', label: 'Also make an MP3' },
    { id: 'm4a', label: 'Also make an M4A' },
    { id: 'wav', label: 'Also make a WAV' },
    { id: 'mp4', label: 'Also make an MP4' },
  ];
  const DEST_KEY = 'castle.downloads.dest';
  const STATE_WORDS = { queued: 'WAITING', waiting: 'WAITING FOR MULLVAD', running: 'DOWNLOADING', paused: 'PAUSED', finishing: 'FINISHING', done: 'DONE', failed: 'FAILED', canceled: 'CANCELED' };
  const INPUT = 'w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';

  let text = $state('');
  let looks = $state([]);
  let reading = $state(false);
  let checking = $state({}); // url -> true while the server is asked
  let route = $state('home');
  let ifDown = $state('wait');
  let dest = $state(readDest());
  let bundle = $state(false);
  let bundleName = $state('');
  let convert = $state('');
  let pack = $state(''); // '', 'archive', 'compress'
  let starting = $state(false);
  let overview = $state(null);
  let problem = $state('');
  let testing = $state('');
  let openOptions = $state({}); // url -> show the other formats

  const tunnel = $derived(overview?.tunnel || null);
  const speeds = $derived(overview?.speeds || {});
  const jobs = $derived(overview?.jobs || []);
  const usable = $derived(looks.filter((l) => !l.problem));
  const knownSize = $derived(usable.reduce((sum, l) => sum + (l.size || 0), 0));
  const allSized = $derived(usable.length > 0 && usable.every((l) => l.size));

  function readDest() {
    try {
      return JSON.parse(localStorage.getItem(DEST_KEY) || 'null');
    } catch {
      return null;
    }
  }

  function size(bytes) {
    if (bytes == null) return '?';
    const units = ['B', 'KB', 'MB', 'GB', 'TB'];
    let v = bytes;
    let u = 0;
    while (v >= 1024 && u < units.length - 1) {
      v /= 1024;
      u += 1;
    }
    return `${u ? v.toFixed(v < 10 ? 2 : 1) : v} ${units[u]}`;
  }
  const rate = (bps) => (bps ? `${size(bps)}/s · ${((bps * 8) / 1e6).toFixed(bps * 8 < 1e7 ? 1 : 0)} Mbit/s` : '');
  function eta(secs) {
    if (secs == null || !isFinite(secs)) return '';
    const s = Math.max(1, Math.round(secs));
    if (s < 60) return `${s} s`;
    if (s < 3600) return `${Math.floor(s / 60)} min ${s % 60} s`;
    return `${Math.floor(s / 3600)} h ${Math.floor(s / 60) % 60} min`;
  }
  const sizeFrom = { name: 'from its name', magnet: 'from the magnet link', server: 'the server said', torrent: 'from the torrent', 'archive.org': 'the Archive said' };
  const when = (ms) => new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });

  async function read(from = text) {
    if (!from.trim() || !source?.downloadsLook) return;
    reading = true;
    try {
      looks = await source.downloadsLook(from);
      if (!looks.length) store.toast('No web address in that');
    } catch (err) {
      store.toast(err?.message || 'The links could not be read');
    } finally {
      reading = false;
    }
  }

  async function askServer(look) {
    checking = { ...checking, [look.url]: true };
    try {
      const fresh = await source.downloadsCheck(look.url, route === 'mullvad' && tunnel?.up ? 'mullvad' : 'home');
      looks = looks.map((l) => (l.url === look.url ? fresh : l));
    } catch (err) {
      store.toast(err?.message || 'The server could not be asked');
    } finally {
      const { [look.url]: _, ...rest } = checking;
      checking = rest;
    }
  }

  /** Swaps an address for another format of the same thing (archive.org). */
  async function useOption(look, option) {
    const fresh = await source.downloadsLook(option.url);
    if (fresh[0]) looks = looks.map((l) => (l.url === look.url ? { ...fresh[0], size: option.size ?? fresh[0].size, sizeFrom: option.size ? 'archive.org' : fresh[0].sizeFrom } : l));
    text = text.replace(look.url, option.url);
  }

  function chooseDest() {
    store.picker = {
      mode: 'download',
      ids: [],
      start: dest?.id || null,
      onpick: (id) => {
        dest = { id, path: hostPath(id) };
        try {
          localStorage.setItem(DEST_KEY, JSON.stringify(dest));
        } catch {
          /* remembered for this visit only */
        }
      },
    };
  }

  async function start() {
    if (!usable.length) return;
    if (!dest) return chooseDest();
    starting = true;
    try {
      await source.downloadsStart({
        urls: usable.map((l) => l.url),
        dest: dest.path,
        route,
        ifDown,
        bundle: bundle ? bundleName.trim() || `Downloads ${new Date().toISOString().slice(0, 10)}` : '',
        after: { convert, archive: pack === 'archive', compress: pack === 'compress' },
      });
      store.toast(usable.length === 1 ? 'Downloading on the box' : `Downloading ${usable.length} files on the box`);
      text = '';
      looks = [];
    } catch (err) {
      store.toast(err?.message || 'The download could not start');
    } finally {
      starting = false;
    }
  }

  async function act(job, item, action, to = '') {
    try {
      await source.downloadsAct(job.id, item?.id || '', action, to);
    } catch (err) {
      store.toast(err?.message || 'The box could not do that');
    }
  }

  async function sendHere(item) {
    try {
      const link = await store.adapter.downloadLink([hostId(item.path)]);
      store.adapter.saveLink(link);
    } catch (err) {
      store.toast(err?.message || 'It could not be sent to this device');
    }
  }

  async function speedTest(way) {
    testing = way;
    try {
      const { bytesPerSecond } = await source.downloadsSpeedTest(way);
      store.toast(`${way === 'mullvad' ? 'Through Mullvad' : 'Home connection'}: ${rate(bytesPerSecond)}`);
    } catch (err) {
      store.toast(err?.message || 'The speed test did not work');
    } finally {
      testing = '';
    }
  }

  const jobGot = (job) => job.items.reduce((s, i) => s + (i.got || 0), 0);
  const jobSize = (job) => (job.items.every((i) => i.size) ? job.items.reduce((s, i) => s + i.size, 0) : null);
  const jobSpeed = (job) => job.items.reduce((s, i) => s + (i.state === 'running' ? i.speed || 0 : 0), 0);
  const settled = (state) => state === 'done' || state === 'failed' || state === 'canceled';
  const pct = (got, total) => (total ? Math.min(100, (got / total) * 100) : 0);

  // Something shared to Castle, sent here to download.
  $effect(() => {
    const shared = incoming;
    if (!shared) return;
    untrack(() => {
      text = shared;
      onincoming();
      read(shared);
    });
  });

  // Every download, live: the list, then each change as it happens.
  $effect(() => {
    const from = source;
    if (!from?.downloads) return;
    const controller = new AbortController();
    untrack(async () => {
      try {
        overview = await from.downloads();
        // Nothing chosen yet on this device: the person's own open Downloads folder on the box.
        if (!dest && overview.defaultDest) dest = { id: hostId(overview.defaultDest), path: overview.defaultDest };
        problem = '';
      } catch (err) {
        problem = err?.message || 'Downloads could not be read';
      }
      let live = true;
      while (!controller.signal.aborted && typeof from.followDownloads === 'function') {
        try {
          if (live) live = (await from.followDownloads((next) => (overview = next), controller.signal)) !== 'off';
          // No live line (a self-hosted castle through castle.dogs.red): the list, every 20 s.
          else overview = await from.downloads();
        } catch {
          /* the line dropped: follow again shortly */
        }
        await new Promise((done) => setTimeout(done, live ? 3000 : 20_000));
      }
    });
    return () => controller.abort();
  });
</script>

<FolderPicker />

{#if !source?.downloadsLook}
  <p class="glass p-4 text-[13px] text-text-dim">Downloads run on a real box: connect one to use them. The demo cannot download.</p>
{:else}
  <!-- ---------------- paste ---------------- -->
  <div class="glass p-4">
    <textarea
      bind:value={text}
      rows="3"
      spellcheck="false"
      autocapitalize="off"
      class="{INPUT} resize-y py-2.5 font-mono text-[12.5px]"
      placeholder="Paste one link or many (one per line). Nothing is sent anywhere until you ask."
      aria-label="Links to download"
      onpaste={() => setTimeout(() => read(text), 0)}
    ></textarea>
    <div class="mt-2 flex flex-wrap items-center gap-2">
      <button class="micro expo t-hover flex h-10 items-center gap-2 border border-hairline px-3 text-white hover:border-chiral/60 disabled:opacity-40" onclick={() => read()} disabled={reading || !text.trim()}>
        {#if reading}<LoaderCircle class="h-3.5 w-3.5 animate-spin" />{:else}<Search class="h-3.5 w-3.5" />{/if}READ THE LINKS
      </button>
      <span class="text-[12px] text-text-faint">Read from the address alone: no server is asked.</span>
    </div>
  </div>

  {#if looks.length}
    <div class="mt-3 grid gap-2" in:fly={{ y: 8, duration: 160 }}>
      {#each looks as look (look.url)}
        <article class="glass p-4">
          <div class="flex items-start gap-3">
            <div class="min-w-0 flex-1">
              <p class="break-words text-[15px] font-semibold text-white">{look.name || look.url}</p>
              <p class="micro mt-1 text-text-faint">
                {(look.site || look.host || '').toUpperCase()}{look.kind ? ` · ${look.kind.toUpperCase()}` : ''}{look.ext ? ` · .${look.ext.toUpperCase()}` : ''}{look.checked ? ' · ASKED THE SERVER' : ' · NOTHING SENT'}
              </p>
            </div>
            {#if !look.problem && look.kind !== 'magnet'}
              <button class="micro expo t-hover flex h-9 shrink-0 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white disabled:opacity-40" onclick={() => askServer(look)} disabled={checking[look.url]} title="Asks the server for the real size and type, without downloading the file">
                {#if checking[look.url]}<LoaderCircle class="h-3.5 w-3.5 animate-spin" />{:else}<Info class="h-3.5 w-3.5" />{/if}ASK THE SERVER
              </button>
            {/if}
          </div>
          <dl class="mt-3 grid grid-cols-2 gap-x-4 gap-y-1.5 text-[13px] sm:grid-cols-4">
            <div><dt class="micro text-text-faint">SIZE</dt><dd class="text-white">{look.size ? size(look.size) : 'Not known yet'}{#if look.size}<span class="text-text-faint"> · {sizeFrom[look.sizeFrom] || look.sizeFrom}</span>{/if}</dd></div>
            <div><dt class="micro text-text-faint">HOME CONNECTION</dt><dd class="text-white">{look.etaHome ? eta(look.etaHome) : look.size ? 'Speed not measured' : '—'}</dd></div>
            <div><dt class="micro text-text-faint">THROUGH MULLVAD</dt><dd class="text-white">{look.etaMullvad ? eta(look.etaMullvad) : look.size ? 'Speed not measured' : '—'}</dd></div>
            <div>
              <dt class="micro text-text-faint">RESUMES</dt>
              <dd class="text-white">{look.resumable == null ? 'Ask the server' : look.resumable ? 'Yes, if the line drops' : 'No: starts over'}</dd>
            </div>
          </dl>
          {#if look.problem}<p class="mt-3 flex gap-2 text-[13px] text-chiral"><CircleAlert class="mt-0.5 h-4 w-4 shrink-0" />{look.problem}</p>{/if}
          {#if look.kind === 'magnet' || look.kind === 'torrent'}
            <button class="micro mt-2 flex items-center gap-1.5 text-bridge hover:text-white" onclick={() => shell.openWith('settings', { group: 'addons' })}><Puzzle class="h-3.5 w-3.5" />QBITTORRENT IN SETTINGS > ADD-ONS</button>
          {/if}
          {#each look.notes as note (note)}<p class="mt-2 text-[12.5px] leading-relaxed text-text-dim">{note}</p>{/each}
          {#if look.mime || look.modified}<p class="micro mt-2 text-text-faint">{look.mime}{look.modified ? ` · CHANGED ${look.modified}` : ''}</p>{/if}
          {#if look.options?.length}
            <button class="micro mt-3 flex items-center gap-1.5 text-bridge hover:text-white" onclick={() => (openOptions = { ...openOptions, [look.url]: !openOptions[look.url] })}>
              <ChevronDown class="h-3.5 w-3.5 {openOptions[look.url] ? 'rotate-180' : ''}" />{look.filesTotal} FILES IN THIS ITEM: CHOOSE ANOTHER FORMAT
            </button>
            {#if openOptions[look.url]}
              <ul class="mt-2 max-h-64 overflow-y-auto border border-hairline-faint">
                {#each look.options as option (option.url)}
                  <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-1.5 text-[12.5px] last:border-0">
                    <span class="min-w-0 flex-1 truncate text-white" title={option.name}>{option.name}</span>
                    <span class="shrink-0 text-text-faint">{option.format}</span>
                    <span class="w-20 shrink-0 text-right tabular-nums text-text-dim">{option.size ? size(option.size) : ''}</span>
                    <button class="micro shrink-0 text-chiral hover:text-white" onclick={() => useOption(look, option)}>USE</button>
                  </li>
                {/each}
              </ul>
            {/if}
          {/if}
          {#if look.files?.length}
            <ul class="mt-3 max-h-48 overflow-y-auto border border-hairline-faint">
              {#each look.files as file, i (i)}
                <li class="flex gap-3 border-b border-hairline-faint px-3 py-1 text-[12px] last:border-0"><span class="min-w-0 flex-1 truncate text-white/80">{file.name}</span><span class="tabular-nums text-text-faint">{file.size ? size(file.size) : ''}</span></li>
              {/each}
            </ul>
          {/if}
        </article>
      {/each}
    </div>

    <!-- ---------------- how to download ---------------- -->
    {#if usable.length}
      <div class="glass mt-3 grid gap-4 p-4 lg:grid-cols-2">
        <div class="grid content-start gap-3">
          <div>
            <p class="micro mb-1.5 text-text-faint">WHERE ON THE BOX</p>
            <button class="flex h-11 w-full items-center gap-2 border border-hairline px-3 text-left text-[13px] text-white hover:border-chiral/60" onclick={chooseDest}>
              <FolderOpen class="h-4 w-4 shrink-0 text-bridge" /><span class="min-w-0 flex-1 truncate">{dest?.path ? (dest.path === overview?.defaultDest ? `Your Downloads · ${dest.path}` : dest.path) : 'Choose a folder'}</span>
            </button>
          </div>
          <div>
            <p class="micro mb-1.5 text-text-faint">WAY OUT</p>
            <div class="grid grid-cols-2 gap-2">
              <button class="flex h-11 items-center gap-2 border px-3 text-[13px] {route === 'home' ? 'border-chiral/60 text-white' : 'border-hairline text-text-dim'}" onclick={() => (route = 'home')}><Globe class="h-4 w-4" />Home connection</button>
              <button class="flex h-11 items-center gap-2 border px-3 text-[13px] disabled:opacity-40 {route === 'mullvad' ? 'border-chiral/60 text-white' : 'border-hairline text-text-dim'}" onclick={() => (route = 'mullvad')} disabled={!tunnel?.setUp} title={tunnel?.setUp ? '' : 'Sign in to Mullvad first (Mullvad, in the list on the left)'}>
                <ShieldCheck class="h-4 w-4" />Mullvad{tunnel?.up ? '' : tunnel?.setUp ? ' (down)' : ''}
              </button>
            </div>
            {#if route === 'mullvad'}
              <p class="micro mb-1.5 mt-3 text-text-faint">IF MULLVAD IS DOWN</p>
              <div class="grid grid-cols-2 gap-2">
                <button class="h-10 border px-3 text-[12.5px] {ifDown === 'wait' ? 'border-chiral/60 text-white' : 'border-hairline text-text-dim'}" onclick={() => (ifDown = 'wait')}>Wait for Mullvad</button>
                <button class="h-10 border px-3 text-[12.5px] {ifDown === 'home' ? 'border-chiral/60 text-white' : 'border-hairline text-text-dim'}" onclick={() => (ifDown = 'home')}>Use the home connection</button>
              </div>
            {/if}
          </div>
        </div>
        <div class="grid content-start gap-3">
          {#if usable.length > 1}
            <label class="flex items-center gap-2 text-[13px] text-white"><input type="checkbox" bind:checked={bundle} class="accent-[var(--color-chiral)]" />Zip everything into one file</label>
            {#if bundle}<input bind:value={bundleName} class="{INPUT} h-10" placeholder="Name of the zip" aria-label="Name of the zip" />{/if}
          {/if}
          {#if overview?.convert}
            <label class="grid gap-1.5">
              <span class="micro text-text-faint">SONGS AND VIDEOS, ONCE IN</span>
              <select bind:value={convert} class="{INPUT} h-10 bg-panel-solid">
                {#each CONVERTS as c (c.id)}<option value={c.id}>{c.label}</option>{/each}
              </select>
            </label>
          {/if}
          {#if !bundle}
            <label class="grid gap-1.5">
              <span class="micro text-text-faint">EACH FILE, ONCE IN</span>
              <select bind:value={pack} class="{INPUT} h-10 bg-panel-solid">
                <option value="">Leave it as it is</option>
                <option value="archive">Zip it (as it is)</option>
                <option value="compress">Compress it (smaller zip)</option>
              </select>
            </label>
          {/if}
          <button class="micro expo t-hover mt-1 flex h-12 items-center justify-center gap-2 bg-chiral font-bold text-black disabled:opacity-40" onclick={start} disabled={starting}>
            {#if starting}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Download class="h-4 w-4" />{/if}
            {dest ? `DOWNLOAD ${usable.length === 1 ? 'IT' : `ALL ${usable.length}`}` : 'CHOOSE WHERE, THEN DOWNLOAD'}
          </button>
          {#if allSized}<p class="micro text-center text-text-faint">{size(knownSize)} IN ALL</p>{/if}
        </div>
      </div>
    {/if}
  {/if}

  <!-- ---------------- speeds ---------------- -->
  <div class="glass mt-3 flex flex-wrap items-center gap-x-5 gap-y-2 p-4 text-[13px]">
    <Gauge class="h-4 w-4 text-text-faint" />
    <span class="text-text-dim">Home: <span class="text-white">{speeds.home ? rate(speeds.home) : 'not measured'}</span></span>
    <span class="text-text-dim">Mullvad: <span class="text-white">{speeds.mullvad ? rate(speeds.mullvad) : 'not measured'}</span></span>
    <span class="flex-1"></span>
    <button class="micro expo t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white disabled:opacity-40" onclick={() => speedTest('home')} disabled={!!testing}>
      {#if testing === 'home'}<LoaderCircle class="h-3.5 w-3.5 animate-spin" />{/if}TEST HOME
    </button>
    <button class="micro expo t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white disabled:opacity-40" onclick={() => speedTest('mullvad')} disabled={!!testing || !tunnel?.up}>
      {#if testing === 'mullvad'}<LoaderCircle class="h-3.5 w-3.5 animate-spin" />{/if}TEST MULLVAD
    </button>
  </div>

  <!-- ---------------- downloads ---------------- -->
  {#if problem}
    <p class="glass mt-3 p-4 text-[13px] text-chiral">{problem}</p>
  {:else if overview && !jobs.length}
    <p class="glass mt-3 p-4 text-[13px] text-text-dim">Nothing downloaded yet. Downloads continue on the box when you close the app.</p>
  {/if}
  <div class="mt-3 grid gap-2">
    {#each jobs as job (job.id)}
      {@const total = jobSize(job)}
      {@const got = jobGot(job)}
      {@const speed = jobSpeed(job)}
      <article class="glass p-4">
        <div class="flex flex-wrap items-baseline gap-x-3 gap-y-1">
          <p class="micro {job.state === 'failed' ? 'text-red-400' : job.state === 'done' ? 'text-live' : 'text-chiral'}">{STATE_WORDS[job.state] || job.state.toUpperCase()}</p>
          <p class="micro text-text-faint">{job.items.length} {job.items.length === 1 ? 'FILE' : 'FILES'} · {job.route === 'mullvad' ? 'MULLVAD' : 'HOME'} · {job.person.toUpperCase()}{job.device ? ` · ${job.device.toUpperCase()}` : ''} · {when(job.created).toUpperCase()}</p>
          <span class="flex-1"></span>
          {#if !settled(job.state)}
            <button class="text-text-dim hover:text-white" title="Pause all" onclick={() => act(job, null, 'pause')}><Pause class="h-4 w-4" /></button>
            <button class="text-text-dim hover:text-white" title="Carry on" onclick={() => act(job, null, 'resume')}><Play class="h-4 w-4" /></button>
            <button class="text-text-dim hover:text-red-400" title="Cancel all" onclick={() => act(job, null, 'cancel')}><X class="h-4 w-4" /></button>
          {:else}
            <button class="text-text-dim hover:text-white" title="Forget this download (finished files stay)" onclick={() => act(job, null, 'remove')}><Trash2 class="h-4 w-4" /></button>
          {/if}
        </div>
        <p class="mt-1 truncate text-[12px] text-text-faint" title={job.dest}>{job.result || job.dest}{job.bundle && !job.result ? ` → ${job.bundle}` : ''}</p>
        {#if !settled(job.state) && (total || got)}
          <div class="mt-2 h-1.5 w-full bg-white/10"><div class="h-full bg-[var(--color-chiral)] transition-[width] duration-500" style="width:{pct(got, total)}%"></div></div>
          <p class="micro mt-1 text-text-faint">
            {size(got)}{total ? ` OF ${size(total)}` : ''}{speed ? ` · ${rate(speed).toUpperCase()}` : ''}{total && speed ? ` · ${eta((total - got) / speed).toUpperCase()} LEFT` : ''}
          </p>
        {/if}
        {#if job.note}<p class="mt-2 text-[12.5px] text-chiral">{job.note}</p>{/if}
        <ul class="mt-2">
          {#each job.items as item (item.id)}
            <li class="border-t border-hairline-faint py-2 first:border-0">
              <div class="flex items-center gap-2">
                <p class="min-w-0 flex-1 truncate text-[13px] text-white" title={item.path || item.url}>{item.name}</p>
                <span class="micro shrink-0 {item.state === 'failed' ? 'text-red-400' : item.state === 'done' ? 'text-live' : 'text-text-faint'}">{STATE_WORDS[item.state] || item.state}</span>
                {#if item.state === 'running' || item.state === 'queued' || item.state === 'waiting'}
                  <button class="text-text-dim hover:text-white" title="Pause" onclick={() => act(job, item, 'pause')}><Pause class="h-3.5 w-3.5" /></button>
                  <button class="text-text-dim hover:text-red-400" title="Cancel" onclick={() => act(job, item, 'cancel')}><X class="h-3.5 w-3.5" /></button>
                {:else if item.state === 'paused'}
                  <button class="text-text-dim hover:text-white" title="Carry on" onclick={() => act(job, item, 'resume')}><Play class="h-3.5 w-3.5" /></button>
                {:else if item.state === 'failed' || item.state === 'canceled'}
                  <button class="text-text-dim hover:text-white" title="Try again" onclick={() => act(job, item, 'retry')}><RotateCcw class="h-3.5 w-3.5" /></button>
                {:else if item.state === 'done' && !job.bundle}
                  <button class="text-text-dim hover:text-white" title="Send it to this device" onclick={() => sendHere(item)}><Smartphone class="h-3.5 w-3.5" /></button>
                  <button class="text-text-dim hover:text-white" title="Zip it" onclick={() => act(job, item, 'archive')}><FileArchive class="h-3.5 w-3.5" /></button>
                  {#if overview?.convert}
                    <select class="micro h-7 border border-hairline bg-panel-solid px-1 text-text-dim" title="Convert" onchange={(e) => { const to = e.currentTarget.value; e.currentTarget.value = ''; if (to) act(job, item, 'convert', to); }}>
                      <option value="">CONVERT…</option>
                      {#each CONVERTS.slice(1) as c (c.id)}<option value={c.id}>{c.id.toUpperCase()}</option>{/each}
                    </select>
                  {/if}
                {/if}
              </div>
              {#if item.state === 'running' || (item.state === 'paused' && item.got)}
                <div class="mt-1.5 h-1 w-full bg-white/10"><div class="h-full bg-white/60 transition-[width] duration-500" style="width:{pct(item.got, item.size)}%"></div></div>
                <p class="micro mt-1 text-text-faint">
                  {size(item.got)}{item.size ? ` OF ${size(item.size)}` : ''}{item.speed ? ` · ${rate(item.speed).toUpperCase()}` : ''}{item.size && item.speed ? ` · ${eta((item.size - item.got) / item.speed).toUpperCase()}` : ''}{item.via === 'mullvad' ? ' · MULLVAD' : ''}
                </p>
              {:else if item.state === 'done'}
                <p class="micro mt-0.5 text-text-faint">{size(item.size)}{item.via === 'mullvad' ? ' · THROUGH MULLVAD' : ''}{item.made?.length ? ` · ALSO ${item.made.map((m) => m.split(/[\\/]/).pop()).join(', ').toUpperCase()}` : ''}</p>
              {/if}
              {#if item.note}<p class="mt-1 text-[12px] {item.state === 'failed' ? 'text-red-400' : 'text-text-dim'}">{item.note}</p>{/if}
            </li>
          {/each}
        </ul>
        {#if job.state === 'done' && job.bundle && job.result}
          <button class="micro mt-2 flex items-center gap-1.5 text-bridge hover:text-white" onclick={() => sendHere({ path: job.result })}><Smartphone class="h-3.5 w-3.5" />SEND THE ZIP TO THIS DEVICE</button>
        {/if}
      </article>
    {/each}
  </div>
{/if}
