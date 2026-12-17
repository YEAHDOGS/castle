<!-- PlayHere: in a game's card, the button that plays it on the computer in front of you instead
     of on the castle (lib/arcade-here.svelte.js). It says what will be fetched, shows how far
     that is, and what did not work. Only in the desktop app on Windows: elsewhere it is empty. -->
<script>
  import { Laptop, X } from '@lucide/svelte';
  import { arcadeHere, jobLine } from '../../lib/arcade-here.svelte.js';
  import { fmtSize } from '../../lib/format.js';

  /** Games this large are worth a word before they come through the public door. */
  const BIG = 2 * 1024 ** 3;

  /** system: its id; game: as the Arcade lists it; disc: which of its discs; name: the title shown. */
  let { source, system, game, disc = 0, name } = $props();

  const discs = $derived(game.discs || []);
  const size = $derived(discs[disc]?.size ?? game.size);
  const label = $derived(discs.length > 1 ? ` ${discs[disc]?.label.toUpperCase()}` : '');
  const plays = $derived(arcadeHere.systems[system]);
  const id = $derived(`game:${system}:${game.id}:${disc}`);
  const job = $derived(arcadeHere.job);
  const mine = $derived(job?.id === id);
  const kept = $derived(arcadeHere.keptGame(system, game.id, disc, game.title));
  const hasEmulator = $derived(arcadeHere.emulators.some((e) => e.emulator === plays?.emulator));
  const pct = $derived(job?.step === 'fetching' && job.bytes ? Math.min(99, Math.floor((job.have / job.bytes) * 100)) : null);
  const trouble = $derived(arcadeHere.trouble?.id === id ? arcadeHere.trouble.words : '');
  const note = $derived(
    kept?.whole
      ? 'On this computer. Your newest saves are fetched first and sent back after.'
      : kept
        ? `${fmtSize(kept.have)} of ${fmtSize(kept.bytes)} is on this computer. It carries on from there.`
        : `Fetches the game (${fmtSize(size)})${hasEmulator ? '' : ' and its emulator'} once and keeps it on this computer. Your saves go back to your castle when you are done.`
  );
</script>

{#if arcadeHere.offers(system)}
  <div class="mt-3">
    {#if mine}
      <div class="border border-hairline px-3 py-2.5" role="status">
        <div class="flex items-center gap-2.5">
          <Laptop class="h-4 w-4 shrink-0 text-chiral" strokeWidth={1.75} />
          <p class="min-w-0 flex-1 truncate text-[13px] font-semibold text-white">{job.step === 'fetching' ? `Fetching ${job.name}` : 'Getting ready'}</p>
          {#if pct !== null}<span class="font-mono text-[11.5px] tabular-nums text-chiral">{pct}%</span>{/if}
          <button class="t-hover -mr-1 grid h-7 w-7 shrink-0 place-items-center text-text-dim hover:text-white" onclick={() => arcadeHere.stop()} aria-label="Stop" title="Stop (what was fetched is kept)">
            <X class="h-3.5 w-3.5" />
          </button>
        </div>
        <div class="mt-2 h-1 overflow-hidden bg-white/[0.08]" role="progressbar" aria-valuemin="0" aria-valuemax="100" aria-valuenow={pct ?? undefined} aria-label={`${name} progress`}>
          <div class="h-full bg-chiral transition-[width] duration-700 ease-out" style:width={`${pct ?? 0}%`}></div>
        </div>
        <p class="mt-1.5 truncate font-mono text-[11px] tabular-nums text-text-dim">{jobLine(job)}</p>
      </div>
    {:else}
      <button
        data-play-here
        data-autofocus
        disabled={!!job || !!arcadeHere.playing}
        onclick={() => arcadeHere.play(system, game.id, disc, name)}
        class="expo t-hover flex h-11 w-full items-center justify-center gap-2 border border-chiral/60 font-bold text-white transition-colors hover:bg-chiral-dim/40 hover:text-chiral disabled:opacity-50"
      >
        <Laptop class="h-4 w-4" strokeWidth={2} />
        <span class="micro font-bold">PLAY{label} ON THIS COMPUTER</span>
      </button>
      {#if trouble}<p class="mt-2 text-[12px] text-chiral" role="alert">{trouble}</p>{/if}
      <p class="mt-2 text-[12px] text-text-dim">
        {#if arcadeHere.playing}
          {arcadeHere.playing.title || 'A game'} is open on this computer. Close it to play another.
        {:else if job}
          {job.title} is on its way to this computer. One game at a time.
        {:else}
          {note}
        {/if}
      </p>
      {#if plays.statesOnly}
        <p class="mt-1 text-[12px] text-text-dim">For this console only save states travel, not what the game saves by itself: make a save state before you close it.</p>
      {/if}
      {#if source?.door && !kept?.whole && size > BIG}
        <p class="mt-1 text-[12px] text-text-dim">You are connected through castle.dogs.red, which carries about 10 GB a day for your castle. A game this large is best fetched over Tailscale or at home.</p>
      {/if}
    {/if}
  </div>
{/if}
