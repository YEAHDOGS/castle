<!-- SubscriptionsView: charges that come back, found in your transactions: the same payee about a
     month apart (three times or more) or a year apart (twice or more), for a similar amount.
     Each shows what it costs a year and when the next one is expected. One that is not a
     subscription can be waved off, and brought back. -->
<script>
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Repeat, Undo2 } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { itemIn } from '../../lib/motion.js';
  import { money, showDate, daysUntil, inDays } from '../../lib/wallet.js';
  import { BTN } from './ui.js';

  let { source, onlocked } = $props();

  let data = $state(null);

  const active = $derived((data?.subscriptions || []).filter((s) => s.active));
  const lapsed = $derived((data?.subscriptions || []).filter((s) => !s.active));
  const yearly = $derived(active.reduce((sum, s) => sum + s.yearly, 0));
  const accountName = (id) => data?.accounts.find((a) => a.id === id)?.name || '';

  async function load() {
    try {
      data = await source.walletMoney();
    } catch (err) {
      if (!onlocked(err)) store.toast(err?.message || 'Subscriptions could not be read');
    }
  }

  async function dismiss(s, undo = false) {
    try {
      await source.walletDismiss(s.key, undo);
      store.toast(undo ? `${s.payee} is back on the list` : `${s.payee} is off the list`);
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be changed');
    }
  }

  $effect(() => {
    void source;
    untrack(load);
  });
</script>

{#snippet row(s, i)}
  {@const days = daysUntil(s.next)}
  <li in:fly={itemIn(i)} class="flex flex-wrap items-center gap-x-3 gap-y-2 border-b border-hairline-faint px-3 py-3 last:border-0">
    <Repeat class="h-5 w-5 shrink-0 text-text-faint" strokeWidth={1.75} />
    <div class="min-w-0 flex-1 basis-40">
      <p class="truncate text-[14px] font-semibold text-white">{s.payee}</p>
      <p class="truncate text-[12px] text-text-faint">
        {money(s.amount)} {s.period === 'monthly' ? 'a month' : 'a year'} · {s.count} charges · {accountName(s.account)}
      </p>
    </div>
    <div class="shrink-0 text-right">
      <p class="text-[14px] font-bold tabular-nums text-white">{money(s.yearly, { whole: true })}<span class="text-[11px] font-normal text-text-faint"> /yr</span></p>
      <p class="text-[11px] {days != null && days >= 0 && days <= 7 ? 'text-chiral' : 'text-text-faint'}">{s.active ? `Next ${showDate(s.next, true)} (${inDays(days)})` : `Last ${showDate(s.last, true)}`}</p>
    </div>
    <button class={BTN} onclick={() => dismiss(s)}>NOT A SUBSCRIPTION</button>
  </li>
{/snippet}

{#if !data}
  <p class="text-[13px] text-text-dim">Looking through your transactions…</p>
{:else}
  <div class="grid gap-3 sm:grid-cols-3">
    <div class="glass p-4">
      <p class="micro text-text-faint">A YEAR, ALL TOGETHER</p>
      <p class="mt-2 text-[30px] font-black leading-none tabular-nums text-white">{money(yearly, { whole: true })}</p>
    </div>
    <div class="glass p-4">
      <p class="micro text-text-faint">A MONTH, ON AVERAGE</p>
      <p class="mt-2 text-[22px] font-bold leading-none tabular-nums text-white">{money(Math.round(yearly / 12))}</p>
    </div>
    <div class="glass p-4">
      <p class="micro text-text-faint">FOUND</p>
      <p class="mt-2 text-[22px] font-bold leading-none tabular-nums text-white">{active.length}</p>
    </div>
  </div>

  {#if active.length}
    <ul class="mt-4 border border-hairline">{#each active as s, i (s.key)}{@render row(s, i)}{/each}</ul>
  {:else}
    <p class="mt-4 text-[13px] text-text-dim">No subscriptions found yet. They show once a charge has come back three months running, or two years running.</p>
  {/if}

  {#if lapsed.length}
    <p class="micro mt-5 text-text-faint">NOT SEEN LATELY (MAYBE CANCELLED)</p>
    <ul class="mt-1 border border-hairline opacity-80">{#each lapsed as s, i (s.key)}{@render row(s, i)}{/each}</ul>
  {/if}

  {#if data.dismissed?.length}
    <p class="micro mt-5 text-text-faint">YOU SAID THESE ARE NOT SUBSCRIPTIONS</p>
    <ul class="mt-1 border border-hairline">
      {#each data.dismissed as d (d.key)}
        <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2 last:border-0">
          <span class="min-w-0 flex-1 truncate text-[13px] text-text-dim">{d.payee}</span>
          <button class={BTN} onclick={() => dismiss(d, true)}><Undo2 class="h-3.5 w-3.5" /> PUT BACK</button>
        </li>
      {/each}
    </ul>
  {/if}
  <p class="mt-4 max-w-3xl text-[12px] leading-relaxed text-text-dim">
    Found from your imported transactions: the same payee about a month apart at least three times, or a year apart at least twice, for a similar amount. Weekly charges are not looked for.
  </p>
{/if}
