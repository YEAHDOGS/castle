<!-- SettingsSection: everything configurable, drawn from the list in lib/settings.js.
     Each row says where its value lives (this device, or the box) and whether changing
     it does something today or is saved for the feature that will read it. -->
<script>
  import { untrack } from 'svelte';
  import { Check, Copy, Info, HardDrive, LoaderCircle } from '@lucide/svelte';
  import { ask } from '../../lib/ask.svelte.js';
  import { connectAi, mcpAddress, isDesktopApp } from '../../lib/box.js';
  import { isAndroidApp } from '../../lib/update.svelte.js';
  import UseThisCastle from '../UseThisCastle.svelte';
  import BackupWayIn from '../BackupWayIn.svelte';
  import HostHealth from '../HostHealth.svelte';
  import { fmtSize } from '../../lib/format.js';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { prefs } from '../../lib/prefs.svelte.js';
  import { SHOWCASE, refused } from '../../lib/showcase.js';
  import { SETTING_GROUPS, SETTINGS, defaultsFor, ringsPhone } from '../../lib/settings.js';
  import SectionFrame from '../SectionFrame.svelte';
  import LiveUpdatesView from '../settings/LiveUpdatesView.svelte';
  import AddonsView from '../settings/AddonsView.svelte';
  import InvitesPanel from '../settings/InvitesPanel.svelte';
  import PagePanel from '../settings/PagePanel.svelte';
  import AppsPanel from '../settings/AppsPanel.svelte';
  import DoorAccessView from '../security/DoorAccessView.svelte';
  import GrantsEditor from '../settings/GrantsEditor.svelte';
  import SealPanel from '../settings/SealPanel.svelte';
  import StorageRootPanel from '../settings/StorageRootPanel.svelte';
  import NotificationsPanel from '../settings/NotificationsPanel.svelte';
  import { door } from '../../lib/door.svelte.js';
  import { alerts } from '../../lib/alerts.svelte.js';
  import MasterSwitch from '../MasterSwitch.svelte';
  import { tour } from '../tour/tour.svelte.js';
  import { THEMES, COLOR_PARTS, currentTheme, customColors, themeColors, pickTheme, setColor } from '../../lib/theme.svelte.js';
  import madeByDogs from '../../assets/made-by-dogs-sticker.webp';

  const BOX_PORT_FALLBACK = '8787';
  const TAILSCALE_RUNNING = 'Running';
  const COPIED_MS = 1600;
  const RESTART_POLL_MS = 1500;
  const RESTART_TRIES = 40; // a minute for the box to come back

  // A member sees only their own account and this device's look; the box's settings are an admin's.
  const MEMBER_GROUPS = ['people', 'live', 'look'];
  const groups = $derived(shell.isAdmin ? SETTING_GROUPS : SETTING_GROUPS.filter((g) => MEMBER_GROUPS.includes(g.id)));
  // What rings on the phone about the whole box is the Owner's; the rest of Notifications is each admin's own.
  const ringsHere = $derived(shell.me?.id === 'owner');
  // A link can open a part of Settings: /?section=settings&group=live.
  const linkedGroup = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('group');
  let group = $state(groups.some((g) => g.id === linkedGroup) ? linkedGroup : shell.isAdmin ? SETTING_GROUPS[0].id : 'people');
  // Opened to a part of Settings from elsewhere (Downloads' "Add-ons" link, say).
  $effect(() => {
    const focus = shell.focus;
    if (focus?.section !== 'settings' || !focus.group) return;
    untrack(() => {
      shell.focus = null;
      if (groups.some((g) => g.id === focus.group)) group = focus.group;
    });
  });
  // People (admins add them; everyone changes their own password).
  let newName = $state('');
  let newPassword = $state('');
  let newRole = $state('member');
  let adding = $state(false);
  let oldPassword = $state('');
  let nextPassword = $state('');
  let changing = $state(false);
  // Connect an AI: a session of this person's own for an AI assistant (castled/src/mcp.rs).
  let aiName = $state('Claude');
  let aiPassword = $state('');
  let connectingAi = $state(false);
  let aiKey = $state(null); // { name, key, address }: shown once, kept nowhere
  // Shared spaces (spaces.rs) and this person's share links.
  let spaces = $state([]);
  let links = $state([]);
  let spaceName = $state('');
  let spaceMembers = $state({});
  let makingSpace = $state(false);
  // The member whose permissions are open (GrantsEditor), by id.
  let grantsFor = $state('');

  async function loadSpaces() {
    if (!accounts) return;
    try {
      [spaces, links] = await Promise.all([store.adapter.spaces(), store.adapter.shares()]);
    } catch {
      spaces = [];
      links = [];
    }
  }

  $effect(() => {
    if (group === 'people' && accounts && shell.peopleKnown) untrack(loadSpaces);
  });

  // With a storage root each space has its own row under Shared (StorageSection), from what
  // the box says about this person: asked again once a space is made, changed or deleted.
  async function spacesChanged() {
    await loadSpaces();
    if (store.files) await shell.loadPeople();
  }

  // Where a space is found: under Shared once there is a storage root, in My Drive's Spaces before.
  const spaceWhere = $derived(store.files ? 'under Shared' : 'in My Drive under Spaces');

  async function makeSpace(e) {
    e.preventDefault();
    if (makingSpace) return;
    makingSpace = true;
    try {
      const members = Object.keys(spaceMembers).filter((id) => spaceMembers[id]);
      const space = await store.adapter.spacesAdd(spaceName.trim(), members);
      store.toast(`${space.name} is ready ${spaceWhere}, for ${space.members.length} ${space.members.length === 1 ? 'person' : 'people'}`);
      spaceName = '';
      spaceMembers = {};
      await spacesChanged();
    } catch (err) {
      store.toast(err?.message || 'That space could not be made');
    }
    makingSpace = false;
  }

  /** Who decides a space's members (castled spaces.rs); whoever made it, in one from before managers. */
  const managersOf = (space) => (space.managers?.length ? space.managers : [space.madeBy]);
  const manages = (space) => managersOf(space).includes(shell.me?.id);

  async function toggleMember(space, id) {
    const members = space.members.includes(id) ? space.members.filter((m) => m !== id) : [...space.members, id];
    try {
      await store.adapter.spacesMembers(space.id, members);
      await spacesChanged();
    } catch (err) {
      store.toast(err?.message || 'The members could not be changed');
    }
  }

  async function deleteSpace(space) {
    if (!(await ask(`Delete the shared space ${space.name}? It must be empty: deleting it never deletes what is in it.`, { yes: 'Delete it', danger: true }))) return;
    try {
      await store.adapter.spacesRemove(space.id);
      await spacesChanged();
    } catch (err) {
      store.toast(err?.message || 'It could not be deleted');
    }
  }

  async function endLink(link) {
    try {
      await store.adapter.shareEnd(link.hint);
      await loadSpaces();
      store.toast('That link no longer opens anything');
    } catch (err) {
      store.toast(err?.message || 'It could not be ended');
    }
  }

  const nameOfPerson = (id) => shell.people.find((p) => p.id === id)?.name || id;
  // Once the box says this is a member, Settings opens on their account.
  $effect(() => {
    if (!groups.some((g) => g.id === group)) group = groups[0]?.id || 'look';
  });
  let boxValues = $state(defaultsFor('box'));
  let localNetwork = $state(null);
  let info = $state(null); // facts the box reports about itself
  let copied = $state('');
  let storage = $state(null); // where the vault is and could be (box.storagePlaces)
  // Castle setup (UseThisCastle): what Castle may touch, for the box this desktop app runs.
  const hostsHere = isDesktopApp() && !isAndroidApp() && /^http:\/\/127\.0\.0\.1[:/]/.test(store.boxUrl || '');
  let setupOpen = $state(false);
  let wayInOpen = $state(false);
  let stopping = $state(false);

  /** Stop being a Castle: the service (Windows), the sign-in start and keeping awake, off. */
  async function stopHosting() {
    if (stopping || !(await ask('Stop hosting the castle on this computer? Your files stay.', { yes: 'Stop hosting', danger: true }))) return;
    stopping = true;
    try {
      const { invoke } = await import('@tauri-apps/api/core');
      await invoke('host_here', { on: false });
      store.toast('This computer no longer hosts the castle.');
    } catch (e) {
      store.toast(e?.message || String(e));
    }
    stopping = false;
  }
  let moving = $state(''); // the name of the place the box is restarting on

  const source = $derived(shell.boxSource);
  const accounts = $derived(!store.isDemo && typeof store.adapter.people === 'function' && store.boxUrl);
  // Came in by an invite: they sign in with a Castle account, so there is no password here to
  // change, and shared spaces and share links are made at home (the box refuses them too).
  const invited = $derived(shell.held && !!shell.access?.door);

  async function addPerson(e) {
    e.preventDefault();
    if (adding) return;
    adding = true;
    try {
      const person = await store.adapter.peopleAdd(newName.trim(), newPassword, newRole);
      const added = person.person || person;
      store.toast(`${added.name} can sign in now with that name and password. On first sign-in they choose their own password, which locks People/${added.id} so only they can open it.`);
      newName = '';
      newPassword = '';
      await shell.loadPeople();
    } catch (err) {
      store.toast(err?.message || 'That person could not be added');
    }
    adding = false;
  }

  /** The Owner lets a person have Master, or takes it back. The box refuses anyone else. */
  let granting = $state('');
  async function grantMaster(person, on) {
    if (granting) return;
    if (on) {
      const question = `Let ${person.name} use Master? With it on, on a device where they give their password, they can open the box's administrative storage: the rest of the vault, This computer and the bucket. Never anyone's own folder. You can take it back at any time.`;
      if (!(await ask(question, { yes: `Allow ${person.name}` }))) return;
    }
    granting = person.id;
    try {
      await store.adapter.peopleMaster(person.id, on);
      await shell.loadPeople();
      store.toast(on ? `${person.name} may turn Master on now` : `Master is off for ${person.name}, on all their devices`);
    } catch (err) {
      store.toast(err?.message || 'That could not be changed');
    }
    granting = '';
  }
  const isOwner = $derived(shell.me?.id === 'owner');
  const masterKnown = $derived(!!store.master);

  async function removePerson(person) {
    const question = `Take ${person.name} off the box? Their devices are signed out. Their folder stays, and nobody can open it.`;
    if (!(await ask(question, { yes: `Remove ${person.name}`, danger: true }))) return;
    try {
      await store.adapter.peopleRemove(person.id);
      await shell.loadPeople();
      store.toast(`${person.name} is off the box`);
    } catch (err) {
      store.toast(err?.message || 'They could not be removed');
    }
  }

  async function changePassword(e) {
    e.preventDefault();
    if (changing) return;
    changing = true;
    try {
      await store.adapter.peoplePassword(oldPassword, nextPassword);
      oldPassword = '';
      nextPassword = '';
      store.toast('Password changed');
      await shell.loadPeople();
    } catch (err) {
      store.toast(err?.message || 'The password could not be changed');
    }
    changing = false;
  }
  async function connectAiNow(e) {
    e.preventDefault();
    if (connectingAi) return;
    if (SHOWCASE || store.isDemo || !store.boxUrl) return refused();
    connectingAi = true;
    try {
      const name = aiName.trim() || 'AI';
      const key = await connectAi(store.boxUrl, shell.me?.id || '', aiPassword, name);
      aiKey = { name, key, address: mcpAddress(store.boxUrl) };
      aiPassword = '';
    } catch (err) {
      store.toast(err?.message || 'The AI could not be connected');
    }
    connectingAi = false;
  }
  const current = $derived(SETTING_GROUPS.find((g) => g.id === group));
  const rows = $derived(SETTINGS.filter((s) => s.group === group && (shell.isAdmin || s.where === 'device') && (ringsHere || !ringsPhone(s))));
  const port = $derived(info?.listen?.split(':').pop() || BOX_PORT_FALLBACK);
  const tailscale = $derived(info?.links?.tailscale || null);
  const serveCommand = $derived(`tailscale serve --bg ${port}`);

  const valueOf = (setting) => (setting.where === 'device' ? prefs.get(setting.id) : boxValues[setting.id]);
  const locked = (setting) => setting.where === 'box' && !source;

  async function change(setting, value) {
    if (SHOWCASE) return refused(); // the read-only demo shows the settings but keeps them as they are
    if (setting.where === 'device') {
      prefs.set(setting.id, value);
      if (setting.id === 'storage.fileView') store.setViewMode(value);
      if (ringsPhone(setting)) alerts.sendNotify();
      return;
    }
    const before = boxValues[setting.id];
    boxValues[setting.id] = value;
    try {
      await source.saveSettings({ [setting.id]: value });
    } catch (err) {
      boxValues[setting.id] = before;
      store.toast(err?.message || 'That setting could not be saved');
    }
  }

  /** Keeps a typed number inside the setting's range; an empty field falls back to the default. */
  function changeNumber(setting, raw) {
    const typed = Number(raw);
    const value = raw === '' || Number.isNaN(typed) ? setting.default : Math.min(setting.max, Math.max(setting.min, Math.round(typed)));
    change(setting, value);
  }

  /** The full Tour, through every section this person may open. */
  function showTour() {
    tour.startOverview(shell.sections.filter((s) => !s.app));
  }

  async function copy(text) {
    try {
      await navigator.clipboard.writeText(text);
      copied = text;
      setTimeout(() => (copied = ''), COPIED_MS);
    } catch {
      store.toast('Could not copy. Select the text instead');
    }
  }

  /**
   * Moves the vault to another place. The box restarts there, so this waits for it to
   * answer again before saying it worked.
   */
  async function choosePlace(place) {
    const from = source;
    const opens = place.hasVault ? 'It already holds a Castle vault, which opens as it is.' : 'A new, empty vault is made there.';
    const question = `Keep everything in “${place.name}” from now on? ${opens} Files are not moved: what is in the vault now stays where it is, and choosing that place again brings it back. Castle restarts.`;
    if (!(await ask(question, { yes: 'Use this place' }))) return;
    try {
      await from.storagePlaceChoose(place.id);
    } catch (err) {
      return store.toast(err?.message || 'That place could not be used');
    }
    moving = place.name;
    for (let tries = 0; tries < RESTART_TRIES; tries++) {
      await new Promise((resolve) => setTimeout(resolve, RESTART_POLL_MS));
      try {
        const next = await from.storagePlaces();
        if (!next.places.find((p) => p.id === place.id)?.current) continue;
        storage = next;
        moving = '';
        return store.toast(`Castle now keeps everything in ${place.name}`);
      } catch {
        /* still restarting */
      }
    }
    moving = '';
    store.toast('The box has not come back yet. Check that it is running');
  }

  async function load(from) {
    boxValues = defaultsFor('box');
    info = null;
    localNetwork = null;
    storage = null;
    if (!from) return;
    from.network?.().then((reading) => from === source && (localNetwork = reading.local)).catch(() => {});
    // Older boxes do not know about places; the rest of Settings still loads.
    from.storagePlaces?.().then((places) => from === source && (storage = places)).catch(() => {});
    try {
      const [saved, facts] = await Promise.all([from.settings(), from.boxInfo()]);
      boxValues = { ...defaultsFor('box'), ...saved };
      info = facts;
    } catch (err) {
      store.toast(err?.message || 'Settings could not be read from the box');
    }
  }

  $effect(() => {
    const from = source;
    if (!shell.isAdmin) return; // a member has no box settings to read
    untrack(() => load(from));
  });
