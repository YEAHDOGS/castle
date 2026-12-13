<!--
  Every place a hash-chained log breaks, newest first, with the likeliest cause of each
  (castled/src/breaks.rs): a power cut the box's journal accounts for, something that looks
  like an edit, or damage nothing explains. A break does not stop the check; the chain goes on
  after it, so this is a timeline, not a single "broken" line.
-->
<script>
  import { Zap, ShieldAlert, CircleHelp, HardDriveDownload } from '@lucide/svelte';

  /** verdict: a log's chain check ({ intact, breaks, explained, summary, ... }). */
  let { verdict } = $props();

  const breaks = $derived([...(verdict?.breaks || [])].reverse());
  const KINDS = {
    unwritten: 'Zero bytes where the line was',
    'cut-off': 'Line cut short',
    unreadable: 'Not a whole entry',
    changed: 'Entry changed after it was written',
    relinked: 'Entries removed, added or moved',
    renumbered: 'Numbering jumps',
  };
  const LOOK = {
    power: { icon: Zap, tone: 'text-chiral', border: 'border-chiral/40', label: 'POWER CUT' },
    lost: { icon: HardDriveDownload, tone: 'text-chiral', border: 'border-chiral/40', label: 'NEVER WRITTEN' },
    tamper: { icon: ShieldAlert, tone: 'text-red-400', border: 'border-red-400/50', label: 'LOOKS CHANGED' },
    unknown: { icon: CircleHelp, tone: 'text-bridge', border: 'border-hairline', label: 'NOT EXPLAINED' },
  };
  const when = (ms) =>
    ms ? new Date(ms).toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit', second: '2-digit' }) : '';
</script>

{#if breaks.length}
  <div class="mt-3">
    <p class="micro {verdict.explained ? 'text-chiral' : 'text-red-400'}">{(verdict.summary || '').toUpperCase()}</p>
    <ol class="mt-2 max-h-96 space-y-2 overflow-y-auto border-l border-hairline pl-4 pr-1">
      {#each breaks as b (b.file + ':' + b.line)}
        {@const look = LOOK[b.likely] || LOOK.unknown}
        <li class="relative border {look.border} bg-white/[0.02] p-3">
          <span class="absolute -left-[22px] top-4 h-2.5 w-2.5 rounded-full bg-current {look.tone}"></span>
          <p class="micro flex flex-wrap items-center gap-x-3 gap-y-1">
            <span class="flex items-center gap-1.5 font-bold {look.tone}"><look.icon class="h-3.5 w-3.5" />{look.label}</span>
            <span class="text-white">{when(b.before || b.after)}</span>
            <span class="text-text-faint">ENTRY {b.seq} · {b.file}, LINE {b.line}</span>
          </p>
          <p class="mt-1.5 text-[13px] font-semibold text-white">{b.likely === 'lost' ? `${b.missing || 'Some'} entries never written` : KINDS[b.kind] || b.kind}</p>
          <p class="mt-0.5 text-[12px] leading-relaxed text-text-dim">{b.cause}</p>
          {#if b.down}
            <p class="micro mt-1.5 text-text-faint">BOX DOWN {when(b.down)} → BACK {when(b.up)}</p>
          {/if}
        </li>
      {/each}
    </ol>
  </div>
{/if}
