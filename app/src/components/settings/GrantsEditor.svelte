<!-- GrantsEditor: what one person may open in this castle (lib/grants.js), for an admin at
     home. Storage (Shared, their own folder, any other folders), the sections of the app, and
     the apps on the box. Also used to pick what an invite gives (no `personId`: it hands the
     choice back through `onchange` instead of saving). The box enforces all of it; a change
     takes effect on the person's next call, and nobody is signed out. -->
<script>
  import { onMount, untrack } from 'svelte';
  import { LoaderCircle, Plus, X, ShieldAlert } from '@lucide/svelte';
  import { SECTIONS } from '../../lib/sections.js';
  import { cleanGrants, presetOf, presetGrants, PRESETS, MEMBER_SECTIONS, withApp, appKey } from '../../lib/grants.js';
  import { door } from '../../lib/door.svelte.js';
  import { store } from '../../lib/store.svelte.js';

  /**
   * personId: whose grants to load and save (the person's id on this box). name: for the words.
   * grants: a starting point (skips loading). onclose: after Save or Cancel. onchange: an
   * invite's editor gets each change here and has no Save of its own.
   */
  let { personId = '', name = '', grants = null, onclose = () => {}, onchange = null } = $props();

  const MODE_WORDS = { none: 'No access', read: 'Look', write: 'Look and change' };
  const MODES = ['none', 'read', 'write'];

  // Read once: the editor is opened for one person, and keeps its own copy from then on.
  const start = untrack(() => ({ grants, personId }));
  let g = $state(cleanGrants(start.grants));
  let loading = $state(!start.grants && !!start.personId);
  let saving = $state(false);
  let error = $state('');
  let newFolder = $state('');
  let newMode = $state('read');

  const preset = $derived(presetOf(g));
  // An owner-only app (Money24) is never given to anyone: the Owner has every app already.
  const apps = $derived(door.registry.filter((a) => !a.ownerOnly));
  // Sections as the wheel names them: the ones the box serves a member (each keeps to the
  // person asking). The Owner's own (Security, the Stable, Network, ...) are no one else's.
  const offered = SECTIONS.filter((s) => MEMBER_SECTIONS.includes(s.id));

  onMount(async () => {
    if (!loading) return;
    try {
      g = cleanGrants(await store.adapter.personGrants(personId));
    } catch (err) {
      error = err?.message || 'Their permissions could not be read';
    }
    loading = false;
  });

  function changed(next) {
    g = cleanGrants(next);
    onchange?.(g);
  }

  const setMode = (part, mode) => changed({ ...g, storage: { ...g.storage, [part]: mode } });
  const toggle = (key) => changed(withApp(g, key, !g.apps.includes(key)));

  function addFolder() {
    const path = newFolder.trim();
    if (!path) return;
    changed({ ...g, storage: { ...g.storage, folders: [...g.storage.folders.filter((f) => f.path !== path), { path, mode: newMode }] } });
    newFolder = '';
  }

  const dropFolder = (path) => changed({ ...g, storage: { ...g.storage, folders: g.storage.folders.filter((f) => f.path !== path) } });

  async function save() {
    saving = true;
    error = '';
    try {
      await store.adapter.setPersonGrants(personId, cleanGrants(g));
      store.toast(`${name || 'Their'} permissions are saved. They apply from their next step.`);
      door.load();
      onclose();
    } catch (err) {
      error = err?.message || 'The permissions could not be saved';
    }
    saving = false;
  }
</script>

