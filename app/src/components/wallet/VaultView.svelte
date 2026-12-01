<!-- VaultView: cards, logins, keys and notes. The list holds only names, kinds and hints (the
     last four, a site); a secret comes from the box one field at a time when it is tapped
     (SecretField), and is dropped again when the item is closed. -->
<script>
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Search, Plus, CreditCard, KeyRound, LockKeyhole, StickyNote, Globe, PenLine, Trash2 } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { itemIn } from '../../lib/motion.js';
  import { NETWORKS, expiryDays } from '../../lib/wallet.js';
  import CardFace from './CardFace.svelte';
  import SecretField from './SecretField.svelte';
  import OneTimeCode from './OneTimeCode.svelte';
  import ItemEditor from './ItemEditor.svelte';
  import Sheet from './Sheet.svelte';
  import { INPUT, BTN, CHIP, CHIP_ON, CHIP_OFF, KEY_KINDS, kindWord } from './ui.js';

  let { source, onlocked } = $props();

  const KINDS = [
    { id: 'all', label: 'All' },
    { id: 'card', label: 'Cards', icon: CreditCard },
    { id: 'login', label: 'Logins', icon: Globe },
    { id: 'key', label: 'Keys', icon: KeyRound },
    { id: 'note', label: 'Notes', icon: StickyNote },
  ];
  const ICONS = { card: CreditCard, login: LockKeyhole, key: KeyRound, note: StickyNote };

  let items = $state([]);
  let loading = $state(true);
  let query = $state('');
  let filter = $state('all');
  let open = $state(null); // the details of the item being looked at
  let editing = $state(null); // { item } or { kind } for a new one
  let adding = $state(false);

  const shown = $derived.by(() => {
    const words = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    return items.filter((i) => {
      if (filter !== 'all' && i.kind !== filter) return false;
      const hay = [i.label, i.site, i.network ? NETWORKS[i.network] : '', i.kind === 'key' ? kindWord(KEY_KINDS, i.keyKind) : '', i.last4].join(' ').toLowerCase();
      return words.every((w) => hay.includes(w));
    });
  });
  const cards = $derived(shown.filter((i) => i.kind === 'card'));
  const others = $derived(shown.filter((i) => i.kind !== 'card'));

  async function load() {
    try {
      items = await source.walletItems();
    } catch (err) {
      if (!onlocked(err)) store.toast(err?.message || 'Your vault could not be read');
    }
    loading = false;
  }

  async function show(item) {
    try {
      open = await source.walletItem(item.id);
    } catch (err) {
      store.toast(err?.message || 'That could not be opened');
    }
  }

  async function remove() {
    const item = open;
    if (!(await ask(`Delete ${item.label}? It cannot be brought back.`, { yes: 'Delete', danger: true }))) return;
    try {
      await source.walletDelete(item.id);
      open = null;
      store.toast('Deleted');
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be deleted');
    }
  }

  async function saved(item) {
    editing = null;
    await load();
    if (open && item?.id === open.id) open = await source.walletItem(item.id).catch(() => null);
  }

  $effect(() => {
    void source;
    untrack(load);
  });

  const hint = (i) => (i.kind === 'login' ? i.site : i.kind === 'key' ? kindWord(KEY_KINDS, i.keyKind) : i.kind === 'note' ? 'Note' : '');
</script>

<div class="flex flex-wrap items-center gap-2">
  <label class="relative min-w-0 flex-1 basis-56">
    <Search class="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-text-faint" />
    <input class="{INPUT} pl-9" bind:value={query} placeholder="Search your vault" autocomplete="off" aria-label="Search your vault" />
  </label>
  <button class={BTN + ' h-11'} onclick={() => (adding = true)}><Plus class="h-4 w-4" /> ADD</button>
