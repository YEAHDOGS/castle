<!-- HereKept: what this computer keeps of the castle's Arcade (lib/arcade-here.svelte.js): the
     games, each to play or take off, the emulators, and any save that has not gone back to the
     castle yet. It is read from this computer, so it shows with the castle out of reach. -->
<script>
  import { Laptop, Play, Trash2, X, RefreshCw } from '@lucide/svelte';
  import { arcadeHere, jobLine } from '../../lib/arcade-here.svelte.js';
  import { EMULATORS, saveName } from '../../lib/arcade-here.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { fmtSize } from '../../lib/format.js';
  import Notice from '../Notice.svelte';

  /** shortOf: the short name of a system, by its id. */
  let { shortOf = (id) => id } = $props();

  const nameOf = (game) => `${game.title}${game.label ? ` (${game.label})` : ''}`;
  const total = $derived(arcadeHere.kept.reduce((n, k) => n + k.have, 0));

  async function removeGame(game) {
    if (await ask(`Take ${nameOf(game)} off this computer? It stays on your castle, and so do its saves.`, { yes: 'Take it off' })) arcadeHere.remove(game.slot);
  }

  async function removeEmulator(one) {
    if (await ask(`Take ${one.title} off this computer, with its settings here? Its games need it: it is fetched again the next time you play one.`, { yes: 'Take it off' })) arcadeHere.remove(one.slot);
  }
</script>

<div class="mb-4 flex flex-wrap items-baseline gap-x-3 gap-y-1">
  <h2 class="text-[15px] font-semibold text-white">On this computer</h2>
  <p class="micro text-text-faint">{fmtSize(total)} KEPT{arcadeHere.free != null ? ` · ${fmtSize(arcadeHere.free)} FREE` : ''}</p>
</div>

{#if arcadeHere.unsent.length}
  <div class="mb-3 flex flex-wrap items-center gap-3 border border-chiral/50 px-4 py-3">
    <p class="min-w-0 flex-1 text-[13px] text-white">
      {arcadeHere.unsent.length === 1 ? `A save of ${saveName(arcadeHere.unsent[0].place)} is` : `${arcadeHere.unsent.length} saves are`} only on this computer until your castle can be reached.
    </p>
    <button
      disabled={arcadeHere.sending || !!arcadeHere.job || !!arcadeHere.playing}
      onclick={() => arcadeHere.send({ asked: true })}
      class="expo t-hover micro flex h-9 items-center gap-2 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50"
    >
      <RefreshCw class="h-3.5 w-3.5 {arcadeHere.sending ? 'animate-spin' : ''}" /> {arcadeHere.sending ? 'SENDING' : 'SEND NOW'}
    </button>
  </div>
{/if}

{#if arcadeHere.job}
  {@const job = arcadeHere.job}
  <div class="glass mb-3 flex items-center gap-3 p-4" role="status">
    <div class="min-w-0 flex-1">
      <p class="truncate text-[13px] font-semibold text-white">{job.title}</p>
      <p class="mt-1 truncate font-mono text-[11px] tabular-nums text-text-dim">{job.step === 'fetching' ? `${job.name} · ` : ''}{jobLine(job)}</p>
    </div>
    <button class="t-hover grid h-8 w-8 shrink-0 place-items-center text-text-dim hover:text-white" onclick={() => arcadeHere.stop()} aria-label="Stop" title="Stop (what was fetched is kept)"><X class="h-4 w-4" /></button>
  </div>
{:else if arcadeHere.trouble}
  <p class="mb-3 text-[13px] text-chiral" role="alert">{arcadeHere.trouble.words}</p>
{/if}

{#if !arcadeHere.kept.length}
  <Notice icon={Laptop} title="NOTHING KEPT HERE YET">Open a game and press <span class="text-white">Play on this computer</span>. It is fetched once, and plays here after that even without your castle.</Notice>
{:else}
  <div class="glass p-4">
    <p class="micro text-text-faint">GAMES</p>
    <ul class="mt-1">
      {#each arcadeHere.games as game (game.slot)}
        <li class="flex items-center gap-3 border-t border-hairline-faint py-2.5">
          <div class="min-w-0 flex-1">
            <p class="truncate text-[13px] text-white" title={nameOf(game)}>{nameOf(game)}</p>
            <p class="micro mt-0.5 text-text-faint">{shortOf(game.system)} · {game.whole ? fmtSize(game.bytes) : `${fmtSize(game.have)} OF ${fmtSize(game.bytes)}`}</p>
          </div>
          {#if arcadeHere.playing?.key === game.key}
            <span class="micro text-live">PLAYING</span>
          {:else}
            <button
              disabled={!!arcadeHere.job || !!arcadeHere.playing}
              onclick={() => arcadeHere.playKept(game)}
              class="expo t-hover micro flex h-8 items-center gap-1.5 border border-hairline px-2.5 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-50"
            >
              <Play class="h-3.5 w-3.5" /> {game.whole ? 'PLAY' : 'CARRY ON'}
            </button>
            <button
              disabled={arcadeHere.job?.id === game.id}
              onclick={() => removeGame(game)}
              class="t-hover grid h-8 w-8 place-items-center text-text-dim hover:text-white disabled:opacity-50"
              aria-label={`Take ${nameOf(game)} off this computer`}
              title="Take it off this computer"
            >
              <Trash2 class="h-4 w-4" strokeWidth={1.75} />
            </button>
          {/if}
        </li>
      {:else}
        <li class="border-t border-hairline-faint py-3 text-[13px] text-text-dim">No games yet.</li>
      {/each}
    </ul>
    {#if arcadeHere.emulators.length}
      <p class="micro mt-4 text-text-faint">EMULATORS</p>
      <ul class="mt-1">
        {#each arcadeHere.emulators as one (one.slot)}
          <li class="flex items-center gap-3 border-t border-hairline-faint py-2.5">
            <div class="min-w-0 flex-1">
              <p class="truncate text-[13px] text-white">{EMULATORS[one.emulator] || one.title}</p>
              <p class="micro mt-0.5 text-text-faint">{fmtSize(one.bytes)}</p>
            </div>
            <button
              disabled={!!arcadeHere.job || !!arcadeHere.playing}
              onclick={() => removeEmulator(one)}
              class="t-hover grid h-8 w-8 place-items-center text-text-dim hover:text-white disabled:opacity-50"
              aria-label={`Take ${one.title} off this computer`}
              title="Take it off this computer"
            >
              <Trash2 class="h-4 w-4" strokeWidth={1.75} />
            </button>
          </li>
        {/each}
      </ul>
    {/if}
  </div>
{/if}
<p class="mt-4 max-w-3xl text-[12px] leading-relaxed text-text-dim">
  Your castle keeps every game and every version of every save. What is here is a copy to play from, and taking it off frees the room without losing anything.
</p>
