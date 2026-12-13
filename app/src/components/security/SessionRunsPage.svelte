<!-- A sign-in's whole session on its own page: every command it ran, with how each ended
     (castled/src/runs.rs). Opened from a sign-in in Security > Global log; Back closes it. -->
<script>
  import { fly } from 'svelte/transition';
  import { ArrowLeft, Search } from '@lucide/svelte';
  import SessionRunList from './SessionRunList.svelte';
  import { backStep } from '../../lib/back.js';

  /** entry: the global log entry; session: what /security/global/session gave; onclose(). */
  let { entry, title, session, onclose } = $props();

  let only = $state('all'); // all, failed, root
  let find = $state('');

  $effect(() => backStep(() => (onclose(), true)));

  const when = (ms) => (ms ? new Date(ms).toLocaleString(undefined, { weekday: 'short', month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit', second: '2-digit' }) : '');
  function span(ms) {
    const s = Math.round(ms / 1000);
    if (s < 60) return `${s} s`;
    const m = Math.floor(s / 60);
    return m < 60 ? `${m} min` : `${Math.floor(m / 60)} h ${m % 60} min`;
  }
  const shown = $derived(
    session.runs.filter((r) => {
      if (only === 'failed' && r.started && (r.exitCode == null || r.exitCode === 0)) return false;
      if (only === 'root' && r.asWhom !== 'root') return false;
      return !find.trim() || r.command.toLowerCase().includes(find.trim().toLowerCase());
    }),
  );
  const FILTERS = [
    { id: 'all', label: 'Everything' },
    { id: 'failed', label: 'Failed or refused' },
    { id: 'root', label: 'As root' },
  ];
</script>

<svelte:window onkeydown={(e) => e.key === 'Escape' && onclose()} />

<div class="fixed inset-0 z-50 overflow-y-auto bg-void" role="dialog" aria-modal="true" aria-label={title} transition:fly={{ x: 40, duration: 180 }}>
  <div class="mx-auto max-w-4xl px-4 pb-16 pt-4">
    <button class="expo t-hover micro flex h-10 items-center gap-2 border border-hairline px-3 text-text-dim hover:text-white" onclick={onclose}>
      <ArrowLeft class="h-3.5 w-3.5" />BACK TO THE GLOBAL LOG
    </button>

    <h1 class="mt-4 text-[20px] font-black text-white">{title}</h1>
    <p class="mt-1 text-[13px] text-text-dim">{entry.detail}</p>

    <div class="glass mt-4 grid grid-cols-2 gap-x-6 gap-y-3 p-4 sm:grid-cols-4">
      <div><p class="micro text-text-faint">BEGAN</p><p class="mt-1 text-[13px] text-white">{when(session.began)}</p></div>
      <div>
        <p class="micro text-text-faint">ENDED</p>
        <p class="mt-1 text-[13px] text-white">{session.ended ? `${when(session.ended)} · ${span(session.ended - session.began)}` : 'Still open, or not recorded'}</p>
      </div>
      <div><p class="micro text-text-faint">COMMANDS</p><p class="mt-1 text-[13px] text-white">{session.total}{session.total > session.runs.length ? ` (first ${session.runs.length})` : ''}</p></div>
      <div>
        <p class="micro text-text-faint">WORKED · FAILED</p>
        <p class="mt-1 text-[13px]"><span class="text-live">{session.succeeded}</span> · <span class={session.failed ? 'text-red-400' : 'text-white'}>{session.failed}</span></p>
      </div>
    </div>
    <p class="micro mt-2 text-text-faint">
      {session.user.toUpperCase()}{session.from ? ` FROM ${session.from}` : ''} · AUDIT SESSION {session.ses}{session.exitsRecorded ? '' : ' · EXIT CODES NOT RECORDED FOR THIS SESSION'}
    </p>
    {#if session.note}<p class="mt-2 text-[12px] text-text-dim">{session.note}</p>{/if}

    <div class="mt-4 flex flex-wrap items-center gap-2">
      {#each FILTERS as f (f.id)}
        <button
          class="expo t-hover micro h-9 border px-3 {only === f.id ? 'border-chiral text-white' : 'border-hairline text-text-dim hover:text-white'}"
          onclick={() => (only = f.id)}>{f.label.toUpperCase()}</button
        >
      {/each}
      <label class="flex h-9 min-w-[12rem] flex-1 items-center gap-2 border border-hairline px-3">
        <Search class="h-3.5 w-3.5 text-text-faint" />
        <input bind:value={find} placeholder="Find a command" class="w-full bg-transparent text-[13px] text-white outline-none placeholder:text-text-faint" />
      </label>
    </div>

    <div class="glass mt-3 px-3 sm:px-4" in:fly={{ y: 8, duration: 160 }}>
      {#if shown.length}
        <SessionRunList runs={shown} user={session.user} />
      {:else}
        <p class="py-4 text-[13px] text-text-dim">Nothing matches.</p>
      {/if}
    </div>
    <p class="mt-3 max-w-3xl text-[12px] leading-relaxed text-text-dim">
      Every program run in this sign-in's session, from the box's audit records: what the kernel saw start, as whom and where, and the exit
      code it ended with (0 is success). Commands built into the shell (cd, echo) are not programs and are not listed. A program stopped by a
      signal leaves no exit code.
    </p>
  </div>
</div>
