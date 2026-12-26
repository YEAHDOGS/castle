<script>
  import { onDestroy, onMount } from 'svelte';
  import { Download, LoaderCircle, CirclePlay } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';

  let url = $state('');
  const services = [
    { name: 'YouTube', hosts: ['youtube.com', 'www.youtube.com', 'm.youtube.com', 'music.youtube.com', 'youtu.be'], links: 'Videos, Shorts, YouTube Music tracks and youtu.be links' },
    { name: 'Instagram', hosts: ['instagram.com', 'www.instagram.com'], links: 'Reels and single-video posts (/reel/ or /p/)' },
    { name: 'TikTok', hosts: ['www.tiktok.com', 'tiktok.com', 'm.tiktok.com', 'vm.tiktok.com', 'vt.tiktok.com'], links: 'Video posts, /t/ links and vm.tiktok.com or vt.tiktok.com links' },
    { name: 'Facebook', hosts: ['www.facebook.com', 'facebook.com', 'm.facebook.com', 'web.facebook.com', 'fb.watch'], links: 'Reels, Watch videos, video posts and shared video links' },
  ];
  const detected = $derived.by(() => {
    try {
      const link = new URL(url.trim());
      return services.find(service => service.hosts.includes(link.hostname));
    } catch { return undefined; }
  });
  let format = $state('mp3');
  let bitrate = $state(0);
  let resolution = $state(0);
  let busy = $state(false);
  let error = $state('');
  let ready = $state('');
  let jobId = $state('');
  let preview = $state(null);
  let previewLoading = $state(false);
  let previewError = $state('');
  let lastPreviewUrl = '';
  let active = true;
  let previewAbort = null;
  let previewTimer = null;
  let previewGen = 0;
  const box = store.adapter;
  onDestroy(() => {
    active = false;
    clearTimeout(previewTimer);
    previewAbort?.abort();
  });

  function formatCount(n) {
    if (n == null || !Number.isFinite(n)) return '';
    if (n >= 1e9) return `${(n / 1e9).toFixed(1).replace(/\.0$/, '')}B`;
    if (n >= 1e6) return `${(n / 1e6).toFixed(1).replace(/\.0$/, '')}M`;
    if (n >= 1e3) return `${(n / 1e3).toFixed(1).replace(/\.0$/, '')}K`;
    return n.toLocaleString();
  }

  function formatBytes(n) {
    if (n == null || !Number.isFinite(n) || n <= 0) return '';
    const units = ['B', 'KB', 'MB', 'GB'];
    let i = 0;
    let val = n;
    while (val >= 1024 && i < units.length - 1) {
      val /= 1024;
      i += 1;
    }
    return `${val.toFixed(val >= 10 || i === 0 ? 0 : 1)} ${units[i]}`;
  }

  async function loadPreview(trimmed) {
    const gen = ++previewGen;
    previewAbort?.abort();
    const ctrl = new AbortController();
    previewAbort = ctrl;
    previewLoading = true;
    previewError = '';
    try {
      const data = await box.previewMedia(trimmed, { signal: ctrl.signal });
      if (!active || gen !== previewGen) return;
      preview = data;
      previewError = '';
    } catch (err) {
      if (!active || gen !== previewGen || err?.name === 'AbortError') return;
      preview = null;
      previewError = err.message || 'Could not load preview.';
    } finally {
      if (active && gen === previewGen) previewLoading = false;
    }
  }

  $effect(() => {
    const trimmed = url.trim();
    const service = detected;
    clearTimeout(previewTimer);
    if (!trimmed || !service || !box?.isBox || !box.previewMedia || store.isDemo) {
      previewAbort?.abort();
      lastPreviewUrl = '';
      previewLoading = false;
      previewError = '';
      preview = null;
      return;
    }
    if (trimmed === lastPreviewUrl) return;
    lastPreviewUrl = trimmed;
    preview = null;
    previewError = '';
    previewTimer = setTimeout(() => loadPreview(trimmed), 250);
    return () => clearTimeout(previewTimer);
  });

  let rows = $state([]);
  let more = $state(false);
  let historyError = $state('');
  let generation = 0;

  async function history(older = false) {
    const request = ++generation;
    try {
      const page = await box.conversionHistory(older ? rows.at(-1)?.seq : null);
      if (request !== generation) return;
      rows = older ? [...rows, ...page.history] : page.history;
      more = page.more;
      historyError = '';
    } catch (err) {
      historyError = err.message;
    }
  }
  onMount(() => { if (box?.conversionHistory && !store.isDemo) history(); });

  async function save(path = ready) {
    error = '';
    try {
      const link = await box.downloadLink([path]);
      if (active && box === store.adapter) box.saveLink(link);
    } catch (err) {
      error = err.message;
    }
  }

  async function start(event) {
    event.preventDefault();
    if (busy) return;
    busy = true;
    ready = error = '';
    try {
      const job = await box.convertMedia(url.trim(), format, format === 'mp3' ? bitrate : resolution);
      jobId = job.id;
      while (active && box === store.adapter) {
        await new Promise(resolve => setTimeout(resolve, 1500));
        if (!active || box !== store.adapter) return;
        const current = (await box.jobs()).find(item => item.id === job.id);
        if (!current) throw new Error('Job expired. Check Downloads in My Drive.');
        if (current.state === 'running') continue;
        if (current.state === 'stopped') return;
        if (current.state !== 'done') throw new Error(current.error || 'Download failed.');
        ready = current.to;
        await save();
        return;
      }
    } catch (err) {
      error = err.message;
    } finally {
      jobId = '';
      busy = false;
      if (active) history();
    }
  }
