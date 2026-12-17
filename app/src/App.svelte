<!-- App: the shell. One section shows at a time; the wheel (top right) switches section and
     the Castle mark (top left) switches person. Each section is its own interface.
     All of it works from the keyboard or a game controller too (lib/input.svelte.js). -->
<script>
  import { onMount, untrack } from 'svelte';
  import { scale } from 'svelte/transition';
  import { sectionIn } from './lib/motion.js';
  import { store } from './lib/store.svelte.js';
  import { arcadeHere } from './lib/arcade-here.svelte.js';
  import { shell } from './lib/shell.svelte.js';
  import { fullScreen } from './lib/fullscreen.svelte.js';
  import HomeSection from './components/sections/HomeSection.svelte';
  import StorageSection from './components/sections/StorageSection.svelte';
  import AiSection from './components/sections/AiSection.svelte';
  import ArcadeSection from './components/sections/ArcadeSection.svelte';
  import TheaterSection from './components/sections/TheaterSection.svelte';
  import CommsSection from './components/sections/CommsSection.svelte';
  import ContactsSection from './components/sections/ContactsSection.svelte';
  import CalendarSection from './components/sections/CalendarSection.svelte';
  import AppsSection from './components/sections/AppsSection.svelte';
  import InvitesSection from './components/sections/InvitesSection.svelte';
  import LinksSection from './components/sections/LinksSection.svelte';
  import ClonesSection from './components/sections/ClonesSection.svelte';
  import PhoenixSection from './components/sections/PhoenixSection.svelte';
  import NetworkSection from './components/sections/NetworkSection.svelte';
  import SecuritySection from './components/sections/SecuritySection.svelte';
  import SettingsSection from './components/sections/SettingsSection.svelte';
  import WalletSection from './components/sections/WalletSection.svelte';
  import TransfersSection from './components/sections/TransfersSection.svelte';
  import WheelMenu from './components/WheelMenu.svelte';
  import UserMenu from './components/UserMenu.svelte';
  import ContextMenu from './components/ContextMenu.svelte';
  import ConvertDialog from './components/ConvertDialog.svelte';
  import PreviewModal from './components/PreviewModal.svelte';
  import ConnectModal from './components/ConnectModal.svelte';
  import Toasts from './components/Toasts.svelte';
  import DropZone from './components/DropZone.svelte';
  import BackupDialog from './components/BackupDialog.svelte';
  import TransfersPanel from './components/TransfersPanel.svelte';
  import MusicBar from './components/MusicBar.svelte';
  import DownloadBar from './components/DownloadBar.svelte';
  import AskDialog from './components/AskDialog.svelte';
  import PadHints from './components/PadHints.svelte';
  import TvStrip from './components/TvStrip.svelte';
  import ShowcaseBanner from './components/ShowcaseBanner.svelte';
  import Tour from './components/tour/Tour.svelte';
  import { SHOWCASE } from './lib/showcase.js';
  import { watchForShares } from './lib/share.js';
  import { watchBack } from './lib/back.js';
  import { listenForMonitor } from './lib/monitor.js';
  import { watchReminders, notifyDevice, AHEAD_DAYS } from './lib/reminders.js';
  import UpdateNotice from './components/UpdateNotice.svelte';
  import YourPassword from './components/YourPassword.svelte';
  import JoinPrompt from './components/JoinPrompt.svelte';
  import StableCall from './components/StableCall.svelte';
  import Welcome from './components/Welcome.svelte';
  import { isDesktopApp } from './lib/box.js';
  import { sectionById } from './lib/sections.js';

  const SECTION_VIEWS = { home: HomeSection, storage: StorageSection, ai: AiSection, arcade: ArcadeSection, theater: TheaterSection, comms: CommsSection, contacts: ContactsSection, links: LinksSection, clones: ClonesSection, phoenix: PhoenixSection, network: NetworkSection, security: SecuritySection, settings: SettingsSection, wallet: WalletSection, transfers: TransfersSection, calendar: CalendarSection, apps: AppsSection, invites: InvitesSection };
  const Section = $derived(SECTION_VIEWS[shell.section] || StorageSection);
  // Not in a castle (no box, not the demo): the Welcome screen is all there is. The desktop
  // app first tries the box on its own computer, so it waits for that before saying Welcome.
  const welcome = $derived(!SHOWCASE && !store.isDemo && !store.boxUrl);
  const starting = $derived(welcome && !store.booted && isDesktopApp());

  // Who this device is signed in as decides which sections show (shell.sections).
  $effect(() => {
    store.boxUrl;
    store.isDemo;
    store.accountRun; // another account on the same box is someone else
    shell.loadPeople();
  });

  // A save of a game played on this computer that never reached the castle goes as soon as the
  // app is in that castle again, whatever section is open (lib/arcade-here.svelte.js).
  $effect(() => {
    const source = shell.arcadeSource;
    untrack(() => arcadeHere.follow(source, (...said) => store.toast(...said), { remembered: true }));
  });

  // Calendar reminders pop up while Castle is open, for whoever is signed in (lib/reminders.js).
  // Not in the demo: its sample events are no one's.
  $effect(() => {
    const source = shell.calendarSource;
    const person = shell.user?.id;
    if (store.isDemo || !source || !person || !shell.sections.some((s) => s.id === 'calendar')) return;
    return watchReminders({
      load: () => source.calendarUpcoming(person, AHEAD_DAYS, 50),
      show: (text, r) => {
        store.toast(text, 12000);
        notifyDevice(text, { body: r.occurrence.place, tag: r.key });
      },
      storage: globalThis.localStorage,
    });
  });

  onMount(() => {
    if (SHOWCASE) {
      document.title = 'Castle — Demo';
      document.documentElement.classList.add('showcase'); // gives the warning strip its room (app.css)
    }
    store.init(); // no login wall: straight into the drive
    fullScreen.listen();
    const stopShares = watchForShares();
    const stopBack = watchBack();
    // The monitor's Screen and Terminal buttons land here (lib/monitor.js).
    const stopMonitor = listenForMonitor((view, section) => {
      // The tray popup's Open Castle (Home), All transfers and All settings.
      if (section) return shell.setSection(section);
      if (!view) return;
      shell.setSection('home');
      shell.focus = { section: 'home', view };
    });
    return () => {
      stopShares?.();
      stopBack();
      stopMonitor();
    };
  });
