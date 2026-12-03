<!-- TransferHistory: what the box says is moving now, and its kept history of every upload,
     download and box download (castled/src/transfers.rs). Files sent together (a dropped
     folder) show as one line that opens to its files. Each line says where on the box: the
     place as Castle shows it, and for an admin the full path on the box's disk.

     The history cannot be changed or emptied from anywhere; this view only reads it. The
     owner sees everyone's, except people who keep theirs to themselves (the switch here, for
     everyone but the owner). Asked again every few seconds while it is shown. -->
<script>
  import { Upload, Download, Globe, ChevronDown, ChevronRight, ShieldCheck, LoaderCircle, Lock } from '@lucide/svelte';
  import { shell } from '../lib/shell.svelte.js';
  import { store } from '../lib/store.svelte.js';
  import { fmtSize, fmtDate } from '../lib/format.js';
  import { groupRows, groupFolder, rowPercent, rowWhere, kindWord, mergeRows } from '../lib/transfers.js';

  let { source, compact = false, showHistory = true } = $props();

  const EVERY_MS = 2500;
  const PAGE = $derived(compact ? 40 : 100);

  let view = $state(null); // { running, history, more, private, everyone }
  // Every history row read since this opened, newest first: each look adds the newest page
  // to it, and "Older" the page before the oldest, so nothing read goes missing.
  let kept = $state([]);
  let more = $state(false);
  let problem = $state('');
  let person = $state('');
  let opened = $state(new Set());
  let verdict = $state(null);
  let checking = $state(false);

  const canAsk = $derived(!!source && typeof source.transfers === 'function');
  const history = $derived(kept);
  const running = $derived(groupRows(view?.running || []));
  const past = $derived(groupRows(history));
  const nameOf = (id) => shell.users.find((u) => u.id === id)?.name || id;
  const isOwner = $derived(shell.user?.id === 'owner');
  const KIND_ICON = { upload: Upload, download: Download, fetch: Globe };
  const when = (ts) => (Date.now() - ts < 864e5 ? new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) : `${fmtDate(ts)} ${new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`);

  async function load() {
    try {
      const next = await source.transfers({ person, limit: PAGE });
      if (next === null) {
        problem = 'This box is older than the transfer history. Update Castle on the box to see it.';
        return;
      }
      if (!kept.length) more = next.more;
      kept = mergeRows(kept, next.history);
      view = next;
      problem = '';
    } catch (err) {
      problem = err?.message || 'The box did not answer.';
    }
  }

  async function loadOlder() {
    const last = history[history.length - 1];
    if (!last) return;
    try {
      const next = await source.transfers({ person, before: last.seq, limit: PAGE });
      kept = mergeRows(kept, next?.history || []);
      more = !!next?.more;
    } catch (err) {
      problem = err?.message || 'The box did not answer.';
    }
  }

  $effect(() => {
    if (!canAsk) return;
    void person;
    kept = [];
    view = null;
    let stopped = false;
    let timer;
    const run = async () => {
      if (stopped) return;
      if (!document.hidden) await load();
      if (!stopped) timer = setTimeout(run, EVERY_MS);
    };
    run();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  });

  function toggle(key) {
    const next = new Set(opened);
    if (next.has(key)) next.delete(key);
    else next.add(key);
    opened = next;
  }

  async function setPrivate(hidden) {
    try {
      await source.transfersPrivate(hidden);
      await load();
      store.toast(hidden ? 'The owner no longer sees your transfers' : 'The owner sees your transfers again');
    } catch (err) {
      store.toast(err?.message || 'That did not work');
    }
  }

  async function check() {
    checking = true;
    try {
      verdict = await source.transfersVerify();
    } catch (err) {
      store.toast(err?.message || 'The box did not answer');
    } finally {
      checking = false;
    }
  }

  const outcomeTone = (g) => (g.failed ? 'text-red-400' : g.stopped && !g.done ? 'text-text-dim' : 'text-text-faint');
  function outcomeWord(g) {
    const n = g.rows.length;
    if (n === 1) return g.failed ? 'FAILED' : g.stopped ? 'STOPPED' : 'DONE';
    const parts = [`${g.done} OF ${n} DONE`];
    if (g.failed) parts.push(`${g.failed} FAILED`);
    if (g.stopped) parts.push(`${g.stopped} STOPPED`);
    return parts.join(' · ');
  }
  const share = (g) => (g.sized && g.size ? Math.min(100, Math.floor((g.bytes / g.size) * 100)) : null);
