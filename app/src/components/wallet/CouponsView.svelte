<!-- CouponsView: coupons, the ones ending soonest first. A code is masked like a secret until it is
     tapped. Expired and used ones fall to their own lists below. -->
<script>
  import { untrack } from 'svelte';
  import { fly } from 'svelte/transition';
  import { Plus, Ticket, Check, PenLine, Trash2, Paperclip } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { itemIn } from '../../lib/motion.js';
  import { showDate, inDays } from '../../lib/wallet.js';
  import Sheet from './Sheet.svelte';
  import SecretField from './SecretField.svelte';
  import WalletFile from './WalletFile.svelte';
  import { INPUT, AREA, LABEL, BTN, BTN_PRIMARY } from './ui.js';

  let { source, onlocked } = $props();

  const MAX_FILE = 10 * 1024 * 1024;

  let data = $state(null);
  let open = $state(null);
  let editing = $state(null);
  let picked = $state(null);
  let error = $state('');
  let saving = $state(false);
  let fileInput = $state(null);
  let clearCode = $state(false);

  async function load() {
    try {
      data = await source.walletCoupons();
      if (open) open = [...data.active, ...data.expired, ...data.used].find((c) => c.id === open.id) || null;
    } catch (err) {
      if (!onlocked(err)) store.toast(err?.message || 'Your coupons could not be read');
    }
  }

  function startEdit(c = null) {
    error = '';
    picked = null;
    clearCode = false;
    editing = c ? { id: c.id, store: c.store, offer: c.offer, expires: c.expires || '', used: c.used, notes: c.notes || '', code: '', hasCode: c.hasCode } : { store: '', offer: '', expires: '', used: false, notes: '', code: '', hasCode: false };
  }

  function pickFile(e) {
    const file = e.currentTarget.files?.[0];
    e.currentTarget.value = '';
    if (!file) return;
    if (file.size > MAX_FILE) return (error = 'That picture is over 10 MB.');
    if (!/^image\//.test(file.type)) return (error = 'Choose a picture.');
    error = '';
    picked = file;
  }

  async function save(e) {
    e.preventDefault();
    error = '';
    if (!editing.store.trim()) return (error = 'Which store is it for?');
    const { hasCode, ...body } = editing;
    body.code = editing.code ? editing.code : clearCode ? '' : null;
    body.expires = body.expires || null;
    saving = true;
    try {
      const saved = await source.walletCouponSave(body);
      if (picked) await source.walletFileUpload(saved.id, picked);
      store.toast(editing.id ? 'Saved' : 'Coupon added');
      editing = null;
      await load();
    } catch (err) {
      error = err?.message || 'That could not be saved';
    }
    void hasCode;
    saving = false;
  }

  async function markUsed(c, used = true) {
    try {
      await source.walletCouponSave({ id: c.id, store: c.store, offer: c.offer, expires: c.expires, notes: c.notes, used, code: null });
      store.toast(used ? 'Marked used' : 'Back in your coupons');
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be changed');
    }
  }

  async function remove(c) {
    if (!(await ask(`Delete the ${c.store} coupon?`, { yes: 'Delete', danger: true }))) return;
    try {
      await source.walletCouponDelete(c.id);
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

{#snippet coupon(c, i, faded)}
  <li in:fly={itemIn(i)} class="border-b border-hairline-faint last:border-0 {faded ? 'opacity-60' : ''}">
    <button class="expo t-hover flex w-full items-center gap-3 px-3 py-3 text-left transition-colors hover:bg-white/[0.03]" onclick={() => (open = c)}>
      <Ticket class="h-5 w-5 shrink-0 {c.days != null && c.days >= 0 && c.days <= 7 ? 'text-chiral' : 'text-text-faint'}" strokeWidth={1.75} />
      <span class="min-w-0 flex-1">
        <span class="block truncate text-[14px] font-semibold text-white">{c.offer || 'Coupon'}</span>
        <span class="block truncate text-[12px] text-text-faint">{c.store}{c.hasCode ? ' · has a code' : ''}{#if c.file}<Paperclip class="ml-1.5 inline h-3 w-3 align-[-2px]" />{/if}</span>
      </span>
      <span class="shrink-0 text-right text-[12px] {c.days != null && c.days >= 0 && c.days <= 7 ? 'text-chiral' : 'text-text-dim'}">
        {c.used ? 'Used' : c.expires ? (c.days < 0 ? `Ended ${showDate(c.expires, true)}` : `Ends ${inDays(c.days)}`) : 'No end date'}
      </span>
    </button>
  </li>
{/snippet}

{#if !data}
  <p class="text-[13px] text-text-dim">Reading your coupons…</p>
{:else}
  <div class="flex items-center gap-2">
    <h2 class="flex-1 text-[15px] font-bold text-white">{data.active.length} to use</h2>
    <button class={BTN + ' h-11'} onclick={() => startEdit()}><Plus class="h-4 w-4" /> ADD A COUPON</button>
  </div>
  {#if data.active.length}
    <ul class="mt-3 border border-hairline">{#each data.active as c, i (c.id)}{@render coupon(c, i, false)}{/each}</ul>
  {:else}
    <p class="mt-3 text-[13px] text-text-dim">No coupons to use. Add one with its code, or a picture of its barcode.</p>
  {/if}
  {#if data.expired.length}
    <p class="micro mt-5 text-text-faint">EXPIRED</p>
    <ul class="mt-1 border border-hairline">{#each data.expired as c, i (c.id)}{@render coupon(c, i, true)}{/each}</ul>
  {/if}
  {#if data.used.length}
    <p class="micro mt-5 text-text-faint">USED</p>
    <ul class="mt-1 border border-hairline">{#each data.used as c, i (c.id)}{@render coupon(c, i, true)}{/each}</ul>
  {/if}
{/if}

{#if open && !editing}
  <Sheet title={open.offer || open.store} onclose={() => (open = null)}>
    <p class="text-[13px] text-text-dim">{open.store} · {open.expires ? `${open.days < 0 ? 'ended' : 'ends'} ${showDate(open.expires)}` : 'no end date'}</p>
    {#if open.hasCode}<div class="mt-3"><SecretField {source} id={open.id} field="code" label="CODE" /></div>{/if}
    {#if open.notes}<p class="mt-3 whitespace-pre-wrap break-words text-[13px] text-text-dim">{open.notes}</p>{/if}
    {#if open.file}<div class="mt-4"><WalletFile {source} owner={open.id} file={open.file} /></div>{/if}
    <div class="mt-4 flex flex-wrap justify-between gap-2">
      <button class="{BTN} h-11 hover:border-red-400/60" onclick={() => remove(open)}><Trash2 class="h-4 w-4" /> DELETE</button>
      <span class="flex gap-2">
        <button class={BTN + ' h-11'} onclick={() => startEdit(open)}><PenLine class="h-4 w-4" /> CHANGE</button>
        <button class={BTN + ' h-11'} onclick={() => markUsed(open, !open.used)}><Check class="h-4 w-4" /> {open.used ? 'NOT USED' : 'USED'}</button>
      </span>
    </div>
  </Sheet>
{/if}

{#if editing}
  <Sheet title={editing.id ? 'Change the coupon' : 'New coupon'} onclose={() => (editing = null)}>
    <form class="space-y-4" onsubmit={save}>
      <label class="block">
        <span class={LABEL}>STORE</span>
        <input class={INPUT} bind:value={editing.store} maxlength="80" placeholder="Green Basket Market" />
      </label>
      <label class="block">
        <span class={LABEL}>WHAT IT GIVES</span>
        <input class={INPUT} bind:value={editing.offer} maxlength="120" placeholder="$5 off $25" />
      </label>
      <div class="grid grid-cols-2 gap-3">
        <label class="block">
          <span class={LABEL}>CODE</span>
          <input class="{INPUT} font-mono" type="password" bind:value={editing.code} maxlength="200" autocomplete="off" placeholder={editing.hasCode && !clearCode ? 'Kept' : ''} />
          {#if editing.hasCode && !clearCode}<button type="button" class="mt-1 text-[12px] text-bridge underline" onclick={() => (clearCode = true)}>Remove the code</button>{/if}
        </label>
        <label class="block">
          <span class={LABEL}>ENDS</span>
          <input class={INPUT} type="date" bind:value={editing.expires} />
        </label>
      </div>
      <label class="block">
        <span class={LABEL}>NOTES</span>
        <textarea class={AREA} rows="2" bind:value={editing.notes} maxlength="2000"></textarea>
      </label>
      <div>
        <input bind:this={fileInput} type="file" accept="image/*" class="hidden" onchange={pickFile} />
        <button type="button" class={BTN + ' h-11'} onclick={() => fileInput.click()}><Paperclip class="h-4 w-4" /> {picked ? 'CHOOSE ANOTHER' : 'PICTURE OR BARCODE'}</button>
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
