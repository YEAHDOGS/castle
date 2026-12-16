<!-- BackupDialog: a dropped folder, before it goes. What is in it, Back up or Copy, where to
     (your own Backups folder unless you pick another place: lib/backup.js defaultParent),
     whether it fits there, and what the box
     measured compressing a sample of it: in, out, the ratio and the whole folder estimated.
     When compressing would make it bigger or save under 3% it says so plainly and Store stays
     chosen; choosing compression anyway takes a second tap. Phase 1 sends files as they are.

     The flow and the job's start live in lib/backup-flow.svelte.js. -->
<script>
  import { X, FolderUp, ShieldCheck, Copy, TriangleAlert, LoaderCircle, FolderOpen, ListChecks } from '@lucide/svelte';
  import { fade, fly } from 'svelte/transition';
  import { backupFlow as flow } from '../lib/backup-flow.svelte.js';
  import { savedWords, durationWords, againstAdvice } from '../lib/backup.js';
  import { fmtSize } from '../lib/format.js';
  import { reducedMotion } from '../lib/motion.js';

  const open = $derived(flow.open);
  const sample = $derived(flow.sample);
  const where = $derived(`${flow.route === 'host' ? flow.parent : `My Drive/${flow.parent}`}`.replace(/\/$/, ''));
  const blocked = $derived(flow.blocked);
  const ratioWords = (r) => `${(r * 100).toFixed(r < 0.1 ? 1 : 0)}%`;

  function close() {
    flow.open = null;
  }
</script>

