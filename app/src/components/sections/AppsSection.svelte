<!-- AppsSection: one dedicated home for every app running behind this castle's door
     (Money24, and future self-hosted apps). Keeps the section wheel uncluttered as apps grow. -->
<script>
  import { AppWindow, ArrowUpRight, ShieldAlert, Settings, LayoutGrid, Bell } from '@lucide/svelte';
  import SectionFrame from '../SectionFrame.svelte';
  import { shell } from '../../lib/shell.svelte.js';

  const items = [{ id: 'all', label: 'All apps', icon: LayoutGrid }];
</script>

<SectionFrame title="Apps" subtitle="Apps running on this castle" {items} active="all">
  {#snippet actions()}
    {#if shell.isAdmin}
      <!-- Whether you are told when an app writes its own files: Settings > Notifications. -->
      <button
        class="expo t-hover inline-flex items-center gap-1.5 border border-hairline bg-white/[0.03] px-3 py-1.5 text-[12px] font-semibold text-white transition-colors hover:border-chiral/60"
        onclick={() => shell.openWith('settings', { group: 'notifications' })}
      >
        <Bell size={14} />
        Notifications
      </button>
      <button
        class="expo t-hover inline-flex items-center gap-1.5 border border-hairline bg-white/[0.03] px-3 py-1.5 text-[12px] font-semibold text-white transition-colors hover:border-chiral/60"
        onclick={() => shell.setSection('settings')}
      >
        <Settings size={14} />
        Manage apps
      </button>
    {/if}
  {/snippet}

  <div class="mx-auto max-w-5xl">
    {#if shell.appTiles.length}
      <div class="grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
        {#each shell.appTiles as tile (tile.id)}
          <button
            class="expo t-hover group flex flex-col justify-between gap-4 border border-hairline bg-white/[0.03] p-5 text-left transition-colors hover:border-chiral/70 hover:bg-white/[0.05]"
            onclick={() => shell.openApp(tile.app)}
          >
            <div class="flex items-start justify-between gap-3">
              <div class="flex h-11 w-11 shrink-0 items-center justify-center border border-hairline bg-chiral/10 text-chiral">
                <AppWindow size={22} />
              </div>
              <ArrowUpRight size={16} class="shrink-0 text-text-faint transition-transform group-hover:translate-x-0.5 group-hover:-translate-y-0.5 group-hover:text-chiral" />
            </div>

            <div class="min-w-0">
              <h2 class="truncate text-[17px] font-semibold text-white">{tile.label}</h2>
              <p class="mt-1 truncate text-[12px] text-text-dim">{tile.app.path || `/apps/${tile.app.id}/`}</p>
              <p class="micro mt-3 flex items-center gap-1.5 truncate {tile.waiting ? 'text-chiral' : 'text-text-faint'}">
                {#if tile.waiting}
                  <ShieldAlert size={12} />
                {/if}
                {tile.note.toUpperCase()}
              </p>
            </div>
          </button>
        {/each}
      </div>
    {:else}
      <div class="border border-hairline bg-white/[0.02] p-8 text-center">
        <AppWindow size={28} class="mx-auto mb-3 text-text-faint" />
        <h2 class="text-[16px] font-semibold text-white">No apps available yet</h2>
        <p class="mx-auto mt-1.5 max-w-md text-[13px] text-text-dim">
          {#if shell.isAdmin}
            Apps registered on this box appear here once granted to your account.
          {:else}
            Ask this castle's owner to grant you access to an app.
          {/if}
        </p>
      </div>
    {/if}
  </div>
</SectionFrame>