</script>

{#if welcome}
  {#if starting}
    <div class="grid min-h-dvh place-items-center bg-void" aria-busy="true" aria-label="Castle is starting"></div>
  {:else}
    <Welcome />
  {/if}
  <AskDialog />
  <Toasts />
{:else}
  <!-- Changing section, or switching between live and demo, fades and settles the whole interface in, rather than cutting to it. -->
  {#key `${shell.section}:${store.isDemo}`}
    <div in:scale={sectionIn()}>
      {#if shell.refused}
        <!-- the address asked for a section that is not part of this person's access -->
        <main class="grid h-app place-items-center bg-void p-8 text-center text-white">
          <div class="max-w-sm">
            <p class="text-[17px] font-semibold">{sectionById(shell.refused).label} is not part of your access</p>
            <p class="mt-2 text-[13px] leading-relaxed text-text-dim">The castle's owner chooses what each person can open. Ask them if you need it.</p>
            {#if shell.sections.some((s) => !s.app)}
              <button class="micro expo t-hover mt-5 h-10 bg-chiral px-5 font-bold text-black" onclick={() => shell.setSection(shell.sections.find((s) => !s.app).id)}>OPEN {shell.sections.find((s) => !s.app).label.toUpperCase()}</button>
            {/if}
          </div>
        </main>
      {:else}
        <Section />
      {/if}
    </div>
  {/key}

  <WheelMenu />
  <UserMenu />
  <ContextMenu />
  <ConvertDialog />
  <PreviewModal />
  <MusicBar />
  <DownloadBar />
  <ConnectModal />
  <AskDialog />
  <Toasts />
  <JoinPrompt />
  <StableCall />
  <DropZone />
  <BackupDialog />
  <TransfersPanel />
  <UpdateNotice />
  <YourPassword />
  <PadHints />
  <TvStrip />
  {#if SHOWCASE}<ShowcaseBanner />{/if}
  <!-- Each section's tutorial: on by itself in the showcase, from Settings anywhere else. -->
  <Tour />
{/if}
