<!-- No castles yet: make one (notes/self-host.md). Three ways, fewest words:
     - Castle hardware: coming soon, does nothing.
     - Host my own on another machine: the Castle app there, or one line on a Linux server.
     - Use this as a Castle: the setup wizard (UseThisCastle), only in the desktop app.
     No text box here: a code from a server is typed at castle.dogs.red/new. -->
<script>
  import { Cpu, Server, Laptop, Copy, Check, ExternalLink, ChevronRight } from '@lucide/svelte';
  import { CLOUD_URL } from '../lib/cloud.js';
  import { isDesktopApp } from '../lib/box.js';
  import { isAndroidApp } from '../lib/update.svelte.js';
  import { openOutside } from '../lib/outside.js';
  import { store } from '../lib/store.svelte.js';

  let { onusehere = () => {} } = $props();

  const APP_DOWNLOAD = 'https://github.com/YEAHDOGS/castle/releases';
  const INSTALL_COMMAND = 'curl -fsSL https://castle.dogs.red/install.sh | sudo bash';
  const CODE_PAGE = `${CLOUD_URL}/new`;

  const here = isDesktopApp() && !isAndroidApp();
  const whyNotHere = isAndroidApp() ? 'Needs the Castle app on a computer.' : 'Needs the Castle app on this machine.';
  let open = $state('');
  let copied = $state(false);

  async function go(url) {
    if (!(await openOutside(url))) store.toast(`Open ${url.replace('https://', '')} in a browser`);
  }

  async function copyCommand() {
    try {
      await navigator.clipboard.writeText(INSTALL_COMMAND);
      copied = true;
      setTimeout(() => (copied = false), 1600);
    } catch {
      store.toast('Select the line and copy it');
    }
  }
</script>

<section aria-label="Create a castle">
  <p class="mb-3 text-[15px] font-semibold text-white">No castles yet. Create one?</p>
  <div class="grid gap-2">
    <button class="pick off" disabled aria-disabled="true">
      <Cpu size={18} class="shrink-0" />
      <span class="min-w-0 flex-1 text-left">I bought Castle hardware</span>
      <span class="micro text-text-faint">COMING SOON</span>
    </button>

    <button class="pick expo t-hover" class:on={open === 'other'} aria-expanded={open === 'other'} onclick={() => (open = open === 'other' ? '' : 'other')}>
      <Server size={18} class="shrink-0 text-chiral" />
      <span class="min-w-0 flex-1 text-left">Host my own on another machine</span>
      <ChevronRight size={16} class="shrink-0 text-text-faint transition-transform {open === 'other' ? 'rotate-90' : ''}" />
    </button>
    {#if open === 'other'}
      <div class="border border-hairline p-4 text-[13px] leading-relaxed text-text-dim">
        <ol class="grid gap-1.5">
          <li><span class="text-chiral">1</span> On that machine, <button class="link" onclick={() => go(APP_DOWNLOAD)}>get the Castle app</button>.</li>
          <li><span class="text-chiral">2</span> Sign in. Pick <span class="text-white">Use this as a Castle</span>.</li>
        </ol>
        <p class="micro mt-4 text-text-faint">NO SCREEN? LINUX SERVER:</p>
        <div class="mt-1.5 flex items-center gap-2 border border-hairline p-2">
          <code class="min-w-0 flex-1 truncate font-mono text-[12px] text-white">{INSTALL_COMMAND}</code>
          <button class="micro expo t-hover flex h-7 items-center gap-1 border border-hairline px-2.5 text-text-dim hover:text-white" onclick={copyCommand}>
            {#if copied}<Check size={12} /> COPIED{:else}<Copy size={12} /> COPY{/if}
          </button>
        </div>
        <button class="micro expo t-hover mt-3 flex items-center gap-1.5 text-text-faint hover:text-white" onclick={() => go(CODE_PAGE)}><ExternalLink size={12} /> GOT A CODE?</button>
      </div>
    {/if}

    <button class="pick expo t-hover" class:off={!here} disabled={!here} onclick={() => onusehere()}>
      <Laptop size={18} class="shrink-0 {here ? 'text-chiral' : ''}" />
      <span class="min-w-0 flex-1 text-left">
        Use this as a Castle
        {#if !here}<span class="block text-[12px] font-normal text-text-faint">{whyNotHere}</span>{/if}
      </span>
      {#if here}<ChevronRight size={16} class="shrink-0 text-chiral" />{/if}
    </button>
  </div>
</section>

<style>
  .pick {
    display: flex;
    min-height: 3.25rem;
    width: 100%;
    align-items: center;
    gap: 0.75rem;
    border: 1px solid var(--color-hairline);
    background: rgba(255, 255, 255, 0.03);
    padding: 0.75rem 1rem;
    font-size: 15px;
    font-weight: 600;
    color: #fff;
    transition-property: border-color, background-color;
  }
  .pick:not(:disabled):hover,
  .pick:not(:disabled):focus-visible,
  .pick.on {
    border-color: color-mix(in srgb, var(--color-chiral) 60%, transparent);
    background: rgba(255, 255, 255, 0.06);
  }
  .pick.off {
    cursor: default;
    color: var(--color-text-faint);
  }
  .link {
    color: var(--color-chiral);
    text-decoration: underline;
    text-underline-offset: 0.2em;
  }
</style>
