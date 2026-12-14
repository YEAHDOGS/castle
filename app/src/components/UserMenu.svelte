<!-- UserMenu: who is using Castle. Opens from the Castle mark, top left. Each person has
     their own storage and arcade; a locked person asks for their PIN before switching.
     Solid, so the section under it does not show through. An admin also gets the box's
     screen and terminal. -->
<script>
  import { X, UserRound, Server, Compass } from '@lucide/svelte';
  import { tour } from './tour/tour.svelte.js';
  import BoxDoors from './BoxDoors.svelte';
  import { scale, fade } from 'svelte/transition';
  import { shell } from '../lib/shell.svelte.js';
  import { pop, reducedMotion } from '../lib/motion.js';
  import PeopleList from './PeopleList.svelte';
  import MasterSwitch from './MasterSwitch.svelte';
  import { store } from '../lib/store.svelte.js';
  import { account } from '../lib/account.svelte.js';
  import { personPage } from '../lib/cloud.js';
  import { openOutside } from '../lib/outside.js';
  import { SHOWCASE } from '../lib/showcase.js';

  const handle = $derived(shell.access?.person?.handle || account.handle || '');

  async function openYourPage() {
    const url = personPage(handle);
    close();
    if (!(await openOutside(url))) store.toast(`Open ${url.replace('https://', '')} in a browser`);
  }

  function close() {
    shell.userMenuOpen = false;
  }
</script>

{#if shell.userMenuOpen}
  <div class="fixed inset-0 z-50" role="dialog" aria-modal="true" aria-label="People">
    <div
      transition:fade={{ duration: reducedMotion() ? 0 : 150 }}
      class="absolute inset-0 bg-black/50"
      onclick={close}
      onkeydown={(e) => { if (e.key === 'Escape') close(); }}
      role="button"
      tabindex="-1"
      aria-label="Close"
    ></div>
    <div
      transition:scale={pop()}
      class="hud-corners absolute left-3 top-3 w-[min(20rem,calc(100vw-1.5rem))] border border-hairline bg-void shadow-2xl shadow-black md:left-4 md:top-16"
      style="transform-origin: top left"
    >
      <div class="flex items-center gap-3 border-b border-hairline px-4 py-3">
        <p class="micro flex-1 text-text-faint">WHO IS USING CASTLE</p>
        <button class="expo t-hover p-1 text-text-dim transition-colors hover:text-white" onclick={close} aria-label="Close">
          <X class="h-4 w-4" strokeWidth={1.75} />
        </button>
      </div>

      <div class="p-2 pb-3">
        <PeopleList ondone={close} />
      </div>

      <div class="border-t border-hairline px-3 py-3">
        <p class="micro mb-2 text-text-faint">HELP</p>
        <button class="micro expo t-hover flex h-9 w-full items-center justify-center gap-1.5 border border-tour/60 font-bold text-tour hover:bg-tour hover:text-black" onclick={() => { close(); tour.startOverview(shell.sections.filter((s) => !s.app)); }}><Compass size={13} /> TOUR — SEE HOW CASTLE WORKS</button>
        <p class="mt-2 text-[12px] leading-relaxed text-text-faint">A short walk through every section you can use.</p>
      </div>

      {#if store.master?.may && !store.master.always}
        <div class="border-t border-hairline px-3 py-3">
          <MasterSwitch />
        </div>
      {/if}

      {#if store.adapter.door}
        <!-- in a castle with a Castle account: where you are, your page, and the way out -->
        <div class="border-t border-hairline px-3 py-3">
          <p class="micro mb-1 text-text-faint">CASTLE</p>
          <p class="truncate text-[14px] font-semibold text-white">{store.adapter.castleTitle || store.adapter.castle}</p>
          {#if handle}
            <p class="mt-0.5 truncate text-[12px] text-text-faint">@{handle}</p>
          {/if}
          <button class="micro expo t-hover mt-2 flex h-9 w-full items-center justify-center gap-1.5 border border-hairline text-text-dim hover:border-chiral/60 hover:text-white" onclick={openYourPage}><UserRound size={13} /> YOUR PAGE</button>
          <div class="mt-2 grid grid-cols-2 gap-2">
            <button class="micro expo t-hover h-9 border border-hairline text-text-dim hover:border-chiral/60 hover:text-white" onclick={() => { close(); store.leaveCastle(); }}>LEAVE</button>
            <button class="micro expo t-hover h-9 border border-hairline text-text-dim hover:border-red-400/60 hover:text-red-400" onclick={() => { close(); store.signOut(); }}>SIGN OUT</button>
          </div>
        </div>
      {:else if handle}
        <div class="border-t border-hairline px-3 py-3">
          <p class="micro mb-1 text-text-faint">CASTLE ACCOUNT</p>
          <p class="truncate text-[13px] text-text-dim">@{handle}</p>
          <button class="micro expo t-hover mt-2 flex h-9 w-full items-center justify-center gap-1.5 border border-hairline text-text-dim hover:border-chiral/60 hover:text-white" onclick={openYourPage}><UserRound size={13} /> YOUR PAGE</button>
        </div>
      {/if}

      {#if shell.isAdmin && shell.boxSource}
        <div class="border-t border-hairline px-3 py-3">
          <p class="micro mb-2 text-text-faint">THE BOX</p>
          <BoxDoors onopen={close} />
        </div>
      {/if}

      {#if !SHOWCASE && !store.adapter.door}
        <!-- which box this device uses, and the way out of sample data (no longer in the header) -->
        <div class="border-t border-hairline px-3 py-3">
          <button class="micro expo t-hover flex h-9 w-full items-center justify-center gap-1.5 border border-hairline hover:border-chiral/60 hover:text-white {store.boxUrl ? 'text-bridge' : 'text-text-dim'}" title={store.boxUrl ? `Connected to ${store.boxUrl}` : 'Connect to a Castle box'} onclick={() => { close(); store.connectOpen = true; }}>
            <Server size={13} /> {store.boxUrl ? 'BOX CONNECTION' : 'CONNECT A BOX'}
          </button>
          {#if store.isDemo}
            <button class="micro expo t-hover mt-2 flex h-9 w-full items-center justify-center border border-bridge/40 text-bridge hover:text-white" onclick={() => { close(); shell.setDemo(false); }}>LEAVE SAMPLE DATA</button>
          {/if}
        </div>
      {/if}
    </div>
  </div>
{/if}
