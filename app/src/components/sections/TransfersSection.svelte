<!-- TransfersSection: everything moving to, from and on the box, in one place.
     History: every upload, download and box download the box has seen, live and kept for
     good (TransferHistory; the owner sees everyone's). This device: the uploads and downloads it started in this visit (lib/transfers.js; the
     page keeps them, so another device's are not here). On the box: copies and conversions
     (castled/src/jobs.rs, GET /jobs), each person seeing only their own, with Stop. Disks right
     now: which disks are reading and writing and which programs are doing it, the same live
     numbers as Box > Activity (only an admin may read those). -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { History, ShieldCheck, ArrowUpDown, Smartphone, Server, HardDrive, Upload, Download, Copy, Clapperboard, LoaderCircle, Check, X, CircleSlash, Inbox } from '@lucide/svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { fmtSize, fmtDate } from '../../lib/format.js';

  // When it started: the time today, the day before that.
  const when = (ts) => (Date.now() - ts < 864e5 ? new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' }) : fmtDate(ts));
  import { countTransfers, jobPercent, transferWord, isEnded, DEMO_JOBS } from '../../lib/transfers.js';
  import SectionFrame from '../SectionFrame.svelte';
  import Notice from '../Notice.svelte';
  import HostActivity from '../box/HostActivity.svelte';
  import TransferHistory from '../TransferHistory.svelte';
  import BackupJobs from '../BackupJobs.svelte';
  import FolderPicker from '../FolderPicker.svelte';

  import Services from '../Services.svelte';
  const VIEWS = [
    { id: 'all', label: 'Everything', icon: ArrowUpDown },
    { id: 'services', label: 'Services', icon: Download },
    { id: 'history', label: 'Uploads and downloads', icon: History },
    { id: 'backups', label: 'Backups', icon: ShieldCheck },
    { id: 'device', label: 'This device', icon: Smartphone },
    { id: 'box', label: 'On the box', icon: Server },
    { id: 'disks', label: 'Disks right now', icon: HardDrive },
  ];
  // How often the box is asked about its copies while this section is open.
  const JOBS_MS = 2000;

  // A link may name the view: /?section=transfers&view=disks
  const linked = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('view');
  let view = $state(VIEWS.some((v) => v.id === linked) ? linked : 'all');
  let jobsProblem = $state('');

  const canAskJobs = $derived(typeof store.adapter.jobs === 'function');
  const historySource = $derived(store.boxUrl ? store.adapter : null);
  const jobs = $derived(store.isDemo && !store.jobs.length ? DEMO_JOBS : store.jobs);
  const runningJobs = $derived(jobs.filter((j) => j.state === 'running').length);
  const counts = $derived(countTransfers(store.transfers));
  const items = $derived(
    VIEWS.map((v) => ({
      ...v,
      count: v.id === 'device' ? counts.active || undefined : v.id === 'box' ? runningJobs || undefined : undefined,
    })),
  );
  const subtitle = $derived.by(() => {
    const going = counts.active + runningJobs;
    if (!going) return 'Nothing moving right now';
    return going === 1 ? 'One thing moving' : `${going} things moving`;
  });
  // The disks are an admin's to read (the box refuses a member /host/activity).
  const source = $derived(shell.isAdmin ? shell.boxSource : null);

  $effect(() => {
    if (!canAskJobs || (view !== 'all' && view !== 'box')) return;
    const run = async () => {
      try {
        await store.loadJobs();
        jobsProblem = '';
      } catch (err) {
        jobsProblem = err?.message || 'The box did not answer.';
      }
    };
    run();
    return every('transfers.jobs', run, JOBS_MS);
  });

  const STATE_ICON = { waiting: LoaderCircle, running: LoaderCircle, handed: Check, done: Check, failed: X, stopped: CircleSlash };
  const stateTone = (state) => (state === 'failed' ? 'text-red-400' : state === 'running' || state === 'waiting' ? 'text-chiral' : 'text-text-faint');
  const jobWord = (job) =>
    job.state === 'running' ? (job.what === 'convert' ? 'Converting' : 'Copying')
    : job.state === 'done' ? 'Done'
    : job.state === 'failed' ? 'Failed'
    : 'Stopped';
</script>

{#snippet deviceList()}
  <div class="flex items-center gap-3">
    <p class="micro flex-1 text-text-faint">THIS DEVICE</p>
    {#if store.transfers.some(isEnded)}
      <button class="micro expo t-hover border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => store.clearTransfers()}>CLEAR FINISHED</button>
    {/if}
  </div>
  {#if !store.transfers.length}
    <p class="mt-2 text-[13px] text-text-dim">Nothing sent or saved from this device yet. Uploads and downloads you start in Storage show here while this page stays open.</p>
  {:else}
    <ul class="glass mt-2 divide-y divide-hairline-faint">
      {#each store.transfers as t (t.id)}
        {@const Icon = STATE_ICON[t.state] || LoaderCircle}
        {@const Kind = t.kind === 'upload' ? Upload : Download}
        <li class="flex items-center gap-3 px-3 py-2.5">
          <Kind class="h-4 w-4 shrink-0 text-text-faint" />
          <div class="min-w-0 flex-1">
            <p class="truncate text-[14px] font-medium text-white" title={t.name}>{t.name}</p>
            <p class="truncate text-[12px] text-text-faint">
              {t.kind === 'upload' ? `To ${t.to}` : 'To this device'}{t.size ? ` · ${fmtSize(t.size)}` : ''} · {when(t.started)}
            </p>
            {#if t.state === 'running'}
              <span class="mt-1.5 block h-0.5 w-full overflow-hidden bg-white/[0.08]"><span class="moving block h-full w-1/3 bg-chiral"></span></span>
            {/if}
            {#if t.error}<p class="mt-1 break-words text-[12px] text-red-400">{t.error}</p>{/if}
          </div>
          <span class="micro flex shrink-0 items-center gap-1.5 {stateTone(t.state)}">
            <Icon class="h-3.5 w-3.5 {t.state === 'running' ? 'animate-spin' : ''}" />{transferWord(t).toUpperCase()}
          </span>
        </li>
      {/each}
    </ul>
    <p class="micro mt-2 text-text-faint">A FILE GOES ONE AT A TIME · A DOWNLOAD GIVEN TO THE BROWSER IS SAVED BY THE BROWSER</p>
  {/if}
{/snippet}

{#snippet boxList()}
  <p class="micro text-text-faint">ON THE BOX</p>
  {#if !canAskJobs && !store.isDemo}
    <p class="mt-2 text-[13px] text-text-dim">Copies and conversions are made by a Castle box. Connect one in Settings.</p>
  {:else if !jobs.length}
    <p class="mt-2 text-[13px] text-text-dim">No copies or conversions running or just finished. Start one from Storage (Copy to, or Convert).</p>
  {:else}
    <ul class="glass mt-2 divide-y divide-hairline-faint">
      {#each jobs as job (job.id)}
        {@const share = jobPercent(job)}
        {@const Kind = job.what === 'convert' ? Clapperboard : Copy}
        <li class="flex items-center gap-3 px-3 py-2.5">
          <Kind class="h-4 w-4 shrink-0 text-text-faint" />
          <div class="min-w-0 flex-1">
            <p class="truncate text-[14px] font-medium text-white" title={job.name}>{job.name}</p>
            <p class="truncate text-[12px] text-text-faint">
              {job.what === 'convert' ? `Into ${job.to}` : `To ${job.to}`}
              {#if job.what !== 'convert' && job.bytesTotal} · {fmtSize(job.bytes)} of {fmtSize(job.bytesTotal)} · {job.files} of {job.filesTotal} {job.filesTotal === 1 ? 'file' : 'files'}{/if}
              {#if job.started} · {when(job.started)}{/if}
            </p>
            {#if job.state === 'running'}
              <span class="mt-1.5 block h-0.5 w-full overflow-hidden bg-white/[0.08]">
                {#if share == null}<span class="moving block h-full w-1/3 bg-chiral"></span>{:else}<span class="block h-full bg-chiral transition-[width] duration-500" style:width="{share}%"></span>{/if}
              </span>
            {/if}
            {#if job.error}<p class="mt-1 break-words text-[12px] text-red-400">{job.error}</p>{/if}
          </div>
          <span class="micro shrink-0 tabular-nums {stateTone(job.state)}">{jobWord(job).toUpperCase()}{job.state === 'running' && share != null ? ` ${share}%` : ''}</span>
          {#if job.state === 'running' && !store.isDemo}
            <button class="micro expo t-hover shrink-0 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => store.stopJob(job.id)}>STOP</button>
          {/if}
        </li>
      {/each}
    </ul>
  {/if}
  {#if jobsProblem}<p class="mt-2 text-[13px] text-chiral">{jobsProblem}</p>{/if}
{/snippet}

{#snippet disks()}
  {#if !source}
    <Notice icon={HardDrive} title={store.boxUrl || store.isDemo ? 'THE DISKS ARE THE ADMIN’S TO SEE' : 'NO BOX CONNECTED'}>
      {store.boxUrl || store.isDemo ? 'What the box’s disks are doing is shown to its admins only.' : 'Connect a Castle box in Settings to see its disks.'}
    </Notice>
  {:else}
    {#key source}
      <HostActivity {source} disksOnly />
    {/key}
  {/if}
{/snippet}

<SectionFrame title="Downloads" {subtitle} tag={store.isDemo ? 'SAMPLE DATA' : ''} {items} active={view} onselect={(id) => (view = id)}>
  {#if view === 'all'}
    <div class="flex min-w-0 flex-col gap-8">
      <section>{@render deviceList()}</section>
      <section><TransferHistory source={historySource} showHistory={false} /></section>
      {#if store.adapter?.isBox}<section><p class="micro mb-2 text-text-faint">YOUR BACKUPS</p><BackupJobs compact /></section>{/if}
      <section>{@render boxList()}</section>
      <section>{@render disks()}</section>
    </div>
  {:else if view === 'services'}
    {#key store.adapter}<Services />{/key}
  {:else if view === 'history'}
    <TransferHistory source={historySource} />
  {:else if view === 'backups'}
    {#if store.adapter?.isBox}<BackupJobs />{:else}<Notice icon={Inbox} title="NO BOX">Backups go to a Castle box. Connect one in Settings.</Notice>{/if}
  {:else if view === 'device'}
    {@render deviceList()}
  {:else if view === 'box'}
    {@render boxList()}
  {:else if view === 'disks'}
    {@render disks()}
  {:else}
    <Notice icon={Inbox} title="NOTHING HERE">Pick a view on the left.</Notice>
  {/if}
</SectionFrame>

<!-- Backups' "check a backup already on the box" asks which folder here (BackupJobs). -->
<FolderPicker />

<style>
  /* An upload or download whose bytes are not counted: a bar that keeps moving. */
  .moving {
    animation: moving 1.4s ease-in-out infinite;
  }
  @keyframes moving {
    from { transform: translateX(-100%); }
    to { transform: translateX(300%); }
  }
  @media (prefers-reduced-motion: reduce) {
    .moving { animation: none; width: 100%; opacity: 0.5; }
  }
</style>
