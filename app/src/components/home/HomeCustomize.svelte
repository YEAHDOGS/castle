<script>
  import { onMount } from 'svelte';
  import { ArrowDown, ArrowUp, ChevronLeft, ChevronRight, Folder, Image, X } from '@lucide/svelte';
  import { backStep } from '../../lib/back.js';
  import { MAX_ALBUMS } from '../../lib/home-prefs.js';
  import { pictureChoices } from '../../lib/home-prefs-media.js';

  let { picker = $bindable(false), prefs, tiles, save, close, box, root, accountKey, invalidate } = $props();
  let dialog;
  let album = $state(null);
  let listing = $state.raw(null);
  let selected = $state([]);
  let failed = $state(false);
  let limit = $state(40);
  const choosing = $derived(picker && root && !prefs.presentationMode);

  function back() {
    if (choosing && album) album = null;
    else close();
    return true;
  }
  onMount(() => {
    dialog.showModal();
    return backStep(back);
  });

  $effect(() => {
    if (!choosing) return;
    const parent = album?.id || root;
    const key = accountKey;
    let active = true;
    listing = null;
    failed = false;
    limit = 40;
    selected = [];
    box.listChildren(parent).then((nodes) => {
      if (!active) return;
      listing = pictureChoices(nodes, parent, key, parent === root);
      selected = listing.photos.map((p) => p.token).filter((id) => prefs.memoriesAlbums.includes(id));
    }).catch((err) => {
      if (!active) return;
      failed = true;
      invalidate(err);
    });
    return () => { active = false; };
  });

  function move(i, by) {
    const ids = tiles.map((t) => t.id);
    [ids[i], ids[i + by]] = [ids[i + by], ids[i]];
    save({ tileOrder: ids });
  }
  const toggle = (ids, id) => ids.includes(id) ? ids.filter((v) => v !== id) : [...ids, id];
</script>

