<!-- ResultsPanel: what a Castle script's runs found, from the box's database. The update in
     words first (today against the days before it), the tracked values over time, the newest
     run and the line it is on or failed at, its pictures, the rows of each dataset, and the
     runs before it. -->
<script>
  import { untrack } from 'svelte';
  import { TrendingDown, TrendingUp, CircleAlert, CircleCheck, LoaderCircle, Image, ScrollText, Table, FileText, Download } from '@lucide/svelte';
  import { BTN } from '../../lib/clones-ui.js';
  import Sparkline from './Sparkline.svelte';
  import { openLink } from '../../lib/outside.js';
  import { zip, csvLine } from '../../lib/zip.js';

  let { source, automation } = $props();

  const ROWS_SHOWN = 25;
  const STATUS = {
    starting: { label: 'STARTING', tone: 'text-chiral', icon: LoaderCircle },
    running: { label: 'RUNNING', tone: 'text-chiral', icon: LoaderCircle },
    done: { label: 'DONE', tone: 'text-live', icon: CircleCheck },
    failed: { label: 'FAILED', tone: 'text-chiral', icon: CircleAlert },
    stopped: { label: 'STOPPED', tone: 'text-text-faint', icon: CircleAlert },
  };

  let results = $state(null);
  let problem = $state('');
  let shots = $state({}); // "<run>/<n>" -> object URL
  let bigShot = $state('');
  let openSet = $state('');
  let showAll = $state(false);
  let showLog = $state(false);
  let showPages = $state(false);
  /** A kept page open in the viewer: its name and HTML (shown in a frame with no scripts). */
  let page = $state(null);
  let pageView = $state('picture');
  let pageProblem = $state('');

  const latest = $derived(results?.runs?.[0]);
  /** Re-read when the newest run moves on: a new run, a new line, a new status. */
  const pulse = $derived(`${automation.latest?.run?.id}|${automation.latest?.run?.status}|${automation.latest?.run?.line}`);
  const money = (name) => /price|cost/i.test(name);
  const fmt = (name, v) => (v == null ? '-' : money(name) ? `$${Number(v).toFixed(2)}` : Number.isInteger(v) ? String(v) : Number(v).toFixed(2));
  const when = (ms) => (ms ? new Date(ms).toLocaleString([], { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' }) : '');

  async function load() {
    try {
      results = await source.cloneResults(automation.id);
      problem = '';
      for (const run of results.runs.slice(0, 1)) {
        for (const s of run.shots) {
          const key = `${run.id}/${s.n}`;
          if (!shots[key] && source.cloneResultShot) shots[key] = await source.cloneResultShot(key).catch(() => '');
        }
      }
    } catch (err) {
      problem = err?.message || 'The results could not be read';
    }
  }

  $effect(() => {
    pulse;
    untrack(load);
  });
  $effect(() => () => Object.values(shots).forEach((url) => url?.startsWith('blob:') && URL.revokeObjectURL(url)));

  /** The cell as text: numbers rounded, links as links. */
  function cell(value) {
    if (value == null) return '';
    if (typeof value === 'number') return Number.isInteger(value) ? String(value) : value.toFixed(2);
    return String(value);
  }
  const size = (n) => (n >= 1024 * 1024 ? `${(n / 1024 / 1024).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`);

  /** Opens a kept page: its picture (when the run took one under the same name) and its HTML,
      with the site's own address for when it is wanted (it may need the run's session). */
  async function openPage(run, p, link = '') {
    pageProblem = '';
    const shot = run.shots?.find((s) => s.label === p.name);
    try {
      page = { name: p.name, link, picture: shot ? shots[`${run.id}/${shot.n}`] || '' : '', html: await source.cloneResultPage(`${run.id}/${p.n}`) };
      pageView = page.picture ? 'picture' : 'page';
    } catch (err) {
      pageProblem = err?.message || 'That page could not be read';
    }
  }

  /** Saves the open page as an .html file on this device. */
  function savePage() {
    if (!page) return;
    const url = URL.createObjectURL(new Blob([page.html], { type: 'text/html' }));
    const a = document.createElement('a');
    a.href = url;
    a.download = `${page.name.replace(/[^\w.-]+/g, '-').slice(0, 100) || 'page'}.html`;
    a.click();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  }
  const isLink = (v) => typeof v === 'string' && /^https?:\/\//.test(v);
  /** The page the newest run kept for this row (named after one of its values: a case number), if any. */
  const keptFor = (row) => latest?.pages?.find((p) => Object.values(row).some((v) => typeof v === 'string' && v === p.name));
  /** A site's own address can need the session the run had (a court's case page sends anyone
      else to its home page), so the page the run kept comes first, and the site's opens outside. */
  /** One list as a ZIP on this device: its CSV, and every page the run kept for a row in
      cases/. The CSV's "document" column names that row's file, so it opens from the unzipped
      folder in any browser; the site's own links stay in their columns. */
  let exporting = $state('');
  const slug = (text) => String(text).replace(/[^\w.-]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 80) || 'results';
  async function exportZip(d) {
    exporting = d.name;
    pageProblem = '';
    try {
      const files = [];
      const used = new Set();
      const lines = [csvLine(['document', ...d.columns])];
      for (const row of d.rows) {
        const kept = keptFor(row);
        let doc = '';
        if (kept) {
          const base = `cases/${slug(kept.name)}`;
          doc = `${base}.html`;
          for (let i = 2; used.has(doc); i++) doc = `${base}-${i}.html`;
          used.add(doc);
          files.push({ name: doc, data: await source.cloneResultPage(`${latest.id}/${kept.n}`) });
        }
        lines.push(csvLine([doc, ...d.columns.map((c) => row[c])]));
      }
      // A byte-order mark, so Excel reads the names as UTF-8.
      files.unshift({ name: `${slug(d.name)}.csv`, data: `\ufeff${lines.join('\r\n')}\r\n` });
      const url = URL.createObjectURL(new Blob([zip(files)], { type: 'application/zip' }));
      const a = document.createElement('a');
      a.href = url;
      a.download = `${slug(automation?.name || 'results')}-${slug(d.name)}-${new Date(d.at || Date.now()).toISOString().slice(0, 10)}.zip`;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (err) {
      pageProblem = err?.message || 'The export could not be made';
    } finally {
      exporting = '';
    }
  }

  /** Where the script starts (its `website` line): opened first, a site's own links work in that browser. */
  const siteStart = $derived.by(() => {
    const at = /^\s*website\s+(\S+)/m.exec(automation?.script || '')?.[1] || '';
    return !at ? '' : /^https:\/\//.test(at) ? at : /^[a-z]+:/i.test(at) ? '' : `https://${at}`;
  });
</script>

<section class="min-w-0 border border-hairline bg-black/30 p-3 sm:p-4" aria-label="Results">
  {#if problem}
    <p class="text-[13px] text-text-dim">{problem}</p>
  {:else if !results}
    <p class="micro text-text-faint">READING THE RESULTS</p>
  {:else if !results.runs.length}
    <p class="text-[13px] leading-relaxed text-text-dim">No runs yet. Press Start, or turn on Run every day in its rules: what it finds shows up here and stays in Castle's database.</p>
  {:else}
    {#if results.update}
      <p class="text-[15px] leading-relaxed text-white">{results.update}</p>
    {/if}

    {#each results.metrics as m (m.name)}
      {@const values = m.points.map((p) => p.value)}
      {@const last = values.at(-1)}
      {@const first = values[0]}
      {@const Trend = last <= first ? TrendingDown : TrendingUp}
      <div class="mt-4 grid items-center gap-4 sm:grid-cols-[minmax(0,14rem)_minmax(0,1fr)]">
        <div>
          <p class="micro text-text-faint">{m.name.toUpperCase()}</p>
          <p class="mt-1 flex items-center gap-2 text-[24px] font-bold text-white">
            {fmt(m.name, last)}
            {#if values.length > 1}<Trend class="h-4 w-4 text-text-dim" aria-hidden="true" />{/if}
          </p>
          <p class="micro text-text-faint">
            {m.points.length} READING{m.points.length === 1 ? '' : 'S'} · LOW {fmt(m.name, Math.min(...values))} · HIGH {fmt(m.name, Math.max(...values))}
            {#if m.better}· {m.better.toUpperCase()} IS BETTER{/if}
          </p>
        </div>
        {#if m.points.length > 1}
          <Sparkline points={m.points} label={m.name} format={(v) => fmt(m.name, v)} />
        {:else}
          <p class="text-[12px] text-text-dim">One reading so far. The line draws itself as the days add up.</p>
        {/if}
      </div>
    {/each}

    {#if latest}
      {@const st = STATUS[latest.status] || STATUS.stopped}
      <div class="mt-4 flex flex-wrap items-center gap-x-3 gap-y-1 border-t border-hairline pt-3 text-[13px]">
        <span class="micro flex items-center gap-1.5 {st.tone}"><st.icon class="h-3.5 w-3.5 {latest.status === 'running' || latest.status === 'starting' ? 'animate-spin' : ''}" /> {st.label}</span>
        <span class="text-text-dim">{when(latest.started)}{latest.trigger === 'schedule' ? ' · on its schedule' : ''}</span>
        {#if latest.status === 'running' && latest.said.startsWith('waiting for you')}
          <span class="text-[13px] font-semibold text-chiral">line {latest.line}: {latest.said}</span>
        {:else if latest.status === 'running' && latest.line}
          <span class="font-mono text-[12px] text-white">line {latest.line}: {latest.said}</span>
        {:else if latest.status === 'starting'}
          <span class="text-text-dim">getting the machine ready (the first run installs a browser)</span>
        {/if}
      </div>
      {#if latest.message}
        <p class="mt-1 text-[13px] leading-relaxed {latest.status === 'failed' ? 'text-chiral' : 'text-text-dim'}">
          {#if latest.line}<span class="font-mono text-[12px]">line {latest.line}{latest.said ? `: ${latest.said}` : ''}. </span>{/if}{latest.message}
        </p>
      {:else if latest.status === 'done' && latest.said}
        <p class="mt-1 text-[13px] text-text-dim">{latest.said}</p>
      {/if}
      {#if latest.shots.length}
        <div class="mt-3 flex flex-wrap gap-2">
          {#each latest.shots as s (s.n)}
            {@const url = shots[`${latest.id}/${s.n}`]}
            <button type="button" class="group w-36 text-left" title={s.label} onclick={() => (bigShot = url || '')}>
              {#if url}<img src={url} alt={s.label} class="aspect-video w-full border border-hairline object-cover object-top group-hover:border-chiral/60" />{:else}<span class="grid aspect-video w-full place-items-center border border-hairline"><Image class="h-4 w-4 text-text-faint" /></span>{/if}
              <span class="micro mt-1 block truncate text-text-faint">{s.label.toUpperCase()}</span>
            </button>
          {/each}
        </div>
      {/if}
    {/if}

    {#if latest?.pages?.length && source.cloneResultPage}
      <div class="mt-4">
        <button type="button" class="micro flex items-center gap-2 text-text-faint hover:text-white" aria-expanded={showPages} onclick={() => (showPages = !showPages)}>
          <FileText class="h-3.5 w-3.5" /> PAGES KEPT · {latest.pages.length}
        </button>
        {#if showPages}
          <ul class="mt-2 max-h-80 divide-y divide-hairline/60 overflow-auto border border-hairline text-[12px]">
            {#each latest.pages as p (p.n)}
              <li>
                <button type="button" class="flex w-full items-center justify-between gap-3 p-2 text-left text-text-dim hover:bg-white/5 hover:text-white" onclick={() => openPage(latest, p)}>
                  <span class="truncate">{p.name}</span>
                  <span class="micro shrink-0 text-text-faint">{size(p.bytes)}</span>
                </button>
              </li>
            {/each}
          </ul>
        {/if}
        {#if pageProblem}<p class="mt-1 text-[12px] text-chiral">{pageProblem}</p>{/if}
      </div>
    {/if}

    {#each results.datasets as d (d.name)}
      {@const open = openSet === d.name || (openSet === '' && d === results.datasets[0])}
      <div class="mt-4">
        <button type="button" class="micro flex items-center gap-2 text-text-faint hover:text-white" aria-expanded={open} onclick={() => (openSet = open ? '-' : d.name)}>
          <Table class="h-3.5 w-3.5" /> {d.name.toUpperCase()} · {d.total} ROW{d.total === 1 ? '' : 'S'} · {when(d.at)}
        </button>
        {#if open}
          {#if source.cloneResultPage && d.rows.length}
            <button type="button" class="{BTN} mb-2" disabled={exporting === d.name} onclick={() => exportZip(d)}>
              {#if exporting === d.name}<LoaderCircle class="h-3.5 w-3.5 animate-spin" />{:else}<Download class="h-3.5 w-3.5" />{/if} EXPORT ZIP (CSV + PAGES)
            </button>
            {#if pageProblem}<p class="mb-2 text-[12px] text-chiral">{pageProblem}</p>{/if}
          {/if}
          {#if siteStart && d.rows.some((row) => Object.values(row).some(isLink))}
            <!-- A court's case links open only in a browser that has started a search there (its
                 human check and its list of courts live in that browser's session). -->
            <p class="micro mb-2 text-text-faint">
              THE LINKS OPEN IN A BROWSER THAT HAS STARTED A SEARCH ON THE SITE (PICK ITS RECORDS, PASS ITS CHECK), THEN STAY OPEN THERE A WHILE:
              <button type="button" class="text-bridge underline" onclick={() => openLink(siteStart)}>OPEN THE SITE FIRST ↗</button>
            </p>
          {/if}
          <div class="mt-2 max-h-80 overflow-auto border border-hairline">
            <table class="w-full text-left text-[12px]">
              <thead class="micro sticky top-0 bg-panel-solid text-text-faint">
                <tr>{#each d.columns as c (c)}<th class="whitespace-nowrap p-2 font-normal">{c.toUpperCase()}</th>{/each}</tr>
              </thead>
              <tbody>
                {#each d.rows.slice(0, showAll ? d.rows.length : ROWS_SHOWN) as row, i (i)}
                  <tr class="border-t border-hairline/60 text-text-dim">
                    {#each d.columns as c (c)}
                      <td class="max-w-[24rem] truncate p-2 {typeof row[c] === 'number' ? 'text-right font-mono text-white' : ''}" title={cell(row[c])}>
                        {#if isLink(row[c])}
                          {@const kept = keptFor(row)}
                          <span class="flex items-center gap-3 whitespace-nowrap">
                            <button type="button" class="text-bridge underline" title={row[c]} onclick={() => openLink(row[c])}>open ↗</button>
                            {#if kept && source.cloneResultPage}<button type="button" class="text-text-faint underline" onclick={() => openPage(latest, kept, row[c])} title="The page as the run saw it">as the run saw it</button>{/if}
                          </span>
                        {:else}{cell(row[c])}{/if}
                      </td>
                    {/each}
                  </tr>
                {/each}
              </tbody>
            </table>
          </div>
          {#if d.rows.length > ROWS_SHOWN}
            <button type="button" class="{BTN} mt-2" onclick={() => (showAll = !showAll)}>{showAll ? 'FEWER ROWS' : `ALL ${d.rows.length} ROWS`}</button>
          {/if}
        {/if}
      </div>
    {/each}

    {#if results.runs.length > 1}
      <details class="mt-4">
        <summary class="micro cursor-pointer text-text-faint hover:text-white">EARLIER RUNS</summary>
        <ul class="mt-2 space-y-1 text-[12px]">
          {#each results.runs.slice(1) as r (r.id)}
            {@const st = STATUS[r.status] || STATUS.stopped}
            <li class="grid grid-cols-[8rem_5rem_minmax(0,1fr)] gap-3 text-text-dim">
              <span>{when(r.started)}</span>
              <span class="micro {st.tone}">{st.label}</span>
              <span class="truncate" title={r.update || r.message || r.said}>{r.status === 'failed' ? `line ${r.line}: ${r.message}` : r.update || r.said || `${r.rows} rows`}</span>
            </li>
          {/each}
        </ul>
      </details>
    {/if}

    {#if results.log.length}
      <button type="button" class="{BTN} mt-3" aria-pressed={showLog} onclick={() => (showLog = !showLog)}><ScrollText class="h-3.5 w-3.5" /> WHAT THE SCRIPT SAID</button>
      {#if showLog}
        <pre class="mt-2 max-h-56 overflow-auto border border-hairline bg-black/60 p-3 font-mono text-[11px] leading-relaxed text-text-dim">{results.log.map((l) => `${l.line ? `line ${l.line}  ` : ''}${l.text}`).join('\n')}</pre>
      {/if}
    {/if}
  {/if}
</section>

{#if page}
  <div class="fixed inset-0 z-50 flex flex-col bg-black/90 p-3 sm:p-6" role="dialog" aria-modal="true" aria-label={page.name}>
    <div class="mb-2 flex items-center gap-2">
      <p class="min-w-0 flex-1 truncate text-[13px] text-white">{page.name}</p>
      {#if page.picture}
        <button type="button" class={BTN} aria-pressed={pageView === 'picture'} onclick={() => (pageView = 'picture')}>PICTURE</button>
        <button type="button" class={BTN} aria-pressed={pageView === 'page'} onclick={() => (pageView = 'page')}>PAGE</button>
      {/if}
      <button type="button" class={BTN} onclick={savePage}><Download class="h-3.5 w-3.5" /> SAVE</button>
      <button type="button" class={BTN} onclick={() => (page = null)}>CLOSE</button>
    </div>
    {#if pageView === 'picture' && page.picture}
      <div class="min-h-0 flex-1 overflow-auto border border-hairline bg-white"><img src={page.picture} alt={page.name} class="w-full" /></div>
    {:else}
      <!-- Another site's HTML: sandboxed, so none of its scripts run and it reaches nothing of Castle. -->
      <iframe title={page.name} sandbox="" srcdoc={page.html} class="min-h-0 w-full flex-1 border border-hairline bg-white"></iframe>
    {/if}
    {#if page.link}
      <p class="micro mt-2 text-text-faint">
        KEPT BY THE RUN. THE SITE'S OWN ADDRESS ONLY WORKS INSIDE A SEARCH ON THAT SITE:
        <button type="button" class="text-bridge underline" onclick={() => openLink(page.link)}>OPEN IT THERE ↗</button>
      </p>
    {/if}
  </div>
{/if}

{#if bigShot}
  <button type="button" class="fixed inset-0 z-50 grid place-items-center bg-black/85 p-6" aria-label="Close the picture" onclick={() => (bigShot = '')}>
    <img src={bigShot} alt="What the machine's browser showed" class="max-h-full max-w-full border border-hairline" />
  </button>
{/if}
