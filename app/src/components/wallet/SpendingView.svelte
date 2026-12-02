<!-- SpendingView: where the money went in a month, by category, beside the month before; the
     places paid most that month; income against spending month by month; and the month's transactions, each of which can be put in
     another category (alone, or with everything else from the same payee). Transfers between
     your own accounts count as neither. -->
<script>
  import { untrack } from 'svelte';
  import { Search, Tag, X } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { money, showDate, showMonth, topPlaces, payeeKey } from '../../lib/wallet.js';
  import Sheet from './Sheet.svelte';
  import { INPUT, LABEL, BTN, BTN_PRIMARY } from './ui.js';

  let { source, onlocked } = $props();

  let data = $state(null);
  let month = $state('');
  let txns = $state([]);
  let query = $state('');
  let recat = $state(null); // { txn, category, all }
  let saving = $state(false);
  let rules = $state(null); // the category rules being changed

  const accountName = (id) => data?.accounts.find((a) => a.id === id)?.name || '';
  const spending = $derived(data?.spending);
  const biggest = $derived(Math.max(1, ...(spending?.categories || []).map((c) => Math.max(c.amount, c.prev))));
  const monthsShown = $derived(data?.months || []);
  const tallest = $derived(Math.max(1, ...monthsShown.map((m) => Math.max(m.income, m.spending))));
  const places = $derived(topPlaces(txns));
  const mostAtOnePlace = $derived(Math.max(1, ...places.map((p) => p.spent)));
  let list = $state(null); // the month's transactions, scrolled to when a place is picked
  let place = $state(null); // a place picked from Where it went: only its charges are listed

  /** Lists only that place's charges this month. */
  function pickPlace(p) {
    place = p;
    list?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
  const shownTxns = $derived.by(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return txns.filter((t) => (!place || payeeKey(t.description) === place.key) && words.every((w) => `${t.description} ${t.memo} ${t.category}`.toLowerCase().includes(w)));
  });

  async function load(which = month) {
    try {
      data = await source.walletMoney(which);
      if (data.spending.month !== month) place = null;
      month = data.spending.month;
      txns = await source.walletTransactions('', month);
    } catch (err) {
      if (!onlocked(err)) store.toast(err?.message || 'Spending could not be read');
    }
  }

  async function saveCategory(e) {
    e.preventDefault();
    if (!recat.category.trim()) return;
    saving = true;
    try {
      const { changed } = await source.walletCategory(recat.txn.id, recat.category.trim(), recat.all);
      store.toast(changed === 1 ? 'Moved' : `${changed} transactions moved`);
      recat = null;
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be changed');
    }
    saving = false;
  }

  async function openRules() {
    try {
      rules = (await source.walletRules()).map((r) => ({ ...r }));
    } catch (err) {
      store.toast(err?.message || 'The rules could not be read');
    }
  }

  async function saveRules(e) {
    e.preventDefault();
    saving = true;
    try {
      await source.walletRulesSave(rules.filter((r) => r.contains.trim() && r.category.trim()));
      rules = null;
      store.toast('Rules saved. Transactions you moved yourself keep their category.');
      await load();
    } catch (err) {
      store.toast(err?.message || 'The rules could not be saved');
    }
    saving = false;
  }

  $effect(() => {
    void source;
    untrack(() => load(''));
  });
</script>

