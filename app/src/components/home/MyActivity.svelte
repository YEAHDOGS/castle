<script>
  import { ArrowUpRight, ChevronDown, Copy, Download, History, RefreshCw, ShieldCheck, Upload } from '@lucide/svelte';
  import { activityTone, activityWords, createMyActivity } from '../../lib/my-activity.js';
  import { fmtDate, fmtSize } from '../../lib/format.js';

  let { box, account, checkedAt, openTransfers, invalidate } = $props();
  let items = $state.raw(null);
  let failed = $state(false);
  let expanded = $state('');
  let retry = $state(0);
  let busy = $state(false);
  const icons = { upload: Upload, download: Download, fetch: Download, backup: ShieldCheck, copy: Copy };
  const when = (at) => new Date(at).toDateString() === new Date().toDateString()
    ? new Date(at).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) : fmtDate(at);

  $effect(() => {
    checkedAt;
    retry;
    const controller = new AbortController();
    const { signal } = controller;
    const feed = createMyActivity({ box, account: () => account });
    busy = true;
    feed.load({ limit: 3, signal }).then((events) => {
      if (signal.aborted) return;
      items = events;
      failed = false;
    }).catch((err) => {
      if (signal.aborted) return;
      items = null;
      failed = true;
      invalidate(err);
    }).finally(() => { if (!signal.aborted) busy = false; });
    return () => { controller.abort(); feed.reset(); };
  });
</script>

<section class="glass mb-4" aria-labelledby="activity-title">
  <div class="heading">
    <h2 class="micro flex items-center gap-2" id="activity-title"><History size={15}/> MY ACTIVITY</h2>
    {#if openTransfers}
      <button class="ml-auto" onclick={openTransfers}>Transfers <ArrowUpRight size={14}/></button>
    {/if}
    <button class:ml-auto={!openTransfers} disabled={busy} aria-label="Refresh my activity" onclick={() => retry++}><RefreshCw size={14}/></button>
  </div>
  {#each items || [] as item (item.source + ':' + item.id)}
    {@const id = item.source + ':' + item.id}
    {@const Icon = icons[item.kind]}
    {@const open = expanded === id}
    <button class="event" aria-expanded={open} onclick={() => expanded = open ? '' : id}>
      <span class="tone" data-tone={activityTone(item)}><Icon size={16}/></span>
      <span class="description">
        <span class="font-medium">{activityWords(item) || item.status}</span>
        <bdi class="truncate text-text-dim">{item.title || (item.source === 'backup' ? 'Backup' : 'Transfer')}</bdi>
      </span>
      {#if item.live && item.progress != null}<span class="text-bridge">{Math.floor(item.progress * 100)}%</span>
      {:else if item.at}<span class="text-text-faint">{when(item.at)}</span>{/if}
      <ChevronDown size={15} class={open ? 'rotate-180' : ''}/>
    </button>
    {#if open}
      <div class="detail">
        <p>{fmtSize(item.bytes)}{item.totalBytes ? ' of ' + fmtSize(item.totalBytes) : ''}{item.at ? ' · ' + new Date(item.at).toLocaleString() : ''}</p>
        {#if item.device}<p>Device · <bdi>{item.device}</bdi></p>{/if}
        {#if item.error}<p class="text-down">{item.error}</p>{/if}
        {#if openTransfers}
          <a class="mt-2 inline-flex items-center gap-1 text-bridge hover:underline"
            href={item.source === 'backup' ? '?section=transfers&view=backups' : '?section=transfers&view=history'}>
            {item.source === 'backup' ? 'Open backups' : 'Open transfer history'} <ArrowUpRight size={14}/>
          </a>
        {/if}
      </div>
    {/if}
  {:else}
    <p class="empty" role="status">{failed ? 'Activity is unavailable. Refresh to try again.' : items ? 'Your uploads, downloads and backups will appear here.' : 'Checking activity…'}</p>
  {/each}
</section>

<style>
  section { padding:0 16px; font-size:13px; container-type:inline-size }
  .heading,button,.description { display:flex; align-items:center; gap:10px }
  .heading { min-height:43px; color:var(--color-text-dim) }
  button { min-height:36px; padding:0 6px; cursor:pointer }
  button:hover { color:var(--color-chiral) }
  .event { display:grid; grid-template-columns:18px minmax(0,1fr) auto auto; width:100%; border-top:1px solid #ffffff10; min-height:42px; text-align:left; font-variant-numeric:tabular-nums }
  .description { min-width:0 }
  .description span { flex:none }
  .tone { color:var(--color-text-faint) }
  [data-tone=ok] { color:var(--color-live) }
  [data-tone=failed] { color:var(--color-down) }
  [data-tone=live] { color:var(--color-bridge) }
  .detail,.empty { color:var(--color-text-dim); padding:0 0 12px 34px; overflow-wrap:anywhere }
  .empty { padding-left:0 }
  @container (max-width:460px) {
    .description { display:grid; gap:1px; padding:7px 0 }
    .event { font-size:12px; gap:6px; padding:0 }
    .heading { gap:2px }
  }
</style>
