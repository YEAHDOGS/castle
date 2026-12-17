<!-- InvitesSection: the Owner's dedicated Invites page (admin only, never shown to non-admins
     or through the public door). Creates invites with label, expiry (1h / 24h / 7d / 30d or
     custom date up to 90 days), max uses (1..50), one-person binding, permission preset
     (GrantsEditor, including storage modes and apps like Money24) and a plain-text note to
     the invitee. After creating, shows castle.dogs.red/<castle>/invite?k=<key> (key only),
     Copy, Share and the inline SVG QR code "Scan this to join my castle". Lists every invite
     with state, uses, bound person, who joined, edit limits/preset and revoke; and shows
     pending join requests right here with Approve (editable grant preset) and Deny. -->
<script>
  import { LoaderCircle, RefreshCw, UserPlus, Clock, SlidersHorizontal, Pencil, Link2, Lock, Users, Check, X, Crown } from '@lucide/svelte';
  import SectionFrame from '../SectionFrame.svelte';
  import LinkOut from '../settings/LinkOut.svelte';
  import GrantsEditor from '../settings/GrantsEditor.svelte';
  import { door } from '../../lib/door.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { SECTIONS } from '../../lib/sections.js';
  import { PRESETS, DEFAULT_PRESET, DEFAULT_GRANTS, presetGrants, cleanGrants, grantsLine } from '../../lib/grants.js';
  import { providerWords } from '../../lib/cloud.js';
  import {
    INVITE_EXPIRY_PRESETS,
    DEFAULT_INVITE_EXPIRY_ID,
    INVITE_LABEL_MAX,
    INVITE_NOTE_MAX,
    INVITE_USES_MIN,
    INVITE_USES_MAX,
    INVITE_MAX_DAYS,
    INVITE_MAX_SECONDS,
    toDateTimeLocal,
    inviteState,
    inviteJoiners,
    inviteBoundPerson,
    cleanInviteUrl,
  } from '../../lib/invites.js';

  const JOIN_CAPTION = 'Scan this to join my castle';
  const USES_SHORTCUTS = [1, 5, 10, 25, 50];
  const STATE_FILTERS = ['all', 'live', 'used up', 'expired', 'revoked'];
  const STATE_STYLE = {
    live: 'border-chiral/60 text-chiral',
    'used up': 'border-hairline text-text-dim',
    expired: 'border-hairline text-text-faint',
    revoked: 'border-red-400/50 text-red-400',
  };

  let view = $state('overview'); // 'overview' | 'pending' | 'new'
  let stateFilter = $state('all');

  // ---- New invite form ----
  let label = $state('');
  let email = $state(''); // sent to Clerk with the invitation; Castle keeps no copy
  let expiryMode = $state(DEFAULT_INVITE_EXPIRY_ID); // '1h' | '24h' | '7d' | '30d' | 'custom'
  let customDate = $state(toDateTimeLocal(Math.floor(Date.now() / 1000) + 7 * 86400));
  let maxUses = $state(1);
  let onePerson = $state(true);
  let note = $state('');
  let preset = $state(DEFAULT_PRESET);
  let grants = $state(presetGrants(DEFAULT_PRESET));
  let showCustomGrants = $state(false);
  let formError = $state('');
  let created = $state(null); // { id, url, label, attemptedEmail, emailed, emailExists, emailError, draft }
  let resendEmail = $state('');
  let resendError = $state('');
  let resending = $state(false);

  // ---- Per-invite UI state ----
  let showingLink = $state(''); // invite id whose Copy/Share/QR drawer is open
  let editingInviteId = $state('');
  let editForm = $state(null); // { label, note, maxUses, onePerson, changeExpiry, expiryMode, customDate, grants, error }

  // ---- Pending join requests: editable preset before Approve ----
  let editingRequest = $state(''); // request.person whose preset editor is expanded
  let requestGrants = $state({}); // person -> edited grants

  const invites = $derived(Array.isArray(door.status?.invites) ? door.status.invites : []);
  const requests = $derived(Array.isArray(door.status?.requests) ? door.status.requests : []);
  const pendingRequests = $derived(requests.filter((r) => r.status === 'pending'));

  const invitesWithMeta = $derived(
    invites.map((inv) => ({
      invite: inv,
      state: inviteState(inv),
      joiners: inviteJoiners(inv, requests),
      bound: inviteBoundPerson(inv, requests),
      url: cleanInviteUrl(door.madeLinks[inv.id] || inv.url || ''),
    })),
  );

  const stateCounts = $derived({
    all: invitesWithMeta.length,
    live: invitesWithMeta.filter((x) => x.state === 'live').length,
    'used up': invitesWithMeta.filter((x) => x.state === 'used up').length,
    expired: invitesWithMeta.filter((x) => x.state === 'expired').length,
    revoked: invitesWithMeta.filter((x) => x.state === 'revoked').length,
  });

  const filteredInvites = $derived(
    stateFilter === 'all' ? invitesWithMeta : invitesWithMeta.filter((x) => x.state === stateFilter),
  );

  const railItems = $derived([
    { id: 'overview', label: 'All invites', icon: Link2, count: invites.length },
    { id: 'pending', label: 'Join requests', icon: Users, count: pendingRequests.length },
    { id: 'new', label: 'New invite', icon: UserPlus },
  ]);

  const minCustomDate = $derived(toDateTimeLocal(Math.floor(Date.now() / 1000) + 120));
  const maxCustomDate = $derived(toDateTimeLocal(Math.floor(Date.now() / 1000) + INVITE_MAX_SECONDS));

  const when = (s) => (s ? new Date(Number(s) * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : '—');
  const providersOf = (request) => providerWords(request.providers).join(', ');

  function pickPreset(id) {
    preset = id;
    if (id === 'custom') {
      showCustomGrants = true;
    } else {
      grants = presetGrants(id);
      showCustomGrants = false;
    }
  }

  /** Finds the starting grant preset for a pending join request (request.grants -> invite.grants -> DEFAULT_GRANTS). */
  function presetForRequest(request) {
    if (requestGrants[request.person]) return requestGrants[request.person];
    if (request.grants) return cleanGrants(request.grants);
    const inv = request.invite ? invites.find((i) => i.id === request.invite) : null;
    if (inv?.grants) return cleanGrants(inv.grants);
    return cleanGrants(DEFAULT_GRANTS);
  }

  function setRequestGrants(person, next) {
    requestGrants = { ...requestGrants, [person]: cleanGrants(next) };
  }

  async function approveRequest(request) {
    const chosen = request.role === 'owner' ? null : presetForRequest(request);
    await door.decide(request, true, chosen);
    if (editingRequest === request.person) editingRequest = '';
  }

  async function createInvite(event) {
    event.preventDefault();
    formError = '';
    resendError = '';
    const wantedEmail = email.trim();
    const draft = {
      label,
      expiryMode,
      customDate,
      maxUses: Number(maxUses),
      onePerson,
      note,
      grants: cleanGrants(grants),
    };
    try {
      const answer = await door.invite({ ...draft, email: wantedEmail });
      const emailSent = answer?.emailed === true;
      const emailExists = answer?.emailExists === true || /already have a Castle account/i.test(answer?.emailError || '');
      const emailError = !emailSent && wantedEmail ? answer?.emailError || 'The invitation email could not be sent.' : '';
      created = {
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
        note = '';
      }
      if (view === 'new') view = 'overview';
    } catch (err) {
      formError = err?.message || 'The invite could not be made';
    }
  }

  async function resendInviteEmail(event) {
    event?.preventDefault();
    if (!created?.draft || resending) return;
    const target = resendEmail.trim();
    if (!target) {
      resendError = 'Enter an email address to send the invitation.';
      return;
    }
    resendError = '';
    resending = true;
    const previousId = created.id;
    try {
      const answer = await door.invite({ ...created.draft, email: target });
      const emailSent = answer?.emailed === true;
      const emailExists = answer?.emailExists === true || /already have a Castle account/i.test(answer?.emailError || '');
      const emailError = !emailSent ? answer?.emailError || 'The invitation email could not be sent.' : '';
      created = {
        ...created,
        id: answer?.invite?.id || '',
        url: answer.url,
        attemptedEmail: target,
        emailed: emailSent ? target : '',
        emailExists,
        emailError,
      };
      if (previousId && previousId !== created.id) {
        await door.revoke(previousId);
      }
      if (emailSent) {
        store.toast(`Invitation emailed to ${target}`);
        label = '';
        email = '';
        note = '';
      }
    } catch (err) {
      resendError = err?.message || 'The invitation email could not be resent.';
    } finally {
      resending = false;
    }
  }

  function startEdit(invite) {
    if (editingInviteId === invite.id) {
      editingInviteId = '';
      editForm = null;
      return;
    }
    editingInviteId = invite.id;
    editForm = {
      label: invite.label || '',
      note: invite.note || '',
      maxUses: Number(invite.maxUses) || 1,
      onePerson: invite.onePerson !== false,
      changeExpiry: false,
      expiryMode: DEFAULT_INVITE_EXPIRY_ID,
      customDate: toDateTimeLocal(invite.expires || Math.floor(Date.now() / 1000) + 7 * 86400),
      grants: cleanGrants(invite.grants || DEFAULT_GRANTS),
      error: '',
    };
  }

  async function saveEdit(event, inviteId) {
    event.preventDefault();
    if (!editForm) return;
    editForm.error = '';
    try {
      await door.editInvite(inviteId, {
        label: editForm.label,
        note: editForm.note,
        maxUses: Number(editForm.maxUses),
        onePerson: editForm.onePerson,
        changeExpiry: editForm.changeExpiry,
        expiryMode: editForm.expiryMode,
        customDate: editForm.customDate,
        grants: editForm.grants,
      });
      store.toast('Invite updated');
      editingInviteId = '';
      editForm = null;
    } catch (err) {
      editForm.error = err?.message || 'The invite could not be updated';
    }
  }
</script>

<SectionFrame
  title="Invites"
  subtitle={door.status?.name ? `castle.dogs.red/${door.status.name}/invite` : 'Invite links, permissions and join requests'}
  tag={store.isDemo ? 'SAMPLE DATA' : ''}
  items={railItems}
  active={view}
  onselect={(id) => (view = id)}
>
  {#snippet actions()}
    {#if door.able}
      <button
        class="micro expo t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white"
        onclick={() => door.load()}
        aria-label="Refresh invites"
      >
        <RefreshCw size={13} /> REFRESH
      </button>
    {/if}
  {/snippet}

  <div class="mx-auto max-w-4xl space-y-5">
    {#if store.isDemo}
      <section class="glass p-5" aria-label="Invites in demo">
        <h2 class="text-[16px] font-bold text-white">Invite people to your castle</h2>
        <p class="mt-1.5 text-[13px] leading-relaxed text-text-dim">
          Connect to your Castle box at home to create expiring invite links (<span class="text-white">castle.dogs.red/&lt;castle&gt;/invite?k=&lt;key&gt;</span>)
          with per-invite permission presets, use caps, one-person locks, QR codes and Owner approval. Nothing is sent in the demo.
        </p>
      </section>
    {:else if !door.status && !door.error}
      <section class="glass p-5">
        <p class="flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle size={14} class="animate-spin text-chiral" /> Asking castle.dogs.red…</p>
      </section>
    {:else if door.error}
      <section class="glass p-5">
        <p class="text-[13px] text-red-400" role="alert">{door.error}</p>
        <button class="micro expo t-hover mt-3 h-9 border border-hairline px-4 text-text-dim hover:text-white" onclick={() => door.load()}>TRY AGAIN</button>
      </section>
    {:else if !door.on}
      <section class="glass p-5">
        <h2 class="text-[16px] font-bold text-white">Public door not enabled</h2>
        <p class="mt-1.5 text-[13px] leading-relaxed text-text-dim">
          This box has no public door yet, so invite links are off. Once the door is configured, create and manage invites here.
        </p>
      </section>
    {:else}
      <!-- ==================== PENDING JOIN REQUESTS ==================== -->
      {#if view === 'pending' || (view === 'overview' && pendingRequests.length > 0)}
        <section class="glass p-5" aria-label="Pending join requests">
          <div class="flex items-center justify-between gap-3">
            <div>
              <h2 class="text-[16px] font-bold text-white">Pending join requests</h2>
              <p class="mt-1 text-[13px] text-text-dim">
                Every new person waits for your approval at home. Review or adjust their permissions before approving.
              </p>
            </div>
            <span class="micro border border-chiral/50 px-2 py-1 text-chiral">{pendingRequests.length} WAITING</span>
          </div>

          {#if pendingRequests.length === 0}
            <p class="mt-4 text-[13px] text-text-dim">No pending join requests right now.</p>
          {:else}
            <ul class="mt-4 divide-y divide-hairline-faint border border-hairline">
              {#each pendingRequests as request (request.person)}
                {@const isOwnerReq = request.role === 'owner'}
                {@const how = providersOf(request)}
                {@const currentPreset = presetForRequest(request)}
                <li class="p-4">
                  <div class="flex flex-wrap items-start gap-3">
                    <div class="min-w-0 flex-1">
                      <p class="flex items-center gap-2 text-[15px] font-semibold text-white">
                        {#if isOwnerReq}<Crown size={14} class="shrink-0 text-chiral" />{/if}
                        <span class="truncate">{request.name || 'Someone'}</span>
                        {#if request.handle}<span class="text-[12px] font-normal text-text-faint">@{request.handle}</span>{/if}
                      </p>
                      <p class="micro mt-0.5 text-text-faint">
                        {isOwnerReq ? 'OWNER ACCOUNT LINK' : 'JOIN REQUEST'} · ASKED {when(request.asked).toUpperCase()}{how ? ` · ${how.toUpperCase()}` : ''}{request.label ? ` · INVITE: ${request.label.toUpperCase()}` : ''}
                      </p>
                      {#if !isOwnerReq}
                        <p class="mt-1.5 text-[12px] text-text-dim">
                          Will receive: <span class="text-white">{grantsLine(currentPreset, SECTIONS, door.registry)}</span>
                        </p>
                      {:else}
                        <p class="mt-1.5 text-[12px] text-text-dim">Confirm only if this is your own Castle account.</p>
                      {/if}
                    </div>
                    <div class="flex flex-wrap items-center gap-2">
                      {#if !isOwnerReq}
                        <button
                          type="button"
                          class="micro expo t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white"
                          aria-expanded={editingRequest === request.person}
                          onclick={() => (editingRequest = editingRequest === request.person ? '' : request.person)}
                        >
                          <SlidersHorizontal size={12} /> {editingRequest === request.person ? 'HIDE PERMISSIONS' : 'EDIT PERMISSIONS'}
                        </button>
                      {/if}
                      <button
                        type="button"
                        class="micro expo t-hover flex h-9 items-center gap-1 bg-chiral px-3.5 font-bold text-black disabled:opacity-40"
                        disabled={door.busy === request.person}
                        onclick={() => approveRequest(request)}
                      >
                        <Check size={13} /> {isOwnerReq ? 'CONFIRM' : 'APPROVE'}
                      </button>
                      <button
                        type="button"
                        class="micro expo t-hover flex h-9 items-center gap-1 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40"
                        disabled={door.busy === request.person}
                        onclick={() => door.decide(request, false)}
                      >
                        <X size={13} /> DENY
                      </button>
                    </div>
                  </div>
                  {#if !isOwnerReq && editingRequest === request.person}
                    <div class="mt-3">
                      <GrantsEditor grants={currentPreset} onchange={(g) => setRequestGrants(request.person, g)} />
                    </div>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {/if}

      <!-- ==================== NEW INVITE FORM ==================== -->
      {#if view === 'overview' || view === 'new'}
        <section class="glass p-5" aria-label="New invite">
          <h2 class="text-[16px] font-bold text-white">New invite</h2>
          <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
            Links point to <span class="text-white">castle.dogs.red/{door.status.name || 'your-castle'}/invite?k=&lt;key&gt;</span>. Permissions and limits
            stay on your box — never in the link itself.
          </p>

          <form class="mt-4 space-y-4" onsubmit={createInvite}>
            <label class="grid gap-1">
              <span class="micro text-text-faint">THEIR EMAIL</span>
              <input
                type="email"
                bind:value={email}
                autocomplete="off"
                placeholder="name@example.com"
                class="h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none"
              />
              <span class="text-[12px] leading-relaxed text-text-faint">Castle accounts are by invitation. They get an email from Castle's sign-in to make their account, and it brings them straight to this invite. Leave it empty for someone who already has an account.</span>
            </label>
            <div class="grid gap-3 sm:grid-cols-2">
              <label class="grid gap-1">
                <span class="flex items-center justify-between">
                  <span class="micro text-text-faint">LABEL (OWNER ONLY)</span>
                  <span class="micro text-text-faint">{label.length} / {INVITE_LABEL_MAX}</span>
                </span>
                <input
                  bind:value={label}
                  maxlength={INVITE_LABEL_MAX}
                  placeholder="Alex, design team, …"
                  class="h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none"
                />
              </label>

              <div class="grid gap-1">
                <span class="micro text-text-faint">MAX USES ({INVITE_USES_MIN}–{INVITE_USES_MAX})</span>
                <div class="flex items-center gap-2">
                  <input
                    type="number"
                    min={INVITE_USES_MIN}
                    max={INVITE_USES_MAX}
                    step="1"
                    bind:value={maxUses}
                    class="h-10 w-24 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white focus:border-chiral/60 focus:outline-none"
                  />
                  <div class="flex flex-wrap gap-1">
                    {#each USES_SHORTCUTS as cap (cap)}
                      <button
                        type="button"
                        class="micro expo t-hover h-8 border px-2 {Number(maxUses) === cap ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                        onclick={() => (maxUses = cap)}
                      >
                        {cap}
                      </button>
                    {/each}
                  </div>
                </div>
              </div>
            </div>

            <!-- Expiry: presets 1h, 24h, 7d, 30d + custom date/time up to 90 days -->
            <div class="grid gap-2">
              <span class="micro flex items-center gap-1.5 text-text-faint"><Clock size={12} /> EXPIRES (MAX {INVITE_MAX_DAYS} DAYS)</span>
              <div class="flex flex-wrap gap-2" role="group" aria-label="Expiry">
                {#each INVITE_EXPIRY_PRESETS as choice (choice.id)}
                  <button
                    type="button"
                    class="micro expo t-hover h-9 border px-3 {expiryMode === choice.id ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                    aria-pressed={expiryMode === choice.id}
                    onclick={() => (expiryMode = choice.id)}
                  >
                    {choice.label.toUpperCase()}
                  </button>
                {/each}
                <button
                  type="button"
                  class="micro expo t-hover h-9 border px-3 {expiryMode === 'custom' ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                  aria-pressed={expiryMode === 'custom'}
                  onclick={() => (expiryMode = 'custom')}
                >
                  CUSTOM DATE…
                </button>
              </div>
              {#if expiryMode === 'custom'}
                <div class="mt-1 flex flex-wrap items-center gap-3">
                  <input
                    type="datetime-local"
                    bind:value={customDate}
                    min={minCustomDate}
                    max={maxCustomDate}
                    aria-label="Custom expiry date and time"
                    class="h-10 border border-hairline bg-panel-solid px-3 text-[13px] text-white focus:border-chiral/60 focus:outline-none"
                  />
                  <span class="text-[12px] text-text-faint">Up to {INVITE_MAX_DAYS} days from now.</span>
                </div>
              {/if}
            </div>

            <!-- One person checkbox (default ON) -->
            <label class="flex cursor-pointer items-start gap-2.5 border border-hairline-faint bg-white/[0.02] p-3">
              <input type="checkbox" bind:checked={onePerson} class="mt-0.5 accent-[var(--color-chiral)]" />
              <span class="text-[13px] leading-snug text-white">
                <span class="font-semibold">Bind to one person</span>
                <span class="mt-0.5 block text-[12px] text-text-dim">
                  The first Castle account that opens this link is bound to it; nobody else can use it even if uses remain.
                </span>
              </span>
            </label>

            <!-- Note to invitee (plain text, up to 280 chars) -->
            <label class="grid gap-1">
              <span class="flex items-center justify-between">
                <span class="micro text-text-faint">NOTE TO INVITEE (SHOWN ON INVITE PAGE, PLAIN TEXT)</span>
                <span class="micro text-text-faint">{note.length} / {INVITE_NOTE_MAX}</span>
              </span>
              <textarea
                bind:value={note}
                rows="2"
                maxlength={INVITE_NOTE_MAX}
                placeholder="Hi! Here’s your invitation to join our Castle."
                class="border border-hairline bg-white/[0.03] px-3 py-2 text-[13px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none"
              ></textarea>
            </label>

            <!-- Permission preset picker reusing GrantsEditor -->
            <div class="grid gap-2">
              <span class="micro text-text-faint">PERMISSION PRESET</span>
              <div class="flex flex-wrap items-center gap-2" role="group" aria-label="Permission preset">
                {#each PRESETS as p (p.id)}
                  <button
                    type="button"
                    class="micro expo t-hover h-9 border px-3 {preset === p.id && !showCustomGrants ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                    title={p.about}
                    onclick={() => pickPreset(p.id)}
                  >
                    {p.label.toUpperCase()}
                  </button>
                {/each}
                <button
                  type="button"
                  class="micro expo t-hover flex h-9 items-center gap-1.5 border px-3 {showCustomGrants ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                  onclick={() => (showCustomGrants = !showCustomGrants)}
                >
                  <SlidersHorizontal size={12} /> {showCustomGrants ? 'HIDE DETAILS' : 'CUSTOMIZE…'}
                </button>
              </div>
              <p class="text-[12px] text-text-dim">
                Preset gives: <span class="text-white">{grantsLine(grants, SECTIONS, door.registry)}</span> (editable before you approve).
              </p>
              {#if showCustomGrants}
                <GrantsEditor
                  {grants}
                  onchange={(g) => {
                    grants = g;
                    preset = 'custom';
                  }}
                />
              {/if}
            </div>

            {#if formError}
              <p class="text-[13px] text-red-400" role="alert">{formError}</p>
            {/if}

            <button
              type="submit"
              disabled={door.busy === 'invite'}
              class="micro expo t-hover flex h-10 items-center gap-2 bg-chiral px-5 font-bold text-black disabled:opacity-40"
            >
              <UserPlus size={14} /> {door.busy === 'invite' ? 'CREATING…' : 'CREATE INVITE'}
            </button>
          </form>

          {#if created?.url}
            {#if created.emailed}
              <div class="mt-4 border border-live/40 bg-white/[0.02] p-3.5 text-[13px] leading-relaxed text-text-dim">
                <p><span class="micro mr-2 border border-live/60 px-1.5 py-0.5 text-live">EMAIL SENT</span>Invitation emailed to <span class="text-white">{created.emailed}</span>.</p>
                <p class="mt-1">They should open the link in that email to create their Castle account and join. If they already have a Castle account, the link below works too.</p>
                <form class="mt-2.5 flex flex-wrap items-center gap-2" onsubmit={resendInviteEmail}>
                  <input
                    type="email"
                    bind:value={resendEmail}
                    autocomplete="off"
                    aria-label="Email address to resend invitation"
                    class="h-8 min-w-[200px] flex-1 border border-hairline bg-white/[0.03] px-2.5 text-[12px] text-white focus:border-chiral/60 focus:outline-none"
                  />
                  <button
                    type="submit"
                    disabled={resending || door.busy === 'invite'}
                    class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white disabled:opacity-40"
                  >
                    {resending ? 'SENDING…' : 'RESEND EMAIL'}
                  </button>
                </form>
                {#if resendError}<p class="mt-1.5 text-[12px] text-red-400" role="alert">{resendError}</p>{/if}
              </div>
            {:else if created.emailExists}
              <div class="mt-4 border border-hairline bg-white/[0.02] p-3.5 text-[13px] leading-relaxed text-text-dim">
                <p><span class="micro mr-2 border border-hairline px-1.5 py-0.5 text-white">EXISTING ACCOUNT</span>No new-account email was sent: <span class="text-white">{created.attemptedEmail}</span> already has a Castle account. Send them the link below to join.</p>
              </div>
            {:else if created.emailError}
              <div class="mt-4 border border-red-400/50 bg-red-400/[0.06] p-3.5 text-[13px] leading-relaxed" role="alert">
                <p class="text-red-400"><span class="micro mr-2 border border-red-400/60 px-1.5 py-0.5 text-red-400">EMAIL NOT SENT</span>Could not email <span class="text-white">{created.attemptedEmail}</span>: {created.emailError}</p>
                <p class="mt-1 text-text-dim">If they do not have a Castle account yet, the link below alone is not enough — they need the invitation email to create an account. Fix the address or resend below (this replaces the invite above).</p>
                <form class="mt-2.5 flex flex-wrap items-center gap-2" onsubmit={resendInviteEmail}>
                  <input
                    type="email"
                    bind:value={resendEmail}
                    autocomplete="off"
                    aria-label="Email address to resend invitation"
                    class="h-9 min-w-[200px] flex-1 border border-hairline bg-white/[0.03] px-3 text-[13px] text-white focus:border-chiral/60 focus:outline-none"
                  />
                  <button
                    type="submit"
                    disabled={resending || door.busy === 'invite'}
                    class="micro expo t-hover h-9 bg-chiral px-4 font-bold text-black disabled:opacity-40"
                  >
                    {resending ? 'SENDING…' : 'RESEND EMAIL'}
                  </button>
                </form>
                {#if resendError}<p class="mt-1.5 text-[12px] text-red-400">{resendError}</p>{/if}
              </div>
            {:else}
              <p class="mt-4 text-[12px] text-text-faint">For someone who already has a Castle account. If they still need to create an account, enter their email above so Castle emails them an account invitation.</p>
            {/if}
            <div class="mt-4">
              <LinkOut
                url={created.url}
                caption={JOIN_CAPTION}
                shareTitle="Join my castle"
                note={`${created.label ? `For ${created.label}. ` : ''}${created.emailed || created.emailError ? 'For someone who already has a Castle account (new accounts must use the invitation email). ' : 'Copy, share, or let them scan the code. '}Only a hash of this key is stored on the server.`}
              />
            </div>
          {/if}
        </section>
      {/if}

      <!-- ==================== ALL INVITES LIST ==================== -->
      {#if view === 'overview'}
        <section class="glass p-5" aria-label="Invite links">
          <div class="flex flex-wrap items-center justify-between gap-3">
            <h2 class="text-[16px] font-bold text-white">Invite links</h2>
            <div class="flex flex-wrap gap-1.5" role="group" aria-label="Filter invites by state">
              {#each STATE_FILTERS as f (f)}
                <button
                  type="button"
                  class="micro expo t-hover h-8 border px-2.5 {stateFilter === f ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                  onclick={() => (stateFilter = f)}
                >
                  {f.toUpperCase()} ({stateCounts[f]})
                </button>
              {/each}
            </div>
          </div>

          {#if filteredInvites.length === 0}
            <p class="mt-4 text-[13px] text-text-dim">
              {invites.length === 0 ? 'No invite links yet. Create one above to share your castle.' : `No ${stateFilter} invites.`}
            </p>
          {:else}
            <ul class="mt-4 divide-y divide-hairline-faint border border-hairline">
              {#each filteredInvites as item (item.invite.id)}
                {@const inv = item.invite}
                <li class="p-4">
                  <div class="flex flex-wrap items-start gap-3">
                    <div class="min-w-0 flex-1 space-y-1">
                      <div class="flex flex-wrap items-center gap-2">
                        <span class="micro border px-1.5 py-0.5 {STATE_STYLE[item.state] || 'border-hairline text-text-dim'}">{item.state.toUpperCase()}</span>
                        <p class="truncate text-[14px] font-semibold text-white">{inv.label ? inv.label : 'Invite'}</p>
                        {#if inv.onePerson !== false}
                          <span class="micro flex items-center gap-1 text-text-faint" title="Bound to the first Castle account that opens it"><Lock size={11} /> ONE PERSON</span>
                        {/if}
                      </div>
                      <p class="micro text-text-faint">
                        USED {inv.uses || 0}{inv.maxUses == null ? '' : ` OF ${inv.maxUses}`} · MADE {when(inv.created).toUpperCase()} · {inv.expires == null ? 'NO EXPIRY' : `${item.state === 'expired' ? 'EXPIRED' : 'UNTIL'} ${when(inv.expires).toUpperCase()}`}
                      </p>
                      {#if item.bound}
                        <p class="text-[12px] text-text-dim">
                          Bound to: <span class="text-white">{item.bound.name}</span>{#if item.bound.handle}<span class="text-text-faint"> (@{item.bound.handle})</span>{/if}
                        </p>
                      {/if}
                      {#if item.joiners.length}
                        <p class="text-[12px] text-text-dim">
                          Used by:
                          {#each item.joiners as j, idx (j.id)}
                            <span class="text-white">{j.name}</span>{#if j.status}<span class="text-text-faint"> ({j.status})</span>{/if}{#if idx < item.joiners.length - 1}, {/if}
                          {/each}
                        </p>
                      {/if}
                      {#if inv.grants}
                        <p class="text-[12px] text-text-dim">
                          Preset: <span class="text-white">{grantsLine(inv.grants, SECTIONS, door.registry)}</span>
                        </p>
                      {/if}
                      {#if inv.note}
                        <p class="whitespace-pre-line border-l-2 border-hairline pl-2.5 text-[12px] text-text-dim">{inv.note}</p>
                      {/if}
                    </div>

                    <div class="flex flex-wrap items-center gap-2">
                      {#if item.url}
                        <button
                          type="button"
                          class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white"
                          onclick={() => (showingLink = showingLink === inv.id ? '' : inv.id)}
                        >
                          <Link2 size={12} /> {showingLink === inv.id ? 'HIDE LINK' : 'LINK & QR'}
                        </button>
                      {/if}
                      {#if item.state !== 'revoked'}
                        <button
                          type="button"
                          class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white"
                          onclick={() => startEdit(inv)}
                        >
                          <Pencil size={12} /> {editingInviteId === inv.id ? 'CLOSE' : 'EDIT'}
                        </button>
                      {/if}
                      {#if item.state === 'live'}
                        <button
                          type="button"
                          class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40"
                          disabled={door.busy === inv.id}
                          onclick={() => door.revoke(inv.id)}
                        >
                          REVOKE
                        </button>
                      {/if}
                    </div>
                  </div>

                  {#if showingLink === inv.id && item.url}
                    <div class="mt-3">
                      <LinkOut url={item.url} caption={JOIN_CAPTION} shareTitle="Join my castle" />
                    </div>
                  {/if}

                  {#if editingInviteId === inv.id && editForm}
                    <form class="mt-3 space-y-3 border border-hairline bg-black/30 p-4" onsubmit={(e) => saveEdit(e, inv.id)}>
                      <p class="micro text-text-faint">EDIT INVITE LIMITS &amp; PRESET</p>
                      <div class="grid gap-3 sm:grid-cols-2">
                        <label class="grid gap-1">
                          <span class="micro text-text-faint">LABEL (OWNER ONLY)</span>
                          <input
                            bind:value={editForm.label}
                            maxlength={INVITE_LABEL_MAX}
                            class="h-9 border border-hairline bg-white/[0.03] px-3 text-[13px] text-white focus:border-chiral/60 focus:outline-none"
                          />
                        </label>
                        <label class="grid gap-1">
                          <span class="micro text-text-faint">MAX USES ({INVITE_USES_MIN}–{INVITE_USES_MAX})</span>
                          <input
                            type="number"
                            min={INVITE_USES_MIN}
                            max={INVITE_USES_MAX}
                            step="1"
                            bind:value={editForm.maxUses}
                            class="h-9 border border-hairline bg-white/[0.03] px-3 text-[13px] text-white focus:border-chiral/60 focus:outline-none"
                          />
                        </label>
                      </div>

                      <label class="flex cursor-pointer items-center gap-2 text-[13px] text-white">
                        <input type="checkbox" bind:checked={editForm.onePerson} class="accent-[var(--color-chiral)]" />
                        <span>Bind to one person</span>
                      </label>

                      <div class="space-y-2">
                        <label class="flex cursor-pointer items-center gap-2 text-[13px] text-white">
                          <input type="checkbox" bind:checked={editForm.changeExpiry} class="accent-[var(--color-chiral)]" />
                          <span>Change expiry date</span>
                        </label>
                        {#if editForm.changeExpiry}
                          <div class="flex flex-wrap gap-2">
                            {#each INVITE_EXPIRY_PRESETS as choice (choice.id)}
                              <button
                                type="button"
                                class="micro expo t-hover h-8 border px-2.5 {editForm.expiryMode === choice.id ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                                onclick={() => (editForm.expiryMode = choice.id)}
                              >
                                {choice.label.toUpperCase()}
                              </button>
                            {/each}
                            <button
                              type="button"
                              class="micro expo t-hover h-8 border px-2.5 {editForm.expiryMode === 'custom' ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}"
                              onclick={() => (editForm.expiryMode = 'custom')}
                            >
                              CUSTOM…
                            </button>
                          </div>
                          {#if editForm.expiryMode === 'custom'}
                            <input
                              type="datetime-local"
                              bind:value={editForm.customDate}
                              min={minCustomDate}
                              max={maxCustomDate}
                              class="h-9 border border-hairline bg-panel-solid px-2.5 text-[13px] text-white focus:border-chiral/60 focus:outline-none"
                            />
                          {/if}
                        {/if}
                      </div>

                      <label class="grid gap-1">
                        <span class="flex items-center justify-between">
                          <span class="micro text-text-faint">NOTE TO INVITEE</span>
                          <span class="micro text-text-faint">{editForm.note.length} / {INVITE_NOTE_MAX}</span>
                        </span>
                        <textarea
                          bind:value={editForm.note}
                          rows="2"
                          maxlength={INVITE_NOTE_MAX}
                          class="border border-hairline bg-white/[0.03] px-3 py-2 text-[13px] text-white focus:border-chiral/60 focus:outline-none"
                        ></textarea>
                      </label>

                      <div>
                        <p class="micro mb-2 text-text-faint">PERMISSION PRESET</p>
                        <GrantsEditor grants={editForm.grants} onchange={(g) => (editForm.grants = g)} />
                      </div>

                      {#if editForm.error}
                        <p class="text-[13px] text-red-400" role="alert">{editForm.error}</p>
                      {/if}

                      <div class="flex justify-end gap-2">
                        <button
                          type="button"
                          class="micro expo t-hover h-9 px-3 text-text-faint hover:text-white"
                          onclick={() => {
                            editingInviteId = '';
                            editForm = null;
                          }}
                        >
                          CANCEL
                        </button>
                        <button
                          type="submit"
                          disabled={door.busy === `edit:${inv.id}`}
                          class="micro expo t-hover h-9 bg-chiral px-4 font-bold text-black disabled:opacity-40"
                        >
                          {door.busy === `edit:${inv.id}` ? 'SAVING…' : 'SAVE CHANGES'}
                        </button>
                      </div>
                    </form>
                  {/if}
                </li>
              {/each}
            </ul>
          {/if}
        </section>
      {/if}
    {/if}
  </div>
</SectionFrame>