</div>
<div class="mt-3 flex gap-2 overflow-x-auto pb-1">
  {#each KINDS as k (k.id)}
    <button class="{CHIP} {filter === k.id ? CHIP_ON : CHIP_OFF}" onclick={() => (filter = k.id)} aria-pressed={filter === k.id}>
      {k.label.toUpperCase()} <span class="text-text-faint">{k.id === 'all' ? items.length : items.filter((i) => i.kind === k.id).length}</span>
    </button>
  {/each}
</div>

{#if loading}
  <p class="mt-6 text-[13px] text-text-dim">Opening your vault…</p>
{:else if !items.length}
  <div class="glass mt-4 p-6 text-center">
    <p class="text-[14px] text-white">Nothing in your vault yet.</p>
    <p class="mt-1 text-[13px] text-text-dim">Add a card, a login, a key or a note. Everything here is encrypted with your own password.</p>
  </div>
{:else}
  {#if cards.length}
    <div class="mt-4 grid grid-cols-[repeat(auto-fill,minmax(min(100%,250px),340px))] gap-4">
      {#each cards as card, i (card.id)}
        <div in:fly={itemIn(i)}><CardFace {card} onclick={() => show(card)} /></div>
      {/each}
    </div>
  {/if}
  {#if others.length}
    <ul class="mt-4 border border-hairline">
      {#each others as item, i (item.id)}
        {@const Icon = ICONS[item.kind]}
        <li in:fly={itemIn(i)} class="border-b border-hairline-faint last:border-0">
          <button class="expo t-hover flex w-full items-center gap-3 px-3 py-3 text-left transition-colors hover:bg-white/[0.03]" onclick={() => show(item)}>
            <Icon class="h-5 w-5 shrink-0 text-text-faint" strokeWidth={1.75} />
            <span class="min-w-0 flex-1">
              <span class="block truncate text-[14px] font-semibold text-white">{item.label}</span>
              <span class="block truncate text-[12px] text-text-faint">{hint(item)}</span>
            </span>
            <span class="micro shrink-0 text-text-faint">{item.kind.toUpperCase()}</span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
  {#if !shown.length}<p class="mt-6 text-[13px] text-text-dim">Nothing matches.</p>{/if}
{/if}

{#if adding}
  <Sheet title="Add to your wallet" onclose={() => (adding = false)}>
    <div class="grid grid-cols-2 gap-3">
      {#each KINDS.slice(1) as k (k.id)}
        <button class="expo t-hover glass flex flex-col items-center gap-2 p-5 transition-colors hover:border-chiral/60" onclick={() => ((adding = false), (editing = { kind: k.id }))}>
          <k.icon class="h-6 w-6 text-chiral" strokeWidth={1.5} />
          <span class="micro text-white">{k.label.slice(0, -1).toUpperCase()}</span>
        </button>
      {/each}
    </div>
  </Sheet>
{/if}

{#if open && !editing}
  {@const days = open.kind === 'card' ? expiryDays(open.expiry) : null}
  <Sheet title={open.label} onclose={() => (open = null)}>
    {#if open.kind === 'card'}
      <CardFace card={open} />
      {#if days != null && days <= 60}
        <p class="mt-2 text-[13px] text-chiral">{days < 0 ? 'This card has expired.' : `This card expires in ${days} days.`}</p>
      {/if}
    {/if}
    <div class="mt-3">
      {#if open.kind === 'card'}
        {#if open.has.number}<SecretField {source} id={open.id} field="number" label="CARD NUMBER" mask={`•••• •••• •••• ${open.last4}`} card />{/if}
        {#if open.has.cvc}<SecretField {source} id={open.id} field="cvc" label="SECURITY CODE" mask="•••" />{/if}
        {@render plain('NAME ON CARD', open.nameOnCard)}
        {@render plain('EXPIRES', open.expiry)}
        {@render plain('BILLING POSTCODE', open.postcode)}
      {:else if open.kind === 'login'}
        {@render plain('ADDRESS', open.address)}
        {@render plain('USERNAME', open.username)}
        {#if open.has.password}<SecretField {source} id={open.id} field="password" label="PASSWORD" />{/if}
        {#if open.has.totp}<OneTimeCode {source} id={open.id} />{/if}
      {:else if open.kind === 'key'}
        {@render plain('KIND', kindWord(KEY_KINDS, open.keyKind))}
        {#if open.has.secret}<SecretField {source} id={open.id} field="secret" label="THE KEY" multiline />{/if}
      {:else if open.has.text}
        <SecretField {source} id={open.id} field="text" label="NOTE" multiline />
      {/if}
      {@render plain('NOTES', open.notes)}
    </div>
    <p class="mt-3 text-[11px] leading-relaxed text-text-faint">Tap a hidden field to show it. It hides again after 30 seconds and when you close this.</p>
    <div class="mt-4 flex justify-between gap-2">
      <button class={BTN + ' h-11 hover:border-red-400/60'} onclick={remove}><Trash2 class="h-4 w-4" /> DELETE</button>
      <button class={BTN + ' h-11'} onclick={() => (editing = { item: open })}><PenLine class="h-4 w-4" /> CHANGE</button>
    </div>
  </Sheet>
{/if}

{#if editing}
  <ItemEditor {source} item={editing.item || null} kind={editing.kind} onsaved={saved} onclose={() => (editing = null)} />
{/if}

{#snippet plain(label, value)}
  {#if value}
    <div class="border-b border-hairline-faint py-2.5 last:border-0">
      <p class="micro text-text-faint">{label}</p>
      <p class="mt-1 whitespace-pre-wrap break-words text-[14px] text-white">{value}</p>
    </div>
  {/if}
{/snippet}
