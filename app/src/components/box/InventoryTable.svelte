<!-- InventoryTable: one of the box's inventory reports (castled/inventory/*.sh) as a table
     that can be searched and sorted, with quick filters where the report has them. Sizes
     come from the box in bytes and times in seconds; they are shown readably here and sorted
     by their numbers. -->
<script>
  import { untrack } from 'svelte';
  import { Search, RefreshCw, ArrowDown, ArrowUp, X } from '@lucide/svelte';
  import { fmtSize } from '../../lib/format.js';

  /** source: the box (or the demo). id: the report. filters: [{ id, label, test(row, col) }] quick filters. */
  let { source, id, filters = [] } = $props();

  const BYTES = new Set(['SIZE', 'USED', 'FREE', 'MEMORY', 'RECEIVED', 'SENT']);
  const SECONDS = new Set(['RUNNING FOR']);
  const SHOWN_AT_FIRST = 400;
  const STEP = 400;

  let report = $state(null);
  let problem = $state('');
  let loading = $state(false);
  let query = $state('');
  let sortBy = $state(-1);
  let descending = $state(false);
  let filter = $state('');
  let shown = $state(SHOWN_AT_FIRST);

  function duration(seconds) {
    const s = Number(seconds);
    if (!Number.isFinite(s)) return seconds;
    if (s < 60) return `${s} s`;
    if (s < 3600) return `${Math.floor(s / 60)} min`;
    if (s < 86400) return `${Math.floor(s / 3600)} h ${Math.floor((s % 3600) / 60)} min`;
    return `${Math.floor(s / 86400)} d ${Math.floor((s % 86400) / 3600)} h`;
  }

  function cell(column, value) {
    if (BYTES.has(column) && /^\d+$/.test(value)) return fmtSize(Number(value));
    if (SECONDS.has(column) && /^\d+$/.test(value)) return duration(value);
    return value;
  }

  async function load(from, which) {
    loading = true;
    try {
      const next = await from.hostInventoryReport(which);
      if (from !== source || which !== id) return;
      report = next;
      problem = '';
    } catch (err) {
      problem = err?.message || 'The report could not be read.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    const from = source;
    const which = id;
    untrack(() => {
      report = null;
      problem = '';
      query = '';
      filter = '';
      sortBy = -1;
      shown = SHOWN_AT_FIRST;
      load(from, which);
    });
  });

  const columns = $derived(report?.columns || []);
  const col = (name) => columns.indexOf(name);
  const rows = $derived.by(() => {
    if (!report) return [];
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    const quick = filters.find((f) => f.id === filter);
    let list = report.rows.filter((row) => (!quick || quick.test(row, col)) && words.every((w) => row.some((c) => c.toLowerCase().includes(w))));
    if (sortBy >= 0) {
      const numeric = list.every((row) => row[sortBy] === '-' || row[sortBy] === '' || !Number.isNaN(Number(row[sortBy])));
      list = [...list].sort((a, b) => {
        const x = a[sortBy] ?? '';
        const y = b[sortBy] ?? '';
        const order = numeric ? (Number(x) || 0) - (Number(y) || 0) : x.localeCompare(y, undefined, { numeric: true, sensitivity: 'base' });
        return descending ? -order : order;
      });
    }
    return list;
  });

  function sort(i) {
    if (sortBy === i) descending = !descending;
    else {
      sortBy = i;
      descending = BYTES.has(columns[i]) || columns[i] === 'CPU %';
    }
  }
</script>

<div class="glass flex flex-wrap items-center gap-2 p-3">
  <label class="flex h-10 min-w-0 flex-1 items-center gap-2 border border-hairline px-3 focus-within:border-chiral/60">
    <Search class="h-4 w-4 shrink-0 text-text-faint" />
    <input class="min-w-0 flex-1 bg-transparent text-[14px] text-white outline-none placeholder:text-text-faint" placeholder="Search every column" bind:value={query} />
    {#if query}
      <button aria-label="Clear the search" onclick={() => (query = '')}><X class="h-4 w-4 text-text-dim" /></button>
    {/if}
  </label>
  {#each filters as f (f.id)}
    <button
      class="micro h-10 border px-3 font-bold transition-colors {filter === f.id ? 'border-chiral bg-chiral-dim text-white' : 'border-hairline text-text-dim hover:border-chiral/60'}"
      onclick={() => (filter = filter === f.id ? '' : f.id)}>{f.label.toUpperCase()}</button
    >
  {/each}
  <button
    class="expo t-hover micro flex h-10 items-center gap-2 border border-hairline px-3 font-bold text-white hover:border-chiral/60 disabled:opacity-50"
    disabled={loading}
    onclick={() => load(source, id)}
  >
    <RefreshCw class="h-3.5 w-3.5 {loading ? 'animate-spin' : ''}" /> {loading ? 'READING' : 'READ AGAIN'}
  </button>
</div>

{#if problem && !report}
  <p class="mt-3 text-[13px] text-chiral">{problem}</p>
{:else if !report}
  <p class="micro mt-4 text-text-faint">READING THE BOX…</p>
{:else}
  <p class="micro mt-3 text-text-faint">
    {rows.length === report.rows.length ? `${report.rows.length} ROWS` : `${rows.length} OF ${report.rows.length} ROWS`}
    · READ {new Date(report.at).toLocaleTimeString()}{report.limited ? ' · AS CASTLE’S OWN ACCOUNT: A FEW ROOT-ONLY DETAILS ARE LEFT OUT' : ''}
  </p>
  <div class="glass mt-2 overflow-x-auto">
    <table class="w-full text-left text-[13px]">
      <thead class="micro sticky top-0 bg-black/60 text-text-faint backdrop-blur">
        <tr>
          {#each columns as name, i (i)}
            <th class="whitespace-nowrap px-3 py-2 font-normal">
              <button class="flex items-center gap-1 hover:text-white {sortBy === i ? 'text-white' : ''}" onclick={() => sort(i)}>
                {name}
                {#if sortBy === i}
                  {#if descending}<ArrowDown class="h-3 w-3" />{:else}<ArrowUp class="h-3 w-3" />{/if}
                {/if}
              </button>
            </th>
          {/each}
        </tr>
      </thead>
      <tbody>
        {#each rows.slice(0, shown) as row, r (r)}
          <tr class="border-t border-hairline-faint align-top hover:bg-white/[0.03]">
            {#each row as value, i (i)}
              <td class="px-3 py-1.5 {i === 0 ? 'whitespace-nowrap font-medium text-white' : 'text-text-dim'} {columns[i] === 'COMMAND' || columns[i] === 'WHAT IT IS' || columns[i] === 'WHAT' || columns[i] === 'VALUE' ? 'min-w-[16rem] break-words' : 'whitespace-nowrap'} {value === 'failed' || value.startsWith('failed') ? 'text-chiral' : ''}">
                {cell(columns[i], value)}
              </td>
            {/each}
          </tr>
        {:else}
          <tr><td colspan={columns.length || 1} class="px-3 py-6 text-center text-text-dim">Nothing matches.</td></tr>
        {/each}
      </tbody>
    </table>
  </div>
  {#if rows.length > shown}
    <button class="micro mt-3 h-10 w-full border border-hairline font-bold text-white hover:border-chiral/60" onclick={() => (shown += STEP)}>
      SHOW {Math.min(STEP, rows.length - shown)} MORE
    </button>
  {/if}
{/if}
