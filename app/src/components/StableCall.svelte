<!-- StableCall: an automation waits for a person (a site's security check). Shown over any
     section; ANSWER IT opens the Stable on that bot's screen in Take Control, so the check is
     answered from the phone in a tap (lib/stable-waiting.svelte.js). -->
<script>
  import { fly } from 'svelte/transition';
  import { ShieldQuestionMark } from '@lucide/svelte';
  import { stableWaiting } from '../lib/stable-waiting.svelte.js';
  import { shell } from '../lib/shell.svelte.js';
  import { reducedMotion, DUR, expoOut } from '../lib/motion.js';

  // A tap on the phone's "needs you" notification answers by itself: the Stable, that run's screen.
  stableWaiting.onAnswer(() => shell.setSection('clones'));

  const motion = () => (reducedMotion() ? { duration: 0 } : { duration: DUR.UI, easing: expoOut, y: -12, opacity: 0 });
</script>

{#if stableWaiting.waiting.length}
  <div class="fixed inset-x-3 top-3 z-[62] flex flex-col gap-2 sm:inset-x-auto sm:right-4 sm:top-16 sm:w-96" aria-live="assertive">
    {#each stableWaiting.waiting as w (w.run)}
      <div transition:fly={motion()} class="glass border border-chiral/60 p-4" role="alertdialog" aria-label="{w.name} needs you" style="box-shadow: 0 8px 32px rgba(0,0,0,.55)">
        <div class="flex items-start gap-3">
          <ShieldQuestionMark size={18} class="mt-0.5 shrink-0 text-chiral" />
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-bold text-white">{w.name} needs you</p>
            <p class="mt-0.5 text-[13px] leading-relaxed text-text-dim">{w.message}</p>
          </div>
        </div>
        <div class="mt-3 grid grid-cols-[1fr_auto] gap-2">
          <button class="micro expo t-hover h-10 bg-chiral font-bold text-black" onclick={() => {
            stableWaiting.answer(w);
            shell.setSection('clones');
          }}>ANSWER IT</button>
          <button class="micro expo t-hover h-10 px-3 text-text-faint hover:text-white" onclick={() => stableWaiting.later(w)}>LATER</button>
        </div>
      </div>
    {/each}
  </div>
{/if}
