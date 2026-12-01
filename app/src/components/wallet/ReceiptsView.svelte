<!-- ReceiptsView: receipts with a photo or PDF (kept encrypted in your space on the box) and what
     you type about them. Totals per month; what can still be returned and what is still under
     warranty, soonest first; and a link to the imported transaction with the same date and
     amount when there is one. Reading the text on a receipt by itself is not built: it would
     need an outside package, so the store, date and total are typed in. -->
<script>
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Search, Plus, Receipt, Link2, Paperclip, PenLine, Trash2, Undo2, ShieldCheck } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { itemIn } from '../../lib/motion.js';
  import { money, showDate, showMonth, daysUntil, inDays, today, parseMoney, centsToInput } from '../../lib/wallet.js';
  import Sheet from './Sheet.svelte';
  import WalletFile from './WalletFile.svelte';
  import { INPUT, AREA, LABEL, BTN, BTN_PRIMARY } from './ui.js';

  let { source, onlocked } = $props();

  const MAX_FILE = 10 * 1024 * 1024;

  let data = $state(null);
  let payers = $state([]); // cards and accounts it may have been paid with: [{ id, label }]
  let query = $state('');
  let open = $state(null);
  let editing = $state(null); // a draft
  let picked = $state(null); // a file chosen in the editor
  let error = $state('');
  let saving = $state(false);
  let fileInput = $state(null);

  const byId = $derived(new Map((data?.receipts || []).map((r) => [r.id, r])));
  const shown = $derived.by(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return (data?.receipts || []).filter((r) => words.every((w) => `${r.store} ${r.notes} ${r.paidWithLabel} ${r.date}`.toLowerCase().includes(w)));
  });
  const returnable = $derived((data?.returnable || []).map((id) => byId.get(id)).filter(Boolean));
  const warranty = $derived((data?.warranty || []).map((id) => byId.get(id)).filter(Boolean));

  async function load() {
    try {
      data = await source.walletReceipts();
      if (open) open = data.receipts.find((r) => r.id === open.id) || null;
    } catch (err) {
      if (!onlocked(err)) store.toast(err?.message || 'Your receipts could not be read');
    }
  }

  async function loadPayers() {
    try {
      const [items, money] = await Promise.all([source.walletItems(), source.walletMoney()]);
      payers = [
        ...items.filter((i) => i.kind === 'card').map((i) => ({ id: i.id, label: `${i.label}${i.last4 ? ` ·· ${i.last4}` : ''}` })),
        ...money.accounts.map((a) => ({ id: a.id, label: `${a.name}${a.last4 ? ` ·· ${a.last4}` : ''}` })),
      ];
    } catch {
      payers = [];
    }
  }

  function startEdit(r = null) {
    error = '';
    picked = null;
    editing = r
      ? { id: r.id, store: r.store, date: r.date, total: centsToInput(r.total), paidWith: r.paidWith || '', returnBy: r.returnBy || '', warrantyUntil: r.warrantyUntil || '', notes: r.notes || '' }
      : { store: '', date: today(), total: '', paidWith: '', returnBy: '', warrantyUntil: '', notes: '' };
    if (!payers.length) loadPayers();
  }

  function pickFile(e) {
    const file = e.currentTarget.files?.[0];
    e.currentTarget.value = '';
    if (!file) return;
    if (file.size > MAX_FILE) return (error = 'That file is over 10 MB.');
    if (!/^image\/|^application\/pdf$/.test(file.type)) return (error = 'Choose a photo or a PDF.');
    error = '';
    picked = file;
  }

  async function save(e) {
    e.preventDefault();
    error = '';
    const total = parseMoney(editing.total);
    if (!editing.store.trim()) return (error = 'Which store was it?');
    if (total == null) return (error = 'Type the total as a number, like 24.99');
    saving = true;
    try {
      const saved = await source.walletReceiptSave({ ...editing, total: Math.abs(total) });
      if (picked) await source.walletFileUpload(saved.id, picked);
      store.toast(editing.id ? 'Saved' : 'Receipt added');
      editing = null;
      picked = null;
      await load();
    } catch (err) {
      error = err?.message || 'That could not be saved';
    }
    saving = false;
  }

  async function remove(r) {
    if (!(await ask(`Delete the receipt from ${r.store}${r.file ? ' and its file' : ''}?`, { yes: 'Delete', danger: true }))) return;
    try {
      await source.walletReceiptDelete(r.id);
      open = null;
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be deleted');
    }
  }

  async function link(r) {
    try {
      await source.walletReceiptLink(r.id, r.suggest.id);
      store.toast('Linked to the transaction');
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be linked');
    }
  }

  $effect(() => {
    void source;
    untrack(load);
  });
