<!-- The commands a sign-in ran (castled/src/runs.rs), one row each: when, whether it worked,
     the command word for word, as whom, where, how long, and how it ended. -->
<script>
  import { Check, X, Ban, CircleHelp, ArrowRight } from '@lucide/svelte';

  /** runs: SessionRuns.runs; user: the account that signed in (its own runs do not say "as"). */
  let { runs = [], user = '' } = $props();

  const clock = (ms) => new Date(ms).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit', second: '2-digit' });
  function took(run) {
    if (!run.ended || run.ended < run.at) return '';
    const ms = run.ended - run.at;
    if (ms < 1000) return `${ms} ms`;
    if (ms < 60_000) return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
    const m = Math.floor(ms / 60_000);
    return m < 60 ? `${m} min ${Math.round((ms % 60_000) / 1000)} s` : `${Math.floor(m / 60)} h ${m % 60} min`;
  }
  function look(run) {
    if (!run.started) return { icon: Ban, tone: 'text-red-400', chip: 'REFUSED' };
    if (run.exitCode === 0) return { icon: Check, tone: 'text-live', chip: 'OK' };
    if (run.exitCode != null) return { icon: X, tone: 'text-red-400', chip: `EXIT ${run.exitCode}` };
    if (run.outcome.startsWith('Became')) return { icon: ArrowRight, tone: 'text-text-dim', chip: 'EXEC' };
    return { icon: CircleHelp, tone: 'text-text-faint', chip: '?' };
  }
</script>

<ol class="divide-y divide-hairline-faint">
  {#each runs as run, i (i)}
    {@const l = look(run)}
    <li class="grid grid-cols-[4.6rem_4.2rem_1fr] items-start gap-2 py-2">
      <span class="pt-0.5 font-mono text-[11px] tabular-nums text-text-dim">{clock(run.at)}</span>
      <span class="micro flex items-center gap-1 pt-0.5 font-bold {l.tone}" title={run.outcome}><l.icon class="h-3 w-3 shrink-0" />{l.chip}</span>
      <div class="min-w-0">
        <p class="break-all font-mono text-[12px] leading-snug text-white">{run.command}</p>
        <p class="mt-0.5 text-[11px] leading-snug text-text-dim">
          {run.outcome}{#if took(run)} · took {took(run)}{/if}{#if run.asWhom && run.asWhom !== user} · as {run.asWhom}{/if}{#if run.cwd} · in {run.cwd}{/if}
          <span class="text-text-faint"> · pid {run.pid}</span>
        </p>
      </div>
    </li>
  {/each}
</ol>
