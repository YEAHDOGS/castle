<!-- BoxUpdatePanel: Settings > Box. Which build the box runs, whether a newer one is promoted
     and signed, what its update window last did, and "Update now" on a box that can be asked
     (os/tools/castle/box/castle-update-now.path). Pressing it only asks: the box itself picks
     the newest promoted build, checks its signature, installs it and puts the old one back if
     the new one does not answer (castle-update --castle). The box restarts on the way. -->
<script>
  import { onDestroy, untrack } from 'svelte';
  import { Download } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { updateWords, settled } from '../../lib/box-update.js';

  let { source } = $props();

  const ASK_AGAIN_MS = 5000;
  const GIVE_UP_MS = 10 * 60_000; // a download on a slow line, then the wait for the new build to answer
  const ANSWER_WITHIN_MS = 15_000; // a box that is restarting is not waited for

  let status = $state(null);
  let asking = $state(false);
  let timer = null;
  let gone = false; // the panel was left: nothing more is asked or shown

  const words = $derived(updateWords(status));

  async function updateNow() {
    const from = source;
    const before = status;
    asking = true;
    try {
      await from.updateNow();
    } catch (err) {
      store.toast(err?.message || 'The box could not be asked');
      asking = false;
      return;
    }
    const started = Date.now();
    const look = async () => {
      // No answer while it restarts is expected: asked again in a moment.
      const now = await from.updates(ANSWER_WITHIN_MS).catch(() => null);
      if (gone || from !== source) return;
      if (now) status = now;
      if (settled(before, now) || Date.now() - started > GIVE_UP_MS) {
        asking = false;
        return;
      }
      timer = setTimeout(look, ASK_AGAIN_MS);
    };
    timer = setTimeout(look, ASK_AGAIN_MS);
  }

  $effect(() => {
    const from = source;
    untrack(async () => {
      const said = from?.updates ? await from.updates(ANSWER_WITHIN_MS).catch(() => null) : null;
      if (!gone && from === source) status = said;
    });
  });
  onDestroy(() => {
    gone = true;
    clearTimeout(timer);
  });
</script>

{#if status}
  <section class="glass mb-4 p-5" aria-label="Updates of this box">
    <div class="flex flex-wrap items-start gap-4">
      <div class="min-w-0 flex-1">
        <h2 class="text-[15px] font-bold text-white">Updates</h2>
        <p class="mt-1 text-[13px] text-text-dim">Running <span class="text-white">{words.current}</span>. {words.ready}.</p>
        <p class="mt-1 text-[12px] text-text-dim">{words.how}</p>
        <p class="mt-1 min-h-4 break-words text-[12px] {words.lastTone}" aria-live="polite">{asking ? 'Asked. The box fetches, checks and installs it, and restarts Castle on the way.' : words.last}</p>
      </div>
      {#if words.canAsk}
        <button
          class="micro expo t-hover flex h-10 shrink-0 items-center gap-2 border border-chiral/60 px-3 font-bold text-chiral hover:bg-chiral hover:text-black disabled:opacity-50"
          disabled={asking}
          onclick={updateNow}
        >
          <Download class="h-4 w-4" strokeWidth={2} /> {asking ? 'UPDATING' : 'UPDATE NOW'}
        </button>
      {/if}
    </div>
  </section>
{/if}
