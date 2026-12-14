<!-- DockedPhones: the Android phones plugged into the box. For each: whether it answers,
     its battery and heat, whether its screen is on, and how long ago its screen came on, a
     person touched it (or Castle did, from afar), and the box last heard from it.

     The box reads all of it from the phone over its cable (castled/src/docked.rs); nothing
     here changes a phone. Screen opens PhoneScreen, which does: it shows the phone's screen
     and sends taps and typing to it. source: where Automation Stable reads from. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { Smartphone, BatteryCharging, Battery, Thermometer, Sun, Moon, Hand, Wifi, Bluetooth, Cable, TriangleAlert, MonitorSmartphone, ListChecks } from '@lucide/svelte';
  import Notice from '../Notice.svelte';
  import { NOT_HOSTED } from '../../lib/hosted.js';
  import PhoneScreen from './PhoneScreen.svelte';
  import PhoneTasks from './PhoneTasks.svelte';

  const REFRESH_MS = 5000;
  // A game or a server draws more than a slow port gives: under this the phone drains while docked.
  const SLOW_PORT_MILLIAMPS = 900;
  // Warm enough to say so. A phone working all day on a charger sits in the thirties.
  const HOT_CELSIUS = 40;
  const STATES = {
    ready: { label: 'ANSWERING', tone: 'text-live' },
    locked: { label: 'NOT ALLOWED YET', tone: 'text-chiral' },
    offline: { label: 'NOT ANSWERING', tone: 'text-text-faint' },
  };

  let { source } = $props();

  let docked = $state(null); // { available, reason, phones } once read
  let problem = $state('');
  let screenOf = $state(''); // the serial of the phone whose screen is open
  let tasksOf = $state(''); // the serial of the phone whose tasks are open
  let darkening = $state(''); // the serial of the phone being switched to dark or back
  // As the list last read it, so the open screen hears when the phone wakes or sleeps.
  // A list read that missed it once does not close the screen: that shows the phone not answering.
  const screenPhone = $derived(screenOf ? docked?.phones.find((p) => p.id === screenOf) || { id: screenOf } : null);

  async function read(from) {
    if (typeof from?.docked !== 'function') return;
    try {
      const next = await from.docked();
      if (from === source) {
        docked = next;
        problem = '';
      }
    } catch (err) {
      if (from === source) problem = err?.message || 'The docked phones could not be read';
    }
  }

  $effect(() => {
    const from = source;
    docked = null;
    read(from);
    return every('stable.phones', () => read(from), REFRESH_MS);
  });

  // Dark mode: lowest brightness and never sleeping while plugged in (castled/src/docked/dark.rs).
  async function setDark(phone, on) {
    const from = source;
    darkening = phone.id;
    try {
      await from.dockedDark(phone.id, on);
      await read(from);
    } catch (err) {
      if (from === source) problem = err?.message || 'The phone did not change';
    } finally {
      darkening = '';
    }
  }

  /** 75 -> "1 min ago", 7300 -> "2 h ago". */
  function ago(seconds) {
    if (seconds == null) return 'unknown';
    if (seconds < 60) return `${seconds} s ago`;
    if (seconds < 3600) return `${Math.floor(seconds / 60)} min ago`;
    if (seconds < 86400) return `${Math.floor(seconds / 3600)} h ago`;
    return `${Math.floor(seconds / 86400)} d ago`;
  }

  const reachedAgo = (phone) => (phone.reached ? Math.max(0, Math.round((Date.now() - phone.reached) / 1000)) : null);
  // Castle's own record of its last use from afar (castled/src/docked/used.rs).
  const usedAgo = (phone) => (phone.usedAt ? Math.max(0, Math.round((Date.now() - phone.usedAt) / 1000)) : null);
  const used = (phone) => (phone.usedAt ? `${ago(usedAgo(phone))}${phone.usedHow ? `, ${phone.usedHow}` : ''}` : 'never');
  const onOff = (value) => (value == null ? 'unknown' : value ? 'on' : 'off');
</script>