</script>

<form class="flex max-w-xl flex-col gap-5 border border-hairline p-5" onsubmit={start}>
  <h2 class="flex items-center gap-3 text-xl font-semibold"><CirclePlay size={26} /> Download a video</h2>
  <p class="text-sm text-text-dim">Castle saves a copy in My Drive → Downloads. Keep this page open to download it to this device automatically.</p>
  {#if box?.isBox && box.convertMedia && !store.isDemo}
    <label class="flex flex-col gap-2 text-sm"><span class="flex justify-between">Video link <span aria-live="polite">{detected?.name ?? ''}</span></span>
      <input class="min-w-0 border border-hairline bg-transparent p-3" type="url" placeholder="Paste a public video URL" required bind:value={url} disabled={busy} />
    </label>
    {#if previewLoading}
      <div class="flex items-center gap-2 border border-hairline p-3 text-sm text-text-dim" aria-live="polite">
        <LoaderCircle class="animate-spin shrink-0" size={16} />
        <span>Fetching {detected?.name ?? 'video'} details…</span>
      </div>
    {:else if previewError}
      <p role="alert" class="border border-red-400/40 p-3 text-sm text-red-400">{previewError}</p>
    {:else if preview}
      <div class="flex flex-col gap-3 border border-hairline p-3.5 text-sm">
        <div class="flex flex-col gap-3 sm:flex-row">
          {#if preview.thumbnail}
            <div class="relative shrink-0 overflow-hidden border border-hairline bg-neutral-900 sm:w-44">
              <img src={preview.thumbnail} alt={preview.title} class="aspect-video w-full object-cover" />
              {#if preview.durationString}
                <span class="absolute right-1.5 bottom-1.5 bg-black/80 px-1.5 py-0.5 text-xs font-medium text-white">{preview.durationString}</span>
              {/if}
            </div>
          {/if}
          <div class="flex min-w-0 flex-1 flex-col gap-1">
            <p class="font-semibold leading-snug text-white break-words">{preview.title}</p>
            <p class="text-text-dim break-words">
              {preview.service}{#if preview.channel} · {preview.channel}{#if preview.channelHandle && preview.channelHandle !== preview.channel} ({preview.channelHandle}){/if}{/if}
            </p>
            <p class="text-xs text-text-dim flex flex-wrap gap-x-2 gap-y-0.5">
              {#if preview.uploadDate}<span>{preview.uploadDate}</span>{/if}
              {#if preview.viewCount != null}<span>{formatCount(preview.viewCount)} views</span>{/if}
              {#if preview.likeCount != null}<span>{formatCount(preview.likeCount)} likes</span>{/if}
              {#if preview.commentCount != null}<span>{formatCount(preview.commentCount)} comments</span>{/if}
              {#if preview.maxHeight}<span>Up to {preview.maxHeight}p{#if preview.fps} · {preview.fps} fps{/if}</span>{:else if preview.resolution}<span>{preview.resolution}</span>{:else if preview.audioOnly}<span>Audio only</span>{/if}
              {#if preview.filesizeApprox}<span>~{formatBytes(preview.filesizeApprox)}</span>{/if}
            </p>
            <p class="mt-1 text-xs text-text-dim break-all">
              Saves as <span class="text-white">{preview.fileStem}.{format}</span>
            </p>
          </div>
        </div>
        {#if preview.description || preview.categories?.length || preview.tags?.length || preview.videoId}
          <details class="border-t border-hairline pt-2 text-xs text-text-dim">
            <summary class="cursor-pointer select-none font-medium text-white">More details</summary>
            <div class="mt-2 flex flex-col gap-2">
              {#if preview.description}
                <p class="whitespace-pre-wrap break-words leading-relaxed">{preview.description}</p>
              {/if}
              {#if preview.categories?.length}
                <p><span class="text-white">Categories:</span> {preview.categories.join(', ')}</p>
              {/if}
              {#if preview.tags?.length}
                <p class="break-words"><span class="text-white">Tags:</span> {preview.tags.join(', ')}</p>
              {/if}
              <p class="flex flex-wrap gap-x-3 gap-y-1">
                {#if preview.videoId}<span><span class="text-white">ID:</span> {preview.videoId}</span>{/if}
                {#if preview.resolution}<span><span class="text-white">Resolution:</span> {preview.resolution}</span>{/if}
                {#if preview.extractor}<span><span class="text-white">Extractor:</span> {preview.extractor}</span>{/if}
              </p>
            </div>
          </details>
        {/if}
      </div>
    {/if}
    <div class="flex flex-wrap gap-5 text-sm">
      {#each [['mp3', 'MP3 audio'], ['mp4', 'MP4 video']] as option}
        <label class="flex items-center gap-2"><input type="radio" bind:group={format} value={option[0]} disabled={busy} />{option[1]}</label>
      {/each}
    </div>
    <label class="flex flex-col gap-2 text-sm">
      {#if format === 'mp3'}
        Audio quality
        <select class="border border-hairline bg-neutral-900 p-3 text-white" bind:value={bitrate} disabled={busy}>
          <option value={0}>Best available · variable bitrate</option>
          {#each [320, 256, 192, 128, 96] as rate}
            <option value={rate}>{rate} kbps</option>
          {/each}
        </select>
      {:else}
        Video quality
        <select class="border border-hairline bg-neutral-900 p-3 text-white" bind:value={resolution} disabled={busy}>
          <option value={0}>Best available</option>
          {#each [2160, 1440, 1080, 720, 480, 360] as height}
            <option value={height}>Up to {height}p</option>
          {/each}
        </select>
      {/if}
    </label>
    <button class="flex items-center justify-center gap-2 bg-white p-3 font-semibold text-black disabled:opacity-60" disabled={busy || !url.trim()}>
      {#if busy}<LoaderCircle class="animate-spin" size={18} /> Preparing on Castle…
      {:else}<Download size={18} /> Download {format.toUpperCase()}{/if}
    </button>
    {#if jobId}<button type="button" onclick={() => box.jobStop(jobId).catch(err => error = err.message)}>Stop</button>{/if}
    {#if ready}<button type="button" class="underline" onclick={() => save()}>Save {ready.split('/').pop()} again</button>{/if}
    {#if error}<p role="alert" class="text-sm text-red-400">{error}</p>{/if}
  {:else}
    <p>Connect to your Castle host to download a video.</p>
  {/if}
</form>

<section class="mt-6 max-w-xl">
  <h3 class="mb-2 font-semibold">Supported services</h3>
  <p class="mb-3 text-sm text-text-dim">Paste one public video link. Private posts, profiles, playlists and links that require sign-in aren’t supported.</p>
  <dl>
    {#each services as service}
      <div class="grid grid-cols-[6rem_1fr] gap-3 border-t border-hairline py-2.5 text-sm">
        <dt class="font-medium" class:text-white={detected === service}>{service.name}</dt>
        <dd class="min-w-0 break-words text-text-dim">{service.links}</dd>
      </div>
    {/each}
  </dl>
</section>

{#if box?.conversionHistory && !store.isDemo}
  <section class="mt-7 max-w-xl">
    <div class="mb-3 flex items-center justify-between">
      <h3 class="font-semibold">Conversion history</h3>
      <button class="text-sm underline" onclick={() => history()}>Refresh</button>
    </div>
    {#if historyError}<p role="alert">{historyError}</p>{/if}
    {#each rows as row (row.seq)}
      <div class="flex items-center justify-between gap-3 border-t border-hairline py-3 text-sm">
        <div class="min-w-0">
          <p class="break-all">{row.name}</p>
          <p class="text-text-dim">{row.batchName || 'YouTube'} · <time datetime={new Date(row.at).toISOString()}>{new Date(row.at).toLocaleString()}</time> · {row.outcome}</p>
          {#if row.error}<p class="text-red-400">{row.error}</p>{/if}
        </div>
        {#if row.outcome === 'done'}
          <button class="shrink-0 underline" onclick={() => save(row.place)}>Save again</button>
        {/if}
      </div>
    {:else}
      <p class="text-sm text-text-dim">No conversions yet.</p>
    {/each}
    {#if more}<button class="mt-3 underline" onclick={() => history(true)}>Show older conversions</button>{/if}
  </section>
{/if}