<div class="border border-hairline bg-black/30 p-4" aria-label={name ? `What ${name} may open` : 'What they may open'}>
  {#if loading}
    <p class="flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle size={14} class="animate-spin" /> Reading their permissions…</p>
  {:else}
    <div class="flex flex-wrap gap-2" role="group" aria-label="Ready-made">
      {#each PRESETS as p (p.id)}
        <button type="button" class="micro expo t-hover h-8 border px-3 {preset === p.id ? 'border-chiral/70 text-chiral' : 'border-hairline text-text-dim hover:text-white'}" aria-pressed={preset === p.id} title={p.about} onclick={() => changed(presetGrants(p.id))}>{p.label.toUpperCase()}</button>
      {/each}
      {#if preset === 'custom'}<span class="micro self-center text-text-faint">CUSTOM</span>{/if}
    </div>

    <h4 class="micro mt-4 text-text-faint">STORAGE</h4>
    <div class="mt-2 grid gap-2 sm:grid-cols-2">
      <label class="grid gap-1">
        <span class="text-[13px] text-white">Shared</span>
        <select value={g.storage.shared} onchange={(e) => setMode('shared', e.currentTarget.value)} class="h-9 border border-hairline bg-panel-solid px-2 text-[13px] text-white">
          {#each MODES as m (m)}<option value={m}>{MODE_WORDS[m]}</option>{/each}
        </select>
      </label>
      <label class="grid gap-1">
        <span class="text-[13px] text-white">A folder of their own</span>
        <select value={g.storage.home} onchange={(e) => setMode('home', e.currentTarget.value)} class="h-9 border border-hairline bg-panel-solid px-2 text-[13px] text-white">
          {#each MODES as m (m)}<option value={m}>{MODE_WORDS[m]}</option>{/each}
        </select>
      </label>
    </div>
    {#if g.storage.folders.length}
      <ul class="mt-2 border border-hairline-faint">
        {#each g.storage.folders as folder (folder.path)}
          <li class="flex items-center gap-2 border-b border-hairline-faint px-2 py-1.5 last:border-0">
            <span class="min-w-0 flex-1 truncate text-[13px] text-white">{folder.path}</span>
            <span class="micro text-text-faint">{MODE_WORDS[folder.mode].toUpperCase()}</span>
            <button type="button" class="expo t-hover p-1 text-text-faint hover:text-red-400" onclick={() => dropFolder(folder.path)} aria-label="Take back {folder.path}"><X size={14} /></button>
          </li>
        {/each}
      </ul>
    {/if}
    <div class="mt-2 grid grid-cols-[1fr_auto_auto] gap-2">
      <input
        bind:value={newFolder}
        maxlength="512"
        placeholder="Another folder, e.g. Media/Films"
        aria-label="Another folder"
        class="h-9 min-w-0 border border-hairline bg-white/[0.03] px-2 text-[13px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none"
        onkeydown={(e) => {
          if (e.key === 'Enter') {
            e.preventDefault();
            addFolder();
          }
        }}
      />
      <select bind:value={newMode} class="h-9 border border-hairline bg-panel-solid px-2 text-[13px] text-white" aria-label="What they may do there">
        <option value="read">{MODE_WORDS.read}</option>
        <option value="write">{MODE_WORDS.write}</option>
      </select>
      <button type="button" disabled={!newFolder.trim()} onclick={addFolder} class="micro expo t-hover flex h-9 items-center gap-1 border border-hairline px-3 text-text-dim hover:text-white disabled:opacity-40"><Plus size={13} /> ADD</button>
    </div>
    <p class="mt-1.5 text-[12px] leading-relaxed text-text-dim">“Look and change” is adding, renaming, moving and deleting. Nobody opens anyone else's own folder.</p>

    <h4 class="micro mt-4 text-text-faint">PARTS OF CASTLE</h4>
    <p class="mt-1 text-[12px] leading-relaxed text-text-dim">Each shows only their own, except Theater: every library not set to Admins.</p>
    <div class="mt-2 grid grid-cols-2 gap-x-3 gap-y-1.5 sm:grid-cols-3">
      {#each offered as section (section.id)}
        <label class="flex items-center gap-2 text-[13px] text-white">
          <input type="checkbox" checked={g.apps.includes(section.id)} onchange={() => toggle(section.id)} class="accent-[var(--color-chiral)]" />
          <span class="truncate">{section.label}</span>
        </label>
      {/each}
    </div>

    {#if apps.length}
      <h4 class="micro mt-4 text-text-faint">APPS ON THIS CASTLE</h4>
      <div class="mt-2 grid gap-1.5">
        {#each apps as app (app.id)}
          <label class="flex items-center gap-2 text-[13px] text-white">
            <input type="checkbox" checked={g.apps.includes(appKey(app.id))} onchange={() => toggle(appKey(app.id))} class="accent-[var(--color-chiral)]" />
            <span>{app.title || app.id}</span>
            {#if app.sensitive}<span class="micro flex items-center gap-1 text-chiral" title="Each new device must also be approved here before it can open it"><ShieldAlert size={12} /> EACH DEVICE APPROVED</span>{/if}
          </label>
        {/each}
      </div>
    {/if}

    {#if error}<p class="mt-3 text-[13px] text-red-400" role="alert">{error}</p>{/if}
    {#if !onchange}
      <div class="mt-4 flex justify-end gap-2">
        <button type="button" class="micro expo t-hover h-9 px-3 text-text-faint hover:text-white" onclick={onclose}>CANCEL</button>
        <button type="button" class="micro expo t-hover h-9 bg-chiral px-4 font-bold text-black disabled:opacity-40" disabled={saving} onclick={save}>{saving ? 'SAVING' : 'SAVE'}</button>
      </div>
    {/if}
  {/if}
</div>