</script>

{#snippet group(g, live)}
  {@const Icon = KIND_ICON[g.kind] || Upload}
  {@const many = g.rows.length > 1}
  {@const pct = live ? share(g) : null}
  <li>
    <button class="flex w-full items-start gap-3 px-3 py-2.5 text-left {many ? 'hover:bg-white/[0.03]' : 'cursor-default'}" onclick={() => many && toggle(g.key)} aria-expanded={many ? opened.has(g.key) : undefined}>
      <Icon class="mt-0.5 h-4 w-4 shrink-0 {live ? 'text-chiral' : 'text-text-faint'}" />
      <div class="min-w-0 flex-1">
        <p class="truncate text-[14px] font-medium text-white" title={g.name}>
          {g.name}{#if many}<span class="text-text-faint"> · {g.rows.length} files</span>{/if}
        </p>
        <p class="break-words text-[12px] text-text-dim">
          {#if many}{g.kind === 'download' ? `From ${groupFolder(g)}` : `Into ${groupFolder(g)}`}{:else}{rowWhere(g.rows[0])}{/if}
        </p>
        {#if !many && g.rows[0].disk && g.rows[0].disk !== g.rows[0].place}
          <p class="break-all font-mono text-[11px] text-text-faint" title="Where on the box's disk">{g.rows[0].disk}</p>
        {/if}
        <p class="micro mt-0.5 text-text-faint">
          {kindWord(g.kind).toUpperCase()}{#if view?.everyone} · {nameOf(g.person).toUpperCase()}{/if}
          · {live ? fmtSize(g.bytes) + (g.sized && g.size ? ` OF ${fmtSize(g.size)}` : '') : fmtSize(g.bytes)}
          · {when(live ? g.started : g.at)}
        </p>
        {#if live}
          <span class="mt-1.5 block h-0.5 w-full overflow-hidden bg-white/[0.08]">
            {#if pct == null}<span class="moving block h-full w-1/3 bg-chiral"></span>{:else}<span class="block h-full bg-chiral transition-[width] duration-500" style:width="{pct}%"></span>{/if}
          </span>
        {/if}
        {#if !many && g.rows[0].error}<p class="mt-1 break-words text-[12px] text-red-400">{g.rows[0].error}</p>{/if}
      </div>
      <span class="micro shrink-0 text-right tabular-nums {live ? 'text-chiral' : outcomeTone(g)}">
        {#if live}{pct == null ? 'MOVING' : `${pct}%`}{:else}{outcomeWord(g)}{/if}
      </span>
      {#if many}
        {#if opened.has(g.key)}<ChevronDown class="mt-0.5 h-4 w-4 shrink-0 text-text-faint" />{:else}<ChevronRight class="mt-0.5 h-4 w-4 shrink-0 text-text-faint" />{/if}
      {/if}
    </button>
    {#if many && opened.has(g.key)}
      <ul class="border-t border-hairline-faint bg-black/20 pb-1">
        {#each g.rows as r (r.id + (r.seq ?? ''))}
          {@const p = live ? rowPercent(r) : null}
          <li class="flex items-start gap-3 py-1.5 pl-10 pr-3">
            <div class="min-w-0 flex-1">
              <p class="break-all text-[12px] text-white">{r.place}</p>
              {#if r.disk && r.disk !== r.place}<p class="break-all font-mono text-[11px] text-text-faint">{r.disk}</p>{/if}
              {#if r.error}<p class="break-words text-[11px] text-red-400">{r.error}</p>{/if}
            </div>
            <span class="micro shrink-0 tabular-nums {r.outcome === 'failed' ? 'text-red-400' : 'text-text-faint'}">
              {#if live}{p == null ? fmtSize(r.bytes) : `${p}%`}{:else}{fmtSize(r.bytes)} · {(r.outcome || '').toUpperCase()}{/if}
            </span>
          </li>
        {/each}
      </ul>
    {/if}
  </li>
{/snippet}

{#if !canAsk}
  <p class="text-[13px] text-text-dim">{store.isDemo ? 'The demo has no box to keep a history.' : 'Connect a Castle box in Settings to see its uploads and downloads.'}</p>
{:else}
  <div class="flex flex-col gap-5">
    {#if view?.everyone}
      <div class="flex flex-wrap items-center gap-1.5" role="group" aria-label="Whose transfers">
        {#each [{ id: '', name: 'Everyone' }, ...shell.users] as u (u.id)}
          <button class="micro expo t-hover border px-2.5 py-1.5 {person === u.id ? 'border-chiral text-chiral' : 'border-hairline text-text-dim hover:text-white'}" onclick={() => (person = u.id)}>{u.name.toUpperCase()}</button>
        {/each}
      </div>
    {:else if view && !isOwner}
      <label class="flex items-center gap-2 text-[13px] text-text-dim">
        <input type="checkbox" checked={!view.private} onchange={(e) => setPrivate(!e.currentTarget.checked)} />
        Let the owner of the box see my uploads and downloads
        {#if view.private}<Lock class="h-3.5 w-3.5 text-text-faint" />{/if}
      </label>
    {/if}

    <section>
      <p class="micro text-text-faint">MOVING NOW ON THE BOX</p>
      {#if !view && !problem}
        <p class="mt-2 flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle class="h-3.5 w-3.5 animate-spin" />Asking the box…</p>
      {:else if !running.length}
        <p class="mt-2 text-[13px] text-text-dim">Nothing is moving to or from the box right now.</p>
      {:else}
        <ul class="glass mt-2 divide-y divide-hairline-faint">
          {#each running as g (g.key)}{@render group(g, true)}{/each}
        </ul>
      {/if}
    </section>

    {#if showHistory}
      <section>
        <div class="flex items-center gap-3">
          <p class="micro flex-1 text-text-faint">HISTORY · KEPT FOR GOOD</p>
          {#if shell.isAdmin && typeof source.transfersVerify === 'function'}
            <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={check} disabled={checking}>
              <ShieldCheck class="h-3.5 w-3.5" />{checking ? 'CHECKING' : 'CHECK'}
            </button>
          {/if}
        </div>
        {#if verdict}
          <p class="mt-2 text-[12px] {verdict.intact ? 'text-text-dim' : 'text-red-400'}">
            {verdict.intact ? `All ${verdict.entries} entries are as they were written.` : `Entry ${verdict.brokenAt} was changed or removed after it was written.`}
          </p>
        {/if}
        {#if !past.length}
          <p class="mt-2 text-[13px] text-text-dim">{view ? 'No uploads or downloads yet.' : ''}</p>
        {:else}
          <ul class="glass mt-2 divide-y divide-hairline-faint">
            {#each past as g (g.key)}{@render group(g, false)}{/each}
          </ul>
          {#if more}
            <button class="micro expo t-hover mt-2 border border-hairline px-3 py-2 text-text-dim hover:text-white" onclick={loadOlder}>OLDER</button>
          {/if}
        {/if}
        <p class="micro mt-2 text-text-faint">NOTHING HERE CAN BE DELETED OR CHANGED</p>
      </section>
    {/if}
    {#if problem}<p class="text-[13px] text-chiral">{problem}</p>{/if}
  </div>
{/if}

<style>
  .moving {
    animation: moving 1.4s ease-in-out infinite;
  }
  @keyframes moving {
    from { transform: translateX(-100%); }
    to { transform: translateX(300%); }
  }
  @media (prefers-reduced-motion: reduce) {
    .moving { animation: none; width: 100%; opacity: 0.5; }
  }
</style>
