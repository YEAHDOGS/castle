<!-- BackupJobs: your backups and copies, each as a timeline. Look at the folder, the
     compression sample, the folder's own checksums, hash and send, read back on the box, the
     sums written, done: each step with when it ran, how long, how much and how fast, and what
     it found. A job that is moving shows how far it is; one that ended can be verified again
     (the box reads every file back and checks it against the SHA256SUMS it wrote).

     Only ever your own: the box answers each person with their jobs alone, the owner included
     (castled/src/backups.rs). In the desktop app the folders this computer is sending are
     listed too, with Pause and Resume; they carry on by themselves after a restart. -->
<script>
  import { ShieldCheck, Copy, CircleCheck, CircleX, CircleDashed, LoaderCircle, RotateCcw, Pause, Play, X, ChevronDown, ChevronRight, Monitor } from '@lucide/svelte';
  import { store } from '../lib/store.svelte.js';
  import { backupFlow, isDesktop, invoke } from '../lib/backup-flow.svelte.js';
  import { STEP_WORDS, durationWords } from '../lib/backup.js';
  import { fromPicked } from '../lib/dropped.js';
  import { isHostId, hostPath } from '../lib/computer.js';
  import { fmtSize, fmtDate } from '../lib/format.js';

  let { compact = false } = $props();

  const EVERY_MS = 2500;
  let jobs = $state([]);
  let local = $state([]); // the desktop app's senders (app/src-tauri/src/backups.rs)
  let heard = $state({}); // local id → its last event
  let problem = $state('');
  let opened = $state(new Set());
  let asking = $state(new Set());
  // "Carry on": the folder of a job this page was sending is picked again (lib/backup-flow.svelte.js).
  let carryInput = $state(null);
  let carrying = null;

  function pickToCarryOn(job) {
    carrying = job;
    carryInput?.click();
  }

  function onCarry(e) {
    const items = fromPicked(e.target.files);
    e.target.value = '';
    if (carrying && items.length) backupFlow.carryOn(carrying, items);
    carrying = null;
  }

  /**
   * A job still sending that nothing here sends and the box has heard nothing of for a while
   * (the page that sent it was closed): it can be carried on by picking its folder again.
   */
  const STALLED_MS = 10 * 60 * 1000;
  const isStalled = (job, mine) => job.state === 'sending' && !mine && !backupFlow.live[job.id] && !backupFlow.paused[job.id] && Date.now() - (job.updated || 0) > STALLED_MS;

  /** The time left at the rate so far: "about 1 h 52 min left". */
  const leftWords = (p) => (p.rate > 0 && p.total > p.bytes ? `about ${durationWords(((p.total - p.bytes) / p.rate) * 1000)} left` : '');
  /** What the box says a read-back waits for, as a sentence. */
  const waitingWords = (w) => w.charAt(0).toUpperCase() + w.slice(1);

  const call = $derived(backupFlow.boxCall);
  const desktop = isDesktop();

  const when = (ts) => (ts ? (Date.now() - ts < 864e5 ? new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit', second: '2-digit' }) : `${fmtDate(ts)} ${new Date(ts).toLocaleTimeString([], { hour: 'numeric', minute: '2-digit' })}`) : '');
  const rateOf = (s) => (s.bytes && s.ended > s.started ? `${fmtSize((s.bytes * 1000) / (s.ended - s.started))}/s` : '');
  const STATE_WORDS = { sending: 'Sending', verifying: 'Reading back', verified: 'Verified', failed: 'Failed', stopped: 'Stopped' };

  async function load() {
    if (!call) return;
    try {
      const res = await call('/backups');
      jobs = (await res.json()).jobs || [];
      problem = '';
    } catch (err) {
      problem = err?.status === 404 ? 'This box is older than backups. Update Castle on the box to use them.' : err?.message || 'The box did not answer.';
    }
    if (desktop) {
      try {
        local = await invoke('backup_local');
      } catch {
        local = [];
      }
    }
  }

  $effect(() => {
    if (!call) return;
    let stopped = false;
    let timer;
    const run = async () => {
      if (stopped) return;
      if (!document.hidden) await load();
      if (!stopped) timer = setTimeout(run, EVERY_MS);
    };
    run();
    return () => {
      stopped = true;
      clearTimeout(timer);
    };
  });

  // The desktop app's senders say each step and how far they are as it happens.
  $effect(() => {
    if (!desktop) return;
    let unlisten = null;
    let gone = false;
    import('@tauri-apps/api/event').then(({ listen }) =>
      listen('castle-backup', (e) => {
        heard = { ...heard, [e.payload.local]: e.payload.event };
        if (['done', 'failed', 'paused', 'started'].includes(e.payload.event?.event)) load();
      }).then((u) => (gone ? u() : (unlisten = u))),
    );
    return () => {
      gone = true;
      unlisten?.();
    };
  });

  /** How far a job is, from what its sender last said (this page's or this computer's). */
  function progressOf(job) {
    const said = backupFlow.live[job.id] || Object.values(heard).find((e) => e?.job === job.id) || local.find((l) => l.job === job.id)?.last;
    if (job.state === 'verifying' && job.verify) return { step: 'verify', bytes: job.verify.bytes, total: job.verify.total, waiting: job.verify.waiting };
    if (said?.event === 'progress') return said;
    if (job.state === 'sending') return { step: 'send', bytes: job.bytesLanded, total: job.bytesTotal };
    return null;
  }

  async function verify(job, again) {
    asking = new Set([...asking, job.id]);
    try {
      await call(`/backups/${encodeURIComponent(job.id)}/verify`, { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify({ again }) });
      await load();
    } catch (err) {
      store.toast(err?.message || 'The box could not start reading it back');
    } finally {
      asking = new Set([...asking].filter((id) => id !== job.id));
    }
  }

  /**
   * A backup already on the box with its own SHA256SUMS (one made by hand or by a script):
   * picked, then read back and checked where it is, and kept here with Verify again.
   */
  function pickToCheck() {
    store.picker = { mode: 'adopt', any: true, title: 'CHECK WHICH FOLDER', verb: 'CHECK THIS FOLDER', ids: [], start: store.files?.backups || 'root', onpick: check };
  }

  async function check(id) {
    const body = isHostId(id) ? { route: 'host', place: hostPath(id) } : { route: 'vault', place: id };
    try {
      await call('/backups/adopt', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) });
      await load();
    } catch (err) {
      store.toast(err?.message || 'The box could not check that folder');
    }
  }

  /** Ends a job for good on the box: it stops waiting to be sent (the history keeps it). */
  async function stopOnBox(id) {
    await call(`/backups/${encodeURIComponent(id)}/cancel`, { method: 'POST' });
  }

  async function stop(job) {
    try {
      await stopOnBox(job.id);
      const { [job.id]: _, ...rest } = backupFlow.paused;
      backupFlow.paused = rest;
      await load();
    } catch (err) {
      store.toast(err?.message || 'The box could not stop it');
    }
  }

  async function act(cmd, l) {
    try {
      await invoke(cmd, cmd === 'backup_resume' ? { local: l.local, bearer: store.adapter?.token || null } : { local: l.local });
      // Stopped on this computer for good: the box's job is ended too, not left sending.
      if (cmd === 'backup_forget' && l.job) await stopOnBox(l.job).catch(() => {});
      await load();
    } catch (err) {
      store.toast(String(err?.message || err));
    }
  }

  function toggle(id) {
    const next = new Set(opened);
    next.has(id) ? next.delete(id) : next.add(id);
    opened = next;
  }

  // Jobs on this computer the box has not heard of yet (just started, or the box was away).
  const localOnly = $derived(local.filter((l) => !l.job || !jobs.some((j) => j.id === l.job)));
  const localFor = (job) => local.find((l) => l.job === job.id);
