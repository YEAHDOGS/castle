<!-- ImportPanel: transactions from a file the person downloaded from their bank (CSV, OFX or
     QFX). Castle connects to no bank. The box reads the file and guesses which column is which;
     the person sees the guess and the first rows, can correct any column (the box reads the file
     again with the correction, so the rows and the count shown are what will be imported), then
     imports. Importing the same file twice adds nothing twice. -->
<script>
  import { Upload, FileText } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { money, showDate } from '../../lib/wallet.js';
  import Sheet from './Sheet.svelte';
  import { INPUT, LABEL, BTN, BTN_PRIMARY, readText } from './ui.js';

  let { source, account, onclose, ondone } = $props();

  const MAX_BYTES = 5 * 1024 * 1024;
  const ROLES = [
    ['date', 'DATE'],
    ['description', 'DESCRIPTION'],
    ['amount', 'AMOUNT'],
    ['debit', 'MONEY OUT'],
    ['credit', 'MONEY IN'],
    ['memo', 'MEMO'],
  ];

  let fileName = $state('');
  let text = $state('');
  let preview = $state(null);
  let mapping = $state(null);
  let busy = $state(false);
  let error = $state('');
  let input = $state(null);
  let rereading = $state(false);
  let asked = 0; // the newest re-read; an older answer arriving late is dropped

  const changed = $derived(!!preview?.guess && JSON.stringify(mapping) !== JSON.stringify(preview.guess));
  // Lines the box could not read: a count from the box, a list from older demo data.
  const problems = $derived(Array.isArray(preview?.problems) ? preview.problems : preview?.problems > 0 && !preview?.missing ? [`${preview.problems} ${preview.problems === 1 ? 'line' : 'lines'} could not be read and will be left out`] : []);

  // A corrected column: the box reads the file again with it, a moment after the last change.
  $effect(() => {
    if (!changed || !text || preview?.format !== 'csv') return;
    const want = { ...mapping };
    const timer = setTimeout(() => reread(want), 350);
    return () => clearTimeout(timer);
  });

  async function reread(want) {
    const mine = ++asked;
    rereading = true;
    error = '';
    try {
      const next = await source.walletImportPreview(account.id, text, want);
      if (mine !== asked) return;
      preview = next;
      mapping = next.guess ? { ...next.guess } : null;
    } catch (err) {
      if (mine === asked) error = err?.message || 'That file could not be read with those columns';
    } finally {
      if (mine === asked) rereading = false;
    }
  }
  const roleOf = (col) => ROLES.find(([role]) => mapping?.[role] === col)?.[1] || '';

  async function pick(e) {
    const file = e.currentTarget.files?.[0];
    e.currentTarget.value = '';
    if (!file) return;
    error = '';
    if (file.size > MAX_BYTES) return (error = 'That file is over 5 MB. Download a shorter date range.');
    busy = true;
    try {
      fileName = file.name;
      text = await readText(file);
      preview = await source.walletImportPreview(account.id, text);
      mapping = preview.guess ? { ...preview.guess } : null;
    } catch (err) {
      error = err?.message || 'That file could not be read';
      preview = null;
    }
    busy = false;
  }

  async function go() {
    busy = true;
    error = '';
    try {
      const done = await source.walletImport(account.id, text, preview.format === 'csv' ? mapping : null);
      text = '';
      store.toast(`${done.added} added${done.skipped ? `, ${done.skipped} already there or unreadable` : ''}`);
      ondone?.(done);
    } catch (err) {
      error = err?.message || 'That import did not work';
    }
    busy = false;
  }
</script>

