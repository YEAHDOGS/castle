<!-- CastlePlay: in a game's card, the button that has the castle itself play it and shows it on
     this screen (CastlePlayer). It says what the castle still needs when it cannot, and what it
     is playing when it is busy: one game at a time. Empty on a castle that has no such thing. -->
<script>
  import { Castle, RotateCcw, Square } from '@lucide/svelte';
  import { cannotPlay } from '../../lib/arcade-player.js';

  /** system: its id; game: as the Arcade lists it; disc: which of its discs; onplay: called with
      { id, title, system } once the castle has it; offered: whether there is anything here. */
  let { source, system, game, disc = 0, onplay, offered = $bindable(false) } = $props();

  let castle = $state.raw(null); // what it answered: { reason, systems, playing }
  let starting = $state(false);
  let trouble = $state('');

  const discs = $derived(game.discs || []);
  const label = $derived(discs.length > 1 ? ` ${discs[disc]?.label.toUpperCase()}` : '');
  const known = $derived(!!castle && Object.hasOwn(castle.systems, system));
  const lacks = $derived(known ? castle.reason || castle.systems[system] : '');
  const playing = $derived(castle?.playing);
  const same = $derived(!!playing?.mine && playing.system === system && playing.game === game.id);

  $effect(() => {
    offered = known;
    return () => (offered = false);
  });

  async function look(from = source) {
    if (typeof from?.arcadeStream !== 'function') return (castle = null);
    try {
      const now = await from.arcadeStream();
      if (from === source) castle = now;
    } catch {
      if (from === source) castle = null; // an older castle, or not for this person
    }
  }
  $effect(() => {
    look(source);
  });

  async function play() {
    trouble = cannotPlay();
    if (trouble || starting) return;
    if (same) return onplay({ id: playing.id, title: playing.title, system });
    starting = true;
    try {
      const { id, title } = await source.arcadeStreamStart(system, game.id, disc);
      onplay({ id, title, system });
    } catch (err) {
      trouble = err?.message || 'Your castle could not start the game.';
      look();
    } finally {
      starting = false;
    }
  }

  async function stop() {
    trouble = '';
    try {
      await source.arcadeStreamStop(playing.stopId);
    } catch (err) {
      trouble = err?.message || 'It could not be stopped.';
    }
    look();
  }
</script>

{#if known}
  <div class="mt-3">
    {#if lacks}
      <p class="text-[12px] text-text-dim"><span class="text-white">Play on the castle:</span> {lacks}</p>
    {:else if playing && !same}
      <div class="flex items-center gap-3 border border-hairline px-3 py-2.5">
        <p class="min-w-0 flex-1 text-[13px] text-text-dim">Your castle is playing <span class="text-white">{playing.title}</span>{playing.minutes ? ` (${playing.minutes} min)` : ''}. One game at a time.</p>
        <button class="expo t-hover micro flex h-8 shrink-0 items-center gap-1.5 border border-hairline px-2.5 font-bold text-white hover:border-chiral/60" onclick={stop} title="Ends that game. What it saved is kept.">
          <Square class="h-3 w-3" /> STOP IT
        </button>
      </div>
    {:else}
      <button
        data-autofocus
        data-play-castle
        disabled={starting}
        onclick={play}
        class="expo t-hover flex h-11 w-full items-center justify-center gap-2 border border-chiral/60 font-bold text-white transition-colors hover:bg-chiral-dim/40 hover:text-chiral disabled:opacity-50"
      >
        {#if same}<RotateCcw class="h-4 w-4" strokeWidth={2} />{:else}<Castle class="h-4 w-4" strokeWidth={2} />{/if}
        <span class="micro font-bold">{starting ? 'YOUR CASTLE IS GETTING READY' : same ? 'BACK TO THE GAME' : `PLAY${label} ON THE CASTLE`}</span>
      </button>
      <p class="mt-2 text-[12px] text-text-dim">Your castle runs the game and shows it here, with the same saves. Works on a phone too.</p>
    {/if}
    {#if trouble}<p class="mt-2 text-[12px] text-chiral" role="alert">{trouble}</p>{/if}
  </div>
{/if}
