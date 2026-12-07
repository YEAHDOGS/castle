<!-- JoinPrompt: "New member wishes to join: Approve / Deny", shown to an admin the moment the
     box hears of a join request at the public door (lib/door.svelte.js, castled/src/door.rs). -->
<script>
  import { fly } from 'svelte/transition';
  import { UserPlus } from '@lucide/svelte';
  import { door } from '../lib/door.svelte.js';
  import { reducedMotion, DUR, expoOut } from '../lib/motion.js';
</script>

{#if door.prompts.length}
  <div class="fixed inset-x-3 bottom-[calc(var(--strip)+5rem)] z-[61] flex flex-col gap-2 sm:inset-x-auto sm:right-4 sm:top-16 sm:bottom-auto sm:w-96" aria-live="assertive">
    {#each door.prompts as request (request.person)}
      <div
        transition:fly={reducedMotion() ? { duration: 0 } : { duration: DUR.UI, easing: expoOut, y: -12, opacity: 0 }}
        class="glass border border-chiral/50 p-4"
        role="alertdialog"
        aria-label="New member wishes to join"
        style="box-shadow: 0 8px 32px rgba(0,0,0,.55)"
      >
        <div class="flex items-start gap-3">
          <UserPlus size={18} class="mt-0.5 shrink-0 text-chiral" />
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-bold text-white">New member wishes to join</p>
            <p class="mt-0.5 truncate text-[13px] text-text-dim">{request.name || 'Someone'}{request.providers ? ` · signed in with ${request.providers.split(',').join(', ')}` : ''}</p>
          </div>
        </div>
        <div class="mt-3 grid grid-cols-[1fr_1fr_auto] gap-2">
          <button class="micro expo t-hover h-10 bg-chiral font-bold text-black disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, true)}>APPROVE</button>
          <button class="micro expo t-hover h-10 border border-hairline text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, false)}>DENY</button>
          <button class="micro expo t-hover h-10 px-3 text-text-faint hover:text-white" onclick={() => door.dismiss(request)} title="Decide later in Settings > People">LATER</button>
        </div>
      </div>
    {/each}
  </div>
{/if}