<Sheet title={`Import into ${account.name}`} {onclose} wide>
  <p class="text-[13px] leading-relaxed text-text-dim">
    Castle does not connect to your bank. Download a CSV, OFX or QFX file from your bank's website (usually under statements or
    activity), then choose it here. The file is read on your box and kept nowhere but your wallet.
  </p>
  <input bind:this={input} type="file" accept=".csv,.ofx,.qfx,text/csv,application/x-ofx" class="hidden" onchange={pick} />
  <button class="{BTN} mt-4 h-11" onclick={() => input.click()} disabled={busy}><Upload class="h-4 w-4" /> {fileName ? 'CHOOSE ANOTHER FILE' : 'CHOOSE A FILE'}</button>
  {#if fileName}<p class="mt-2 flex items-center gap-2 truncate text-[12px] text-text-faint"><FileText class="h-3.5 w-3.5 shrink-0" /> {fileName}</p>{/if}

  {#if preview}
    <p class="mt-4 text-[13px] text-white">
      {preview.format === 'ofx' ? 'A bank file (OFX/QFX)' : 'A CSV file'} with {preview.count} {preview.count === 1 ? 'transaction' : 'transactions'}.
      {#if preview.balance}Its balance on {showDate(preview.balance.date)} was {money(preview.balance.amount)}: that is kept too.{/if}
    </p>
    {#each problems as problem}<p class="mt-1 text-[12px] text-chiral">{problem}</p>{/each}
    {#if preview.missing}<p class="mt-1 text-[12px] text-chiral">Nothing can be read yet: {preview.missing}.</p>{/if}

    {#if preview.format === 'csv' && mapping}
      <p class="micro mt-4 text-text-faint">WHICH COLUMN IS WHICH (CHANGE ANY THAT ARE WRONG)</p>
      <div class="mt-2 grid grid-cols-1 gap-3 sm:grid-cols-3">
        {#each ROLES as [role, word] (role)}
          <label class="block">
            <span class={LABEL}>{word}</span>
            <select class={INPUT} bind:value={mapping[role]}>
              <option value={-1}>None</option>
              {#each preview.columns as col, i (i)}<option value={i}>{col || `Column ${i + 1}`}</option>{/each}
            </select>
          </label>
        {/each}
      </div>
      <p class="mt-2 text-[11px] text-text-faint">Use either one amount column, or a money out and a money in column.</p>
      <div class="mt-3 flex flex-wrap gap-x-5 gap-y-2 text-[13px] text-text-dim">
        <label class="flex items-center gap-2"><input type="checkbox" bind:checked={mapping.dayFirst} /> Dates are day first (31/12/2026)</label>
        <label class="flex items-center gap-2"><input type="checkbox" bind:checked={mapping.negate} /> Flip signs (the bank shows spending as positive)</label>
      </div>
    {/if}

    {#if !changed && preview.parsed?.length}
      <p class="micro mt-4 text-text-faint">THE FIRST ROWS, AS THEY WILL BE IMPORTED</p>
      <ul class="mt-2 border border-hairline">
        {#each preview.parsed.slice(0, 8) as row, i (i)}
          <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2 text-[13px] last:border-0">
            <span class="w-20 shrink-0 text-text-faint">{row.date ? showDate(row.date, true) : '?'}</span>
            <span class="min-w-0 flex-1 truncate text-white">{row.description}</span>
            <span class="shrink-0 tabular-nums {row.amount < 0 ? 'text-white' : 'text-live'}">{money(row.amount)}</span>
          </li>
        {/each}
      </ul>
    {:else if preview.format === 'csv' && preview.rows?.length}
      <p class="micro mt-4 text-text-faint">THE FIRST ROWS OF THE FILE</p>
      <div class="mt-2 overflow-x-auto border border-hairline">
        <table class="w-full text-left text-[12px]">
          <thead>
            <tr>
              {#each preview.columns as col, i (i)}
                <th class="whitespace-nowrap border-b border-hairline px-2 py-1.5 font-normal {roleOf(i) ? 'text-chiral' : 'text-text-faint'}">{roleOf(i) || col || `Column ${i + 1}`}</th>
              {/each}
            </tr>
          </thead>
          <tbody>
            {#each preview.rows.slice(0, 6) as row, r (r)}
              <tr class="border-b border-hairline-faint last:border-0">
                {#each row as cell, c (c)}<td class="max-w-[12rem] truncate px-2 py-1.5 {roleOf(c) ? 'text-white' : 'text-text-dim'}">{cell}</td>{/each}
              </tr>
            {/each}
          </tbody>
        </table>
      </div>
      <p class="mt-1 text-[11px] text-text-faint">{rereading ? 'Reading the file again with your choices.' : 'Dates and amounts are worked out from your choices.'}</p>
    {/if}

    {#if error}<p class="mt-3 text-[13px] text-chiral" role="alert">{error}</p>{/if}
    <div class="mt-4 flex justify-end gap-2">
      <button class={BTN + ' h-11'} onclick={onclose}>CANCEL</button>
      <button class={BTN_PRIMARY} onclick={go} disabled={busy || rereading || !preview.count}>{busy ? 'IMPORTING' : `IMPORT ${preview.count}`}</button>
    </div>
  {:else if error}
    <p class="mt-3 text-[13px] text-chiral" role="alert">{error}</p>
  {/if}
</Sheet>
