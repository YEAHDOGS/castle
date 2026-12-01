<!-- WalletSection: the signed-in person's own wallet. Cards, logins, keys and notes (the vault);
     accounts, net worth and spending from files they download from their bank (Castle connects
     to no bank); subscriptions found in that history; receipts and coupons.

     It all lives in the person's encrypted private space on the box (castled/src/wallet.rs), so
     it opens only on a device signed in with their own name and password: the box token and
     the admins cannot open it, and the first screen says so and offers to sign in. Secrets are
     fetched one at a time when tapped and dropped again after 30 seconds or when the view goes. -->
<script>
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Wallet, LayoutDashboard, LockKeyhole, Landmark, ChartColumn, Repeat, Receipt, Ticket, CreditCard, Undo2, ShieldCheck, TriangleAlert } from '@lucide/svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { itemIn } from '../../lib/motion.js';
  import { money, showDate, inDays, daysUntil } from '../../lib/wallet.js';
  import SectionFrame from '../SectionFrame.svelte';
  import Notice from '../Notice.svelte';
  import WalletLocked from '../wallet/WalletLocked.svelte';
  import VaultView from '../wallet/VaultView.svelte';
  import AccountsView from '../wallet/AccountsView.svelte';
  import SpendingView from '../wallet/SpendingView.svelte';
  import SubscriptionsView from '../wallet/SubscriptionsView.svelte';
  import ReceiptsView from '../wallet/ReceiptsView.svelte';
  import CouponsView from '../wallet/CouponsView.svelte';
  import { isLocked } from '../wallet/ui.js';

  const VIEWS = [
    { id: 'overview', label: 'Overview', icon: LayoutDashboard },
    { id: 'vault', label: 'Vault', icon: LockKeyhole },
    { id: 'accounts', label: 'Accounts', icon: Landmark },
    { id: 'spending', label: 'Spending', icon: ChartColumn },
    { id: 'subscriptions', label: 'Subscriptions', icon: Repeat },
    { id: 'receipts', label: 'Receipts', icon: Receipt },
    { id: 'coupons', label: 'Coupons', icon: Ticket },
  ];
  const ATTENTION = { coupon: { icon: Ticket, view: 'coupons' }, return: { icon: Undo2, view: 'receipts' }, warranty: { icon: ShieldCheck, view: 'receipts' }, card: { icon: CreditCard, view: 'vault' } };

  // A link may name the view: /demo?section=wallet&view=receipts.
  const linked = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('view');
  let view = $state(VIEWS.some((v) => v.id === linked) ? linked : 'overview');
  let overview = $state(null);
  let locked = $state(''); // the box's reason, when the wallet cannot open on this device
  let problem = $state('');
  let opened = $state(0); // goes up after signing in, so every view reads again

  const source = $derived(shell.walletSource);
  const items = $derived(
    VIEWS.map((v) => ({
      ...v,
      count:
        !overview ? undefined
        : v.id === 'vault' ? overview.counts.cards + overview.counts.logins + overview.counts.keys + overview.counts.notes
        : v.id === 'receipts' ? overview.counts.receipts
        : v.id === 'coupons' ? overview.counts.coupons
        : undefined,
    })),
  );
  const subtitle = $derived(locked ? 'Locked on this device' : overview ? `Net worth ${money(overview.netWorth.net, { whole: true })}` : 'Cards, keys, accounts and receipts');

  /** A view's read failed: true when it failed because the wallet is locked (then this screen shows why). */
  function onlocked(err) {
    if (!isLocked(err?.message)) return false;
    locked = err.message;
    return true;
  }

  async function load(from) {
    problem = '';
    try {
      overview = await from.walletOverview();
      locked = '';
    } catch (err) {
      overview = null;
      if (!onlocked(err)) problem = err?.message || 'Your wallet could not be opened';
    }
  }

  $effect(() => {
    const from = source;
    void opened;
    if (!from) return;
    untrack(() => load(from));
  });
</script>

