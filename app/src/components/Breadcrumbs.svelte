<!-- Breadcrumbs: drill path. Backspace goes up; so does clicking. -->
<script>
  import { Copy, ChevronRight, LoaderCircle, Lock, FilePlus2, ShieldCheck } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';
  import { hostPath } from '../lib/computer.js';
  import { bucketKey } from '../lib/bucket.js';

  const physical = $derived(store.view === 'computer' || (store.view === 'drive' && !store.inFolders &&
    store.adminStorage && !!store.adapter.diskPath));
  const label = $derived(physical ? 'Copy absolute path' : store.view === 'bucket' ? 'Copy bucket URI' : 'Copy Castle path');

  async function copyPath() {
    const { id } = store.cwd;
    const adapter = store.adapter;
    try {
      let path;
      if (store.view === 'computer') path = hostPath(id);
      else if (store.view === 'bucket') path = `s3://${store.bucket.bucket}/${bucketKey(id)}`;
      else if (physical) path = await adapter.diskPath(id);
      // Merged categories and member views have a user-visible root, not a single exposed disk root.
      else path = '/' + store.path.map(crumb => crumb.name).join('/');
      if (store.cwd.id !== id || adapter !== store.adapter) return;
      if (!path) throw new Error();
      await navigator.clipboard.writeText(path);
      store.toast('Path copied');
    } catch {
      store.toast('Could not copy the path. Check clipboard access.');
    }
  }
</script>

{#if store.browsing && !store.query}
  <nav class="flex shrink-0 items-center gap-1 overflow-x-auto border-b border-hairline-faint px-4 py-2.5 md:px-6" aria-label="Breadcrumb">
    {#each store.path as crumb, i (crumb.id)}
      {@const last = i === store.path.length - 1}
      {#if i > 0}
        <ChevronRight class="h-3.5 w-3.5 shrink-0 text-text-faint" strokeWidth={1.75} />
      {/if}
      <button
        class="expo t-hover micro whitespace-nowrap px-1 py-0.5 transition-colors {last ? 'text-chiral' : 'text-text-dim hover:text-white'}"
        onclick={() => store.goToCrumb(i)}
        aria-current={last ? 'page' : undefined}
        disabled={last}
      >
        {crumb.name}
      </button>
    {/each}
    {#if !store.atFolders && (store.view !== 'computer' || hostPath(store.cwd.id)) && (store.view !== 'bucket' || store.bucket?.bucket)}
      <button class="ml-1 grid h-7 w-7 shrink-0 place-items-center rounded-full border border-hairline text-text-dim hover:border-chiral hover:text-chiral"
        aria-label={label} title={label} onclick={copyPath}>
        <Copy size={13} />
      </button>
    {/if}
  </nav>
{:else if store.query}
  <div class="micro shrink-0 border-b border-hairline-faint px-4 py-2.5 text-text-dim md:px-6">
    <div class="flex flex-wrap items-center gap-x-3 gap-y-2">
      <span class="min-w-0 flex-1">RESULTS FOR “{store.query.toUpperCase()}”{#if store.view === 'computer' && store.path.length > 1}{' '}IN {store.cwd.name.toUpperCase()} AND EVERY FOLDER INSIDE IT{/if}</span>
      {#if store.canSearchInside}
        <!-- Names, or what is written inside text files (notes, lists, subtitles). -->
        <div class="flex shrink-0 border border-hairline" role="group" aria-label="Search in">
          {#each [[false, 'NAMES'], [true, 'INSIDE FILES']] as [inside, label] (label)}
            <button
              class="micro expo t-hover px-2.5 py-1 transition-colors {store.searchInside === inside ? 'bg-chiral text-black' : 'text-text-dim hover:text-white'}"
              aria-pressed={store.searchInside === inside}
              onclick={() => store.setSearchInside(inside)}
            >{label}</button>
          {/each}
        </div>
      {/if}
    </div>
    {#if store.searchNote}<p class="mt-1 normal-case tracking-normal text-text-faint">{store.searchNote}</p>{/if}
  </div>
{:else}
  <div class="micro shrink-0 border-b border-hairline-faint px-4 py-2.5 text-text-dim md:px-6">
    {{ drive: 'MY DRIVE', computer: 'THIS COMPUTER', shared: 'SHARED', recent: 'RECENT', starred: 'STARRED', trash: 'TRASH' }[store.view]}
  </div>
{/if}

<!-- A view that is taking a while to arrive from the box: it says so, and can be given up on.
     The rest of the screen stays usable meanwhile. -->
{#if store.loadingSlow}
  <div class="flex shrink-0 items-center gap-3 border-b border-hairline-faint bg-black/40 px-4 py-2 md:px-6" role="status">
    <LoaderCircle class="h-4 w-4 shrink-0 animate-spin text-chiral" strokeWidth={2} />
    <span class="micro min-w-0 flex-1 truncate text-text-dim">OPENING {(store.cwd?.name || '').toUpperCase()}</span>
    <button class="micro expo t-hover shrink-0 border border-hairline px-2.5 py-1.5 text-text-dim transition-colors hover:text-white" onclick={() => store.cancelLoad()}>CANCEL</button>
  </div>
{/if}

<!-- The open folder's type, when it is not open to everything. -->
{#if store.browsing && !store.query && !store.atComputerTop && store.rule.rule !== 'open'}
  <div class="flex shrink-0 items-center gap-2.5 border-b border-hairline-faint bg-white/[0.02] px-4 py-2 md:px-6" role="note">
    {#if store.rule.rule === 'system'}
      <ShieldCheck class="h-3.5 w-3.5 shrink-0 text-system" strokeWidth={2} />
      <span class="micro min-w-0 truncate text-system">SYSTEM FILES · KEPT BY THE DRIVE. VIEW ONLY, NOTHING HERE CAN BE CHANGED</span>
    {:else if store.rule.rule === 'sealed'}
      <Lock class="h-3.5 w-3.5 shrink-0 text-text-dim" strokeWidth={2} />
      <span class="micro min-w-0 truncate text-text-dim">SEALED · VIEW ONLY. NOTHING HERE CAN BE CHANGED</span>
    {:else}
      <FilePlus2 class="h-3.5 w-3.5 shrink-0 text-text-dim" strokeWidth={2} />
      <span class="micro min-w-0 truncate text-text-dim">ADD ONLY · NEW FILES STAY FOR GOOD</span>
    {/if}
  </div>
{/if}
