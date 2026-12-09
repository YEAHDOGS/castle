<!-- AppTiles: the apps on the box this person was given (GET /me `apps`, lib/shell.svelte.js
     appTiles), each a tile that opens its path: in this tab through the public door in a
     browser, otherwise at castle.dogs.red/<castle>/apps/<id> in the browser. A sensitive app not
     yet approved for this device says so; the door shows a waiting page until an admin at
     home approves it. -->
<script>
  import { AppWindow, ShieldAlert } from '@lucide/svelte';
  import { shell } from '../lib/shell.svelte.js';
</script>

{#if shell.appTiles.length}
  <nav class="flex flex-wrap gap-2" aria-label="Apps on this castle">
    {#each shell.appTiles as tile (tile.id)}
      <button class="expo t-hover flex min-w-[10rem] items-center gap-3 border border-hairline bg-white/[0.03] px-3 py-2.5 text-left transition-colors hover:border-chiral/60" onclick={() => shell.openApp(tile.app)}>
        <AppWindow size={18} class="shrink-0 text-chiral" />
        <span class="min-w-0">
          <span class="block truncate text-[14px] font-semibold text-white">{tile.label}</span>
          <span class="micro flex items-center gap-1 truncate {tile.waiting ? 'text-chiral' : 'text-text-faint'}">{#if tile.waiting}<ShieldAlert size={11} />{/if}{tile.note.toUpperCase()}</span>
        </span>
      </button>
    {/each}
  </nav>
{/if}
