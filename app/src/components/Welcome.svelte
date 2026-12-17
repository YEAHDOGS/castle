<!-- Welcome: all the app shows while it is not in a castle. Sign in with a Castle account
     (Google, Apple or Facebook first, then email or username), pick a castle, and go in. Signing
     in happens in the person's own browser at castle.dogs.red (lib/signin.js): the app never shows
     a password field of its own and never sees one. In a plain browser the buttons are links
     to castle.dogs.red, which does all of it.

     With them, Continue with Tailscale (TailscaleSignIn): the way in that does not need
     castle.dogs.red, one tap, nothing typed. Under them, boxes this device has been in. Nowhere on this screen is there a text box to fill in. -->
<script>
  import { onMount } from 'svelte';
  import { fade } from 'svelte/transition';
  import { LoaderCircle, ExternalLink, Copy, Check, LogOut, RefreshCw, ChevronRight, Crown, UserRound, MonitorSmartphone } from '@lucide/svelte';
  import { account } from '../lib/account.svelte.js';
  import { PROVIDERS, ACCOUNT_URL, DEMO_URL, personPage } from '../lib/cloud.js';
  import { openOutside } from '../lib/outside.js';
  import { castleNote, SIGNIN_WORDS } from '../lib/signin.js';
  import { store } from '../lib/store.svelte.js';
  import ConnectPanel from './ConnectPanel.svelte';
  import TailscaleSignIn from './TailscaleSignIn.svelte';
  import NewCastle from './NewCastle.svelte';
  import UseThisCastle from './UseThisCastle.svelte';

  const COPIED_MS = 1600;
  const BUSY_WORDS = { starting: 'Opening your browser…', loading: 'Finding your castles…', entered: 'Opening your castle…' };

  const s = $derived(account.state);
  let copied = $state(false);
  /** '' | 'pick' (the three ways, beside a list of castles) | 'here' (the setup wizard). */
  let making = $state('');

  const linkFor = (provider) => `${ACCOUNT_URL}${provider ? `?provider=${provider}` : ''}`;
  const handle = $derived(s.person?.handle ? String(s.person.handle) : '');

  /** The person's own page at castle.dogs.red/u/<username>, in the browser. */
  async function openPage(part = '') {
    if (!(await openOutside(personPage(handle, part)))) store.toast(`Open ${personPage(handle, part).replace('https://', '')} in a browser`);
  }
  const castleTitle = (name) => s.castles.find((c) => c.name === name)?.title || name;
  const busy = $derived(s.phase in BUSY_WORDS || s.phase === 'entering');

  onMount(() => {
    account.resume();
    // Asking castle.dogs.red goes on only while this screen waits for it.
    return () => {
      if (account.state.phase === 'waiting' || account.state.phase === 'starting') account.cancel();
    };
  });

  async function copyLink() {
    try {
      await navigator.clipboard.writeText(s.url);
      copied = true;
      setTimeout(() => (copied = false), COPIED_MS);
    } catch {
      store.toast('Select the address and copy it');
    }
  }

  function launchDemo(event) {
    // Inside the app the demo opens right here; a browser follows the link.
    if (!account.inApp) return;
    event.preventDefault();
    store.setDemo(true);
  }
</script>

<!-- One column no wider than the screen: left to size itself, the column grows to the widest
     line in it and a phone cuts the page off on the right. -->