</script>

{#snippet command(text)}
  <button
    class="expo t-hover group mt-2 flex w-full items-center gap-3 border border-hairline bg-black/60 px-3 py-2 text-left font-mono text-[12px] text-bridge transition-colors hover:border-bridge/50"
    onclick={() => copy(text)}
    aria-label={`Copy the command: ${text}`}
  >
    <span class="min-w-0 flex-1 truncate">{text}</span>
    {#if copied === text}
      <Check class="h-3.5 w-3.5 shrink-0 text-live" strokeWidth={2} />
    {:else}
      <Copy class="h-3.5 w-3.5 shrink-0 text-text-faint group-hover:text-white" strokeWidth={1.75} />
    {/if}
  </button>
{/snippet}

{#snippet fact(label, value)}
  <div>
    <dt class="micro text-text-faint">{label}</dt>
    <dd class="mt-0.5 break-all text-[13px] text-white">{value}</dd>
  </div>
{/snippet}

<SectionFrame
  title="Settings"
  subtitle={current?.blurb}
  tag={store.isDemo ? 'SAMPLE DATA' : ''}
  items={groups}
  active={group}
  onselect={(id) => (group = id)}
>
  <div class="mx-auto max-w-3xl">
    {#if group === 'people' && accounts}
      <section class="glass mb-4 p-5" aria-label="People on this box">
        <h2 class="text-[15px] font-bold text-white">People on this box</h2>
        <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
          {#if invited}
            You sign in with your Castle account. Your own folder opens only for you. Shared is everyone's.
          {:else}
          Each person signs in with their own name and password, and has a private folder, People/&lt;name&gt;, that only they can open. An
          admin cannot open it either. Shared is everyone's.
          {/if}
          {#if invited}
            <!-- nothing of the box's own storage is theirs to hear about -->
          {:else if masterKnown}
            The rest of the drive, This computer and the bucket are the box's administrative storage: closed to everyone, the Owner
            included, until Master is turned on for a device.
          {:else}
            The rest of the drive is the admins'.
          {/if}
        </p>
        <ul class="mt-3 border border-hairline">
          {#each shell.people as person (person.id)}
            <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
              <div class="min-w-0 flex-1">
                <p class="truncate text-[14px] font-semibold text-white">{person.name}{#if person.id === shell.me?.id}<span class="micro ml-2 text-live">YOU</span>{/if}</p>
                <!-- how someone else signs in and keeps their folder is an admin's to see (the box says it to no one else) -->
                <p class="micro text-text-faint">{person.role.toUpperCase()}{#if shell.isAdmin || person.id === shell.me?.id} · PEOPLE/{person.id.toUpperCase()}{person.sealed ? ' · ENCRYPTED' : ''}{person.firstPassword ? ' · HAS NOT CHOSEN A PASSWORD YET' : ''}{person.hasPassword ? '' : person.door ? ' · CASTLE ACCOUNT' : ' · SIGNS IN WITH THE BOX TOKEN'}{masterKnown && person.master ? ' · MAY USE MASTER' : ''}{/if}</p>
              </div>
              {#if masterKnown && isOwner && person.role === 'admin' && person.id !== 'owner'}
                <button
                  class="micro expo t-hover h-8 shrink-0 border px-3 disabled:opacity-40 {person.master ? 'border-chiral/60 text-chiral hover:bg-chiral hover:text-black' : 'border-hairline text-text-dim hover:border-chiral/60 hover:text-chiral'}"
                  disabled={granting === person.id}
                  aria-pressed={!!person.master}
                  title={person.master ? `Take Master back from ${person.name}` : `Let ${person.name} use Master`}
                  onclick={() => grantMaster(person, !person.master)}
                >{person.master ? 'MASTER: ALLOWED' : 'ALLOW MASTER'}</button>
              {/if}
              {#if shell.isAdmin && person.role !== 'admin' && person.id !== shell.me?.id && person.id !== 'owner'}
                <button class="micro expo t-hover h-8 shrink-0 border border-hairline px-3 text-text-dim hover:border-chiral/60 hover:text-white" aria-expanded={grantsFor === person.id} onclick={() => (grantsFor = grantsFor === person.id ? '' : person.id)}>PERMISSIONS</button>
              {/if}
              {#if shell.isAdmin && person.id !== shell.me?.id && person.id !== 'owner'}
                <button class="micro expo t-hover h-8 shrink-0 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400" onclick={() => removePerson(person)}>REMOVE</button>
              {/if}
            </li>
            {#if grantsFor === person.id}
              <li class="border-b border-hairline-faint px-3 py-2.5 last:border-0">
                <GrantsEditor personId={person.id} name={person.name} onclose={() => (grantsFor = '')} />
              </li>
            {/if}
          {/each}
        </ul>
        {#if shell.isAdmin}
          <form class="mt-4 grid gap-2 sm:grid-cols-[1fr_1fr_auto_auto]" onsubmit={addPerson}>
            <input bind:value={newName} placeholder="Their name" autocomplete="off" class="expo h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
            <input bind:value={newPassword} type="password" placeholder="A first password (8+)" autocomplete="new-password" class="expo h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
            <select bind:value={newRole} class="h-10 border border-hairline bg-panel-solid px-2 text-[13px] text-white">
              <option value="member">Member</option>
              <option value="admin">Admin</option>
            </select>
            <button type="submit" disabled={adding || !newName.trim() || newPassword.length < 8} class="micro expo t-hover h-10 bg-chiral px-4 font-bold text-black disabled:opacity-40">{adding ? 'ADDING' : 'ADD'}</button>
          </form>
          <p class="mt-2 text-[12px] text-text-dim">Give them the name and this temporary password. When they first sign in they choose their own, which encrypts their folder with a key only they hold, and they get a recovery key to write down. Nobody, an admin included, can change someone else's password or open their folder.</p>
        {/if}
      </section>
      {#if shell.isAdmin}
        <InvitesPanel />
        {#if door.on}
          <AppsPanel />
          <PagePanel />
        {/if}
      {/if}
      {#if store.master?.may && !store.master.always}
        <section class="glass mb-4 p-5" aria-label="Master">
          <h2 class="text-[15px] font-bold text-white">Master</h2>
          <p class="mb-3 mt-1 text-[13px] leading-relaxed text-text-dim">
            Off, this device shows only your own files and what is shared with you. On, it also shows the box's administrative storage: the
            rest of the vault, This computer and the bucket. It is turned on with your password, for this device only, and turns itself off
            after 12 hours, when you sign out, or when the box restarts. {isOwner ? 'The Owner always may; you choose who else may, in the list above.' : 'The Owner allowed it for your account and can take it back.'}
          </p>
          <MasterSwitch />
        </section>
      {/if}
      {#if !invited}
      <section class="glass mb-4 p-5" aria-label="Private spaces">
        <h2 class="text-[15px] font-bold text-white">Private spaces</h2>
        <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
          Create a folder {spaceWhere} and choose who can open it. Only its members can open it, not even a Castle admin who is not one of them. Its managers decide who is a member: you, for a space you make.
        </p>
        {#if spaces.length}
          <ul class="mt-3 border border-hairline">
            {#each spaces as space (space.id)}
              <li class="border-b border-hairline-faint px-3 py-2.5 last:border-0">
                <div class="flex items-center gap-3">
                  <p class="min-w-0 flex-1 truncate text-[14px] font-semibold text-white">{space.name} <span class="micro text-text-faint">SPACES/{space.id.toUpperCase()}</span></p>
                  {#if space.madeBy === shell.me?.id}
                    <button class="micro expo t-hover h-8 shrink-0 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400" onclick={() => deleteSpace(space)}>DELETE</button>
                  {/if}
                </div>
                <div class="mt-2 flex flex-wrap gap-1.5">
                  {#each shell.people as person (person.id)}
                    {@const inIt = space.members.includes(person.id)}
                    <button
                      class="micro h-7 border px-2 {inIt ? 'border-chiral/60 text-chiral' : 'border-hairline text-text-faint'} disabled:opacity-60"
                      disabled={!manages(space) || managersOf(space).includes(person.id)}
                      onclick={() => toggleMember(space, person.id)}
                      aria-pressed={inIt}
                      title={managersOf(space).includes(person.id) ? 'Manages it: always a member' : !manages(space) ? (inIt ? 'A member' : 'Not a member') : inIt ? `Take ${person.name} out` : `Add ${person.name}`}
                    >{person.name.toUpperCase()}</button>
                  {/each}
                </div>
              </li>
            {/each}
          </ul>
        {/if}
        <form class="mt-3 space-y-2" onsubmit={makeSpace}>
          <input bind:value={spaceName} aria-label="Space name" placeholder="Space name, e.g. Design Team, Book Club or Family" class="expo h-10 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
          <div class="flex flex-wrap gap-1.5">
            {#each shell.people.filter((p) => p.id !== shell.me?.id) as person (person.id)}
              <label class="micro flex h-8 cursor-pointer items-center gap-1.5 border px-2 {spaceMembers[person.id] ? 'border-chiral/60 text-chiral' : 'border-hairline text-text-dim'}">
                <input type="checkbox" class="hidden" bind:checked={spaceMembers[person.id]} />{person.name.toUpperCase()}
              </label>
            {/each}
          </div>
          <button type="submit" disabled={makingSpace || !spaceName.trim()} class="micro expo t-hover h-10 border border-chiral/60 px-4 font-bold text-chiral hover:bg-chiral hover:text-black disabled:opacity-40">{makingSpace ? 'MAKING' : 'CREATE PRIVATE SPACE'}</button>
        </form>
      </section>
      <section class="glass mb-4 p-5" aria-label="Your share links">
        <h2 class="text-[15px] font-bold text-white">Your share links</h2>
        <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
          A share link opens one file for anyone who has it and can reach this box. Make one from a file's menu in Storage (right-click or
          long-press). Files in your encrypted private space cannot be shared this way.
        </p>
        {#if links.length}
          <ul class="mt-3 border border-hairline">
            {#each links as link (link.hint + link.id)}
              <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2 last:border-0">
                <p class="min-w-0 flex-1 truncate text-[13px] text-white">{link.id}</p>
                <button class="micro expo t-hover h-8 shrink-0 border border-hairline px-3 text-text-dim hover:text-white" onclick={() => endLink(link)}>END</button>
              </li>
            {/each}
          </ul>
        {:else}
          <p class="micro mt-3 text-text-faint">NONE</p>
        {/if}
      </section>
      <section class="glass mb-4 p-5" aria-label="Your password">
        <h2 class="text-[15px] font-bold text-white">Your password</h2>
        <p class="mt-1 text-[13px] text-text-dim">{shell.me?.hasPassword ? 'Change it here. You need the one you have now.' : 'You sign in with the box token. A password lets you sign in by name on a new device too.'}</p>
        <form class="mt-3 grid gap-2 sm:grid-cols-[1fr_1fr_auto]" onsubmit={changePassword}>
          {#if shell.me?.hasPassword}
            <input bind:value={oldPassword} type="password" placeholder="Current password" autocomplete="current-password" class="expo h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
          {/if}
          <input bind:value={nextPassword} type="password" placeholder="New password (8+)" autocomplete="new-password" class="expo h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
          <button type="submit" disabled={changing || nextPassword.length < 8} class="micro expo t-hover h-10 border border-chiral/60 px-4 font-bold text-chiral hover:bg-chiral hover:text-black disabled:opacity-40">{changing ? 'SAVING' : 'SAVE'}</button>
        </form>
      </section>
      {/if}
      <SealPanel />
      {#if shell.me?.hasPassword}
        <section class="glass mb-4 p-5" aria-label="Connect an AI">
          <h2 class="text-[15px] font-bold text-white">Connect an AI</h2>
          <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
            Lets an AI assistant read Castle with your rights: your folders, your calendar{shell.isAdmin ? ", the box's drives and its health" : ''}. It cannot change anything. It gets a key of its own, which you can end any time under Security, like a device.
          </p>
          {#if aiKey}
            <p class="micro mt-4 text-text-faint">ADDRESS</p>
            {@render command(aiKey.address)}
            <p class="micro mt-3 text-text-faint">KEY FOR {aiKey.name.toUpperCase()} · SHOWN ONCE, COPY IT NOW</p>
            {@render command(`Bearer ${aiKey.key}`)}
            <p class="micro mt-3 text-text-faint">FOR CLAUDE CODE, ONE LINE</p>
            {@render command(`claude mcp add --transport http castle ${aiKey.address} --header "Authorization: Bearer ${aiKey.key}"`)}
            <p class="mt-3 text-[13px] text-text-dim">Other assistants: add an MCP server over HTTP with that address, and send the key as the Authorization header.</p>
            <button type="button" onclick={() => (aiKey = null)} class="micro expo t-hover mt-3 h-9 border border-hairline px-4 font-bold text-text-dim hover:text-white">DONE</button>
          {:else}
            <form class="mt-3 grid gap-2 sm:grid-cols-[1fr_1fr_auto]" onsubmit={connectAiNow}>
              <input bind:value={aiName} maxlength="40" placeholder="Which AI (e.g. Claude)" aria-label="Which AI" class="expo h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
              <input bind:value={aiPassword} type="password" placeholder="Your password" autocomplete="current-password" aria-label="Your password" class="expo h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
              <button type="submit" disabled={connectingAi || !aiPassword} class="micro expo t-hover h-10 border border-chiral/60 px-4 font-bold text-chiral hover:bg-chiral hover:text-black disabled:opacity-40">{connectingAi ? 'CONNECTING' : 'CONNECT'}</button>
            </form>
          {/if}
        </section>
      {/if}
    {/if}
    {#if !shell.isAdmin && group === 'people'}
      <!-- a member's Settings: their account (above), their own devices that come in through
           castle.dogs.red, and this device's look; nothing of the box's -->
      {#if !store.isDemo && store.boxUrl}
        <section class="mt-6">
          <h2 class="micro mb-3 text-text-faint">THROUGH CASTLE.DOGS.RED</h2>
          <DoorAccessView />
        </section>
      {/if}
    {:else if group === 'addons'}
      <AddonsView />
    {:else if group === 'live'}
      <LiveUpdatesView />
    {:else if group === 'notifications'}
      <NotificationsPanel />
    {:else if group === 'connections'}
      <section class="glass mb-4 p-5">
        <h2 class="text-[15px] font-bold text-white">Where the box answers</h2>
        {#if store.boxUrl}
          <p class="mt-2 text-[13px] text-text-dim">Connected address</p>
          <p class="mt-1 break-all text-[14px] text-white">{store.boxUrl}</p>
          <button class="mt-2 text-[13px] text-bridge underline" onclick={() => copy(store.boxUrl)}>{copied === store.boxUrl ? 'Copied' : 'Copy address'}</button>
        {/if}
        {#if localNetwork?.address}
          <p class="mt-3 text-[13px] text-text-dim">Home-network IP: <span class="text-white">{localNetwork.address}</span> · {localNetwork.adapter}</p>
        {/if}
        {#if info}
          <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
            {#if info.loopback}
              Castle listens on <span class="text-white">{info.listen}</span> inside the box. Direct home-network access to this port is off, so the local scan cannot find it.
              A configured tunnel can still reach Castle. Tailscale addresses require Tailscale on your phone, including at home.
            {:else}
              On <span class="text-white">{info.listen}</span>, which other machines on the network can reach, without encryption. Use it only on a network you trust.
            {/if}
          </p>
        {:else}
          <p class="mt-2 text-[13px] text-text-dim">Connect to a box to see how it is reached.</p>
        {/if}
      </section>

      <section class="glass mb-4 p-5">
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="flex-1 text-[15px] font-bold text-white">Tailscale</h2>
          {#if tailscale}
            <p class="micro flex items-center gap-2 {tailscale.state === TAILSCALE_RUNNING ? 'text-live' : 'text-text-faint'}" role="status">
              <span class="h-2 w-2 rounded-full bg-current"></span>
              {!tailscale.installed ? 'NOT INSTALLED ON THE BOX' : tailscale.state === TAILSCALE_RUNNING ? 'CONNECTED' : tailscale.state ? tailscale.state.toUpperCase() : 'INSTALLED'}
            </p>
          {/if}
        </div>
        <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
          Tailscale gives each of your devices a private address that only your other devices can reach, wherever they are. Nothing is
          opened on your router. It is free for personal use and built on WireGuard.
        </p>
        {#if tailscale?.state === TAILSCALE_RUNNING}
          <dl class="mt-4 grid gap-3 sm:grid-cols-2">
            {@render fact('THIS BOX IS', tailscale.name || 'unnamed')}
            {@render fact('PRIVATE ADDRESS', tailscale.addresses.join(', ') || 'unknown')}
          </dl>
        {/if}
        <ol class="mt-4 space-y-4 text-[13px] leading-relaxed text-text-dim">
          <li>
            <span class="text-white">1. Put Tailscale on the box's machine.</span> Install it from tailscale.com, then sign in. Signing in creates your private network.
            {@render command('tailscale up')}
          </li>
          <li>
            <span class="text-white">2. Put Tailscale on your phone and laptop</span> and sign in with the same account. They can now see the box's machine.
          </li>
          <li>
            <span class="text-white">3. Share Castle to those devices.</span> Run this on the box's machine and open the https address it prints. The first time, Tailscale asks you to turn on HTTPS certificates for your account.
            {@render command(serveCommand)}
          </li>
        </ol>
        <p class="mt-4 flex gap-2 text-[12px] leading-relaxed text-text-dim">
          <Info class="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-faint" strokeWidth={1.75} />
          <span>Castle does not run these for you yet. Once shared, any of your Tailscale devices that has the box token can use everything, including Automation Stable and Arcade's Play.</span>
        </p>
      </section>

      <section class="glass mb-4 p-5">
        <div class="flex flex-wrap items-center gap-3">
          <h2 class="flex-1 text-[15px] font-bold text-white">WireGuard</h2>
          {#if info}
            <p class="micro text-text-faint">{info.links.wireguardInstalled ? 'INSTALLED ON THE BOX' : 'NOT INSTALLED ON THE BOX'}</p>
          {/if}
        </div>
        <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
          The same encryption without Tailscale's account and coordination. You set it up by hand: each device gets a key pair, the box
          lists every device as a peer, and your router forwards one port to the box. It suits a backup way in. Castle does not write
          that configuration for you yet.
        </p>
      </section>
    {:else if group === 'box' && info}
      <section class="glass mb-4 p-5">
        <h2 class="text-[15px] font-bold text-white">How this box was started</h2>
        <dl class="mt-3 grid gap-3 sm:grid-cols-2">
          {@render fact('VERSION', info.version)}
          {@render fact('ANSWERS ON', info.listen)}
          {@render fact('AUTOMATION STABLE', info.clones ? 'On: a Clonewars folder was given' : 'Off: start with --clonewars')}
          {@render fact('ARCADE', info.arcade ? 'On: a games folder was given' : 'Off: start with --arcade')}
        </dl>
        <p class="mt-3 text-[12px] leading-relaxed text-text-dim">
          These are chosen when the box starts, not from this screen: a web page should not be able to point the box at a new folder of programs to run.
        </p>
      </section>
    {:else if group === 'storage'}
      {#if hostsHere && isOwner}
        <section class="glass mb-4 flex items-center gap-4 p-5" aria-label="Castle setup">
          <div class="min-w-0 flex-1">
            <h2 class="text-[15px] font-bold text-white">Castle setup</h2>
            <p class="mt-1 text-[13px] text-text-dim">Storage, what Castle may touch, checks.</p>
          </div>
          <button class="micro expo t-hover shrink-0 border border-chiral/60 px-3 py-2 font-bold text-chiral hover:bg-chiral hover:text-black" onclick={() => (setupOpen = true)}>OPEN</button>
        </section>
        <section class="glass mb-4 p-5" aria-label="This computer hosts the castle">
          <HostHealth onwayin={() => (wayInOpen = true)} />
          <div class="mt-3 flex flex-wrap gap-2">
            <button class="micro expo t-hover border border-hairline px-3 py-2 text-text-dim hover:text-white" onclick={() => (wayInOpen = true)}>BACKUP WAY IN</button>
            <button class="micro expo t-hover border border-hairline px-3 py-2 text-text-dim hover:text-white" onclick={stopHosting} disabled={stopping}>{stopping ? 'STOPPING…' : 'STOP HOSTING'}</button>
          </div>
        </section>
      {/if}
      <StorageRootPanel from={source} />
      {#if storage}
      <section class="glass mb-4 p-5">
        <h2 class="flex items-center gap-2 text-[15px] font-bold text-white"><HardDrive class="h-4 w-4 text-chiral" />Where the vault lives</h2>
        <p class="mt-1 break-all font-mono text-[12px] text-bridge">{storage.current}</p>
        <p class="mt-2 text-[12px] leading-relaxed text-text-dim">
          Castle's own state, everyone's Private space and the shared spaces. Once a storage root is chosen (above), everyone's folders and Shared live there instead.
        </p>
        {#if storage.missing}
          <p class="mt-2 text-[13px] leading-relaxed text-bridge">The place chosen before, “{storage.missing}”, was not there when the box started (is the drive plugged in?), so it is using the folder above. Plug the drive in and restart the box, or choose a place below.</p>
        {/if}
        {#if moving}
          <p class="micro mt-4 flex items-center gap-2 text-text-dim" aria-live="polite"><LoaderCircle class="h-3.5 w-3.5 animate-spin" />CASTLE IS RESTARTING ON {moving.toUpperCase()}</p>
        {:else if storage.canChoose}
          <ul class="mt-4 grid gap-2">
            {#each storage.places as place (place.id)}
              <li class="flex flex-wrap items-center gap-x-4 gap-y-2 border px-3 py-2.5 {place.current ? 'border-chiral/50' : 'border-hairline'}">
                <div class="min-w-[12rem] flex-1">
                  <p class="text-[14px] font-semibold text-white">{place.name}{#if place.hasVault && !place.current}<span class="micro ml-2 text-text-faint">HAS A VAULT</span>{/if}</p>
                  <p class="break-all font-mono text-[11px] text-text-faint">{place.path}</p>
                  <p class="micro mt-1 text-text-dim">{fmtSize(place.free)} FREE OF {fmtSize(place.total)}</p>
                </div>
                {#if place.current}
                  <span class="micro flex items-center gap-1.5 text-chiral"><Check class="h-3.5 w-3.5" />IN USE</span>
                {:else}
                  <button class="micro expo t-hover shrink-0 border border-chiral/60 px-3 py-2 font-bold text-chiral transition-colors hover:bg-chiral hover:text-black" onclick={() => choosePlace(place)}>USE THIS PLACE</button>
                {/if}
              </li>
            {/each}
          </ul>
          <p class="mt-3 text-[12px] leading-relaxed text-text-dim">
            Each drive given to the box is a place. Choosing one restarts Castle with its vault there; nothing is moved or deleted (the storage root stays where it is), and every device stays connected. To add a drive, name it in the box's .env file (docker-box.env.example shows how).
          </p>
        {:else}
          <p class="mt-3 text-[12px] leading-relaxed text-text-dim">
            This box was started on that folder and cannot change it from here. Castle in Docker can: give it drives in its .env file and they are listed here. The desktop app's vault is set in its box.json.
          </p>
        {/if}
      </section>
      {/if}
    {:else if group === 'look'}
      {@const theme = currentTheme()}
      {@const colors = themeColors()}
      {@const changed = customColors()}
      <section class="glass mb-4 p-4" aria-label="Theme">
        <div class="flex flex-wrap items-baseline gap-x-3">
          <p class="text-[14px] font-semibold text-white">Theme</p>
          <p class="micro text-bridge">THIS DEVICE</p>
        </div>
        <p class="mt-0.5 text-[12px] leading-relaxed text-text-dim">Pick one, then change any of its colours. The whole app follows at once.</p>
        <div class="mt-3 grid grid-cols-2 gap-2 sm:grid-cols-4 xl:grid-cols-7" role="radiogroup" aria-label="Ready-made themes">
          {#each THEMES as t (t.id)}
            {@const on = t.id === theme.id}
            <button
              class="expo t-hover flex flex-col gap-2 border p-2.5 text-left transition-colors {on ? 'border-chiral' : 'border-hairline hover:border-white/25'}"
              style="background: {t.colors.ground}"
              role="radio"
              aria-checked={on}
              onclick={() => pickTheme(t.id)}
            >
              <span class="flex gap-1" aria-hidden="true">
                <span class="h-4 w-4 rounded-full" style="background: {t.colors.accent}"></span>
                <span class="h-4 w-4 rounded-full" style="background: {t.colors.second}"></span>
                <span class="h-4 w-4 rounded-full border border-white/15" style="background: {t.colors.panel}"></span>
              </span>
              <span class="micro text-white">{t.name.toUpperCase()}{on && Object.keys(changed).length ? ' · CHANGED' : ''}</span>
            </button>
          {/each}
        </div>
        <ul class="mt-3 grid gap-2 sm:grid-cols-2">
          {#each COLOR_PARTS as part (part.id)}
            <li class="flex items-center gap-3 border border-hairline p-2.5">
              <input
                type="color"
                class="h-9 w-12 shrink-0 cursor-pointer border border-hairline bg-transparent p-0.5"
                value={colors[part.id]}
                oninput={(e) => setColor(part.id, e.currentTarget.value)}
                aria-label={part.label}
              />
              <div class="min-w-0 flex-1">
                <p class="text-[13px] font-semibold text-white">{part.label}</p>
                <p class="truncate text-[11px] text-text-faint">{part.help}</p>
              </div>
              {#if changed[part.id]}
                <button class="micro expo t-hover shrink-0 px-2 py-1 text-text-dim hover:text-white" onclick={() => setColor(part.id, null)} title="Back to {theme.name}'s own colour">RESET</button>
              {/if}
            </li>
          {/each}
        </ul>
      </section>
      <section class="glass mb-4 flex flex-wrap items-center gap-x-4 gap-y-3 p-4">
        <div class="min-w-[12rem] flex-1">
          <p class="text-[14px] font-semibold text-white">The Tour</p>
          <p class="mt-0.5 text-[12px] leading-relaxed text-text-dim">A short walk through every section you can open. It only ever starts from here or the person menu. A new account is shown each section's own pop-ups once; skipping one ends them all, on every device.</p>
        </div>
        <button class="micro expo t-hover shrink-0 border border-chiral/60 px-3 py-2 font-bold text-chiral transition-colors hover:bg-chiral hover:text-black" onclick={showTour}>
          TAKE THE TOUR
        </button>
      </section>
    {/if}

    {#if group === 'notifications' && ringsHere}
      <section class="glass mb-6 p-5">
        <h2 class="text-[15px] font-bold text-white">Where these ring</h2>
        <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
          {alerts.onPhone
            ? 'On this phone, through the Castle app, even when it is closed. Sign-ins have their own kind in the phone\'s settings and ring one by one.'
            : 'On the phone where you set them, in the Castle app. Open Settings > Notifications there; this device keeps its own copy.'}
          Email and text come later.
        </p>
      </section>
    {/if}

    {#if group === 'updates' && shell.isAdmin && source}
      <section class="glass mb-4 flex flex-wrap items-center gap-x-4 gap-y-3 p-4">
        <div class="min-w-[12rem] flex-1">
          <p class="text-[14px] font-semibold text-white">Box OS updates (explicit only)</p>
          <p class="mt-0.5 text-[12px] leading-relaxed text-text-dim">Inspect pending Linux and package patches, read changelogs, and install updates only when you explicitly say so.</p>
        </div>
        <button class="micro expo t-hover shrink-0 border border-chiral/60 px-3 py-2 font-bold text-chiral transition-colors hover:bg-chiral hover:text-black" onclick={() => shell.openWith('home', { view: 'updates' })}>
          OPEN UPDATES
        </button>
      </section>
    {/if}

    <ul class="space-y-3">
      {#each rows as setting (setting.id)}
        {@const value = valueOf(setting)}
        {@const off = locked(setting)}
        <li class="glass p-4 {off ? 'opacity-50' : ''}">
          <div class="flex flex-wrap items-start gap-x-4 gap-y-3">
            <div class="min-w-[12rem] flex-1">
              <p class="text-[14px] font-semibold text-white">{setting.label}</p>
              <p class="mt-0.5 text-[12px] leading-relaxed text-text-dim">{setting.help}</p>
              <p class="micro mt-2 flex flex-wrap gap-x-3 gap-y-1">
                <span class={setting.where === 'device' ? 'text-bridge' : 'text-chiral'}>{setting.where === 'device' ? 'THIS DEVICE' : 'ON THE BOX'}</span>
                {#if !setting.live}<span class="text-text-faint">SAVED · NOT ACTIVE YET</span>{/if}
              </p>
            </div>

            {#if setting.type === 'toggle'}
              <button
                role="switch"
                aria-checked={!!value}
                aria-label={setting.label}
                disabled={off}
                onclick={() => change(setting, !value)}
                class="expo t-hover relative h-7 w-12 shrink-0 border transition-colors {value ? 'border-chiral bg-chiral-dim' : 'border-hairline bg-white/[0.03]'}"
              >
                <span class="expo t-ui absolute top-1/2 h-4 w-4 -translate-y-1/2 transition-all {value ? 'left-[26px] bg-chiral' : 'left-1 bg-text-faint'}"></span>
              </button>
            {:else if setting.type === 'choice'}
              <div class="flex shrink-0 flex-wrap border border-hairline" role="radiogroup" aria-label={setting.label}>
                {#each setting.options as option (option.value)}
                  <button
                    role="radio"
                    aria-checked={value === option.value}
                    disabled={off}
                    onclick={() => change(setting, option.value)}
                    class="expo t-hover micro px-3 py-2 transition-colors {value === option.value ? 'bg-chiral font-bold text-black' : 'text-text-dim hover:text-white'}"
                  >
                    {option.label}
                  </button>
                {/each}
              </div>
            {:else if setting.type === 'number'}
              <label class="flex shrink-0 items-center gap-2">
                <input
                  type="number"
                  min={setting.min}
                  max={setting.max}
                  {value}
                  disabled={off}
                  aria-label={setting.label}
                  onchange={(e) => (SHOWCASE ? ((e.currentTarget.value = value ?? ""), refused()) : changeNumber(setting, e.currentTarget.value))}
                  class="h-9 w-24 border border-hairline bg-white/[0.03] px-2 text-right text-[14px] tabular-nums text-white focus:border-chiral/60 focus:outline-none"
                />
                <span class="micro w-14 text-text-faint">{setting.unit}</span>
              </label>
            {:else}
              <input
                type="text"
                {value}
                disabled={off}
                placeholder={setting.placeholder || ''}
                aria-label={setting.label}
                autocomplete="off"
                spellcheck="false"
                onchange={(e) => (SHOWCASE ? ((e.currentTarget.value = value ?? ""), refused()) : change(setting, e.currentTarget.value.trim()))}
                class="h-9 w-full border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none sm:w-64"
              />
            {/if}
          </div>
        </li>
      {/each}
    </ul>

    {#if !source && rows.some((s) => s.where === 'box')}
      <p class="mt-4 text-[12px] text-text-dim">
        Settings marked ON THE BOX need a box. Connect to one from Storage, or try them in the <a class="text-bridge underline" href="/demo">demo</a>.
      </p>
    {/if}

    <!-- On a phone the sticker ends the list. Wider, it is pinned to the corner (below), and
         this room under the last setting keeps it from covering anything. -->
    <a class="expo t-hover mx-auto mt-8 block w-fit opacity-90 transition-opacity hover:opacity-100 md:hidden" href="https://wearedogs.net" target="_blank" rel="noreferrer">
      <img src={madeByDogs} alt="This product was made by DOGS" width="360" height="119" class="h-auto w-[180px]" />
    </a>
    <div class="hidden h-24 md:block" aria-hidden="true"></div>
  </div>
</SectionFrame>

{#if wayInOpen}
  <div class="fixed inset-0 z-50 overflow-y-auto bg-void px-4 py-10">
    <div class="mx-auto w-full max-w-md">
      <h2 class="mb-5 text-[19px] font-bold text-white">Backup way in</h2>
      <BackupWayIn nextLabel="Close" onnext={() => (wayInOpen = false)} />
    </div>
  </div>
{/if}

{#if setupOpen}
  <div class="fixed inset-0 z-50 overflow-y-auto bg-void px-4 py-10">
    <UseThisCastle mode="settings" onclose={() => (setupOpen = false)} ondone={() => (setupOpen = false)} />
  </div>
{/if}

<!-- Wider screens: the sticker is pinned to the bottom right corner and stays there while the page scrolls. -->
<a class="expo t-hover fixed bottom-[calc(var(--strip)+1rem)] right-4 z-10 hidden opacity-90 transition-opacity hover:opacity-100 md:block" href="https://wearedogs.net" target="_blank" rel="noreferrer">
  <img src={madeByDogs} alt="This product was made by DOGS" width="360" height="119" class="h-auto w-[200px]" />
</a>
