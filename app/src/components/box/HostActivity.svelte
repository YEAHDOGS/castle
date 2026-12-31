<!-- HostActivity: Box > Activity. What the box is doing right now, refreshed live: each disk
     with its reads and writes, which programs are writing (from the box's root helper,
     castle-activity), the busiest processes, network and anything that failed. The same
     numbers as the monitor (components/monitor), with room for all of them. With `disksOnly`
     (the Transfers section) it shows only the disks and who is using them. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { HardDrive, TriangleAlert } from '@lucide/svelte';
  import Notice from '../Notice.svelte';
  import { fmtSize } from '../../lib/format.js';
  import { fmtRate, activityLevel, diskLabel, pct } from '../../lib/monitor.js';

  let { source, disksOnly = false } = $props();

  const ACTIVITY_MS = 2000;
  const WRITERS_MS = 5000;

  const BYTE_UNITS = ['B', 'KB', 'MB', 'GB', 'TB', 'PB', 'EB'];
  const SCALE = 1000;

  // Decimal totals match Linux byte counters, including multi-terabyte writes.
  function totalBytes(bytes) {
    const unit = Math.min(BYTE_UNITS.length - 1, Math.floor(Math.log10(Math.max(1, bytes)) / 3));
    return (bytes / SCALE ** unit).toLocaleString(undefined, { maximumFractionDigits: 2 }) + ' ' + BYTE_UNITS[unit];
  }

  let act = $state(null);
  let writers = $state(null);
  let problem = $state('');

  $effect(() => {
    const from = source;
    act = null;
    writers = null;
    problem = '';
    const stops = [];
    const loop = (name, ms, step) => {
      step();
      stops.push(every(name, step, ms));
    };
    loop('specs.activity', ACTIVITY_MS, async () => {
      try {
        act = await from.hostActivity();
        problem = '';
      } catch (err) {
        problem = err?.message || 'The box could not be read.';
      }
    });
    loop('specs.writers', WRITERS_MS, async () => {
      try {
        writers = await from.hostActivityWriters();
      } catch (err) {
        writers = { available: false, reason: err?.message || 'The box could not say.', writers: [] };
      }
    });
    return () => stops.forEach((stop) => stop());
  });

  const load = $derived(act?.load ? act.load.map((n) => n.toFixed(2)).join('  ') : '—');
</script>

