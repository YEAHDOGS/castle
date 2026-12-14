<!-- SitesView: websites the box serves (castled/src/sites.rs): a folder in the vault with
     an index.html, or an app already running on the box that requests are passed to. Each
     site is on a port of its own, reachable as far as
     the box is (the tailnet) and no further. Lists each site, where it answers, and who
     asked it for what lately. Going public through a Cloudflare Tunnel comes later. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { PanelsTopLeft, Plus, Power, Pencil, Trash2, List, ExternalLink, X } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { siteAddress, cleanFolder, siteState, ago } from '../../lib/sites.js';
  import Notice from '../Notice.svelte';

  let { source } = $props();

  /** The demo box's address, for the sample sites' links. */
  const DEMO_BOX = 'http://192.168.1.20:8080';
  const REFRESH_MS = 15_000;
  const TONES = { good: 'text-chiral', bad: 'text-red-400', faint: 'text-text-faint' };
  const INPUT = 'micro h-10 min-w-0 border border-hairline bg-white/[0.03] px-3 normal-case text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';

  let sites = $state([]);
  let loaded = $state(false);
  let problem = $state('');
  let draft = $state({ kind: 'folder', name: '', folder: '', app: '', port: '' });
  let editing = $state(null); // { id, kind, name, folder, app, port, on } while a site is being changed
  let busy = $state(false);
  let opened = $state(null); // the site whose requests show
  let requests = $state([]);

  const boxUrl = $derived(store.isDemo ? DEMO_BOX : store.boxUrl);

  async function load() {
    if (!source?.sites) return;
    try {
      sites = (await source.sites()).sites || [];
      problem = '';
    } catch (err) {
      problem = err?.message || 'The sites could not be read';
    }
    loaded = true;
  }

  $effect(() => {
    source;
    untrack(load);
    return every('network.sites', load, REFRESH_MS);
  });

  function portOf(value) {
    const n = Number(String(value).trim());
    return String(value).trim() === '' ? undefined : n;
  }

  /** What the box takes: a folder, or an app's port. */
  function body(site) {
    const app = site.kind === 'app' ? portOf(site.app ?? '') : undefined;
    return { id: site.id, name: site.name, on: site.on, port: portOf(site.port ?? ''), ...(app === undefined ? { folder: cleanFolder(site.folder) } : { app }) };
  }

  async function save(site) {
    busy = true;
    try {
      const saved = await source.siteSave(body(site));
      if (saved.on && !saved.running && saved.problem) store.toast(saved.problem);
      await load();
      return true;
    } catch (err) {
      store.toast(err?.message || 'The site could not be saved');
      return false;
    } finally {
      busy = false;
    }
  }

  async function add() {
    if (await save({ ...draft, name: draft.name.trim(), on: true })) draft = { kind: draft.kind, name: '', folder: '', app: '', port: '' };
  }

  async function keepEdit() {
    if (await save(editing)) editing = null;
  }

  const kindOf = (site) => (site.app ? 'app' : 'folder');
  const toggle = (site) => save({ id: site.id, kind: kindOf(site), name: site.name, folder: site.folder, app: site.app, port: site.port, on: !site.on });
  const ready = (d) => !!d.name.trim() && (d.kind === 'app' ? /^[0-9]+$/.test(String(d.app).trim()) : !!cleanFolder(d.folder));

  async function remove(site) {
    if (!confirm(`Delete the site "${site.name}"? Its folder and files stay in the vault.`)) return;
    try {
      await source.siteDelete(site.id);
      if (opened?.id === site.id) opened = null;
      await load();
    } catch (err) {
      store.toast(err?.message || 'The site could not be deleted');
    }
  }

  async function showRequests(site) {
    if (opened?.id === site.id) {
      opened = null;
      return;
    }
    opened = site;
    requests = [];
    try {
      requests = (await source.siteRequests(site.id)).requests || [];
    } catch (err) {
      store.toast(err?.message || 'The requests could not be read');
    }
  }

  const time = (at) => new Date(at).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit', second: '2-digit' });
</script>

