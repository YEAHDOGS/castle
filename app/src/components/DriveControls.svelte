<!-- DriveControls: which box the files are on, how they are laid out and how they are sorted.
     In the bar on a wide screen (TopBar), and on the row under it on a phone (StorageSection),
     where the bar itself has room only for search and New.
     between: optional snippet shown after the box button (the bar puts live/demo there). -->
<script>
  import { LayoutGrid, List, ArrowDownUp, ArrowUp, ArrowDown, Server } from '@lucide/svelte';
  import { store, SORT_LABELS } from '../lib/store.svelte.js';
  import { SHOWCASE } from '../lib/showcase.js';

  let { between = null } = $props();
</script>

<!-- box connection: cyan when files are on a real box, faint otherwise. Not in the showcase: it has no box. -->
{#if !SHOWCASE}
<button
  class="expo t-hover flex h-10 items-center gap-1.5 border border-hairline px-2.5 transition-colors {store.boxUrl ? 'text-bridge' : 'text-text-faint hover:text-white'}"
  onclick={() => (store.connectOpen = true)}
  title={store.boxUrl ? `Connected to ${store.boxUrl}` : store.isDemo ? 'Demo: sample files, reset on reload' : 'Local drive. Connect to a Castle box'}
  aria-label={store.boxUrl ? `Connected to ${store.boxUrl}` : 'Connect to a Castle box'}
>
  <Server class="h-4 w-4" strokeWidth={1.75} />
  <span class="micro hidden lg:inline">{store.boxUrl ? 'BOX' : store.isDemo ? 'DEMO' : 'LOCAL'}</span>
</button>
{/if}


{#if between}{@render between()}{/if}


<!-- density toggle: compact grid / comfortable list -->
<div class="flex items-center border border-hairline" role="group" aria-label="Density">
  <button
    class="expo t-hover p-2.5 transition-colors {store.viewMode === 'grid' ? 'bg-white/[0.07] text-chiral' : 'text-text-faint hover:text-white'}"
    onclick={() => store.setViewMode('grid')}
    aria-label="Compact grid"
    aria-pressed={store.viewMode === 'grid'}
  >
    <LayoutGrid class="h-4 w-4" strokeWidth={1.75} />
  </button>
  <button
    class="expo t-hover p-2.5 transition-colors {store.viewMode === 'list' ? 'bg-white/[0.07] text-chiral' : 'text-text-faint hover:text-white'}"
    onclick={() => store.setViewMode('list')}
    aria-label="Comfortable list"
    aria-pressed={store.viewMode === 'list'}
  >
    <List class="h-4 w-4" strokeWidth={1.75} />
  </button>
</div>

<!-- sort control -->
<div class="flex items-center border border-hairline" role="group" aria-label="Sort">
  <button
    class="expo t-hover flex items-center gap-1.5 p-2.5 transition-colors text-text-faint hover:text-white"
    onclick={() => store.cycleSortKey()}
    title={`Sort by ${SORT_LABELS[store.sortKey]} (${store.sortDir === 1 ? 'ascending' : 'descending'}) — tap to cycle`}
    aria-label={`Sort key: ${SORT_LABELS[store.sortKey]}. Activate to cycle name, size, modified.`}
  >
    <ArrowDownUp class="h-4 w-4" strokeWidth={1.75} />
    <span class="micro hidden lg:inline">{SORT_LABELS[store.sortKey]}</span>
  </button>
  <button
    class="expo t-hover border-l border-hairline p-2.5 transition-colors text-chiral hover:brightness-125"
    onclick={() => store.toggleSortDir()}
    aria-label={store.sortDir === 1 ? 'Sort ascending — activate for descending' : 'Sort descending — activate for ascending'}
  >
    {#if store.sortDir === 1}
      <ArrowUp class="h-4 w-4" strokeWidth={1.75} />
    {:else}
      <ArrowDown class="h-4 w-4" strokeWidth={1.75} />
    {/if}
  </button>
</div>