</script>

{#snippet ending(list, field, title, Icon)}
  {#if list.length}
    <div class="glass p-4">
      <p class="micro flex items-center gap-2 text-text-faint"><Icon class="h-3.5 w-3.5" /> {title}</p>
      <ul class="mt-2 space-y-1.5">
        {#each list.slice(0, 5) as r (r.id)}
          {@const days = daysUntil(r[field])}
          <li>
            <button class="expo t-hover flex w-full items-center gap-3 text-left text-[13px]" onclick={() => (open = r)}>
              <span class="min-w-0 flex-1 truncate text-white">{r.store}</span>
              <span class="shrink-0 {days <= 7 ? 'text-chiral' : 'text-text-dim'}">{showDate(r[field], true)} · {inDays(days)}</span>
            </button>
          </li>
        {/each}
      </ul>
    </div>
  {/if}
{/snippet}

{#if !data}
  <p class="text-[13px] text-text-dim">Reading your receipts…</p>
{:else}
  <div class="flex flex-wrap items-center gap-2">
    <label class="relative min-w-0 flex-1 basis-56">
      <Search class="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-text-faint" />
      <input class="{INPUT} pl-9" bind:value={query} placeholder="Search receipts" aria-label="Search receipts" />
    </label>
    <button class={BTN + ' h-11'} onclick={() => startEdit()}><Plus class="h-4 w-4" /> ADD A RECEIPT</button>
  </div>

  {#if returnable.length || warranty.length}
    <div class="mt-3 grid gap-3 sm:grid-cols-2">
      {@render ending(returnable, 'returnBy', 'RETURNABLE UNTIL', Undo2)}
      {@render ending(warranty, 'warrantyUntil', 'UNDER WARRANTY UNTIL', ShieldCheck)}
    </div>
  {/if}

  {#if !data.receipts.length}
    <div class="glass mt-4 p-6 text-center">
      <p class="text-[14px] text-white">No receipts yet.</p>
      <p class="mt-1 text-[13px] text-text-dim">Add one with a photo or a PDF, so returns and warranties are easy to prove.</p>
    </div>
  {:else}
    {#each data.months as m (m.month)}
      {@const inMonth = shown.filter((r) => r.date.startsWith(m.month))}
      {#if inMonth.length}
        <div class="mt-4 flex items-baseline justify-between gap-3">
          <p class="micro text-text-faint">{showMonth(m.month).toUpperCase()}</p>
          <p class="text-[12px] tabular-nums text-text-dim">{money(m.total)} · {m.count} {m.count === 1 ? 'receipt' : 'receipts'}</p>
        </div>
        <ul class="mt-1 border border-hairline">
          {#each inMonth as r, i (r.id)}
            <li in:fly={itemIn(i)} class="border-b border-hairline-faint last:border-0">
              <button class="expo t-hover flex w-full items-center gap-3 px-3 py-3 text-left transition-colors hover:bg-white/[0.03]" onclick={() => (open = r)}>
                <Receipt class="h-5 w-5 shrink-0 text-text-faint" strokeWidth={1.75} />
                <span class="min-w-0 flex-1">
                  <span class="flex items-center gap-1.5 truncate text-[14px] font-semibold text-white">{r.store}{#if r.file}<Paperclip class="h-3.5 w-3.5 shrink-0 text-text-faint" />{/if}</span>
                  <span class="block truncate text-[12px] text-text-faint">{showDate(r.date)}{r.paidWithLabel ? ` · ${r.paidWithLabel}` : ''}{r.txn ? ' · linked' : r.suggest ? ' · a match was found' : ''}</span>
                </span>
                <span class="shrink-0 text-[14px] font-bold tabular-nums text-white">{money(r.total)}</span>
              </button>
            </li>
          {/each}
        </ul>
      {/if}
    {/each}
    {#if !shown.length}<p class="mt-4 text-[13px] text-text-dim">Nothing matches.</p>{/if}
  {/if}
  <p class="mt-4 max-w-3xl text-[12px] leading-relaxed text-text-dim">
    Pictures and PDFs are kept encrypted in your own space. Castle does not read the text on a receipt by itself, so the store, date and total are typed in.
  </p>
{/if}

{#if open && !editing}
  <Sheet title={open.store} onclose={() => (open = null)} wide>
    <p class="text-[24px] font-black tabular-nums text-white">{money(open.total)}</p>
    <p class="text-[13px] text-text-dim">{showDate(open.date)}{open.paidWithLabel ? ` · paid with ${open.paidWithLabel}` : ''}</p>
    <div class="mt-3 space-y-1 text-[13px]">
      {#if open.returnBy}<p class="{daysUntil(open.returnBy) < 0 ? 'text-text-faint' : 'text-white'}">Return by {showDate(open.returnBy)} ({inDays(daysUntil(open.returnBy))})</p>{/if}
      {#if open.warrantyUntil}<p class="{daysUntil(open.warrantyUntil) < 0 ? 'text-text-faint' : 'text-white'}">Under warranty until {showDate(open.warrantyUntil)} ({inDays(daysUntil(open.warrantyUntil))})</p>{/if}
    </div>
    {#if open.notes}<p class="mt-3 whitespace-pre-wrap break-words text-[13px] text-text-dim">{open.notes}</p>{/if}
    {#if open.txn}
      <p class="mt-3 flex items-center gap-2 text-[13px] text-live"><Link2 class="h-4 w-4" /> Linked to its transaction.</p>
    {:else if open.suggest}
      <div class="mt-3 border border-bridge/40 bg-bridge-dim p-3">
        <p class="text-[13px] text-white">A transaction matches: {showDate(open.suggest.date, true)} · {open.suggest.description} · {money(open.suggest.amount)}</p>
        <button class="{BTN} mt-2" onclick={() => link(open)}><Link2 class="h-3.5 w-3.5" /> LINK TO THE MATCHING TRANSACTION</button>
      </div>
    {/if}
    {#if open.file}<div class="mt-4"><WalletFile {source} owner={open.id} file={open.file} /></div>{/if}
    <div class="mt-4 flex justify-between gap-2">
      <button class="{BTN} h-11 hover:border-red-400/60" onclick={() => remove(open)}><Trash2 class="h-4 w-4" /> DELETE</button>
      <button class={BTN + ' h-11'} onclick={() => startEdit(open)}><PenLine class="h-4 w-4" /> CHANGE</button>
    </div>
  </Sheet>
{/if}

{#if editing}
  <Sheet title={editing.id ? 'Change the receipt' : 'New receipt'} onclose={() => (editing = null)}>
    <form class="space-y-4" onsubmit={save}>
      <label class="block">
        <span class={LABEL}>STORE</span>
        <input class={INPUT} bind:value={editing.store} maxlength="80" placeholder="Everything Store" />
      </label>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class={LABEL}>DATE</span>
          <input class={INPUT} type="date" bind:value={editing.date} />
        </label>
        <label class="block">
          <span class={LABEL}>TOTAL</span>
          <input class={INPUT} bind:value={editing.total} inputmode="decimal" placeholder="0.00" />
        </label>
      </div>
      <label class="block">
        <span class={LABEL}>PAID WITH</span>
        <select class={INPUT} bind:value={editing.paidWith}>
          <option value="">Not saying</option>
          {#each payers as p (p.id)}<option value={p.id}>{p.label}</option>{/each}
        </select>
      </label>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class={LABEL}>RETURN BY</span>
          <input class={INPUT} type="date" bind:value={editing.returnBy} />
        </label>
        <label class="block">
          <span class={LABEL}>WARRANTY UNTIL</span>
          <input class={INPUT} type="date" bind:value={editing.warrantyUntil} />
        </label>
      </div>
      <label class="block">
        <span class={LABEL}>ITEMS AND NOTES</span>
        <textarea class={AREA} rows="3" bind:value={editing.notes} maxlength="4000"></textarea>
      </label>
      <div>
        <input bind:this={fileInput} type="file" accept="image/*,application/pdf" class="hidden" onchange={pickFile} />
        <button type="button" class={BTN + ' h-11'} onclick={() => fileInput.click()}><Paperclip class="h-4 w-4" /> {picked ? 'CHOOSE ANOTHER' : 'PHOTO OR PDF'}</button>
        {#if picked}<p class="mt-1 truncate text-[12px] text-text-faint">{picked.name}</p>{/if}
      </div>
      {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}
      <div class="flex justify-end gap-2">
        <button type="button" class={BTN + ' h-11'} onclick={() => (editing = null)}>CANCEL</button>
        <button class={BTN_PRIMARY} disabled={saving}>{saving ? 'SAVING' : 'SAVE'}</button>
      </div>
    </form>
  </Sheet>
{/if}