{#if problem && !loaded}
  <Notice icon={PanelsTopLeft} title="SITES UNAVAILABLE">{problem}</Notice>
{:else if problem && !sites.length}
  <Notice icon={PanelsTopLeft} title="SITES UNAVAILABLE">{problem} An older box has no Sites yet: update it to the newest Castle.</Notice>
{:else}
  <p class="max-w-2xl text-[13px] leading-relaxed text-text-dim">
    A site is a folder in the vault with an <span class="text-white">index.html</span> in it, or an app already running on the box. The box
    shows it on a port of its own, to the same devices that reach the box (your tailnet), never the open internet. No page on a site can use
    your sign in to the box, and a folder site only reads files. People's own folders and shared spaces cannot be a site.
  </p>

  <div class="mt-5 grid gap-3">
    {#each sites as site (site.id)}
      {@const now = siteState(site)}
      {@const address = siteAddress(boxUrl, site.port)}
      <div class="glass p-4">
        {#if editing?.id === site.id}
          <form class="grid gap-2 md:grid-cols-[1fr_1.4fr_8rem_auto_auto]" onsubmit={(e) => (e.preventDefault(), keepEdit())}>
            <input bind:value={editing.name} class={INPUT} aria-label="Site name" />
            {#if editing.kind === 'app'}
              <input bind:value={editing.app} inputmode="numeric" class={INPUT} aria-label="The app's port on the box" />
            {:else}
              <input bind:value={editing.folder} class={INPUT} aria-label="Folder in the vault" />
            {/if}
            <input bind:value={editing.port} inputmode="numeric" class={INPUT} aria-label="Port" />
            <button type="submit" disabled={busy || !ready(editing)} class="micro expo t-hover h-10 bg-chiral px-4 font-bold text-black hover:opacity-90 disabled:opacity-50">KEEP</button>
            <button type="button" onclick={() => (editing = null)} class="micro t-hover h-10 border border-hairline px-4 text-text-dim hover:text-white">CANCEL</button>
          </form>
        {:else}
          <div class="flex flex-wrap items-start gap-3">
            <PanelsTopLeft class="mt-0.5 h-5 w-5 shrink-0 {TONES[now.tone]}" strokeWidth={1.75} />
            <div class="min-w-0 flex-1">
              <p class="flex flex-wrap items-baseline gap-x-3 gap-y-1">
                <span class="text-[16px] font-bold text-white">{site.name}</span>
                <span class="micro {TONES[now.tone]}">{now.word}</span>
              </p>
              <p class="mt-1 break-all text-[13px] text-text-dim">
                {#if site.running && address}
                  <a href={address} target="_blank" rel="noopener noreferrer" class="text-bridge underline">{address}</a>
                  <ExternalLink class="inline h-3 w-3 text-bridge" strokeWidth={2} />
                {:else}
                  Port {site.port}
                {/if}
                {#if site.app}
                  · passed to the app on <span class="text-white">port {site.app}</span> of the box
                {:else}
                  · from <span class="text-white">{site.folder}</span>
                {/if}
              </p>
              {#if site.problem}<p class="mt-1 text-[12px] text-red-400">{site.problem}</p>{/if}
              <p class="micro mt-1 text-text-faint">
                {site.requests} REQUEST{site.requests === 1 ? '' : 'S'} SINCE THE BOX STARTED · LAST {ago(site.lastRequest).toUpperCase()} · TAILNET ONLY
              </p>
            </div>
            <div class="flex flex-wrap gap-2">
              <button onclick={() => toggle(site)} disabled={busy} class="micro t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white disabled:opacity-50" aria-label={site.on ? `Turn off ${site.name}` : `Turn on ${site.name}`}>
                <Power class="h-3.5 w-3.5" strokeWidth={2} /> {site.on ? 'TURN OFF' : 'TURN ON'}
              </button>
              <button onclick={() => showRequests(site)} class="micro t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white" aria-label="Requests to {site.name}">
                <List class="h-3.5 w-3.5" strokeWidth={2} /> REQUESTS
              </button>
              <button onclick={() => (editing = { id: site.id, kind: kindOf(site), name: site.name, folder: site.folder, app: site.app ? String(site.app) : '', port: String(site.port), on: site.on })} class="micro t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white" aria-label="Change {site.name}">
                <Pencil class="h-3.5 w-3.5" strokeWidth={2} />
              </button>
              <button onclick={() => remove(site)} class="micro t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-red-400" aria-label="Delete {site.name}">
                <Trash2 class="h-3.5 w-3.5" strokeWidth={2} />
              </button>
            </div>
          </div>
        {/if}
        {#if opened?.id === site.id}
          <div class="mt-4 overflow-x-auto border-t border-hairline pt-3">
            <p class="micro mb-2 flex items-center justify-between text-text-faint">
              LAST REQUESTS, NEWEST FIRST
              <button onclick={() => (opened = null)} aria-label="Close requests" class="t-hover text-text-faint hover:text-white"><X class="h-4 w-4" /></button>
            </p>
            {#if requests.length}
              <table class="w-full text-left text-[13px]">
                <thead class="micro text-text-faint">
                  <tr><th class="py-1 pr-4 font-normal">TIME</th><th class="py-1 pr-4 font-normal">PAGE</th><th class="py-1 pr-4 font-normal">ANSWER</th><th class="py-1 font-normal">FROM</th></tr>
                </thead>
                <tbody>
                  {#each requests as r, i (i)}
                    <tr class="border-t border-hairline/50">
                      <td class="py-1 pr-4 tabular-nums text-text-dim">{time(r.at)}</td>
                      <td class="max-w-[18rem] truncate py-1 pr-4 text-white">{r.path}</td>
                      <td class="py-1 pr-4 tabular-nums {r.status < 400 ? 'text-chiral' : 'text-red-400'}">{r.status}</td>
                      <td class="py-1 tabular-nums text-text-dim">{r.from}</td>
                    </tr>
                  {/each}
                </tbody>
              </table>
            {:else}
              <p class="text-[13px] text-text-dim">No one has opened it since the box started.</p>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      {#if loaded}
        <p class="text-[13px] text-text-dim">No sites yet. Make a folder in Storage, put an index.html in it, then add it below.</p>
      {/if}
    {/each}
  </div>

  <div class="mt-6 mb-2 flex flex-wrap items-center gap-3">
    <p class="micro text-text-faint">ADD A SITE</p>
    <div class="flex border border-hairline" role="radiogroup" aria-label="What the site shows">
      {#each [['folder', 'A FOLDER'], ['app', 'AN APP ON THE BOX']] as [kind, label] (kind)}
        <button type="button" role="radio" aria-checked={draft.kind === kind} onclick={() => (draft.kind = kind)} class="micro t-hover h-8 px-3 {draft.kind === kind ? 'bg-chiral font-bold text-black' : 'text-text-dim hover:text-white'}">{label}</button>
      {/each}
    </div>
  </div>
  <form class="grid gap-2 md:grid-cols-[1fr_1.4fr_8rem_auto]" onsubmit={(e) => (e.preventDefault(), add())}>
    <input bind:value={draft.name} placeholder="NAME, e.g. FAMILY RECIPES" class={INPUT} aria-label="Site name" />
    {#if draft.kind === 'app'}
      <input bind:value={draft.app} inputmode="numeric" placeholder="THE APP'S PORT ON THE BOX, e.g. 3000" class={INPUT} aria-label="The app's port on the box" />
    {:else}
      <input bind:value={draft.folder} placeholder="FOLDER, e.g. Sites/recipes" class={INPUT} aria-label="Folder in the vault" />
    {/if}
    <input bind:value={draft.port} inputmode="numeric" placeholder="PORT (AUTO)" class={INPUT} aria-label="Port" />
    <button type="submit" disabled={busy || !ready(draft)} class="micro expo t-hover flex h-10 items-center justify-center gap-1.5 bg-chiral px-4 font-bold text-black hover:opacity-90 disabled:opacity-50">
      <Plus class="h-4 w-4" strokeWidth={2.5} /> ADD
    </button>
  </form>
  <p class="mt-3 max-w-2xl text-[12px] leading-relaxed text-text-dim">
    The folder is named as Storage shows it, from the top of My Drive. An app is anything already running on the box that listens on
    127.0.0.1 (a container, a dev server): the site passes every request to it, so the app decides what may be changed. Leave the port
    empty and the box picks one from 8400 up. Going public on a dogs.red address, through a Cloudflare Tunnel, is not built yet.
  </p>
{/if}