{#snippet stat(label, value, tone = 'text-white')}
  <div class="glass p-4">
    <p class="micro text-text-faint">{label}</p>
    <p class="mt-2 text-[26px] font-black leading-none tabular-nums {tone}">{value}</p>
  </div>
{/snippet}

<SectionFrame title="Wallet" {subtitle} tag={store.isDemo ? 'SAMPLE DATA' : ''} items={locked || !source ? [] : items} active={view} onselect={(id) => (view = id)}>
  {#if !source}
    <Notice icon={Wallet} title="NO BOX CONNECTED">
      Your wallet is kept on a Castle box, encrypted with your own password. Connect to one from Storage, or open the
      <a class="text-bridge underline" href="/demo?section=wallet">demo</a> to see it with sample data.
    </Notice>
  {:else if locked}
    <WalletLocked reason={locked} onopened={() => opened++} />
  {:else if problem && !overview}
    <Notice icon={Wallet} title="WALLET UNAVAILABLE">{problem}</Notice>
  {:else if view === 'overview'}
    {#if !overview}
      <p class="text-[13px] text-text-dim">Opening your wallet…</p>
    {:else}
      <div class="grid gap-3 sm:grid-cols-3">
        {@render stat('NET WORTH', money(overview.netWorth.net, { whole: true }))}
        {@render stat('WHAT YOU HAVE', money(overview.netWorth.assets, { whole: true }), 'text-live')}
        {@render stat('WHAT YOU OWE', money(overview.netWorth.debts, { whole: true }), 'text-chiral')}
      </div>
      {#if overview.netWorth.asOf}<p class="micro mt-2 text-text-faint">FROM BALANCES UP TO {showDate(overview.netWorth.asOf).toUpperCase()}</p>{/if}

      <div class="mt-4 grid gap-3 lg:grid-cols-2">
        <div class="glass p-4">
          <p class="micro text-text-faint">NEEDS ATTENTION</p>
          {#if overview.attention.length}
            <ul class="mt-2">
              {#each overview.attention as a, i (`${a.kind}:${a.id}`)}
                {@const look = ATTENTION[a.kind] || { icon: TriangleAlert, view: 'overview' }}
                <li in:fly={itemIn(i)} class="border-b border-hairline-faint last:border-0">
                  <button class="expo t-hover flex w-full items-center gap-3 py-2.5 text-left" onclick={() => (view = look.view)}>
                    <look.icon class="h-4 w-4 shrink-0 {a.days <= 7 ? 'text-chiral' : 'text-text-faint'}" strokeWidth={1.75} />
                    <span class="min-w-0 flex-1">
                      <span class="block truncate text-[13px] text-white">{a.title}</span>
                      <span class="block truncate text-[12px] text-text-faint">{a.detail}</span>
                    </span>
                    <span class="shrink-0 text-[12px] {a.days <= 7 ? 'text-chiral' : 'text-text-dim'}">{a.days < 0 ? 'ended' : inDays(a.days)}</span>
                  </button>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="mt-2 text-[13px] text-text-dim">Nothing ends soon: no coupons, return windows, warranties or cards.</p>
          {/if}
        </div>
        <div class="glass p-4">
          <p class="micro text-text-faint">COMING UP</p>
          {#if overview.upcoming.length}
            <ul class="mt-2">
              {#each overview.upcoming as s, i (s.key)}
                <li in:fly={itemIn(i)} class="border-b border-hairline-faint last:border-0">
                  <button class="expo t-hover flex w-full items-center gap-3 py-2.5 text-left" onclick={() => (view = 'subscriptions')}>
                    <Repeat class="h-4 w-4 shrink-0 text-text-faint" strokeWidth={1.75} />
                    <span class="min-w-0 flex-1 truncate text-[13px] text-white">{s.payee}</span>
                    <span class="shrink-0 text-right text-[12px] text-text-dim">{money(s.amount)} · {inDays(daysUntil(s.next))}</span>
                  </button>
                </li>
              {/each}
            </ul>
          {:else}
            <p class="mt-2 text-[13px] text-text-dim">No subscription is due in the next two weeks.</p>
          {/if}
        </div>
      </div>

      <div class="mt-4 grid grid-cols-2 gap-3 sm:grid-cols-4">
        {#each [['CARDS', overview.counts.cards, 'vault'], ['LOGINS', overview.counts.logins, 'vault'], ['KEYS AND NOTES', overview.counts.keys + overview.counts.notes, 'vault'], ['ACCOUNTS', overview.counts.accounts, 'accounts']] as [label, n, to] (label)}
          <button class="expo t-hover glass p-4 text-left transition-colors hover:border-chiral/60" onclick={() => (view = to)}>
            <p class="micro text-text-faint">{label}</p>
            <p class="mt-1 text-[22px] font-bold tabular-nums text-white">{n}</p>
          </button>
        {/each}
      </div>
      <p class="mt-4 max-w-3xl text-[12px] leading-relaxed text-text-dim">
        Everything here is encrypted with a key made from your own password and opens only on devices you signed in on. Castle does not
        connect to banks: balances and transactions come from files you download from your bank, or are typed in.
      </p>
    {/if}
  {:else}
    {#key opened}
      {#if view === 'vault'}<VaultView {source} {onlocked} />
      {:else if view === 'accounts'}<AccountsView {source} {onlocked} />
      {:else if view === 'spending'}<SpendingView {source} {onlocked} />
      {:else if view === 'subscriptions'}<SubscriptionsView {source} {onlocked} />
      {:else if view === 'receipts'}<ReceiptsView {source} {onlocked} />
      {:else if view === 'coupons'}<CouponsView {source} {onlocked} />
      {/if}
    {/key}
  {/if}
</SectionFrame>
