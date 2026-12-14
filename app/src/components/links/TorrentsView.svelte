<!-- TorrentsView: Links and Downloads > Torrents (castled/src/torrents.rs). The box's one
     qBittorrent, sealed into Mullvad: its account can reach nothing but castle-net's door,
     so when the tunnel is down torrents wait instead of leaking.

     Add a magnet link or a .torrent file: everything it would make the box contact (its
     trackers, web seeds, peers named in the link) is checked first, and what fails is left
     out and said. Then the list, live: how far, how fast, seeds and peers (and how many the
     swarm has), connections against the limit with a one-tap raise when a torrent is held
     back by it, who started it, and its trackers with what the guard says of each.

     "qBittorrent window" is qBittorrent's own window on the box, live (relay.rs, Torrents):
     the same qBittorrent, so anything done there shows here and the other way round.
     "Settings" are Castle's torrent settings (the owner's defaults: upload 100 KiB/s,
     download unlimited, anonymous mode, 10,000 connections, stop at ratio 0.10) and the
     tracker block list. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { Magnet, FileUp, Play, Square, Trash2, X, ShieldCheck, ShieldOff, Monitor, SlidersHorizontal, ArrowDown, ArrowUp, LoaderCircle, CircleAlert, ChevronDown, Bell, TrendingUp, List, RotateCcw } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { torrentNotices } from '../../lib/torrents.svelte.js';
  import HostScreen from '../box/HostScreen.svelte';

  let { source } = $props();

  const INPUT = 'w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';
  const TABS = [
    { id: 'list', label: 'TORRENTS', icon: List },
    { id: 'window', label: 'QBITTORRENT WINDOW', icon: Monitor },
    { id: 'settings', label: 'SETTINGS', icon: SlidersHorizontal },
  ];

  let tab = $state('list');
  let data = $state(null);
  let problem = $state('');
  let magnets = $state('');
  let adding = $state(false);
  let dragging = $state(false);
  let open = $state({}); // hash -> trackers answer, or 'loading'
  let busy = $state({}); // hash -> action going on
  let form = $state(null); // the settings being edited
  let blockedText = $state('');
  let saving = $state(false);
  let fileInput = $state();

  const torrents = $derived(data?.torrents || []);
  const mineFirst = $derived([...torrents].sort((a, b) => (b.addedOn || 0) - (a.addedOn || 0)));
  const notices = $derived(torrentNotices.list.filter((n) => n.kind !== 'progress').slice(0, 12));

  function speed(bytes) {
    if (!bytes) return '0 B/s';
    const units = ['B/s', 'KiB/s', 'MiB/s', 'GiB/s'];
    let i = 0;
    let n = bytes;
    while (n >= 1024 && i < units.length - 1) {
      n /= 1024;
      i++;
    }
    return `${n >= 100 || i === 0 ? Math.round(n) : n.toFixed(1)} ${units[i]}`;
  }

  function size(bytes) {
    if (!bytes) return '—';
    const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
    let i = 0;
    let n = bytes;
    while (n >= 1024 && i < units.length - 1) {
      n /= 1024;
      i++;
    }
    return `${n >= 100 || i === 0 ? Math.round(n) : n.toFixed(1)} ${units[i]}`;
  }

  function eta(seconds) {
    if (!seconds || seconds >= 8_640_000 || seconds < 0) return '';
    if (seconds < 60) return `${seconds}s left`;
    const m = Math.round(seconds / 60);
    if (m < 60) return `${m} min left`;
    const h = Math.floor(m / 60);
    if (h < 48) return `${h} h ${m % 60} min left`;
    return `${Math.round(h / 24)} days left`;
  }

  const who = (p) => (p === 'owner' ? 'the owner' : p);
  const when = (ms) => new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' });

  async function refresh(from = source) {
    try {
      data = await from.torrents();
      problem = '';
      if (!form) resetForm();
    } catch (err) {
      problem = err?.message || 'Torrents could not be read';
    }
  }

  function resetForm() {
    if (!data?.settings) return;
    form = { ...data.settings };
    blockedText = (data.settings.blocked || []).join('\n');
  }

  $effect(() => {
    const from = source;
    if (!from?.torrents) return;
    untrack(() => refresh(from));
    return every('links.torrents', () => refresh(from), 2000);
  });

  async function addMagnets() {
    const lines = magnets.split(/\s+/).map((l) => l.trim()).filter(Boolean);
    if (!lines.length) return;
    adding = true;
    let added = 0;
    for (const magnet of lines) {
      try {
        const t = await source.torrentAdd({ magnet });
        added++;
        store.toast(`Started: ${t.name}`);
      } catch (err) {
        store.toast(err?.message || 'That torrent was not added', 6000);
      }
    }
    if (added === lines.length) magnets = '';
    adding = false;
    refresh();
  }

  async function addFiles(files) {
    const list = [...(files || [])].filter((f) => /\.torrent$/i.test(f.name) || f.type === 'application/x-bittorrent');
    if (!list.length) {
      store.toast('Choose a .torrent file');
      return;
    }
    adding = true;
    for (const f of list) {
      try {
        if (f.size > 4 * 1024 * 1024) throw new Error(`${f.name} is too big to be a .torrent file`);
        const bytes = new Uint8Array(await f.arrayBuffer());
        let bin = '';
        for (let i = 0; i < bytes.length; i += 0x8000) bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
        const t = await source.torrentAdd({ file: btoa(bin), fileName: f.name });
        store.toast(`Started: ${t.name}`);
      } catch (err) {
        store.toast(err?.message || `${f.name} was not added`, 6000);
      }
    }
    adding = false;
    if (fileInput) fileInput.value = '';
    refresh();
  }

  async function act(t, action) {
    if (action === 'delete' && !(await ask(`Remove “${t.name}” and delete its files from the box?`, { yes: 'Delete files', danger: true }))) return;
    if (action === 'remove' && !(await ask(`Take “${t.name}” off the list? Its files stay on the box.`, { yes: 'Remove' }))) return;
    busy = { ...busy, [t.hash]: action };
    try {
      await source.torrentAct(t.hash, action);
      await refresh();
    } catch (err) {
      store.toast(err?.message || 'The box could not do that');
    } finally {
      const { [t.hash]: _, ...rest } = busy;
      busy = rest;
    }
  }

  async function toggleTrackers(t) {
    if (open[t.hash]) {
      const { [t.hash]: _, ...rest } = open;
      open = rest;
      return;
    }
    open = { ...open, [t.hash]: 'loading' };
    try {
      open = { ...open, [t.hash]: await source.torrentTrackers(t.hash) };
    } catch (err) {
      const { [t.hash]: _, ...rest } = open;
      open = rest;
      store.toast(err?.message || 'Its trackers could not be read');
    }
  }

  async function raise(which, to, seq = 0) {
    try {
      const s = await source.torrentRaise(which, to);
      form = { ...s };
      blockedText = (s.blocked || []).join('\n');
      store.toast(which === 'total' ? `Connections in all raised to ${to.toLocaleString()}` : `Connections per torrent raised to ${to.toLocaleString()}`);
      if (seq) torrentNotices.dismiss(seq);
      refresh();
    } catch (err) {
      store.toast(err?.message || 'The limit was not raised');
    }
  }

  async function save() {
    saving = true;
    try {
      const s = await source.torrentSettingsSave({ ...form, blocked: blockedText.split(/\n+/).map((b) => b.trim()).filter(Boolean) });
      form = { ...s };
      blockedText = (s.blocked || []).join('\n');
      store.toast('Torrent settings saved and given to qBittorrent');
      refresh();
    } catch (err) {
      store.toast(err?.message || 'The settings were not saved', 6000);
    } finally {
      saving = false;
    }
  }

  function drop(e) {
    e.preventDefault();
    dragging = false;
    const text = e.dataTransfer?.getData('text/plain') || '';
    if (text.trim().toLowerCase().startsWith('magnet:')) {
      magnets = (magnets ? magnets + '\n' : '') + text.trim();
      return;
    }
    addFiles(e.dataTransfer?.files);
  }
