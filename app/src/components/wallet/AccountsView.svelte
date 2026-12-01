<!-- AccountsView: every account with its balance and latest activity, net worth now and over
     time. Balances are typed in or come with an imported bank file; Castle connects to no bank.
     Brokerage and retirement accounts also list what they hold (typed in, priced by hand);
     their balance today follows the holdings' total. -->
<script>
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Plus, Upload, PenLine, Trash2, Landmark, PiggyBank, CreditCard, TrendingUp, HandCoins, Banknote, CircleDot } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { itemIn } from '../../lib/motion.js';
  import { money, showDate, today, parseMoney, centsToInput } from '../../lib/wallet.js';
  import NetWorthChart from './NetWorthChart.svelte';
  import ImportPanel from './ImportPanel.svelte';
  import Sheet from './Sheet.svelte';
  import { INPUT, LABEL, BTN, BTN_PRIMARY, ACCOUNT_KINDS, kindWord } from './ui.js';

  let { source, onlocked } = $props();

  const ICONS = { checking: Landmark, savings: PiggyBank, credit: CreditCard, brokerage: TrendingUp, retirement: TrendingUp, cash: Banknote, loan: HandCoins, other: CircleDot };
  const SOURCE_WORD = { import: 'FROM A FILE', holdings: 'HOLDINGS', typed: 'TYPED' };

  let data = $state(null);
  let open = $state(null); // an account being looked at
  let balances = $state([]);
  let editing = $state(null); // an account draft
  let importing = $state(null);
  let newBalance = $state({ date: today(), amount: '' });
  let error = $state('');
  let saving = $state(false);
  let holding = $state(null); // a holding draft: the text typed, turned into numbers on save
  let holdingError = $state('');

  const draftWorth = $derived.by(() => {
    if (!holding) return null;
    const shares = parseShares(holding.shares);
    const price = parseMoney(holding.price);
    return shares == null || price == null ? null : Math.round(shares * price);
  });

  /** "1,234.5" -> 1234.5; null when it is not a number above nothing. */
  function parseShares(text) {
    const n = Number(String(text || '').replace(/,/g, '').trim());
    return Number.isFinite(n) && n > 0 ? n : null;
  }

  function newHolding() {
    holdingError = '';
    holding = { account: open.id, symbol: '', name: '', shares: '', price: '', priceDate: today(), cost: '' };
  }

  function editHolding(h) {
    holdingError = '';
    holding = { id: h.id, symbol: h.symbol, name: h.name, shares: String(h.shares), price: centsToInput(h.price), priceDate: h.priceDate || today(), cost: h.cost ? centsToInput(h.cost) : '' };
  }

  async function saveHolding(e) {
    e.preventDefault();
    holdingError = '';
    if (!holding.symbol.trim() && !holding.name.trim()) return (holdingError = 'Give it a symbol or a name.');
    const shares = parseShares(holding.shares);
    if (shares == null) return (holdingError = 'Type how many shares, like 12.5');
    const price = parseMoney(holding.price);
    if (price == null || price < 0) return (holdingError = 'Type the price of one share, like 250.00');
    const cost = holding.cost.trim() ? parseMoney(holding.cost) : 0;
    if (cost == null || cost < 0) return (holdingError = 'Type what you paid for all of them, or leave it empty.');
    saving = true;
    try {
      open = await source.walletHoldingSave({ id: holding.id, account: holding.account, symbol: holding.symbol, name: holding.name, shares, price, priceDate: holding.priceDate, cost });
      holding = null;
      await load();
      await show(open);
    } catch (err) {
      holdingError = err?.message || 'That could not be saved';
    }
    saving = false;
  }

  async function removeHolding(h) {
    if (!(await ask(`Remove ${h.symbol || h.name} from ${open.name}?`, { yes: 'Remove', danger: true }))) return;
    try {
      open = await source.walletHoldingDelete(h.id);
      await load();
      await show(open);
    } catch (err) {
      store.toast(err?.message || 'That could not be removed');
    }
  }

  const assets = $derived((data?.accounts || []).filter((a) => !a.debt));
  const debts = $derived((data?.accounts || []).filter((a) => a.debt));

  async function load() {
    try {
      data = await source.walletMoney();
      if (open) open = data.accounts.find((a) => a.id === open.id) || null;
    } catch (err) {
      if (!onlocked(err)) store.toast(err?.message || 'Your accounts could not be read');
    }
  }

  async function show(account) {
    open = account;
    newBalance = { date: today(), amount: '' };
    try {
      balances = await source.walletBalances(account.id);
    } catch {
      balances = [];
    }
  }

  async function addBalance(e) {
    e.preventDefault();
    const amount = parseMoney(newBalance.amount);
    if (amount == null) return store.toast('Type the balance as a number, like 1250.00');
    try {
      await source.walletBalanceAdd(open.id, newBalance.date, amount);
      newBalance.amount = '';
      await load();
      await show(open);
    } catch (err) {
      store.toast(err?.message || 'That balance could not be added');
    }
  }

  async function removeBalance(b) {
    try {
      await source.walletBalanceDelete(b.id);
      await load();
      await show(open);
    } catch (err) {
      store.toast(err?.message || 'That balance could not be removed');
    }
  }

  async function saveAccount(e) {
    e.preventDefault();
    error = '';
    if (!editing.name.trim()) return (error = 'Give the account a name.');
    if (editing.last4 && !/^\d{4}$/.test(editing.last4)) return (error = 'The last four are four digits.');
    saving = true;
    try {
      await source.walletAccountSave({ ...editing, currency: editing.currency || 'USD' });
      editing = null;
      await load();
    } catch (err) {
      error = err?.message || 'That could not be saved';
    }
    saving = false;
  }

  async function removeAccount() {
    const account = open;
    if (!(await ask(`Delete ${account.name} with its balances and ${account.transactions} transactions?`, { yes: 'Delete', danger: true }))) return;
    try {
      await source.walletAccountDelete(account.id);
      open = null;
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be deleted');
    }
  }

  $effect(() => {
    void source;
    untrack(load);
  });