{#snippet fact(Icon, label, value, warn = false)}
  <div class="flex items-center gap-2.5 border border-hairline-faint bg-black/30 px-3 py-2.5">
    <Icon class="h-4 w-4 shrink-0 {warn ? 'text-chiral' : 'text-text-faint'}" strokeWidth={1.75} />
    <div class="min-w-0">
      <p class="micro text-text-faint">{label}</p>
      <p class="truncate text-[13px] {warn ? 'text-chiral' : 'text-white'}">{value}</p>
    </div>
  </div>
{/snippet}

{#if typeof source?.docked !== 'function'}
  <Notice icon={Smartphone} title="NO PHONES IN THE DEMO">
    Plug an Android phone into a Castle box with its cable and it shows here: whether it is awake, its battery, and when it was last touched.
  </Notice>
{:else if problem === NOT_HOSTED}
  <p class="text-[13px] text-text-dim">{NOT_HOSTED}</p>
{:else if problem}
  <Notice icon={Smartphone} title="DOCKED PHONES UNAVAILABLE">{problem}</Notice>
{:else if !docked}
  <p class="micro text-text-faint">ASKING THE BOX</p>
{:else if !docked.available}
  <Notice icon={Cable} title="THE BOX CANNOT TALK TO PHONES YET">{docked.reason}</Notice>
{:else if !docked.phones.length}
  <Notice icon={Cable} title="NO PHONE PLUGGED IN">
    Plug an Android phone into the box with a data cable. On the phone, turn on USB debugging (Settings, Developer options) and accept
    this box with <span class="text-white">Always allow</span> ticked.
  </Notice>
{:else}
  <p class="micro mb-3 text-text-faint">{docked.phones.length} DOCKED</p>
  <div class="grid gap-4 xl:grid-cols-2">
    {#each docked.phones as phone (phone.id)}
      {@const state = STATES[phone.state] || STATES.offline}
      {@const slow = phone.chargeMilliamps != null && phone.chargeMilliamps < SLOW_PORT_MILLIAMPS}
      <article class="hud-corners glass p-4">
        <header class="mb-3 flex items-center gap-3">
          <Smartphone class="h-6 w-6 shrink-0 text-text-dim" strokeWidth={1.5} />
          <div class="min-w-0 flex-1">
            <h2 class="truncate text-[15px] font-semibold text-white">{phone.name || 'Android phone'}</h2>
            <p class="micro truncate text-text-faint">{phone.android ? `ANDROID ${phone.android} · ` : ''}…{phone.id.slice(-4)}</p>
          </div>
          <span class="micro shrink-0 {state.tone}">{state.label}</span>
        </header>
        {#if (phone.state === 'ready' && typeof source.dockedScreen === 'function') || typeof source.dockedTasks === 'function'}
          <div class="mb-3 grid grid-cols-2 gap-2 sm:flex">
            {#if phone.state === 'ready' && typeof source.dockedScreen === 'function'}
              <button
                class="expo t-hover micro flex h-10 items-center justify-center gap-2 border border-chiral/60 px-3 font-bold text-chiral transition-colors hover:bg-chiral-dim"
                onclick={() => (screenOf = phone.id)}
                title="See its screen and use it from here"
              >
                <MonitorSmartphone class="h-4 w-4" /> SCREEN
              </button>
            {/if}
            {#if typeof source.dockedTasks === 'function'}
              <button
                class="expo t-hover micro flex h-10 items-center justify-center gap-2 border px-3 font-bold transition-colors {tasksOf === phone.id ? 'border-chiral/60 bg-chiral-dim text-chiral' : 'border-hairline text-white hover:border-chiral/60'}"
                onclick={() => (tasksOf = tasksOf === phone.id ? '' : phone.id)}
                aria-expanded={tasksOf === phone.id}
                title="Lines the phone runs on its own: open an app, tap, type, wait"
              >
                <ListChecks class="h-4 w-4" /> TASKS
              </button>
            {/if}
            {#if phone.state === 'ready' && typeof source.dockedDark === 'function'}
              <button
                class="expo t-hover micro flex h-10 items-center justify-center gap-2 border px-3 font-bold transition-colors disabled:opacity-40 {phone.dark ? 'border-chiral/60 bg-chiral-dim text-chiral' : 'border-hairline text-white hover:border-chiral/60'}"
                onclick={() => setDark(phone, !phone.dark)}
                disabled={darkening === phone.id}
                aria-pressed={Boolean(phone.dark)}
                title={phone.dark ? 'Put back the brightness and sleep settings it had' : 'Lowest brightness, and the screen never sleeps while plugged in, so a game or tasks keep running'}
              >
                <Moon class="h-4 w-4" /> {darkening === phone.id ? 'ASKING' : phone.dark ? 'DARK: ON' : 'DARK'}
              </button>
            {/if}
          </div>
        {/if}
        {#if phone.state === 'locked'}
          <p class="text-[13px] leading-relaxed text-text-dim">
            The phone has not accepted this box. Unlock it and accept the "Allow USB debugging?" question with <span class="text-white">Always allow</span> ticked.
          </p>
        {:else if phone.state !== 'ready'}
          <p class="text-[13px] leading-relaxed text-text-dim">It is plugged in but does not answer. It may be starting up, or its cable only charges.</p>
        {:else}
          <div class="grid grid-cols-2 gap-2">
            {@render fact(phone.awake ? Sun : Moon, 'SCREEN', phone.awake == null ? 'unknown' : `${phone.awake ? 'on' : 'off'}${phone.dark ? ', dark' : ''}${phone.screenLocked ? ', locked' : ''}${phone.screenWidth ? ` · ${phone.screenWidth}×${phone.screenHeight}` : ''}`)}
            {@render fact(phone.charging ? BatteryCharging : Battery, 'BATTERY', phone.battery == null ? 'unknown' : `${phone.battery}%${phone.charging ? ', charging' : ', not charging'}`, !phone.charging)}
            {@render fact(Sun, 'SCREEN CAME ON', ago(phone.screenOnAgo))}
            {@render fact(Moon, 'SCREEN WENT OFF', ago(phone.screenOffAgo))}
            {#if phone.touchedByCastle}
              {@render fact(Hand, 'LAST TOUCHED, BY CASTLE', ago(phone.touchedAgo))}
            {:else}
              {@render fact(Hand, 'LAST TOUCHED BY A PERSON', ago(phone.touchedAgo))}
            {/if}
            {@render fact(MonitorSmartphone, 'LAST USED FROM CASTLE', used(phone))}
            {@render fact(Cable, 'LAST ANSWERED THE BOX', ago(reachedAgo(phone)))}
            {@render fact(Thermometer, 'TEMPERATURE', phone.celsius == null ? 'unknown' : `${phone.celsius.toFixed(1)} °C`, phone.celsius >= HOT_CELSIUS)}
            {@render fact(Cable, 'PORT GIVES', phone.chargeMilliamps == null ? 'unknown' : `${phone.chargeMilliamps} mA`, slow)}
            {@render fact(Wifi, 'WI-FI', onOff(phone.wifi))}
            {@render fact(Bluetooth, 'BLUETOOTH', onOff(phone.bluetooth))}
          </div>
          {#if slow}
            <p class="mt-3 flex items-start gap-2 text-[12px] leading-relaxed text-chiral">
              <TriangleAlert class="mt-0.5 h-4 w-4 shrink-0" strokeWidth={1.75} />
              <span>This port gives {phone.chargeMilliamps} mA. A phone running an app all day draws more than that and will slowly drain while docked. A blue USB 3 port or a powered hub gives more.</span>
            </p>
          {/if}
        {/if}
        {#if tasksOf === phone.id}
          <PhoneTasks {source} {phone} />
        {/if}
      </article>
    {/each}
  </div>
{/if}

{#if screenPhone}
  <PhoneScreen {source} phone={screenPhone} onclose={() => (screenOf = '')} />
{/if}
