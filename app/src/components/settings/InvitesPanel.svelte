<!-- InvitesPanel: Settings > People for an admin on a box with a public door. Invite links
     (who it is for, expiry, a cap on uses, what they may open, revoke), shown with Copy, Share
     and a QR code; everyone who asked to join (approve, deny, permissions, remove access);
     and linking this castle to the Owner's own Castle account. lib/door.svelte.js talks to
     the box; the box to castle.dogs.red (castled/src/door.rs). Every approval happens here. -->
<script>
  import { LoaderCircle, Crown, Link2, SlidersHorizontal, ArrowRight } from '@lucide/svelte';
  import { door, INVITE_EXPIRY, INVITE_USES, INVITE_LABEL_MAX } from '../../lib/door.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { shell } from '../../lib/shell.svelte.js';
  import { PRESETS, DEFAULT_PRESET, presetGrants, grantsLine } from '../../lib/grants.js';
  import { providerWords } from '../../lib/cloud.js';
  import { SECTIONS } from '../../lib/sections.js';
  import LinkOut from './LinkOut.svelte';
  import GrantsEditor from './GrantsEditor.svelte';

  const STATUS_WORDS = { pending: 'WAITING', approved: 'MEMBER', denied: 'REFUSED' };
  const JOIN_CAPTION = 'Scan this to join my castle';
  const LINK_CAPTION = 'Open where you are signed in to Castle';

  let label = $state('');
  let email = $state('');
  let expiry = $state(INVITE_EXPIRY[2].seconds);
  let uses = $state(INVITE_USES[0]);
  let preset = $state(DEFAULT_PRESET);
  let custom = $state(null); // grants chosen by hand, when the preset is "Choose…"
  let made = $state(null); // { id, url, label, attemptedEmail, emailed, emailExists, emailError, draft }
  let resendEmail = $state('');
  let resendError = $state('');
  let resending = $state(false);
  let ownerLink = $state(null); // { url, until }
  let editing = $state(''); // the request whose permissions are open
  const presetAbout = $derived(PRESETS.find((p) => p.id === preset)?.about || 'Pick below what they may open.');

  const when = (s) => new Date(s * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
  const alive = (i) => !i.revoked && (i.expires == null || i.expires * 1000 > Date.now()) && (i.maxUses == null || i.uses < i.maxUses);
  const providersOf = (request) => providerWords(request.providers).join(', ');
  const requests = $derived(door.status?.requests || []);
  const owners = $derived(requests.filter((r) => r.role === 'owner'));
  const members = $derived(requests.filter((r) => r.role !== 'owner'));

  async function create(event) {
    event.preventDefault();
    resendError = '';
    const grants = preset === 'custom' ? custom || presetGrants(DEFAULT_PRESET) : presetGrants(preset);
    const wantedEmail = email.trim();
    const draft = { expiresIn: expiry, maxUses: uses, label, grants, onePerson: true };
    try {
      const answer = await door.invite({ ...draft, email: wantedEmail });
      const emailSent = answer?.emailed === true;
      const emailExists = answer?.emailExists === true || /already have a Castle account/i.test(answer?.emailError || '');
      const emailError = !emailSent && wantedEmail ? answer?.emailError || 'The invitation email could not be sent.' : '';
      made = {
        id: answer?.invite?.id || '',
        url: answer.url,
        label: label.trim(),
        attemptedEmail: wantedEmail,
        emailed: emailSent ? wantedEmail : '',
        emailExists,
        emailError,
        draft,
      };
      resendEmail = wantedEmail;
      if (emailSent) store.toast(`Invitation emailed to ${wantedEmail}`);
      else if (wantedEmail && !emailExists) store.toast('Invite created, but the email failed to send');
      if (!wantedEmail || emailSent || emailExists) {
        label = '';
        email = '';
      }
    } catch (err) {
      store.toast(err?.message || 'The invite could not be made');
    }
  }

  async function resendInviteEmail(event) {
    event?.preventDefault();
    if (!made?.draft || resending) return;
    const target = resendEmail.trim();
    if (!target) {
      resendError = 'Enter an email address to send the invitation.';
      return;
    }
    resendError = '';
    resending = true;
    const previousId = made.id;
    try {
      const answer = await door.invite({ ...made.draft, email: target });
      const emailSent = answer?.emailed === true;
      const emailExists = answer?.emailExists === true || /already have a Castle account/i.test(answer?.emailError || '');
      const emailError = !emailSent ? answer?.emailError || 'The invitation email could not be sent.' : '';
      made = {
        ...made,
        id: answer?.invite?.id || '',
        url: answer.url,
        attemptedEmail: target,
        emailed: emailSent ? target : '',
        emailExists,
        emailError,
      };
      if (previousId && previousId !== made.id) {
        await door.revoke(previousId);
      }
      if (emailSent) {
        store.toast(`Invitation emailed to ${target}`);
        label = '';
        email = '';
      }
    } catch (err) {
      resendError = err?.message || 'The invitation email could not be resent.';
    } finally {
      resending = false;
    }
  }

  async function linkAccount() {
    try {
      const answer = await door.link();
      ownerLink = { url: answer.url, until: Date.now() + (Number(answer.expires_in) || 600) * 1000 };
    } catch (err) {
      store.toast(err?.message || 'The link could not be made');
    }
  }

  const minutesLeft = (until) => Math.max(1, Math.round((until - Date.now()) / 60000));
</script>

<section class="glass mb-4 p-5" aria-label="Invites and join requests">
  <div class="flex flex-wrap items-center justify-between gap-2">
    <h2 class="text-[15px] font-bold text-white">Invite people</h2>
    <button type="button" class="micro expo t-hover flex h-8 items-center gap-1.5 border border-chiral/60 px-3 text-chiral hover:bg-chiral hover:text-black" onclick={() => shell.setSection('invites')}>
      OPEN INVITES PAGE <ArrowRight size={12} />
    </button>
  </div>
  {#if !door.status && !door.error}
    <p class="mt-2 flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle size={14} class="animate-spin" /> Asking castle.dogs.red…</p>
  {:else if door.error}
    <p class="mt-2 text-[13px] text-red-400">{door.error}</p>
  {:else if !door.on}
    <p class="mt-1 text-[13px] leading-relaxed text-text-dim">This box has no public door, so nobody can join from a browser. See castled/README.md, The public door.</p>
  {:else}
    <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
      Castle accounts are by invitation. Enter their email so Castle sends them an account invitation that brings them straight here, or leave email blank for someone who already has a Castle account and send them the link or QR code.
      They wait for you to approve them here, and reach this castle at <span class="text-white">castle.dogs.red/{door.status.name || 'your castle'}</span> with only what you give them. For custom expiry dates, notes to invitees, one-person locks and editing invites, open the Invites page.
    </p>

    <form class="mt-4 grid gap-2" onsubmit={create}>
      <label class="grid gap-1">
        <span class="micro text-text-faint">THEIR EMAIL (REQUIRED FOR NEW CASTLE ACCOUNTS)</span>
        <input type="email" bind:value={email} autocomplete="off" placeholder="name@example.com" class="h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
      </label>
      <label class="grid gap-1">
        <span class="micro text-text-faint">WHO IT IS FOR (ONLY YOU SEE THIS)</span>
        <input bind:value={label} maxlength={INVITE_LABEL_MAX} placeholder="Mum, the neighbours, …" class="h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
      </label>
      <div class="grid gap-2 sm:grid-cols-3">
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
        <label class="grid gap-1">
          <span class="micro text-text-faint">WHAT THEY MAY OPEN</span>
          <select bind:value={preset} class="h-10 border border-hairline bg-panel-solid px-2 text-[13px] text-white">
            {#each PRESETS as p (p.id)}<option value={p.id}>{p.label}</option>{/each}
            <option value="custom">Choose…</option>
          </select>
        </label>
      </div>
      <p class="text-[12px] text-text-dim">{presetAbout} You can change it for each person later.</p>
      {#if preset === 'custom'}
        <GrantsEditor grants={custom || presetGrants(DEFAULT_PRESET)} onchange={(g) => (custom = g)} />
      {/if}
      <button type="submit" disabled={door.busy === 'invite'} class="micro expo t-hover h-10 justify-self-start bg-chiral px-5 font-bold text-black disabled:opacity-40">{door.busy === 'invite' ? 'MAKING' : 'MAKE LINK'}</button>
    </form>
    {#if made}
      {#if made.emailed}
        <div class="mt-4 border border-live/40 bg-white/[0.02] p-3 text-[13px] leading-relaxed text-text-dim">
          <p><span class="micro mr-2 border border-live/60 px-1.5 py-0.5 text-live">EMAIL SENT</span>Invitation emailed to <span class="text-white">{made.emailed}</span>. They should open the link in that email to create their account and join.</p>
          <form class="mt-2 flex flex-wrap items-center gap-2" onsubmit={resendInviteEmail}>
            <input type="email" bind:value={resendEmail} autocomplete="off" aria-label="Email address to resend invitation" class="h-8 min-w-[180px] flex-1 border border-hairline bg-white/[0.03] px-2.5 text-[12px] text-white focus:border-chiral/60 focus:outline-none" />
            <button type="submit" disabled={resending || door.busy === 'invite'} class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white disabled:opacity-40">{resending ? 'SENDING…' : 'RESEND EMAIL'}</button>
          </form>
          {#if resendError}<p class="mt-1.5 text-[12px] text-red-400" role="alert">{resendError}</p>{/if}
        </div>
      {:else if made.emailExists}
        <p class="mt-4 text-[13px] text-text-dim"><span class="micro mr-2 border border-hairline px-1.5 py-0.5 text-white">EXISTING ACCOUNT</span><span class="text-white">{made.attemptedEmail}</span> already has a Castle account, so no new-account email was sent. Send them the link below.</p>
      {:else if made.emailError}
        <div class="mt-4 border border-red-400/50 bg-red-400/[0.06] p-3 text-[13px] leading-relaxed" role="alert">
          <p class="text-red-400"><span class="micro mr-2 border border-red-400/60 px-1.5 py-0.5 text-red-400">EMAIL NOT SENT</span>Could not email <span class="text-white">{made.attemptedEmail}</span>: {made.emailError}</p>
          <p class="mt-1 text-text-dim">If they do not have a Castle account yet, the link below alone is not enough — they need the invitation email to create an account.</p>
          <form class="mt-2 flex flex-wrap items-center gap-2" onsubmit={resendInviteEmail}>
            <input type="email" bind:value={resendEmail} autocomplete="off" aria-label="Email address to resend invitation" class="h-9 min-w-[180px] flex-1 border border-hairline bg-white/[0.03] px-3 text-[13px] text-white focus:border-chiral/60 focus:outline-none" />
            <button type="submit" disabled={resending || door.busy === 'invite'} class="micro expo t-hover h-9 bg-chiral px-4 font-bold text-black disabled:opacity-40">{resending ? 'SENDING…' : 'RESEND EMAIL'}</button>
          </form>
          {#if resendError}<p class="mt-1.5 text-[12px] text-red-400">{resendError}</p>{/if}
        </div>
      {/if}
      <LinkOut url={made.url} caption={JOIN_CAPTION} shareTitle="Join my castle" note={`${made.label ? `For ${made.label}. ` : ''}${made.emailed || made.emailError ? 'For someone who already has a Castle account (new accounts must use the invitation email). ' : 'For someone who already has a Castle account. '}Copy or share it now: Castle keeps only a fingerprint of it, so it cannot be shown again.`} />
    {/if}

    {#if members.length}
      <h3 class="micro mt-6 text-text-faint">WHO ASKED TO JOIN</h3>
      <ul class="mt-2 border border-hairline">
        {#each members as request (request.person)}
          {@const how = providersOf(request)}
          <li class="border-b border-hairline-faint px-3 py-2.5 last:border-0">
            <div class="flex flex-wrap items-center gap-3">
              <div class="min-w-0 flex-1">
                <p class="truncate text-[14px] font-semibold text-white">{request.name || 'Someone'}{#if request.local}<span class="micro ml-2 text-text-faint">PEOPLE/{request.local.toUpperCase()}</span>{/if}</p>
                <p class="micro text-text-faint">
                  {STATUS_WORDS[request.status] || request.status} · ASKED {when(request.asked).toUpperCase()}{how ? ` · ${how.toUpperCase()}` : ''}{request.label ? ` · INVITE: ${request.label.toUpperCase()}` : ''}
                </p>
                {#if request.status === 'approved' && request.grants}
                  <p class="mt-0.5 truncate text-[12px] text-text-dim">{grantsLine(request.grants, SECTIONS, door.registry)}</p>
                {/if}
              </div>
              {#if request.status === 'approved' && request.local}
                <button class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white" aria-expanded={editing === request.person} onclick={() => (editing = editing === request.person ? '' : request.person)}><SlidersHorizontal size={12} /> PERMISSIONS</button>
              {/if}
              {#if request.status !== 'approved'}
                <button class="micro expo t-hover h-8 bg-chiral px-3 font-bold text-black disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, true)}>APPROVE</button>
              {/if}
              {#if request.status !== 'denied'}
                <button class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, false)}>{request.status === 'approved' ? 'REMOVE ACCESS' : 'DENY'}</button>
              {/if}
            </div>
            {#if editing === request.person}
              <div class="mt-2"><GrantsEditor personId={request.local} name={request.name} grants={request.grants} onclose={() => (editing = '')} /></div>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}

    {#if door.status.invites?.length}
      <h3 class="micro mt-6 text-text-faint">INVITE LINKS</h3>
      <ul class="mt-2 border border-hairline">
        {#each door.status.invites as invite (invite.id)}
          <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
            <div class="min-w-0 flex-1">
              <p class="truncate text-[13px] text-white">{invite.label ? `For ${invite.label}` : 'Invite'} · made {when(invite.created)}</p>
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

    <!-- the Owner's own Castle account: linked once, confirmed here like any request -->
    <h3 class="micro mt-6 flex items-center gap-1.5 text-text-faint"><Crown size={12} /> YOUR CASTLE ACCOUNT</h3>
    {#if owners.length}
      <ul class="mt-2 border border-hairline">
        {#each owners as request (request.person)}
          <li class="flex flex-wrap items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">{request.name || 'A Castle account'}</p>
              <p class="micro text-text-faint">{request.status === 'approved' ? 'LINKED AS OWNER' : request.status === 'denied' ? 'REFUSED' : 'WANTS TO BE LINKED AS OWNER'} · {when(request.asked).toUpperCase()}</p>
            </div>
            {#if request.status !== 'approved'}
              <button class="micro expo t-hover h-8 bg-chiral px-3 font-bold text-black disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, true)}>CONFIRM</button>
            {/if}
            {#if request.status !== 'denied'}
              <button class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, false)}>{request.status === 'approved' ? 'UNLINK' : 'REFUSE'}</button>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if !owners.some((r) => r.status === 'approved')}
      <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
        Link this castle to your own Castle account, so it is listed when you sign in at castle.dogs.red or in the app anywhere. Through the
        public door even the Owner sees only what is given there: the rest of Castle stays at home.
      </p>
      <button class="micro expo t-hover mt-3 flex h-10 items-center gap-1.5 border border-chiral/60 px-4 font-bold text-chiral hover:bg-chiral hover:text-black disabled:opacity-40" disabled={door.busy === 'link'} onclick={linkAccount}>
        <Link2 size={14} /> {door.busy === 'link' ? 'MAKING' : 'LINK THIS CASTLE TO MY CASTLE ACCOUNT'}
      </button>
      {#if ownerLink}
        <LinkOut url={ownerLink.url} caption={LINK_CAPTION} shareTitle="Link my castle" open note={`Open it while signed in to your Castle account. It works once, for about ${minutesLeft(ownerLink.until)} minutes. Then confirm it here.`} />
      {/if}
    {/if}
  {/if}
</section>