</script>

{#snippet accountRow(a, i)}
  {@const Icon = ICONS[a.kind] || CircleDot}
  <li in:fly={itemIn(i)} class="border-b border-hairline-faint last:border-0">
    <button class="expo t-hover flex w-full items-start gap-3 px-3 py-3 text-left transition-colors hover:bg-white/[0.03]" onclick={() => show(a)}>
      <Icon class="mt-0.5 h-5 w-5 shrink-0 text-text-faint" strokeWidth={1.75} />
      <span class="min-w-0 flex-1">
        <span class="block truncate text-[14px] font-semibold text-white">{a.name}</span>
        <span class="block truncate text-[12px] text-text-faint">{a.institution}{a.last4 ? ` ·· ${a.last4}` : ''} · {kindWord(ACCOUNT_KINDS, a.kind)}</span>
        {#if a.latest?.[0]}
          <span class="mt-1 block truncate text-[12px] text-text-dim">{showDate(a.latest[0].date, true)} · {a.latest[0].description} · {money(a.latest[0].amount)}</span>
        {/if}
      </span>
      <span class="shrink-0 text-right">
        <span class="block text-[15px] font-bold tabular-nums {a.debt ? 'text-chiral' : 'text-white'}">{a.balance == null ? '—' : money(a.balance)}</span>
        {#if a.balanceDate}<span class="block text-[11px] text-text-faint">{showDate(a.balanceDate, true)}</span>{/if}
      </span>
    </button>
  </li>
{/snippet}

{#if !data}
  <p class="text-[13px] text-text-dim">Reading your accounts…</p>
{:else}
  <div class="grid gap-3 sm:grid-cols-3">
    <div class="glass p-4">
      <p class="micro text-text-faint">NET WORTH</p>
      <p class="mt-2 text-[30px] font-black leading-none tabular-nums text-white">{money(data.netWorth.net, { whole: true })}</p>
    </div>
    <div class="glass p-4">
      <p class="micro text-text-faint">WHAT YOU HAVE</p>
      <p class="mt-2 text-[22px] font-bold leading-none tabular-nums text-live">{money(data.netWorth.assets, { whole: true })}</p>
    </div>
    <div class="glass p-4">
      <p class="micro text-text-faint">WHAT YOU OWE</p>
      <p class="mt-2 text-[22px] font-bold leading-none tabular-nums text-chiral">{money(data.netWorth.debts, { whole: true })}</p>
    </div>
  </div>
  <div class="glass mt-3 p-4">
    <p class="micro mb-2 text-text-faint">NET WORTH OVER TIME</p>
    <NetWorthChart series={data.series} />
  </div>

  <div class="mt-4 flex flex-wrap items-center gap-2">
    <h2 class="flex-1 text-[15px] font-bold text-white">Accounts</h2>
    <button class={BTN} onclick={() => (editing = { name: '', kind: 'checking', institution: '', last4: '', currency: 'USD' })}><Plus class="h-3.5 w-3.5" /> ADD AN ACCOUNT</button>
  </div>
  {#if !data.accounts.length}
    <p class="mt-2 text-[13px] text-text-dim">No accounts yet. Add one, then type its balance or import a file from your bank.</p>
  {/if}
  {#if assets.length}
    <p class="micro mt-3 text-text-faint">WHAT YOU HAVE</p>
    <ul class="mt-1 border border-hairline">{#each assets as a, i (a.id)}{@render accountRow(a, i)}{/each}</ul>
  {/if}
  {#if debts.length}
    <p class="micro mt-3 text-text-faint">WHAT YOU OWE</p>
    <ul class="mt-1 border border-hairline">{#each debts as a, i (a.id)}{@render accountRow(a, i)}{/each}</ul>
  {/if}
  <p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
    Castle does not connect to banks. Balances are typed in, or come with a CSV, OFX or QFX file you download from your bank. All amounts are in US dollars for now.
  </p>
{/if}

{#if open && !editing && !importing && !holding}
  <Sheet title={open.name} onclose={() => (open = null)} wide>
    <p class="text-[13px] text-text-dim">{open.institution}{open.last4 ? ` ·· ${open.last4}` : ''} · {kindWord(ACCOUNT_KINDS, open.kind)} · {open.currency}</p>
    <p class="mt-2 text-[28px] font-black tabular-nums {open.debt ? 'text-chiral' : 'text-white'}">{open.balance == null ? 'No balance yet' : money(open.balance)}</p>
    {#if open.debt}<p class="text-[12px] text-text-faint">Owed. It counts against your net worth.</p>{/if}
    {#if open.holds}
      <div class="mt-4">
        <div class="flex flex-wrap items-center gap-2">
          <p class="micro flex-1 text-text-faint">HOLDINGS{open.holdings?.length ? ` · WORTH ${money(open.holdingsValue)}` : ''}</p>
          <button class={BTN} onclick={newHolding}><Plus class="h-3.5 w-3.5" /> ADD A HOLDING</button>
        </div>
        {#if open.holdings?.length}
          {#if open.holdingsCost > 0}
            <p class="mt-1 text-[12px] text-text-dim">
              <span class="tabular-nums {open.holdingsGain >= 0 ? 'text-live' : 'text-chiral'}">{money(open.holdingsGain, { sign: true })}</span> on the {money(open.holdingsCost)} you paid
            </p>
          {/if}
          <ul class="mt-1 border border-hairline">
            {#each open.holdings as h (h.id)}
              <li class="flex items-center gap-1 border-b border-hairline-faint last:border-0">
                <button class="expo t-hover flex min-w-0 flex-1 items-center gap-3 px-3 py-2 text-left transition-colors hover:bg-white/[0.03]" onclick={() => editHolding(h)} aria-label="Change {h.symbol || h.name}">
                  <span class="min-w-0 flex-1">
                    <span class="block truncate text-[13px] text-white">{#if h.symbol}<span class="mr-1.5 font-mono font-bold">{h.symbol}</span>{/if}<span class={h.symbol ? 'text-text-dim' : ''}>{h.name}</span></span>
                    <span class="block truncate text-[11px] text-text-faint">{h.shares.toLocaleString(undefined, { maximumFractionDigits: 6 })} × {money(h.price)}{h.priceDate ? ` · ${showDate(h.priceDate, true)}` : ''}</span>
                  </span>
                  <span class="shrink-0 text-right">
                    <span class="block text-[13px] font-semibold tabular-nums text-white">{money(h.value)}</span>
                    {#if h.gain != null}<span class="block text-[11px] tabular-nums {h.gain >= 0 ? 'text-live' : 'text-chiral'}">{money(h.gain, { sign: true })}</span>{/if}
                  </span>
                </button>
                <button class="expo t-hover shrink-0 p-2 text-text-faint hover:text-chiral" onclick={() => removeHolding(h)} aria-label="Remove {h.symbol || h.name}"><Trash2 class="h-3.5 w-3.5" /></button>
              </li>
            {/each}
          </ul>
          <p class="mt-1 text-[11px] text-text-faint">Prices are typed in: Castle asks no market for them. Today's balance follows the total.</p>
        {:else}
          <p class="mt-1 text-[12px] text-text-dim">No holdings yet. Add the funds or shares this account holds (and its cash, as a holding named Cash) and its balance will follow their total.</p>
        {/if}
      </div>
    {/if}

    <div class="mt-4 flex flex-wrap gap-2">
      <button class={BTN} onclick={() => (importing = open)}><Upload class="h-3.5 w-3.5" /> IMPORT A BANK FILE</button>
      <button class={BTN} onclick={() => (editing = { ...open })}><PenLine class="h-3.5 w-3.5" /> CHANGE</button>
      <button class="{BTN} hover:border-red-400/60" onclick={removeAccount}><Trash2 class="h-3.5 w-3.5" /> DELETE</button>
    </div>

    <form class="mt-5 flex flex-wrap items-end gap-2" onsubmit={addBalance}>
      <label class="block w-40 grow sm:grow-0">
        <span class={LABEL}>DATE</span>
        <input class={INPUT} type="date" bind:value={newBalance.date} max={today()} />
      </label>
      <label class="block w-40 grow">
        <span class={LABEL}>{open.debt ? 'AMOUNT OWED' : 'BALANCE'}</span>
        <input class={INPUT} bind:value={newBalance.amount} inputmode="decimal" placeholder="0.00" />
      </label>
      <button class={BTN + ' h-11'}><Plus class="h-4 w-4" /> ADD BALANCE</button>
    </form>

    {#if balances.length}
      <p class="micro mt-4 text-text-faint">BALANCES</p>
      <ul class="mt-1 max-h-60 overflow-y-auto border border-hairline">
        {#each balances as b (b.id)}
          <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2 text-[13px] last:border-0">
            <span class="w-28 shrink-0 text-text-dim">{showDate(b.date)}</span>
            <span class="min-w-0 flex-1 tabular-nums text-white">{money(b.amount)}</span>
            <span class="micro shrink-0 text-text-faint">{SOURCE_WORD[b.source] || 'TYPED'}</span>
            <button class="expo t-hover shrink-0 p-1 text-text-faint hover:text-chiral" onclick={() => removeBalance(b)} aria-label="Remove this balance"><Trash2 class="h-3.5 w-3.5" /></button>
          </li>
        {/each}
      </ul>
    {/if}

    {#if open.latest?.length}
      <p class="micro mt-4 text-text-faint">LATEST ACTIVITY · {open.transactions} IN ALL</p>
      <ul class="mt-1 border border-hairline">
        {#each open.latest as t, i (i)}
          <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2 text-[13px] last:border-0">
            <span class="w-16 shrink-0 text-text-faint">{showDate(t.date, true)}</span>
            <span class="min-w-0 flex-1 truncate text-white">{t.description}</span>
            <span class="shrink-0 tabular-nums {t.amount > 0 ? 'text-live' : 'text-white'}">{money(t.amount)}</span>
          </li>
        {/each}
      </ul>
    {/if}
  </Sheet>
{/if}

{#if editing}
  <Sheet title={editing.id ? `Change ${editing.name}` : 'New account'} onclose={() => (editing = null)}>
    <form class="space-y-4" onsubmit={saveAccount}>
      <label class="block">
        <span class={LABEL}>NAME</span>
        <input class={INPUT} bind:value={editing.name} maxlength="80" placeholder="Everyday checking" />
      </label>
      <label class="block">
        <span class={LABEL}>KIND</span>
        <select class={INPUT} bind:value={editing.kind}>
          {#each ACCOUNT_KINDS as [id, word] (id)}<option value={id}>{word}</option>{/each}
        </select>
      </label>
      <label class="block">
        <span class={LABEL}>BANK OR COMPANY</span>
        <input class={INPUT} bind:value={editing.institution} maxlength="80" placeholder="Example Bank" />
      </label>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class={LABEL}>LAST FOUR</span>
          <input class="{INPUT} font-mono" bind:value={editing.last4} maxlength="4" inputmode="numeric" placeholder="1234" />
        </label>
        <label class="block">
          <span class={LABEL}>CURRENCY</span>
          <input class={INPUT} value="USD" disabled />
        </label>
      </div>
      {#if error}<p class="text-[13px] text-chiral" role="alert">{error}</p>{/if}
      <div class="flex justify-end gap-2">
        <button type="button" class={BTN + ' h-11'} onclick={() => (editing = null)}>CANCEL</button>
        <button class={BTN_PRIMARY} disabled={saving}>{saving ? 'SAVING' : 'SAVE'}</button>
      </div>
    </form>
  </Sheet>
{/if}

{#if holding}
  <Sheet title={holding.id ? `Change ${holding.symbol || holding.name}` : `Add a holding to ${open?.name || 'this account'}`} onclose={() => (holding = null)}>
    <form class="space-y-4" onsubmit={saveHolding}>
      <div class="grid grid-cols-[7rem_1fr] gap-3">
        <label class="block">
          <span class={LABEL}>SYMBOL</span>
          <input class="{INPUT} font-mono uppercase" bind:value={holding.symbol} maxlength="12" placeholder="VTI" autocapitalize="characters" />
        </label>
        <label class="block">
          <span class={LABEL}>NAME</span>
          <input class={INPUT} bind:value={holding.name} maxlength="80" placeholder="Total stock market fund" />
        </label>
      </div>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class={LABEL}>SHARES</span>
          <input class={INPUT} bind:value={holding.shares} inputmode="decimal" placeholder="12.5" />
        </label>
        <label class="block">
          <span class={LABEL}>PRICE OF ONE</span>
          <input class={INPUT} bind:value={holding.price} inputmode="decimal" placeholder="0.00" />
        </label>
      </div>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class={LABEL}>PRICE ON</span>
          <input class={INPUT} type="date" bind:value={holding.priceDate} max={today()} />
        </label>
        <label class="block">
          <span class={LABEL}>WHAT YOU PAID (ALL)</span>
          <input class={INPUT} bind:value={holding.cost} inputmode="decimal" placeholder="optional" />
        </label>
      </div>
      <p class="text-[13px] text-text-dim">Worth <span class="font-semibold tabular-nums text-white">{draftWorth == null ? '—' : money(draftWorth)}</span></p>
      {#if holdingError}<p class="text-[13px] text-chiral" role="alert">{holdingError}</p>{/if}
      <div class="flex justify-end gap-2">
        <button type="button" class={BTN + ' h-11'} onclick={() => (holding = null)}>CANCEL</button>
        <button class={BTN_PRIMARY} disabled={saving}>{saving ? 'SAVING' : 'SAVE'}</button>
      </div>
    </form>
  </Sheet>
{/if}

{#if importing}
  <ImportPanel {source} account={importing} onclose={() => (importing = null)} ondone={async () => { importing = null; await load(); if (open) await show(open); }} />
{/if}
