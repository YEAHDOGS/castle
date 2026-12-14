<!-- AddonsView: Settings > Add-ons. The outside software Castle uses, in one place
     (castled/src/addons.rs): what each is for, whether it is on the box, running, signed in,
     and a button to install it from here. Installs go through the box's own root helper,
     which installs only the add-ons it lists, from the system's package manager; the lines
     it prints show here as it works, and the global log keeps who asked and how it went. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { untrack } from 'svelte';
  import { Puzzle, Check, CircleAlert, LoaderCircle, Download, ExternalLink, LogIn, Monitor } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { shell } from '../../lib/shell.svelte.js';

  const REFRESH_MS = 4000;
  const STATE_WORDS = { installed: 'INSTALLED', missing: 'NOT INSTALLED', partial: 'PARTLY INSTALLED', elsewhere: 'ON WINDOWS PCS', unknown: 'NOT CHECKED' };

  let data = $state(null);
  let problem = $state('');
  let asking = $state('');

  const addons = $derived(data?.addons || []);
  const job = $derived(data?.job || null);
  const busy = $derived(job?.state === 'running');

  async function load() {
    if (!store.adapter?.addons) return;
    try {
      data = await store.adapter.addons();
      problem = '';
    } catch (err) {
      problem = err?.message || 'Add-ons could not be read';
    }
  }

  async function install(addon) {
    asking = addon.id;
    try {
      await store.adapter.addonInstall(addon.id);
      await load();
    } catch (err) {
      store.toast(err?.message || `${addon.name} could not be installed`);
    } finally {
      asking = '';
    }
  }

  /** Signing in happens where the add-on is used: Mullvad in Links and Downloads. */
  function signIn(addon) {
    if (addon.id === 'mullvad') shell.openWith('links', { view: 'mullvad' });
  }

  $effect(() => {
    untrack(load);
    return every('settings.addons', load, REFRESH_MS);
  });
</script>

{#if store.isDemo || !store.adapter?.addons}
  <p class="glass p-5 text-[13px] text-text-dim">Add-ons are checked and installed on a real box.</p>
{:else if problem && !data}
  <p class="glass p-5 text-[13px] text-chiral">{problem}</p>
{:else if !data}
  <p class="glass flex items-center gap-2 p-5 text-[13px] text-text-dim"><LoaderCircle class="h-4 w-4 animate-spin" />Checking the box</p>
{:else}
  {#if job}
    <section class="glass mb-4 p-5">
      <p class="micro {job.state === 'failed' ? 'text-red-400' : job.state === 'running' ? 'text-chiral' : 'text-live'}">
        {job.state === 'running' ? 'INSTALLING' : job.state === 'installed' ? 'INSTALLED' : job.state === 'queued' ? 'WAITING FOR THE 06:20 UPDATE WINDOW' : 'DID NOT INSTALL'} · {job.id.toUpperCase()} · ASKED BY {job.by.toUpperCase()}
      </p>
      {#if job.lines.length}
        <pre class="mt-2 max-h-56 overflow-auto whitespace-pre-wrap border border-hairline-faint bg-black/40 p-3 font-mono text-[11.5px] leading-relaxed text-white/75">{job.lines.slice(-60).join('\n')}</pre>
      {/if}
    </section>
  {/if}

  <div class="grid gap-3">
    {#each addons as addon (addon.id)}
      <article class="glass p-5">
        <div class="flex items-start gap-3">
          {#if addon.place === 'windows'}<Monitor class="mt-0.5 h-5 w-5 shrink-0 text-text-faint" />{:else}<Puzzle class="mt-0.5 h-5 w-5 shrink-0 {addon.state === 'installed' ? 'text-live' : 'text-text-faint'}" />{/if}
          <div class="min-w-0 flex-1">
            <div class="flex flex-wrap items-baseline gap-x-3 gap-y-1">
              <h3 class="text-[15px] font-bold text-white">{addon.name}</h3>
              <span class="micro {addon.state === 'installed' ? 'text-live' : addon.state === 'missing' || addon.state === 'partial' ? 'text-chiral' : 'text-text-faint'}">{STATE_WORDS[addon.state] || addon.state}{addon.version ? ` · ${addon.version}` : ''}</span>
              {#if addon.running}<span class="micro {addon.running === 'active' ? 'text-live' : 'text-chiral'}">{addon.running === 'active' ? 'RUNNING' : addon.running.toUpperCase()}</span>{/if}
              {#if addon.signedIn}<span class="micro text-bridge">SIGNED IN · {addon.signedIn.toUpperCase()}</span>{/if}
            </div>
            <p class="mt-1 text-[13px] text-text-dim">{addon.what}</p>
            <p class="micro mt-1.5 text-text-faint">USED BY {addon.usedBy.join(' · ').toUpperCase()}</p>
            {#if addon.detail}<p class="mt-2 text-[12.5px] text-white/80">{addon.detail}</p>{/if}
            {#if addon.note}<p class="mt-2 flex gap-2 text-[12.5px] text-text-dim"><CircleAlert class="mt-0.5 h-3.5 w-3.5 shrink-0 text-chiral" />{addon.note}</p>{/if}
          </div>
          <div class="flex shrink-0 flex-col items-end gap-2">
            {#if addon.installable && addon.state !== 'installed'}
              <button class="micro expo t-hover flex h-10 items-center gap-2 bg-chiral px-4 font-bold text-black disabled:opacity-40" onclick={() => install(addon)} disabled={busy || !!asking}>
                {#if asking === addon.id || (busy && job?.id === addon.id)}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Download class="h-4 w-4" />{/if}INSTALL
              </button>
            {:else if addon.state === 'installed' && addon.installable}
              <span class="micro flex items-center gap-1.5 text-live"><Check class="h-3.5 w-3.5" />ON THE BOX</span>
            {/if}
            {#if addon.id === 'mullvad'}
              <button class="micro expo t-hover flex h-10 items-center gap-2 border border-hairline px-4 text-white hover:border-chiral/60" onclick={() => signIn(addon)}><LogIn class="h-4 w-4" />{addon.signedIn ? 'OPEN' : 'SIGN IN'}</button>
            {/if}
            {#if addon.link}<a class="micro flex items-center gap-1 text-text-faint hover:text-white" href={addon.link} target="_blank" rel="noopener noreferrer">WEBSITE <ExternalLink class="h-3 w-3" /></a>{/if}
          </div>
        </div>
      </article>
    {/each}
  </div>
{/if}