{#snippet stat(label, value, sub = '')}
  <div class="glass p-4">
    <p class="micro text-text-faint">{label}</p>
    <p class="mt-2 text-[24px] font-black leading-none tabular-nums text-white">{value}</p>
    {#if sub}<p class="micro mt-2 text-text-faint">{sub}</p>{/if}
  </div>
{/snippet}

{#snippet processes(title, list, byCpu)}
  <div class="glass overflow-x-auto">
    <p class="micro px-3 pt-3 text-text-faint">{title}</p>
    <table class="mt-1 w-full text-left text-[13px]">
      <thead class="micro text-text-faint">
        <tr><th class="px-3 py-2 font-normal">PROGRAM</th><th class="px-3 py-2 font-normal">ACCOUNT</th><th class="px-3 py-2 text-right font-normal">{byCpu ? 'PROCESSOR' : 'MEMORY'}</th></tr>
      </thead>
      <tbody>
        {#each list as p (p.pid)}
          <tr class="border-t border-hairline-faint hover:bg-white/[0.03]">
            <td class="whitespace-nowrap px-3 py-1.5 font-medium text-white" title={`Process ${p.pid}`}>{p.name}</td>
            <td class="whitespace-nowrap px-3 py-1.5 text-text-dim">{p.account || '—'}</td>
            <td class="whitespace-nowrap px-3 py-1.5 text-right tabular-nums text-text-dim">{byCpu ? `${p.cpuPercent.toFixed(1)}%` : fmtSize(p.memory)}</td>
          </tr>
        {/each}
      </tbody>
    </table>
  </div>
{/snippet}

{#if problem && !act}
  <p class="text-[13px] text-chiral">{problem}</p>
{:else if !act}
  <p class="micro text-text-faint">READING THE BOX…</p>
{:else}
  {#if !disksOnly}
  <div class="grid gap-3 sm:grid-cols-2 xl:grid-cols-4">
    {@render stat('PROCESSOR', pct(act.cpuPercent), `LOAD ${load}`)}
    {@render stat('MEMORY', fmtSize(act.memoryUsed), `OF ${fmtSize(act.memoryTotal)}`)}
    {@render stat('NETWORK IN', fmtRate(act.netInPerSec), `OUT ${fmtRate(act.netOutPerSec)}`)}
    {@render stat('SIGNED IN', act.signedIn ?? '—', act.signedIn === 1 ? 'ACCOUNT ON THE MACHINE' : 'ACCOUNTS ON THE MACHINE')}
  </div>
  {#if problem}<p class="mt-3 text-[13px] text-chiral">{problem}</p>{/if}

  {#if act.failedUnits?.length}
    <div class="glass mt-3 flex items-start gap-3 border-chiral/50 p-4">
      <TriangleAlert class="mt-0.5 h-5 w-5 shrink-0 text-chiral" />
      <div class="min-w-0">
        <p class="text-[14px] font-bold text-white">{act.failedUnits.length === 1 ? 'A service failed' : `${act.failedUnits.length} services failed`}</p>
        <p class="mt-1 break-words text-[13px] text-text-dim">{act.failedUnits.join(', ')}</p>
      </div>
    </div>
  {/if}
  {/if}

  <p class="micro text-text-faint" class:mt-6={!disksOnly}>DISKS</p>
  {#if act.disks?.length}
    <div class="mt-2 grid gap-3 md:grid-cols-2">
      {#each act.disks as d (d.name)}
        <div class="glass p-4">
          <div class="flex items-center gap-3">
            <HardDrive class="h-5 w-5 shrink-0 {d.writtenBytesPerSec > 0 ? 'text-chiral' : 'text-text-faint'}" />
            <div class="min-w-0 flex-1">
              <p class="truncate text-[15px] font-bold text-white">{diskLabel(d)} <span class="font-normal text-text-dim">· {d.name}</span></p>
              <p class="truncate text-[12px] text-text-faint">{[d.model, d.connection, d.size ? fmtSize(d.size) : ''].filter(Boolean).join(' · ')}</p>
            </div>
            <span class="micro tabular-nums text-text-dim">{pct(d.busyPercent)} BUSY</span>
          </div>
          <span class="mt-3 block h-1.5 overflow-hidden bg-white/[0.07]">
            <span class="expo block h-full transition-[width] duration-500 {d.writtenBytesPerSec > 0 ? 'bg-chiral' : 'bg-bridge'}" style="width: {activityLevel(d)}%"></span>
          </span>
          <dl class="mt-3 grid grid-cols-2 gap-x-4 gap-y-1 text-[13px] tabular-nums">
            <dt class="text-text-faint">Reading</dt><dd class="text-right text-white">{fmtRate(d.readBytesPerSec)} <span class="text-text-faint">· {d.readsPerSec.toFixed(1)}/s</span></dd>
            <dt class="text-text-faint">Writing</dt><dd class="text-right text-white">{fmtRate(d.writtenBytesPerSec)} <span class="text-text-faint">· {d.writesPerSec.toFixed(1)}/s</span></dd>
            {#if d.writtenBytes != null}
              <dt class="text-text-dim">Written since boot¹</dt><dd class="text-right font-medium text-white">{totalBytes(d.writtenBytes)}</dd>
              <dt class="text-text-dim">Read since boot¹</dt><dd class="text-right text-white">{totalBytes(d.readBytes)}</dd>
            {/if}
          </dl>
        </div>
      {/each}
    </div>
    {#if act.disks.some(d => d.writtenBytes != null)}
      <p class="mt-2 text-[12px] text-text-dim">¹ Disk totals reset on reboot or reconnect. Rewrites count each time, even if free space stays the same.</p>
    {/if}
  {:else}
    <p class="mt-2 text-[13px] text-text-dim">This box does not show its disks here (only a Linux box does).</p>
  {/if}

  <p class="micro mt-6 text-text-faint">WHO IS USING THE DISKS</p>
  {#if !writers}
    <p class="micro mt-2 text-text-faint">ASKING THE BOX…</p>
  {:else if !writers.available}
    <Notice icon={HardDrive} title="NOT SET UP ON THIS BOX YET">
      {writers.reason} On a Linux box, install castle-activity.socket from os/tools/castle/box.
    </Notice>
  {:else if !writers.writers?.length}
    <p class="mt-2 text-[13px] text-text-dim">Nothing read or wrote in the last second.</p>
  {:else}
    <div class="glass mt-2 overflow-x-auto">
      <table class="w-full text-left text-[13px]">
        <thead class="micro text-text-faint">
          <tr>
            <th class="px-3 py-2 font-normal">PROGRAM</th>
            <th class="px-3 py-2 font-normal">ACCOUNT</th>
            <th class="px-3 py-2 text-right font-normal">WRITING</th>
            <th class="px-3 py-2 text-right font-normal">READING</th>
            <th class="px-3 py-2 font-normal">COMMAND</th>
          </tr>
        </thead>
        <tbody>
          {#each writers.writers as w (w.pid)}
            <tr class="border-t border-hairline-faint align-top hover:bg-white/[0.03]">
              <td class="whitespace-nowrap px-3 py-1.5 font-medium text-white" title={`Process ${w.pid}`}>{w.name}</td>
              <td class="whitespace-nowrap px-3 py-1.5 text-text-dim">{w.account || '—'}</td>
              <td class="whitespace-nowrap px-3 py-1.5 text-right tabular-nums {w.writeBytesPerSec > 0 ? 'text-chiral' : 'text-text-dim'}">{fmtRate(w.writeBytesPerSec)}
                {#if w.writeBytes != null}<span class="block text-[12px] text-white">{totalBytes(w.writeBytes)} total</span>{/if}
              </td>
              <td class="whitespace-nowrap px-3 py-1.5 text-right tabular-nums text-text-dim">{fmtRate(w.readBytesPerSec)}
                {#if w.readBytes != null}<span class="block text-[12px] text-text-dim">{totalBytes(w.readBytes)} total</span>{/if}
              </td>
              <td class="min-w-[16rem] break-words px-3 py-1.5 font-mono text-[12px] text-text-dim">{w.command}</td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
    <p class="mt-2 text-[12px] text-text-dim">Rates cover one second. Totals cover each active process since it started, across all disks. Linux can count writes later canceled.</p>
  {/if}

  {#if !disksOnly}
  <p class="micro mt-6 text-text-faint">BUSIEST PROCESSES</p>
  <div class="mt-2 grid gap-3 lg:grid-cols-2">
    {@render processes('BY PROCESSOR', act.busiest?.cpu || [], true)}
    {@render processes('BY MEMORY', act.busiest?.memory || [], false)}
  </div>
  {/if}
{/if}