{#if !data}
  <p class="text-[13px] text-text-dim">Reading your spending…</p>
{:else if !data.monthsWithData.length}
  <div class="glass p-6 text-center">
    <p class="text-[14px] text-white">No transactions yet.</p>
    <p class="mt-1 text-[13px] text-text-dim">Import a CSV, OFX or QFX file from your bank under Accounts, and your spending shows here.</p>
  </div>
{:else}
  <div class="flex flex-wrap items-center gap-3">
    <select class="{INPUT} sm:max-w-xs" value={month} onchange={(e) => load(e.currentTarget.value)} aria-label="Month">
      {#each data.monthsWithData as m (m)}<option value={m}>{showMonth(m)}</option>{/each}
    </select>
    <p class="min-w-0 flex-1 text-[13px] text-text-dim">
      {money(spending.total, { whole: true })} spent
      {#if spending.prevTotal}
        · {spending.total <= spending.prevTotal ? `${money(spending.prevTotal - spending.total, { whole: true })} less` : `${money(spending.total - spending.prevTotal, { whole: true })} more`} than {showMonth(spending.prev, true)}
      {/if}
    </p>
    <button class={BTN} onclick={openRules}><Tag class="h-3.5 w-3.5" /> CATEGORY RULES</button>
  </div>

  <div class="glass mt-3 p-4">
    <div class="flex flex-wrap items-center justify-between gap-2">
      <p class="micro text-text-faint">BY CATEGORY</p>
      <p class="flex items-center gap-3 text-[11px] text-text-faint">
        <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 bg-chiral"></span>{showMonth(spending.month, true)}</span>
        <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 bg-white/20"></span>{showMonth(spending.prev, true)}</span>
      </p>
    </div>
    <ul class="mt-3 space-y-3">
      {#each spending.categories as c (c.category)}
        <li>
          <div class="flex items-baseline justify-between gap-3 text-[13px]">
            <span class="min-w-0 truncate text-white">{c.category}</span>
            <span class="shrink-0 tabular-nums text-text-dim"><span class="text-white">{money(c.amount, { whole: true })}</span> · {money(c.prev, { whole: true })}</span>
          </div>
          <svg viewBox="0 0 100 10" preserveAspectRatio="none" class="mt-1 block h-3 w-full" aria-hidden="true">
            <rect x="0" y="0" width={(c.prev / biggest) * 100} height="10" fill="rgba(255,255,255,0.14)" />
            <rect x="0" y="2.5" width={(c.amount / biggest) * 100} height="5" fill="var(--color-chiral)" />
          </svg>
        </li>
      {:else}
        <li class="text-[13px] text-text-dim">Nothing spent this month.</li>
      {/each}
    </ul>
  </div>

  {#if places.length}
    <div class="glass mt-3 p-4">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="micro text-text-faint">WHERE IT WENT</p>
        <p class="text-[11px] text-text-faint">Places paid most in {showMonth(spending.month, true)}. Pick one to see its charges.</p>
      </div>
      <ul class="mt-3 space-y-1">
        {#each places as p (p.key)}
          <li>
            <button class="expo t-hover block w-full px-1 py-1.5 text-left hover:bg-white/[0.03]" onclick={() => pickPlace(p)}>
              <span class="flex items-baseline justify-between gap-3 text-[13px]">
                <span class="min-w-0 truncate text-white">{p.name}</span>
                <span class="shrink-0 tabular-nums text-text-dim">{p.visits === 1 ? 'once' : `${p.visits} times`} · <span class="text-white">{money(p.spent, { whole: p.spent >= 10000 })}</span></span>
              </span>
              <svg viewBox="0 0 100 4" preserveAspectRatio="none" class="mt-1 block h-1 w-full" aria-hidden="true">
                <rect x="0" y="0" width="100" height="4" fill="rgba(255,255,255,0.06)" />
                <rect x="0" y="0" width={(p.spent / mostAtOnePlace) * 100} height="4" fill="var(--color-bridge)" />
              </svg>
            </button>
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  {#if monthsShown.length}
    <div class="glass mt-3 p-4">
      <div class="flex flex-wrap items-center justify-between gap-2">
        <p class="micro text-text-faint">INCOME AND SPENDING</p>
        <p class="flex items-center gap-3 text-[11px] text-text-faint">
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 bg-live"></span>In</span>
          <span class="flex items-center gap-1"><span class="inline-block h-2 w-3 bg-chiral"></span>Out</span>
        </p>
      </div>
      <svg viewBox="0 0 {monthsShown.length * 40} 100" preserveAspectRatio="none" class="mt-3 block h-36 w-full" role="img" aria-label="Income and spending by month">
        {#each monthsShown as m, i (m.month)}
          <rect x={i * 40 + 6} y={100 - (m.income / tallest) * 100} width="13" height={(m.income / tallest) * 100} fill="var(--color-live)" opacity="0.85" />
          <rect x={i * 40 + 21} y={100 - (m.spending / tallest) * 100} width="13" height={(m.spending / tallest) * 100} fill="var(--color-chiral)" opacity="0.85" />
        {/each}
      </svg>
      <div class="mt-1 grid text-center text-[11px] text-text-faint" style="grid-template-columns: repeat({monthsShown.length}, minmax(0, 1fr));">
        {#each monthsShown as m (m.month)}
          <span class="truncate">
            {showMonth(m.month, true)}
            <span class="block {m.income - m.spending >= 0 ? 'text-live' : 'text-chiral'}">{money(m.income - m.spending, { whole: true, sign: true })}</span>
          </span>
        {/each}
      </div>
    </div>
  {/if}

  <div class="mt-4 flex scroll-mt-4 flex-wrap items-center gap-2" bind:this={list}>
    <h2 class="flex-1 text-[15px] font-bold text-white">{showMonth(month)}</h2>
    {#if place}
      <button class="expo t-hover flex items-center gap-1.5 border border-bridge/50 px-2.5 py-1.5 text-[12px] text-white hover:border-bridge" onclick={() => (place = null)} aria-label="Show every place again">
        Only {place.name} <X class="h-3.5 w-3.5 text-text-faint" />
      </button>
    {/if}
    <label class="relative w-full sm:w-64">
      <Search class="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-text-faint" />
      <input class="{INPUT} pl-9" bind:value={query} placeholder="Search this month" aria-label="Search this month" />
    </label>
  </div>
  <ul class="mt-2 border border-hairline">
    {#each shownTxns as t (t.id)}
      <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
        <span class="w-14 shrink-0 text-[12px] text-text-faint">{showDate(t.date, true)}</span>
        <span class="min-w-0 flex-1">
          <span class="block truncate text-[13px] text-white">{t.description}</span>
          <button class="expo t-hover micro mt-0.5 inline-flex max-w-full items-center gap-1 truncate text-text-faint hover:text-bridge" onclick={() => (recat = { txn: t, category: t.category, all: false })}>
            <Tag class="h-3 w-3 shrink-0" /> {t.category.toUpperCase()}{t.manual ? ' · YOURS' : ''}
          </button>
          <span class="block truncate text-[11px] text-text-faint sm:hidden">{accountName(t.account)}</span>
        </span>
        <span class="hidden w-36 shrink-0 truncate text-[12px] text-text-faint sm:block">{accountName(t.account)}</span>
        <span class="shrink-0 text-[13px] tabular-nums {t.amount > 0 ? 'text-live' : 'text-white'}">{money(t.amount)}</span>
      </li>
    {:else}
      <li class="px-3 py-6 text-center text-[13px] text-text-dim">Nothing matches.</li>
    {/each}
  </ul>
{/if}

{#if recat}
  <Sheet title="Change the category" onclose={() => (recat = null)}>
    <form class="space-y-4" onsubmit={saveCategory}>
      <p class="text-[13px] text-text-dim">{showDate(recat.txn.date)} · {recat.txn.description} · {money(recat.txn.amount)}</p>
      <label class="block">
        <span class={LABEL}>CATEGORY</span>
        <input class={INPUT} bind:value={recat.category} list="wallet-categories" maxlength="40" />
        <datalist id="wallet-categories">{#each data.categories as c (c)}<option value={c}></option>{/each}</datalist>
      </label>
      <div class="space-y-2 text-[13px] text-text-dim">
        <label class="flex items-center gap-2"><input type="radio" name="scope" checked={!recat.all} onchange={() => (recat.all = false)} /> Just this one</label>
        <label class="flex items-center gap-2"><input type="radio" name="scope" checked={recat.all} onchange={() => (recat.all = true)} /> Everything from this payee, and from now on</label>
      </div>
      <div class="flex justify-end gap-2">
        <button type="button" class={BTN + ' h-11'} onclick={() => (recat = null)}>CANCEL</button>
        <button class={BTN_PRIMARY} disabled={saving}>{saving ? 'SAVING' : 'SAVE'}</button>
      </div>
    </form>
  </Sheet>
{/if}

{#if rules}
  <Sheet title="Category rules" onclose={() => (rules = null)} wide>
    <form onsubmit={saveRules}>
      <p class="text-[13px] leading-relaxed text-text-dim">A transaction whose description contains the words goes in that category. The first rule that matches wins.</p>
      <ul class="mt-3 space-y-2">
        {#each rules as rule, i (i)}
          <li class="flex items-center gap-2">
            <input class="{INPUT} flex-1" bind:value={rule.contains} placeholder="contains" aria-label="Description contains" maxlength="60" />
            <input class="{INPUT} flex-1" bind:value={rule.category} placeholder="category" aria-label="Category" maxlength="40" list="wallet-categories" />
            <button type="button" class="expo t-hover shrink-0 p-2 text-text-faint hover:text-chiral" onclick={() => rules.splice(i, 1)} aria-label="Remove this rule"><X class="h-4 w-4" /></button>
          </li>
        {/each}
      </ul>
      <datalist id="wallet-categories">{#each data.categories as c (c)}<option value={c}></option>{/each}</datalist>
      <div class="mt-4 flex flex-wrap justify-between gap-2">
        <button type="button" class={BTN + ' h-11'} onclick={() => rules.push({ contains: '', category: '' })}>ADD A RULE</button>
        <button class={BTN_PRIMARY} disabled={saving}>{saving ? 'SAVING' : 'SAVE RULES'}</button>
      </div>
    </form>
  </Sheet>
{/if}