{#if open}
  <div class="fixed inset-0 z-[70] flex items-end justify-center md:items-center" role="dialog" aria-modal="true" aria-label="Back up a folder">
    <div class="absolute inset-0 bg-black/70" transition:fade={{ duration: reducedMotion() ? 0 : 160 }} onclick={close} role="presentation"></div>
    <div class="relative flex max-h-[92dvh] w-full flex-col border border-hairline bg-panel-solid md:max-w-xl" transition:fly={{ y: 60, duration: reducedMotion() ? 0 : 240 }}>
      <div class="flex shrink-0 items-center gap-2 border-b border-hairline px-3 py-2.5">
        <FolderUp class="ml-1 h-4 w-4 text-chiral" />
        <p class="micro min-w-0 flex-1 truncate px-1 text-chiral">{open.name}</p>
        <button class="expo t-hover p-2 text-text-dim hover:text-white" onclick={close} aria-label="Cancel"><X class="h-4 w-4" /></button>
      </div>

      <div class="flex-1 space-y-5 overflow-y-auto px-4 py-4">
        <!-- What is in it -->
        <section>
          <p class="text-[15px] text-white">
            {#if open.files || !flow.sampling}{open.files.toLocaleString()} files in {open.folders.toLocaleString()} folders, {fmtSize(open.total)}{:else}Looking at the folder…{/if}
          </p>
          {#if open.byType.length}
            <p class="mt-1 text-[12px] text-text-dim">{open.byType.map((t) => `${t.ext ? `.${t.ext}` : 'no ending'} ${t.files} (${fmtSize(t.bytes)})`).join(' · ')}</p>
          {/if}
          {#if open.lists.length}
            <p class="mt-2 flex items-start gap-2 text-[12px] text-text-dim"><ListChecks class="mt-0.5 h-3.5 w-3.5 shrink-0 text-live" />Its own checksum lists are checked before anything is sent: {open.lists.join(', ')}</p>
          {/if}
          {#if open.leftOut.length}
            <p class="mt-2 flex items-start gap-2 text-[12px] text-system"><TriangleAlert class="mt-0.5 h-3.5 w-3.5 shrink-0" />Left out, the box does not keep these names: {open.leftOut.slice(0, 6).join(', ')}{open.leftOut.length > 6 ? ` and ${open.leftOut.length - 6} more` : ''}</p>
          {/if}
        </section>

        <!-- Back up or Copy -->
        <section class="grid grid-cols-2 gap-2">
          {#each [{ id: 'backup', icon: ShieldCheck, label: 'Back up', about: 'Verified on the box, then made read-only' }, { id: 'copy', icon: Copy, label: 'Copy', about: 'Verified on the box, stays changeable' }] as m (m.id)}
            {@const Icon = m.icon}
            <button class="expo t-hover flex items-start gap-2.5 border px-3 py-3 text-left {flow.mode === m.id ? 'border-chiral bg-chiral-dim' : 'border-hairline hover:bg-white/[0.04]'}" onclick={() => (flow.mode = m.id)} aria-pressed={flow.mode === m.id}>
              <Icon class="mt-0.5 h-4 w-4 shrink-0 {flow.mode === m.id ? 'text-chiral' : 'text-text-dim'}" />
              <span><span class="block text-[14px] font-semibold text-white">{m.label}</span><span class="block text-[12px] text-text-dim">{m.about}</span></span>
            </button>
          {/each}
        </section>

        <!-- Where -->
        <section>
          <p class="micro mb-1.5 text-text-faint">WHERE</p>
          <div class="flex items-center gap-2">
            <button class="expo t-hover flex min-w-0 flex-1 items-center gap-2 border border-hairline px-3 py-2.5 text-left hover:bg-white/[0.04]" onclick={() => flow.pickPlace()}>
              <FolderOpen class="h-4 w-4 shrink-0 text-chiral" />
              <span class="truncate text-[13px] text-white">{flow.placed ? `${where || 'My Drive'}/` : 'Pick where it goes'}</span>
            </button>
            <input class="w-[42%] min-w-0 border border-hairline bg-transparent px-3 py-2.5 text-[13px] text-white outline-none focus:border-bridge" bind:value={flow.folder} aria-label="Folder name" spellcheck="false" />
          </div>
          {#if flow.fits}
            <p class="mt-1.5 text-[12px] {flow.fits.fits ? 'text-text-dim' : 'text-down'}">
              {fmtSize(flow.fits.free)} free there{#if !flow.fits.fits}: it needs {fmtSize(flow.fits.need)}, so it will not fit. Pick another place.{/if}
            </p>
          {/if}
        </section>

        <!-- The sample -->
        <section>
          <p class="micro mb-1.5 text-text-faint">COMPRESSION SAMPLE</p>
          {#if flow.sampling}
            <p class="flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle class="h-4 w-4 animate-spin" />Compressing a sample of it on the box…</p>
          {:else if sample}
            {#if sample.warning}
              <p class="mb-2 flex items-start gap-2 border border-system/40 bg-system/10 px-3 py-2 text-[13px] text-system"><TriangleAlert class="mt-0.5 h-4 w-4 shrink-0" />{sample.warning}</p>
            {/if}
            <p class="mb-1.5 text-[12px] text-text-dim">A {fmtSize(sample.sampleIn)} sample of {fmtSize(sample.total)}, compressed each way:</p>
            <div class="border border-hairline">
              {#each sample.options as o (o.id)}
                <button class="expo t-hover flex w-full items-center gap-3 border-b border-hairline-faint px-3 py-2 text-left last:border-b-0 {flow.compression === o.id ? 'bg-chiral-dim' : 'hover:bg-white/[0.04]'}" onclick={() => flow.choose(o.id)} aria-pressed={flow.compression === o.id}>
                  <span class="h-3 w-3 shrink-0 rounded-full border {flow.compression === o.id ? 'border-chiral bg-chiral' : 'border-text-faint'}"></span>
                  <span class="min-w-0 flex-1">
                    <span class="block text-[13px] text-white">{o.label}{#if o.id === sample.recommended}<span class="micro ml-2 text-live">ADVISED</span>{/if}</span>
                    {#if o.about}<span class="block text-[11px] text-text-dim">{o.about}</span>{/if}
                    <span class="block text-[11px] text-text-faint">{fmtSize(o.sampleIn)} → {fmtSize(o.sampleOut)} in {durationWords(o.sampleMillis)}{#if o.id !== 'store' && o.estimateMillis >= 1000}; about {durationWords(o.estimateMillis)} to compress all of it{/if}</span>
                  </span>
                  <span class="shrink-0 text-right">
                    <span class="block text-[13px] {o.saved < 0 ? 'text-down' : 'text-white'}">{ratioWords(o.ratio)}</span>
                    <span class="block text-[11px] text-text-faint">{o.id === 'store' ? fmtSize(o.estimate) : `≈ ${fmtSize(o.estimate)}, ${savedWords(o.saved)}`}</span>
                  </span>
                </button>
              {/each}
            </div>
            <p class="mt-1.5 text-[11px] text-text-faint">For now every file is sent as it is: the choice is kept with the job, and packing comes later.</p>
            {#if againstAdvice(sample, flow.compression)}
              <label class="mt-2 flex items-center gap-2 text-[12px] text-system">
                <input type="checkbox" bind:checked={flow.confirmed} />
                Compress anyway, though the sample says it is not worth it
              </label>
            {/if}
          {:else}
            <p class="text-[13px] text-text-dim">No sample: the files are sent as they are.</p>
          {/if}
        </section>

        {#if flow.error}<p class="text-[13px] text-down">{flow.error}</p>{/if}
      </div>

      <div class="flex shrink-0 gap-2 border-t border-hairline p-3">
        {#if open.kind === 'browser'}
          <button class="micro expo t-hover h-12 flex-1 border border-hairline text-text-dim hover:text-white" onclick={() => flow.justUpload()}>JUST UPLOAD</button>
        {/if}
        <button class="micro expo t-hover hud-corners flex h-12 flex-[2] items-center justify-center gap-2 bg-chiral font-bold text-black disabled:opacity-30" onclick={() => flow.start()} disabled={!!blocked}>
          {#if flow.starting}<LoaderCircle class="h-4 w-4 animate-spin" />{/if}
          {blocked && blocked !== 'wait' && blocked !== 'confirm' ? blocked.toUpperCase() : flow.mode === 'backup' ? 'BACK IT UP' : 'COPY IT'}
        </button>
      </div>
    </div>
  </div>
{/if}
