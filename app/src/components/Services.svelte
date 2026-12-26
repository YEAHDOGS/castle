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
  let active = true;
  const box = store.adapter;
  onDestroy(() => { active = false; });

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
