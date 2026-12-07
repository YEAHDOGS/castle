<!-- InvitesPanel: Settings > People for an admin on a box with a public door. Invite links
     (expiry, a cap on uses, revoke) and everyone who asked to join (approve, deny, remove).
     lib/door.svelte.js talks to the box; the box to c.dogs.red (castled/src/door.rs). -->
<script>
  import { Check, Copy, LoaderCircle } from '@lucide/svelte';
  import { door, INVITE_EXPIRY, INVITE_USES } from '../../lib/door.svelte.js';
  import { store } from '../../lib/store.svelte.js';

  const COPIED_MS = 1600;
  const STATUS_WORDS = { pending: 'WAITING', approved: 'MEMBER', denied: 'REFUSED' };

  let expiry = $state(INVITE_EXPIRY[3].seconds);
  let uses = $state(INVITE_USES[0]);
  let made = $state('');
  let copied = $state(false);

  const when = (s) => new Date(s * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const alive = (i) => !i.revoked && (i.expires == null || i.expires * 1000 > Date.now()) && (i.maxUses == null || i.uses < i.maxUses);

  async function create(event) {
    event.preventDefault();
    try {
      made = await door.invite(expiry, uses);
      copied = false;
    } catch (err) {
      store.toast(err?.message || 'The invite could not be made');
    }
  }

  async function copy() {
    try {
      await navigator.clipboard.writeText(made);
      copied = true;
      setTimeout(() => (copied = false), COPIED_MS);
    } catch {
      store.toast('Select the link and copy it');
    }
  }
</script>

<section class="glass mb-4 p-5" aria-label="Invites and join requests">
  <h2 class="text-[15px] font-bold text-white">Invite people</h2>
  {#if !door.status && !door.error}
    <p class="mt-2 flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle size={14} class="animate-spin" /> Asking c.dogs.red…</p>
  {:else if door.error}
    <p class="mt-2 text-[13px] text-red-400">{door.error}</p>
  {:else if !door.on}
    <p class="mt-1 text-[13px] leading-relaxed text-text-dim">This box has no public door, so nobody can join from a browser. See castled/README.md, The public door.</p>
  {:else}
    <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
      Send a link. They open it on any phone or computer, sign in with Google, Apple or Facebook (no password), and wait for you to approve
      them here. Approved members reach Shared from <span class="text-white">{door.status.address}</span>, nothing else.
    </p>

    <form class="mt-4 grid gap-2 sm:grid-cols-[1fr_1fr_auto]" onsubmit={create}>
      <label class="grid gap-1">
        <span class="micro text-text-faint">LINK WORKS FOR</span>
        <select bind:value={expiry} class="h-10 border border-hairline bg-panel-solid px-2 text-[13px] text-white">
          {#each INVITE_EXPIRY as choice (choice.label)}<option value={choice.seconds}>{choice.label}</option>{/each}
        </select>
      </label>
      <label class="grid gap-1">
        <span class="micro text-text-faint">PEOPLE WHO MAY USE IT</span>
        <select bind:value={uses} class="h-10 border border-hairline bg-panel-solid px-2 text-[13px] text-white">
          {#each INVITE_USES as cap (cap)}<option value={cap}>{cap == null ? 'No limit' : cap === 1 ? '1 person' : `${cap} people`}</option>{/each}
        </select>
      </label>
      <button type="submit" disabled={door.busy === 'invite'} class="micro expo t-hover h-10 self-end bg-chiral px-4 font-bold text-black disabled:opacity-40">{door.busy === 'invite' ? 'MAKING' : 'MAKE LINK'}</button>
    </form>
    {#if made}
      <div class="mt-3 flex items-center gap-2 border border-chiral/50 p-2">
        <input readonly value={made} class="min-w-0 flex-1 bg-transparent px-1 text-[13px] text-white focus:outline-none" onfocus={(e) => e.currentTarget.select()} />
        <button class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:text-white" onclick={copy}>
          {#if copied}<Check size={13} /> COPIED{:else}<Copy size={13} /> COPY{/if}
        </button>
      </div>
      <p class="mt-1 text-[12px] text-text-dim">Copy it now: Castle keeps only a fingerprint of it, so it cannot be shown again.</p>
    {/if}

    {#if door.status.requests?.length}
      <h3 class="micro mt-5 text-text-faint">WHO ASKED TO JOIN</h3>
      <ul class="mt-2 border border-hairline">
        {#each door.status.requests as request (request.person)}
          <li class="flex flex-wrap items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">{request.name || 'Someone'}{#if request.local}<span class="micro ml-2 text-text-faint">PEOPLE/{request.local.toUpperCase()}</span>{/if}</p>
              <p class="micro text-text-faint">{STATUS_WORDS[request.status] || request.status} · ASKED {when(request.asked).toUpperCase()}{request.providers ? ` · ${request.providers.toUpperCase()}` : ''}</p>
            </div>
            {#if request.status !== 'approved'}
              <button class="micro expo t-hover h-8 bg-chiral px-3 font-bold text-black disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, true)}>APPROVE</button>
            {/if}
            {#if request.status !== 'denied'}
              <button class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, false)}>{request.status === 'approved' ? 'REMOVE ACCESS' : 'DENY'}</button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}

    {#if door.status.invites?.length}
      <h3 class="micro mt-5 text-text-faint">INVITE LINKS</h3>
      <ul class="mt-2 border border-hairline">
        {#each door.status.invites as invite (invite.id)}
          <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
            <div class="min-w-0 flex-1">
              <p class="text-[13px] text-white">Made {when(invite.created)}</p>
              <p class="micro text-text-faint">
                USED {invite.uses}{invite.maxUses == null ? '' : ` OF ${invite.maxUses}`} ·
                {invite.revoked ? 'TAKEN BACK' : invite.expires == null ? 'NEVER EXPIRES' : invite.expires * 1000 < Date.now() ? 'EXPIRED' : `UNTIL ${when(invite.expires).toUpperCase()}`}
              </p>
            </div>
            {#if alive(invite)}
              <button class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === invite.id} onclick={() => door.revoke(invite.id)}>REVOKE</button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  {/if}
</section>