</script>

{#if !source?.torrents}
  <p class="glass p-4 text-[13px] text-text-dim">Torrents run on a real box: connect one to use them.</p>
{:else if problem && !data}
  <p class="glass p-4 text-[13px] text-chiral">{problem}</p>
{:else if data}
  <!-- How it stands: qBittorrent, the tunnel, the speeds, the connections. -->
  <div class="glass p-5">
    <div class="flex flex-wrap items-start gap-4">
      <div class="flex min-w-0 flex-1 items-start gap-3">
        {#if data.client.running && data.door.up}<ShieldCheck class="h-6 w-6 shrink-0 text-live" />{:else}<ShieldOff class="h-6 w-6 shrink-0 text-chiral" />{/if}
        <div class="min-w-0">
          <p class="text-[18px] font-bold text-white">
            {#if !data.client.running}qBittorrent is not answering{:else if data.door.up}Sealed into Mullvad{:else}Waiting for Mullvad{/if}
          </p>
          <p class="mt-0.5 text-[13px] text-text-dim">
            {#if !data.client.running}{data.client.problem || 'It is not running on this box.'}
            {:else if data.door.up}Every torrent goes out through {data.door.location || data.door.relay}{data.door.exitIp ? ` as ${data.door.exitIp}` : ''}. qBittorrent can reach nothing else.
            {:else}The tunnel is down, so torrents wait: nothing leaves any other way. Links and Downloads > Mullvad connects it.{/if}
          </p>
        </div>
      </div>
      {#if data.client.running}
        <div class="flex gap-5 text-right">
          <div><p class="micro text-text-faint">DOWN</p><p class="flex items-center justify-end gap-1 font-mono text-[15px] text-white"><ArrowDown class="h-3.5 w-3.5 text-live" />{speed(data.dl)}</p></div>
          <div><p class="micro text-text-faint">UP</p><p class="flex items-center justify-end gap-1 font-mono text-[15px] text-white"><ArrowUp class="h-3.5 w-3.5 text-chiral" />{speed(data.up)}</p></div>
          <div><p class="micro text-text-faint">CONNECTIONS</p><p class="font-mono text-[15px] text-white">{data.connections.toLocaleString()} <span class="text-text-faint">/ {data.settings.maxConnections.toLocaleString()}</span></p></div>
        </div>
      {/if}
    </div>
    {#if data.raiseTotal}
      <div class="mt-4 flex flex-wrap items-center gap-3 border border-chiral/50 bg-chiral/10 p-3">
        <CircleAlert class="h-4 w-4 shrink-0 text-chiral" />
        <p class="min-w-0 flex-1 text-[13px] text-white">All torrents together are at the connection limit ({data.raiseTotal.from.toLocaleString()}).</p>
        <button class="micro expo t-hover flex h-9 items-center gap-2 bg-chiral px-4 font-bold text-black" onclick={() => raise('total', data.raiseTotal.to)}><TrendingUp class="h-4 w-4" />RAISE TO {data.raiseTotal.to.toLocaleString()}</button>
      </div>
    {/if}
  </div>

  <div class="mt-3 flex flex-wrap gap-1" role="tablist">
    {#each TABS as t (t.id)}
      {@const Icon = t.icon}
      <button role="tab" aria-selected={tab === t.id} class="micro expo t-hover flex h-10 items-center gap-2 border px-4 {tab === t.id ? 'border-chiral/60 text-white' : 'border-hairline text-text-dim hover:text-white'}" onclick={() => (tab = t.id)}>
        <Icon class="h-4 w-4" />{t.label}
      </button>
    {/each}
  </div>

  {#if tab === 'list'}
    <!-- Adding: a magnet link (or several, one per line), or .torrent files. -->
    <div
      class="glass mt-3 p-5 {dragging ? 'outline outline-1 outline-chiral' : ''}"
      role="region"
      aria-label="Add a torrent"
      ondragover={(e) => { e.preventDefault(); dragging = true; }}
      ondragleave={() => (dragging = false)}
      ondrop={drop}
    >
      <p class="micro mb-2 text-text-faint">ADD A TORRENT</p>
      <textarea bind:value={magnets} rows="2" placeholder="Paste a magnet link (one per line for several), or drop .torrent files here" class="{INPUT} min-h-[3rem] resize-y py-2 font-mono text-[13px]" aria-label="Magnet links"></textarea>
      <div class="mt-2 flex flex-wrap gap-2">
        <button class="micro expo t-hover flex h-11 items-center gap-2 bg-chiral px-5 font-bold text-black disabled:opacity-40" onclick={addMagnets} disabled={adding || !magnets.trim() || !data.client.running}>
          {#if adding}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Magnet class="h-4 w-4" />{/if}START
        </button>
        <button class="micro expo t-hover flex h-11 items-center gap-2 border border-hairline px-4 text-white hover:border-chiral/60 disabled:opacity-40" onclick={() => fileInput?.click()} disabled={adding || !data.client.running}><FileUp class="h-4 w-4" />.TORRENT FILE</button>
        <input bind:this={fileInput} type="file" accept=".torrent,application/x-bittorrent" multiple class="hidden" onchange={(e) => addFiles(e.currentTarget.files)} />
      </div>
      <p class="mt-2 text-[12px] leading-relaxed text-text-faint">
        Before it starts, every address it would make the box contact is checked: trackers and web seeds must be on the public internet (http, https or udp), never this computer, your home network or the tailnet, never on your blocked list. Peers named in a link must be public too. What fails is left out and you are told. Files land in {data.torrents[0]?.savePath || 'Open/Torrents'} on the box.
      </p>
    </div>

    {#if notices.length}
      <div class="glass mt-3 p-5">
        <p class="micro mb-2 flex items-center gap-2 text-text-faint"><Bell class="h-3.5 w-3.5" />FOR YOU</p>
        <ul>
          {#each notices as n (n.seq)}
            <li class="flex flex-wrap items-start gap-3 border-b border-hairline-faint py-2 last:border-0">
              <span class="w-12 shrink-0 font-mono text-[12px] text-text-faint">{when(n.at)}</span>
              <div class="min-w-0 flex-1">
                <p class="text-[13px] {n.kind === 'problem' || n.kind === 'tracker' || n.kind === 'limit' ? 'text-chiral' : 'text-white'}">{n.title}</p>
                {#if n.detail}<p class="text-[12px] leading-relaxed text-text-dim">{n.detail}</p>{/if}
              </div>
              {#if n.raise && n.raise.to > (n.raise.which === 'total' ? data.settings.maxConnections : data.settings.maxPerTorrent)}
                <button class="micro expo t-hover flex h-8 items-center gap-1.5 bg-chiral px-3 font-bold text-black" onclick={() => raise(n.raise.which, n.raise.to, n.seq)}><TrendingUp class="h-3.5 w-3.5" />RAISE TO {n.raise.to.toLocaleString()}</button>
              {/if}
            </li>
          {/each}
        </ul>
      </div>
    {/if}

    {#if !mineFirst.length}
      <p class="glass mt-3 p-4 text-[13px] text-text-dim">No torrents on the box. Paste a magnet link above, or open the qBittorrent window.</p>
    {:else}
      <ul class="mt-3 flex flex-col gap-2">
        {#each mineFirst as t (t.hash)}
          {@const live = torrentNotices.live[t.hash]}
          {@const stopped = t.state.startsWith('stopped') || t.state.startsWith('paused')}
          <li class="glass p-4">
            <div class="flex flex-wrap items-start gap-3">
              <div class="min-w-0 flex-1">
                <p class="break-words text-[15px] font-bold text-white">{t.name}</p>
                <p class="micro mt-1 text-text-faint">
                  {t.status.toUpperCase()} · {size(t.size)} · BY {who(t.who).toUpperCase()}{t.from === 'window' ? ' IN THE WINDOW' : ''}{eta(t.eta) && !stopped ? ` · ${eta(t.eta).toUpperCase()}` : ''}
                </p>
              </div>
              <div class="flex gap-1.5">
                {#if stopped}
                  <button class="t-hover flex h-9 w-9 items-center justify-center border border-hairline text-white hover:border-chiral/60" title="Start" aria-label="Start" onclick={() => act(t, 'start')} disabled={!!busy[t.hash]}><Play class="h-4 w-4" /></button>
                {:else}
                  <button class="t-hover flex h-9 w-9 items-center justify-center border border-hairline text-white hover:border-chiral/60" title="Stop" aria-label="Stop" onclick={() => act(t, 'stop')} disabled={!!busy[t.hash]}><Square class="h-4 w-4" /></button>
                {/if}
                <button class="t-hover flex h-9 w-9 items-center justify-center border border-hairline text-text-dim hover:text-white" title="Ask the trackers again" aria-label="Ask the trackers again" onclick={() => act(t, 'reannounce')} disabled={!!busy[t.hash]}><RotateCcw class="h-4 w-4" /></button>
                <button class="t-hover flex h-9 w-9 items-center justify-center border border-hairline text-text-dim hover:text-white" title="Take it off the list (the files stay)" aria-label="Remove" onclick={() => act(t, 'remove')} disabled={!!busy[t.hash]}><X class="h-4 w-4" /></button>
                <button class="t-hover flex h-9 w-9 items-center justify-center border border-hairline text-text-dim hover:text-chiral" title="Remove and delete its files" aria-label="Delete files" onclick={() => act(t, 'delete')} disabled={!!busy[t.hash]}><Trash2 class="h-4 w-4" /></button>
              </div>
            </div>

            <div class="mt-3 h-1.5 w-full bg-white/[0.06]">
              <div class="h-full {t.progress >= 1 ? 'bg-live' : 'bg-chiral'}" style="width: {Math.min(100, (live?.progress ?? t.progress) * 100).toFixed(1)}%"></div>
            </div>
            <div class="mt-2 grid grid-cols-2 gap-x-4 gap-y-1 font-mono text-[12px] text-text-dim sm:grid-cols-4">
              <span>{((live?.progress ?? t.progress) * 100).toFixed(1)}% · ratio {t.ratio.toFixed(2)}</span>
              <span class="flex items-center gap-1"><ArrowDown class="h-3 w-3 text-live" />{speed(t.dl)} <ArrowUp class="ml-2 h-3 w-3 text-chiral" />{speed(t.up)}</span>
              <span>seeds {t.seeds} ({t.swarmSeeds.toLocaleString()}) · peers {t.peers} ({t.swarmPeers.toLocaleString()})</span>
              <span>connections {t.connections.toLocaleString()} / {data.settings.maxPerTorrent.toLocaleString()}</span>
            </div>

            {#if t.raise}
              <div class="mt-3 flex flex-wrap items-center gap-3 border border-chiral/50 bg-chiral/10 p-3">
                <CircleAlert class="h-4 w-4 shrink-0 text-chiral" />
                <p class="min-w-0 flex-1 text-[13px] text-white">At its connection limit ({t.raise.from.toLocaleString()}) while the swarm has {(t.swarmSeeds + t.swarmPeers).toLocaleString()}.</p>
                <button class="micro expo t-hover flex h-9 items-center gap-2 bg-chiral px-4 font-bold text-black" onclick={() => raise('perTorrent', t.raise.to)}><TrendingUp class="h-4 w-4" />RAISE TO {t.raise.to.toLocaleString()}</button>
              </div>
            {/if}

            <button class="micro mt-3 flex items-center gap-1.5 text-text-faint hover:text-white" onclick={() => toggleTrackers(t)}>
              <ChevronDown class="h-3.5 w-3.5 transition-transform {open[t.hash] ? 'rotate-180' : ''}" />TRACKERS ({t.trackers})
            </button>
            {#if open[t.hash] === 'loading'}
              <p class="mt-2 flex items-center gap-2 text-[12px] text-text-dim"><LoaderCircle class="h-3.5 w-3.5 animate-spin" />Asking qBittorrent</p>
            {:else if open[t.hash]}
              <ul class="mt-2">
                {#each [...open[t.hash].trackers.map((x) => ({ ...x, kind: 'tracker' })), ...open[t.hash].webSeeds.map((x) => ({ ...x, kind: 'web seed' }))] as x (x.kind + x.url)}
                  <li class="flex flex-wrap items-baseline gap-2 border-b border-hairline-faint py-1.5 text-[12px] last:border-0">
                    <span class="min-w-0 flex-1 break-all font-mono {x.verdict ? 'text-chiral' : 'text-white'}">{x.url}</span>
                    <span class="text-text-faint">{x.verdict ? `BLOCKED: ${x.verdict}` : x.kind === 'web seed' ? 'web seed · fine' : `${x.working ? 'working' : x.message || 'not answering'}${x.peers >= 0 ? ` · ${x.peers} peers` : ''}`}</span>
                  </li>
                {:else}
                  <li class="py-1.5 text-[12px] text-text-dim">No trackers: it finds peers through DHT and peer exchange.</li>
                {/each}
              </ul>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  {:else if tab === 'window'}
    <div class="mt-3 flex h-[75vh] min-h-[420px] flex-col">
      {#if data.window}
        <HostScreen {source} kind="torrents" />
      {:else}
        <p class="glass p-4 text-[13px] text-text-dim">qBittorrent's window is not running on this box (castle-torrent.service).</p>
      {/if}
    </div>
    <p class="mt-2 text-[12px] leading-relaxed text-text-faint">The same qBittorrent as the list: a torrent added here belongs to you and you get its notices. Its proxy and the parts that keep it sealed are put back by Castle if they are changed here; your speed, connection and ratio choices are taken into Castle's settings.</p>
  {:else if tab === 'settings' && form}
    <div class="glass mt-3 p-5">
      <div class="grid gap-4 sm:grid-cols-2">
        <label class="block">
          <span class="micro text-text-faint">UPLOAD LIMIT, KIB/S (0 = NONE)</span>
          <input type="number" min="0" bind:value={form.upKib} class="{INPUT} mt-1 h-11 font-mono" />
        </label>
        <label class="block">
          <span class="micro text-text-faint">DOWNLOAD LIMIT, KIB/S (0 = NONE)</span>
          <input type="number" min="0" bind:value={form.downKib} class="{INPUT} mt-1 h-11 font-mono" />
        </label>
        <label class="block">
          <span class="micro text-text-faint">CONNECTIONS IN ALL</span>
          <input type="number" min="1" max="65535" bind:value={form.maxConnections} class="{INPUT} mt-1 h-11 font-mono" />
        </label>
        <label class="block">
          <span class="micro text-text-faint">CONNECTIONS PER TORRENT</span>
          <input type="number" min="1" max="65535" bind:value={form.maxPerTorrent} class="{INPUT} mt-1 h-11 font-mono" />
        </label>
        <label class="block">
          <span class="micro text-text-faint">STOP SHARING AT RATIO</span>
          <div class="mt-1 flex gap-2">
            <input type="number" min="0" step="0.01" bind:value={form.ratioLimit} disabled={!form.ratioOn} class="{INPUT} h-11 flex-1 font-mono disabled:opacity-40" />
            <select bind:value={form.atRatio} disabled={!form.ratioOn} class="h-11 border border-hairline bg-panel-solid px-3 text-[14px] text-white disabled:opacity-40">
              <option value="stop">then stop</option>
              <option value="remove">then remove (files stay)</option>
            </select>
          </div>
        </label>
        <div class="flex flex-col justify-end gap-2 text-[13px] text-white">
          <label class="flex items-center gap-2"><input type="checkbox" bind:checked={form.ratioOn} /> A share ratio limit</label>
          <label class="flex items-center gap-2"><input type="checkbox" bind:checked={form.anonymous} /> Anonymous mode (no client name or version, no local address in what peers see)</label>
          <label class="flex items-center gap-2"><input type="checkbox" bind:checked={form.progress} /> Progress on my phone while a torrent downloads</label>
        </div>
      </div>
      <p class="mt-3 text-[12px] leading-relaxed text-text-faint">Alternate speed limits stay qBittorrent's own. More connections than a swarm has does nothing; when a torrent is held back by its limit, Castle says so and offers a raise.</p>
    </div>

    <div class="glass mt-3 p-5">
      <label class="flex items-center gap-2 text-[13px] text-white"><input type="checkbox" bind:checked={form.trackerGuard} /> Check trackers and web seeds, and remove the ones that fail (when added, and while running)</label>
      <p class="micro mb-1 mt-4 text-text-faint">BLOCKED TRACKERS, ONE PER LINE</p>
      <textarea bind:value={blockedText} rows="5" placeholder={'tracker.example.com\n*.example.net\n203.0.113.7'} class="{INPUT} resize-y py-2 font-mono text-[13px]"></textarea>
      <p class="mt-2 text-[12px] leading-relaxed text-text-faint">A name, every name under a domain (*.example.net), or an address. Always refused besides: anything on this computer, your home network or the tailnet, other private ranges, addresses with a user name or password in them, hidden-service names, and kinds other than http, https and udp.</p>
    </div>

    <div class="mt-3 flex gap-2">
      <button class="micro expo t-hover flex h-11 items-center gap-2 bg-chiral px-5 font-bold text-black disabled:opacity-40" onclick={save} disabled={saving}>
        {#if saving}<LoaderCircle class="h-4 w-4 animate-spin" />{/if}SAVE
      </button>
      <button class="micro expo t-hover flex h-11 items-center gap-2 border border-hairline px-4 text-text-dim hover:text-white" onclick={resetForm} disabled={saving}>UNDO CHANGES</button>
    </div>
  {/if}
{/if}
