<!-- SectionFrame: the layout AI, Arcade and Automation Stable share. Left rail with the section's
     views (one row on phones that opens the list, where the rail is hidden), a header that leaves room
     for the section wheel, and a scrolling body. -->
<script>
  import { fly } from 'svelte/transition';
  import { shell } from '../lib/shell.svelte.js';
  import { viewIn } from '../lib/motion.js';
  import Sidebar from './Sidebar.svelte';
  import Avatar from './Avatar.svelte';
  import ModeSwitch from './ModeSwitch.svelte';
  import { SHOWCASE } from '../lib/showcase.js';
  import { backStep } from '../lib/back.js';
  import { ChevronDown } from '@lucide/svelte';

  /**
   * title, subtitle: header text. tag: small label beside the title (e.g. SAMPLE DATA).
   *   The showcase says SAMPLE DATA once, on its strip at the bottom, so the header drops it there.
   * items/active/onselect: the section's views, as Sidebar takes them.
   * actions: optional snippet on the right of the header. children: the body.
   * bare: the body fills the space edge to edge and does not scroll (for an app shown in a frame).
   */
  let { title, subtitle = '', tag = '', items = [], active = null, onselect = () => {}, actions = null, bare = false, children } = $props();

  // The phone's list of views: closed until its row is tapped. Picking a view, or Back, closes it.
  let viewsOpen = $state(false);
  const current = $derived(items.find((i) => i.id === active) || items[0]);
  function pick(id) {
    viewsOpen = false;
    onselect(id);
  }
  $effect(() =>
    backStep(() => {
      if (!viewsOpen) return false;
      viewsOpen = false;
      return true;
    }),
  );

  // Back from any other view of the section lands on its first one; from there it leaves the section.
  $effect(() =>
    backStep(() => {
      const first = items[0]?.id;
      // The open list of views closes first (its own step, above).
      if (viewsOpen || first == null || active == null || active === first) return false;
      onselect(first);
      return true;
    }, { last: true }),
  );
</script>

<div class="flex h-app overflow-hidden bg-void text-white">
  <div class="hidden h-full shrink-0 md:block">
    <Sidebar {items} {active} {onselect} />
  </div>

  <div class="flex min-w-0 flex-1 flex-col">
    <!-- pr-16 keeps the header clear of the wheel button in the corner. On a phone the header
         is at the bottom, under the thumb, with the wheel button (WheelMenu) beside it. -->
    <header class="order-last flex min-h-16 shrink-0 items-center gap-3 border-t border-hairline bg-black/40 py-2 pb-[calc(0.5rem+var(--music,0px))] pl-3 pr-16 md:order-none md:border-b md:border-t-0 md:pb-2 md:pl-6" data-tour="topbar">
      <button class="md:hidden" onclick={() => (shell.userMenuOpen = true)} aria-label={`Signed in as ${shell.user.name}. Change person`}>
        <Avatar person={shell.user} />
      </button>
      <div class="min-w-0 flex-1">
        <div class="flex items-center gap-2">
          <h1 class="truncate text-[17px] font-black uppercase tracking-[0.16em]">{title}</h1>
          {#if tag && !(SHOWCASE && tag === 'SAMPLE DATA')}
            <span class="micro shrink-0 border border-bridge/40 px-1.5 py-0.5 text-bridge">{tag}</span>
          {/if}
        </div>
        {#if subtitle}
          <p class="micro mt-0.5 truncate text-text-faint">{subtitle}</p>
        {/if}
      </div>
      {#if actions}
        {@render actions()}
      {/if}
      <div class="hidden sm:block"><ModeSwitch /></div>
    </header>

    {#if items.length}
      <!-- phone: the view in use, which opens the list of all of them. A row of chips ran off
           the side of the screen and under the wheel button once a section had more than a few. -->
      <div class="shrink-0 border-b border-hairline-faint px-3 py-2 md:hidden" data-tour="tabs">
        <button
          class="expo t-hover flex h-10 w-full items-center gap-2 border px-3 transition-colors {viewsOpen ? 'border-chiral/70' : 'border-hairline'}"
          onclick={() => (viewsOpen = !viewsOpen)}
          aria-expanded={viewsOpen}
          aria-controls="section-views"
        >
          {#if current}
            {@const Icon = current.icon}
            {#if Icon}<Icon class="h-4 w-4 shrink-0 text-chiral" strokeWidth={1.75} />{/if}
            <span class="micro truncate text-white">{current.label.toUpperCase()}</span>
            {#if current.count != null}<span class="micro shrink-0 text-text-faint">{current.count}</span>{/if}
          {/if}
          <ChevronDown class="ml-auto h-4 w-4 shrink-0 text-text-faint transition-transform {viewsOpen ? 'rotate-180' : ''}" strokeWidth={1.75} />
        </button>
      </div>
      {#if viewsOpen}
        <nav id="section-views" class="max-h-[60vh] shrink-0 overflow-y-auto border-b border-hairline bg-black/60 md:hidden" aria-label={`${title} views`}>
          {#each items as item (item.id)}
            {@const Icon = item.icon}
            <button
              class="expo t-hover flex w-full items-center gap-3 py-3.5 pr-4 text-left transition-colors {item.indent ? 'pl-10' : 'pl-4'} {active === item.id ? 'text-chiral' : 'text-text-dim'}"
              onclick={() => pick(item.id)}
              aria-current={active === item.id ? 'page' : undefined}
            >
              {#if Icon}<Icon class="h-4 w-4 shrink-0" strokeWidth={1.75} />{/if}
              <span class="micro min-w-0 flex-1 truncate">{item.label.toUpperCase()}</span>
              {#if item.count != null}<span class="micro shrink-0 text-text-faint">{item.count}</span>{/if}
              {#if item.wip}<span class="micro shrink-0 text-chiral">WIP</span>{/if}
            </button>
          {/each}
        </nav>
      {/if}
    {/if}

    <main class="min-h-0 flex-1 {bare ? 'overflow-hidden' : 'overflow-y-auto p-4 md:p-6'}">
      <!-- Every view change in every section animates here, so no section has to remember to. -->
      {#key active}
        <div in:fly={viewIn()} class={bare ? 'h-full' : ''}>
          {@render children()}
        </div>
      {/key}
    </main>
  </div>
</div>
