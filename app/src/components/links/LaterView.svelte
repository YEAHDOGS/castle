<!-- LaterView: Links and Downloads > Later (castled/src/downloads.rs, Later). A place to drop a
     link or a note quickly, say while watching reels, to look at later. Nothing here asks any
     server for anything, ever: what each link is (site, name, kind, a size its name states)
     is read from the address alone, on the box. Download moves it to Downloads, where asking
     the server is a button you press. -->
<script>
  import { untrack } from 'svelte';
  import { Clock, Plus, LoaderCircle, Trash2, Download, Check, Undo2 } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';

  let { source, incoming = '', onincoming = () => {}, ondownload = () => {} } = $props();

  let items = $state(null);
  let text = $state('');
  let saving = $state(false);
  let showDone = $state(false);

  const shown = $derived((items || []).filter((i) => showDone || !i.done));
  const doneCount = $derived((items || []).filter((i) => i.done).length);
  const when = (ms) => new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: '2-digit', minute: '2-digit' });
  const size = (b) => (b >= 1 << 30 ? `${(b / (1 << 30)).toFixed(1)} GB` : b >= 1 << 20 ? `${(b / (1 << 20)).toFixed(0)} MB` : b ? `${Math.round(b / 1024)} KB` : '');

  async function load(from = source) {
    try {
      items = await from.later();
    } catch (err) {
      store.toast(err?.message || 'Later could not be read');
      items = [];
    }
  }

  async function keep(what = text) {
    if (!what.trim()) return;
    saving = true;
    try {
      await source.laterAdd(what);
      text = '';
      await load();
    } catch (err) {
      store.toast(err?.message || 'It could not be kept');
    } finally {
      saving = false;
    }
  }

  async function edit(item, change) {
    try {
      await source.laterEdit(item.id, change);
      await load();
    } catch (err) {
      store.toast(err?.message || 'The box could not do that');
    }
  }

  $effect(() => {
    const from = source;
    if (from?.later) untrack(() => load(from));
  });

  $effect(() => {
    const shared = incoming;
    if (!shared) return;
    untrack(() => {
      onincoming();
      keep(shared);
    });
  });
</script>

{#if !source?.later}
  <p class="glass p-4 text-[13px] text-text-dim">Later is kept on a real box: connect one to use it.</p>
{:else}
  <form class="glass p-4" onsubmit={(e) => { e.preventDefault(); keep(); }}>
    <textarea bind:value={text} rows="2" class="w-full resize-y border border-hairline bg-white/[0.03] px-3 py-2.5 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" placeholder="Paste a link, or a few, and a note. Kept for later; nothing is fetched." aria-label="Keep for later"></textarea>
    <div class="mt-2 flex items-center gap-2">
      <button type="submit" class="micro expo t-hover flex h-10 items-center gap-2 bg-chiral px-4 font-bold text-black disabled:opacity-40" disabled={saving || !text.trim()}>
        {#if saving}<LoaderCircle class="h-3.5 w-3.5 animate-spin" />{:else}<Plus class="h-3.5 w-3.5" />{/if}KEEP
      </button>
      <span class="text-[12px] text-text-faint">No server is asked anything from here.</span>
      <span class="flex-1"></span>
      {#if doneCount}<button type="button" class="micro text-text-dim hover:text-white" onclick={() => (showDone = !showDone)}>{showDone ? 'HIDE' : 'SHOW'} {doneCount} DONE</button>{/if}
    </div>
  </form>

  {#if items && !shown.length}
    <p class="glass mt-3 p-4 text-[13px] text-text-dim">Nothing kept for later. From a phone, share a link to Castle and choose Later.</p>
  {/if}
  <div class="mt-3 grid gap-2">
    {#each shown as item (item.id)}
      <article class="glass p-4 {item.done ? 'opacity-60' : ''}">
        <div class="flex items-start gap-3">
          <Clock class="mt-0.5 h-4 w-4 shrink-0 text-text-faint" />
          <p class="min-w-0 flex-1 whitespace-pre-wrap break-words text-[13.5px] text-white">{item.text}</p>
          <button class="text-text-dim hover:text-white" title={item.done ? 'Not done' : 'Done'} onclick={() => edit(item, { done: !item.done })}>
            {#if item.done}<Undo2 class="h-4 w-4" />{:else}<Check class="h-4 w-4" />{/if}
          </button>
          <button class="text-text-dim hover:text-red-400" title="Delete" onclick={() => edit(item, { delete: true })}><Trash2 class="h-4 w-4" /></button>
        </div>
        {#if item.looks.length}
          <ul class="mt-2 grid gap-1 pl-7">
            {#each item.looks as look (look.url)}
              <li class="flex flex-wrap items-center gap-x-2 text-[12px]">
                <span class="micro text-bridge">{(look.site || look.host || '').toUpperCase()}</span>
                <span class="text-text-dim">{look.kind}{look.size ? ` · ${size(look.size)} by its name` : ''}</span>
                {#if look.problem}<span class="text-chiral">{look.problem}</span>{/if}
              </li>
            {/each}
          </ul>
          <div class="mt-2 pl-7">
            <button class="micro flex items-center gap-1.5 text-chiral hover:text-white" onclick={() => ondownload(item.urls.join('\n'))}><Download class="h-3.5 w-3.5" />DOWNLOAD…</button>
          </div>
        {/if}
        <p class="micro mt-2 pl-7 text-text-faint">{when(item.at).toUpperCase()}{item.device ? ` · ${item.device.toUpperCase()}` : ''}</p>
      </article>
    {/each}
  </div>
{/if}