<dialog bind:this={dialog} onclose={close} aria-labelledby="home-edit-title">
  <header>
    <h2 id="home-edit-title">{choosing ? 'Choose photos or an album' : 'Customize Home'}</h2>
    <button class="icon" onclick={close} aria-label="Close"><X size={18}/></button>
  </header>
  <div class="body">
    {#if choosing}
      <p>Choose up to {MAX_ALBUMS} photos from your Pictures folder. Saving replaces your selection. New photos need your approval.</p>
      {#if album}
        <button class="row" onclick={() => album = null}><ChevronLeft size={16}/> Pictures / <bdi class="truncate">{album.name}</bdi></button>
      {/if}
      {#if failed}
        <p role="alert">Pictures are unavailable. Try again later.</p>
      {:else if !listing}
        <p role="status">Reading Pictures…</p>
      {:else}
        {#each listing.albums as a (a.id)}
          <button class="row" onclick={() => album = a}><Folder size={17}/><bdi class="truncate">{a.name}</bdi><ChevronRight class="ml-auto" size={16}/></button>
        {/each}
        {#if listing.photos.length}
          <button class="row accent" onclick={() => selected = listing.photos.slice(0, MAX_ALBUMS).map((p) => p.token)}>
            <Image size={17}/> {listing.photos.length > MAX_ALBUMS ? 'Select first ' + MAX_ALBUMS : album ? 'Select this album' : 'Select all photos'}
          </button>
          {#each listing.photos.slice(0, limit) as photo (photo.token)}
            <label class="row">
              <input type="checkbox" checked={selected.includes(photo.token)} disabled={selected.length >= MAX_ALBUMS && !selected.includes(photo.token)}
                onchange={() => selected = toggle(selected, photo.token)} />
              <bdi class="truncate">{photo.name}</bdi>
            </label>
          {/each}
          {#if limit < listing.photos.length}<button class="row accent" onclick={() => limit += 40}>More photos</button>{/if}
        {:else if !listing.albums.length}
          <p>No personal photos here. Add JPEG, PNG, WebP or AVIF files in Storage.</p>
        {/if}
      {/if}
    {:else}
      <p>Saved for your account on this device.</p>
      <label class="row"><input type="checkbox" checked={prefs.presentationMode} onchange={() => save({ presentationMode: !prefs.presentationMode })}/>Presentation mode</label>
      <p>Hide photos, activity and personal details while sharing your screen.</p>
      <label class="row"><input type="checkbox" checked={prefs.showBanner} onchange={() => save({ showBanner: !prefs.showBanner })}/>Panorama</label>
      <label class="row"><input type="checkbox" checked={prefs.showActivity} onchange={() => save({ showActivity: !prefs.showActivity })}/>My Activity</label>
      {#if !prefs.presentationMode}
        {#if root}
          <button class="row accent" onclick={() => picker = true}><Image size={17}/> Choose photos or an album</button>
        {:else}
          <p>Memories needs access to your personal Pictures folder.</p>
        {/if}
        {#if prefs.showMemories}
          <button class="row" onclick={() => save({ showMemories: false, memoriesAlbums: [] })}>Turn off Memories and clear selection</button>
        {/if}
      {/if}
      <h3 class="micro">FAVORITES</h3>
      <p>Hide or move tiles on Home. You can still open them from the wheel.</p>
      {#each tiles as tile, i (tile.id)}
        <div class="row">
          <label class="flex min-w-0 flex-1 items-center gap-3">
            <input type="checkbox" checked={!prefs.hiddenTiles.includes(tile.id)} onchange={() => save({ hiddenTiles: toggle(prefs.hiddenTiles, tile.id) })} />
            <span class="truncate">{tile.label}</span>
          </label>
          <button class="icon" aria-label={'Move ' + tile.label + ' up'} disabled={!i} onclick={() => move(i, -1)}><ArrowUp size={16}/></button>
          <button class="icon" aria-label={'Move ' + tile.label + ' down'} disabled={i === tiles.length - 1} onclick={() => move(i, 1)}><ArrowDown size={16}/></button>
        </div>
      {/each}
    {/if}
  </div>
  <footer>
    {#if choosing}
      <button onclick={close}>Cancel</button>
      <button class="primary" disabled={!selected.length} onclick={() => { save({ showBanner: true, showMemories: true, memoriesAlbums: selected }); close(); }}>
        Show on Home ({selected.length})
      </button>
    {:else}
      <button onclick={() => save({ tileOrder: [], hiddenTiles: [] })}>Reset favorites</button>
      <button class="primary" onclick={close}>Done</button>
    {/if}
  </footer>
</dialog>

<style>
  dialog { margin:auto; width:min(29rem,94vw); max-height:88dvh; background:#10141e; color:white; border:1px solid #ffffff24; font-size:14px; }
  dialog[open] { display:flex; flex-direction:column }
  dialog::backdrop { background:#040710cb }
  header,footer,.row { display:flex; align-items:center; justify-content:space-between; gap:12px }
  header,footer { padding:12px 18px; border-bottom:1px solid var(--color-hairline) }
  footer { border-top:1px solid var(--color-hairline); border-bottom:none }
  .body { padding:0 18px 12px; overflow:auto; overscroll-behavior:contain }
  h2 { font-size:18px; font-weight:650 }
  h3 { margin-top:24px }
  p { color:var(--color-text-dim); font-size:13px; margin:10px 0 14px; line-height:1.55 }
  button,label,input { cursor:pointer }
  input { accent-color:var(--color-chiral); width:17px; height:17px; flex:none }
  .row { justify-content:start; width:100%; min-height:45px; border-top:1px solid #ffffff10 }
  .icon { display:grid; place-items:center; width:36px; height:36px; border-radius:50% }
  .accent, button:hover { color:var(--color-chiral) }
  button:disabled { opacity:.32; cursor:default }
  .primary { padding:10px 16px; border-radius:24px; background:var(--color-chiral); color:#0a0b10; font-weight:650 }
</style>