</script>

{#if call}
  <input bind:this={carryInput} type="file" webkitdirectory class="hidden" onchange={onCarry} />
  <div class="space-y-2">
    {#if !compact}
      <div class="flex justify-end">
        <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={pickToCheck} title="A folder on the box with its own SHA256SUMS: read back and checked, nothing in it changed"><ShieldCheck class="h-3.5 w-3.5" />CHECK A BACKUP ALREADY ON THE BOX</button>
      </div>
    {/if}
    {#if problem}<p class="text-[13px] text-text-dim">{problem}</p>{/if}

    {#each localOnly as l (l.local)}
      {@const e = heard[l.local] || l.last}
      <div class="border border-hairline px-3 py-2.5">
        <div class="flex items-center gap-2">
          <Monitor class="h-4 w-4 shrink-0 text-bridge" />
          <p class="min-w-0 flex-1 truncate text-[13px] text-white">{l.folder} <span class="text-text-faint">from {l.source}</span></p>
          <span class="micro text-text-dim">{(l.outcome || 'starting').toUpperCase()}</span>
        </div>
        {#if l.error}<p class="mt-1 text-[12px] text-down">{l.error}</p>{:else if e?.event === 'progress'}<p class="mt-1 text-[12px] text-text-dim">{STEP_WORDS[e.step] || e.step}: {fmtSize(e.bytes)} of {fmtSize(e.total)}</p>{/if}
      </div>
    {/each}

    {#each jobs as job (job.id)}
      {@const p = progressOf(job)}
      {@const mine = localFor(job)}
      {@const open = opened.has(job.id)}
      {@const ModeIcon = job.mode === 'copy' ? Copy : ShieldCheck}
      {@const stalled = isStalled(job, mine)}
      {@const sendingHere = job.state === 'sending' && !!backupFlow.live[job.id]}
      {@const pausedHere = job.state === 'sending' && !!backupFlow.paused[job.id]}
      <div class="border border-hairline">
        <button class="expo t-hover flex w-full items-center gap-2.5 px-3 py-2.5 text-left hover:bg-white/[0.03]" onclick={() => toggle(job.id)} aria-expanded={open}>
          {#if open}<ChevronDown class="h-4 w-4 shrink-0 text-text-faint" />{:else}<ChevronRight class="h-4 w-4 shrink-0 text-text-faint" />{/if}
          <ModeIcon class="h-4 w-4 shrink-0 {job.state === 'verified' ? 'text-live' : job.state === 'failed' ? 'text-down' : 'text-chiral'}" />
          <span class="min-w-0 flex-1">
            <span class="block truncate text-[13px] text-white">{job.name}{#if mine}<Monitor class="ml-1.5 inline h-3 w-3 text-bridge" aria-label="Sent from this computer" />{/if}</span>
            <span class="block truncate text-[11px] text-text-faint">{job.place} · {job.filesTotal.toLocaleString()} files, {fmtSize(job.bytesTotal)} · {when(job.created)}</span>
          </span>
          <span class="micro shrink-0 {job.state === 'verified' ? 'text-live' : job.state === 'failed' ? 'text-down' : 'text-text-dim'}">{(mine?.outcome === 'paused' ? 'Paused' : STATE_WORDS[job.state] || job.state).toUpperCase()}</span>
        </button>

        {#if p && (job.state === 'sending' || job.state === 'verifying')}
          <div class="px-3 pb-2.5">
            <div class="h-1 overflow-hidden bg-white/10"><div class="h-full bg-chiral transition-[width]" style="width: {p.total ? Math.min(100, (p.bytes / p.total) * 100) : 0}%"></div></div>
            <p class="mt-1 text-[11px] text-text-dim">
              {#if p.waiting}{waitingWords(p.waiting)}{:else}{STEP_WORDS[p.step] || p.step}: {fmtSize(p.bytes)} of {fmtSize(p.total)}{#if p.rate}, {fmtSize(p.rate)}/s{/if}{#if leftWords(p)}, {leftWords(p)}{/if}{#if p.file} · {p.file}{/if}{/if}
            </p>
          </div>
        {/if}

        {#if job.report && !open}<p class="px-3 pb-2.5 text-[12px] text-text-dim">{job.report}</p>{/if}
        {#if job.error && !open}<p class="px-3 pb-2.5 text-[12px] text-down">{job.error}</p>{/if}

        {#if open}
          <ol class="border-t border-hairline-faint px-3 py-2">
            {#each job.steps as s (s.key)}
              <li class="flex gap-2.5 py-1.5">
                {#if s.state === 'done'}<CircleCheck class="mt-0.5 h-4 w-4 shrink-0 text-live" />{:else if s.state === 'failed'}<CircleX class="mt-0.5 h-4 w-4 shrink-0 text-down" />{:else if s.state === 'running'}<LoaderCircle class="mt-0.5 h-4 w-4 shrink-0 animate-spin text-chiral" />{:else}<CircleDashed class="mt-0.5 h-4 w-4 shrink-0 text-text-faint" />{/if}
                <div class="min-w-0 flex-1">
                  <p class="text-[13px] text-white">{STEP_WORDS[s.step] || s.step}</p>
                  <p class="text-[11px] text-text-faint">
                    {when(s.started)}{#if s.ended && s.ended >= s.started} · {durationWords(s.ended - s.started)}{/if}{#if s.bytes} · {fmtSize(s.bytes)}{/if}{#if s.files} · {s.files.toLocaleString()} {s.files === 1 ? 'file' : 'files'}{/if}{#if rateOf(s)} · {rateOf(s)}{/if}
                  </p>
                  {#if s.detail}<p class="text-[12px] {s.state === 'failed' ? 'text-down' : 'text-text-dim'}">{s.detail}</p>{/if}
                </div>
              </li>
            {/each}
          </ol>
          {#if job.report}<p class="px-3 pb-2 text-[12px] text-text-dim">{job.report}</p>{/if}
          {#if job.error}<p class="px-3 pb-2 text-[12px] text-down">{job.error}</p>{/if}
          {#if job.written?.sha256 && !compact}<p class="px-3 pb-2 text-[11px] text-text-faint">Beside it: {[job.written.sha256, job.written.md5, job.written.manifest].filter(Boolean).map((p) => p.split('/').pop()).join(', ')}</p>{/if}
        {/if}

        {#if job.written?.sha256 || (job.state === 'sending' && job.filesLanded >= job.filesTotal && !p?.file) || stalled || sendingHere || pausedHere || (mine && mine.outcome !== 'verified' && mine.outcome !== 'failed')}
          <div class="flex flex-wrap gap-2 border-t border-hairline-faint px-3 py-2">
            {#if job.written?.sha256 && job.state !== 'verifying'}
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white disabled:opacity-40" onclick={() => verify(job, true)} disabled={asking.has(job.id)}><RotateCcw class="h-3.5 w-3.5" />VERIFY AGAIN</button>
            {:else if job.state === 'sending' && job.filesLanded >= job.filesTotal && !mine}
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white disabled:opacity-40" onclick={() => verify(job, false)} disabled={asking.has(job.id)}><ShieldCheck class="h-3.5 w-3.5" />VERIFY</button>
            {:else if sendingHere}
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => backupFlow.pause(job.id)} title="Stops once the file under way is in"><Pause class="h-3.5 w-3.5" />PAUSE</button>
            {:else if pausedHere}
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => backupFlow.resumePaused(job.id)}><Play class="h-3.5 w-3.5" />RESUME</button>
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => stop(job)}><X class="h-3.5 w-3.5" />STOP</button>
            {:else if stalled}
              <!-- Nothing is sending it (the page that was closed or reloaded): pick the folder again. -->
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => pickToCarryOn(job)} title="Pick {job.source} again: what the box has is not sent again"><Play class="h-3.5 w-3.5" />CARRY ON</button>
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => stop(job)}><X class="h-3.5 w-3.5" />STOP</button>
            {/if}
            {#if mine && mine.outcome !== 'verified' && mine.outcome !== 'failed'}
              {#if mine.outcome === 'paused' || mine.outcome === 'stopped' || mine.outcome === 'waiting'}
                <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => act('backup_resume', mine)}><Play class="h-3.5 w-3.5" />RESUME</button>
              {:else}
                <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => act('backup_pause', mine)}><Pause class="h-3.5 w-3.5" />PAUSE</button>
              {/if}
              <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={() => act('backup_forget', mine)}><X class="h-3.5 w-3.5" />STOP SENDING</button>
            {/if}
          </div>
        {/if}
      </div>
    {:else}
      {#if !localOnly.length && !problem}<p class="text-[13px] text-text-faint">No backups yet. Drop a folder on Storage{desktop ? ' or on this window' : ''} to back it up.</p>{/if}
    {/each}
  </div>
{/if}