<main class="welcome grid min-h-dvh grid-cols-[minmax(0,1fr)] place-items-center overflow-x-hidden overflow-y-auto bg-void px-4 py-10 text-white" aria-label="Welcome to Castle">
  <div class="w-full min-w-0 max-w-sm" in:fade={{ duration: 180 }}>
    <div class="mb-8 flex flex-col items-center text-center">
      <img src="/favicon.svg" alt="" class="mb-5 h-24 w-24 rounded-2xl bg-black p-2" />
      <h1 class="text-[26px] font-bold tracking-tight">Welcome to Castle</h1>
      {#if s.phase === 'welcome'}
        <p class="mt-2 text-[14px] text-text-dim">Sign in to open your castle.</p>
      {/if}
    </div>

    {#if s.error}
      <p class="mb-4 break-words border border-chiral/40 bg-chiral-dim px-4 py-3 text-[13px] leading-relaxed text-chiral" role="alert">{s.error}</p>
    {/if}

    {#if s.phase === 'welcome'}
      <div class="grid gap-2.5">
        {#each PROVIDERS as provider (provider.id)}
          {#if account.inApp}
            <button class="provider expo t-hover" onclick={() => account.start(provider.id)}>Continue with {provider.label}</button>
          {:else}
            <a class="provider expo t-hover" href={linkFor(provider.id)}>Continue with {provider.label}</a>
          {/if}
        {/each}
        <TailscaleSignIn />
      </div>
      <div class="mt-4 text-center">
        {#if account.inApp}
          <button class="quiet expo t-hover" onclick={() => account.start('')}>Use email or username</button>
        {:else}
          <a class="quiet expo t-hover" href={linkFor('')}>Use email or username</a>
        {/if}
      </div>
      <p class="mt-5 text-center text-[12px] leading-relaxed text-text-faint">
        {account.inApp ? 'Signing in happens in your browser, at castle.dogs.red. Castle never sees your password.' : 'Signing in happens at castle.dogs.red. Your castle never sees your password.'}
      </p>
    {:else if s.phase === 'waiting'}
      <section class="glass p-5" aria-live="polite">
        <p class="flex items-center gap-2 text-[15px] font-semibold"><LoaderCircle size={16} class="animate-spin text-chiral" /> Finish signing in in your browser</p>
        <p class="mt-2 text-[13px] leading-relaxed text-text-dim">
          {s.provider ? `Continue with ${PROVIDERS.find((p) => p.id === s.provider)?.label || 'your account'} there.` : 'Sign in there with your email or username and password, or any other way.'}
          When it asks, check that it shows this code, then come back here.
        </p>
        {#if s.code}
          <p class="code mt-4 text-center text-[26px] font-bold tracking-[0.2em] text-white" aria-label="Code {s.code.split('').join(' ')}">{s.code}</p>
        {/if}
        {#if s.note}
          <p class="mt-4 text-[13px] text-text-dim">{SIGNIN_WORDS.noBrowser}</p>
          <div class="mt-2 flex items-center gap-2 border border-hairline p-2">
            <input readonly value={s.url} class="min-w-0 flex-1 bg-transparent px-1 text-[13px] text-white focus:outline-none" onfocus={(e) => e.currentTarget.select()} aria-label="Sign-in address" />
            <button class="micro expo t-hover flex h-8 items-center gap-1 border border-hairline px-3 text-text-dim hover:text-white" onclick={copyLink}>
              {#if copied}<Check size={13} /> COPIED{:else}<Copy size={13} /> COPY{/if}
            </button>
          </div>
        {/if}
        <div class="mt-5 grid grid-cols-2 gap-2">
          <button class="micro expo t-hover flex h-10 items-center justify-center gap-1.5 border border-hairline text-text-dim hover:border-chiral/60 hover:text-white" onclick={() => account.openAgain()}><ExternalLink size={13} /> OPEN AGAIN</button>
          <button class="micro expo t-hover h-10 border border-hairline text-text-dim hover:text-white" onclick={() => account.cancel()}>CANCEL</button>
        </div>
      </section>
    {:else if s.phase === 'picking' && making === 'here'}
      <UseThisCastle
        onclose={() => (making = '')}
        ondone={(name) => {
          making = '';
          if (name) account.enter(name);
          else account.again();
        }}
      />
    {:else if s.phase === 'picking'}
      <section aria-label="Your castles">
        <div class="mb-2 flex items-end justify-between gap-3">
          <p class="micro text-text-faint">{s.person?.name ? `SIGNED IN AS ${s.person.name.toUpperCase()}` : 'SIGNED IN'}</p>
          <button class="micro expo t-hover flex items-center gap-1.5 text-text-faint hover:text-white" onclick={() => account.again()} aria-label="Look again"><RefreshCw size={13} /> AGAIN</button>
        </div>
        {#if s.castles.length}
          <ul class="border border-hairline">
            {#each s.castles as castle (castle.name)}
              {@const note = castleNote(castle)}
              <li>
                <button
                  class="expo t-hover flex w-full items-center gap-3 border-b border-hairline-faint px-4 py-3.5 text-left last:border-0 enabled:hover:bg-white/[0.04] disabled:cursor-default"
                  disabled={!!note}
                  onclick={() => account.enter(castle.name)}
                >
                  <span class="min-w-0 flex-1">
                    <span class="flex items-center gap-2 truncate text-[15px] font-semibold text-white">{castle.title || castle.name}{#if castle.role === 'owner'}<Crown size={13} class="shrink-0 text-chiral" aria-label="You own it" />{/if}</span>
                    <span class="micro block truncate {note ? 'text-text-faint' : 'text-text-dim'}">{note ? note.toUpperCase() : `CASTLE.DOGS.RED/${castle.name.toUpperCase()}`}</span>
                  </span>
                  {#if !note}<ChevronRight size={18} class="shrink-0 text-chiral" />{/if}
                </button>
              </li>
            {/each}
          </ul>
        {/if}
        {#if !s.castles.length || making === 'pick'}
          <div class="mt-3"><NewCastle onusehere={() => (making = 'here')} /></div>
          {#if !s.castles.length}<p class="mt-3 text-center text-[12px] text-text-faint">{SIGNIN_WORDS.none}</p>{/if}
        {:else}
          <button class="micro expo t-hover mt-2 flex w-full items-center justify-center gap-1.5 border border-dashed border-hairline py-2.5 text-text-dim hover:border-chiral/60 hover:text-white" onclick={() => (making = 'pick')}>+ NEW CASTLE</button>
        {/if}
        {#if handle}<p class="mt-3 text-center text-[12px] text-text-faint">@{handle}</p>{/if}
        <div class="mt-3 grid grid-cols-2 gap-2">
          <button class="micro expo t-hover flex h-9 items-center justify-center gap-1.5 border border-hairline text-text-dim hover:border-chiral/60 hover:text-white" onclick={() => openPage()}><UserRound size={13} /> YOUR PAGE</button>
          <button class="micro expo t-hover flex h-9 items-center justify-center gap-1.5 border border-hairline text-text-dim hover:border-chiral/60 hover:text-white" onclick={() => openPage('devices')} title="Every session and device signed in to your account, to end any of them"><MonitorSmartphone size={13} /> DEVICES</button>
        </div>
        <button class="micro expo t-hover mt-4 flex w-full items-center justify-center gap-1.5 text-text-faint hover:text-white" onclick={() => account.signOut()}><LogOut size={13} /> SIGN OUT OF YOUR CASTLE ACCOUNT</button>
      </section>
    {:else if busy}
      <p class="flex items-center justify-center gap-2 py-6 text-[14px] text-text-dim" aria-live="polite">
        <LoaderCircle size={16} class="animate-spin text-chiral" />
        {s.phase === 'entering' ? `Going into ${castleTitle(s.castle)}…` : BUSY_WORDS[s.phase]}
      </p>
    {/if}

    {#if s.phase === 'welcome' || (s.phase === 'picking' && making !== 'here')}
      <p class="mt-8 text-center text-[13px] text-text-faint">
        or <a class="text-bridge hover:underline" href={DEMO_URL} onclick={launchDemo}>launch demo</a>
      </p>

      <div class="mt-8">
        <ConnectPanel tailnet={false} />
      </div>
    {/if}
  </div>
</main>

<style>
  .provider {
    display: flex;
    height: 3rem;
    align-items: center;
    justify-content: center;
    gap: 0.5rem;
    border: 1px solid var(--color-hairline);
    background: rgba(255, 255, 255, 0.04);
    font-size: 15px;
    font-weight: 600;
    color: #fff;
    transition-property: border-color, background-color;
  }
  .provider:hover,
  .provider:focus-visible {
    border-color: color-mix(in srgb, var(--color-chiral) 60%, transparent);
    background: rgba(255, 255, 255, 0.07);
  }
  .quiet {
    font-size: 14px;
    color: var(--color-text-dim);
    text-decoration: underline;
    text-underline-offset: 0.25em;
    text-decoration-color: var(--color-hairline);
    transition-property: color;
  }
  .quiet:hover {
    color: #fff;
  }
  .code {
    font-variant-numeric: tabular-nums;
  }
</style>
