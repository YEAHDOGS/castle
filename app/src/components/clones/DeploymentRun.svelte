<!-- DeploymentRun: one run of a deployment. The step it is on is shown large: a person's step
     with its instructions, an answer box when it asks something, and Done; a step the box
     does with Run (and "run every automatic step up to the next one that needs me") and its
     output as it arrives. Careful steps say so and only start on their own press. A failed
     step can be retried, any step skipped with a reason, and the run stopped. Below, every
     step with what happened to it. The box keeps the run (castled/src/deployments.rs), so
     another device sees the same thing.

     id: the run. catalog: the box's action catalog (may still be loading). nameOf: a
     deployment's name by id. onback: up to the deployment. -->
<script>
  import { untrack } from 'svelte';
  import { ChevronLeft, Play, FastForward, Check, SkipForward, RotateCcw, Square, TriangleAlert, LoaderCircle, Hand, Cpu, CircleCheck } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { shell } from '../../lib/shell.svelte.js';
  import { BTN, BTN_PRIMARY, BTN_STOP, INPUT } from '../../lib/clones-ui.js';
  import { KIND_LABEL, STEP_LABEL, STEP_TONE, RUN_LABEL, RUN_TONE, isCareful, paramWords, ago, stepHtml, PROSE } from '../../lib/deploy-ui.js';
  import Notice from '../Notice.svelte';

  let { source, id, catalog, nameOf, onback } = $props();

  const FAST_MS = 1000; // while a step runs
  const SLOW_MS = 5000; // otherwise, to see what another device did
  const CONFIRM_MS = 4000;
  const KIND_ICON = { person: Hand, action: Cpu, check: CircleCheck };

  let run = $state(null);
  let problem = $state('');
  let busy = $state(false);
  let answer = $state('');
  let skipping = $state(false);
  let reason = $state('');
  let confirmStop = $state(false);
  let openStep = $state('');

  const at = $derived(run ? run.steps.findIndex((s) => s.state !== 'done' && s.state !== 'skipped') : -1);
  const step = $derived(run && at >= 0 ? run.deployment.steps[at] : null);
  const slot = $derived(run && at >= 0 ? run.steps[at] : null);
  const working = $derived(!!run?.steps.some((s) => s.state === 'running'));
  const done = $derived(run ? run.steps.filter((s) => s.state === 'done' || s.state === 'skipped').length : 0);

  async function read(from = source) {
    try {
      const next = await from.deploymentRun(id);
      if (from !== source) return;
      run = next;
      problem = '';
    } catch (err) {
      if (from === source) problem = err?.message || 'The run could not be read';
    }
  }

  $effect(() => {
    const from = source;
    const which = id;
    untrack(() => {
      run = null;
      read(from);
    });
    let timer;
    const tick = async () => {
      if (!busy && which === id) await read(from);
      timer = setTimeout(tick, working ? FAST_MS : SLOW_MS);
    };
    timer = setTimeout(tick, FAST_MS);
    return () => clearTimeout(timer);
  });

  // A new step: clear what was typed for the last one.
  $effect(() => {
    void step?.id;
    untrack(() => {
      answer = '';
      reason = '';
      skipping = false;
    });
  });

  async function act(what, extra = {}, done = '') {
    if (!step) return;
    busy = true;
    try {
      run = await source.deploymentStep(run.id, step.id, what, extra);
      if (done) store.toast(done);
    } catch (err) {
      store.toast(err?.message || 'That did not work');
    } finally {
      busy = false;
    }
  }

  async function stop() {
    if (!confirmStop) {
      confirmStop = true;
      setTimeout(() => (confirmStop = false), CONFIRM_MS);
      return;
    }
    confirmStop = false;
    busy = true;
    try {
      run = await source.deploymentStop(run.id);
      store.toast('Run stopped');
    } catch (err) {
      store.toast(err?.message || 'The run could not be stopped');
    } finally {
      busy = false;
    }
  }

  function follow(e) {
    const link = e.target.closest?.('a[data-section]');
    if (!link) return;
    e.preventDefault();
    shell.openWith(link.dataset.section, link.dataset.view ? { view: link.dataset.view } : {});
  }

  const actionLabel = (s) => catalog?.actions.find((a) => a.id === s.action)?.label || s.action;
  const when = (ms) => (ms ? new Date(ms).toLocaleString([], { dateStyle: 'medium', timeStyle: 'short' }) : '');
</script>

{#snippet output(text)}
  <pre class="mt-3 max-h-72 overflow-auto whitespace-pre-wrap break-words border border-hairline bg-black/60 p-3 font-mono text-[11.5px] leading-relaxed text-text-dim">{text}</pre>
{/snippet}

<div class="mx-auto max-w-4xl">
  <button class="micro expo t-hover mb-3 flex items-center gap-1 text-text-faint hover:text-white" onclick={onback}><ChevronLeft class="h-4 w-4" />BACK</button>

  {#if problem}
    <Notice icon={Cpu} title="THIS RUN COULD NOT BE READ">{problem}</Notice>
  {:else if !run}
    <p class="micro text-text-faint">READING</p>
  {:else}
    <header class="mb-4">
      <div class="flex flex-wrap items-start gap-3">
        <div class="min-w-0 flex-1">
          <h2 class="text-[18px] font-bold leading-snug text-white">{run.deployment.name}</h2>
          <p class="micro mt-1 flex flex-wrap gap-x-3 text-text-faint">
            <span class={RUN_TONE[run.state]}>{RUN_LABEL[run.state] || run.state}</span>
            {#if run.target?.name}<span>{run.target.name.toUpperCase()}</span>{/if}
            <span>STARTED {when(run.started).toUpperCase()}</span>
            {#if run.ended}<span>ENDED {ago(run.ended).toUpperCase()}</span>{/if}
          </p>
        </div>
        {#if run.state === 'active'}
          <button class={BTN_STOP} disabled={busy} onclick={stop}><Square class="h-3.5 w-3.5 fill-current" />{confirmStop ? 'STOP THIS RUN?' : 'STOP'}</button>
        {/if}
      </div>
      <div class="mt-3 flex items-center gap-3">
        <div class="h-1.5 flex-1 bg-white/[0.06]" role="progressbar" aria-valuemin="0" aria-valuemax={run.steps.length} aria-valuenow={done}>
          <div class="h-full bg-chiral transition-all" style="width: {(done / run.steps.length) * 100}%"></div>
        </div>
        <span class="micro text-text-faint">{done} OF {run.steps.length}</span>
      </div>
    </header>

    {#if run.state === 'active' && step}
      {@const careful = isCareful(step)}
      {@const KindIcon = KIND_ICON[step.kind] || Cpu}
      <section class="hud-corners glass mb-6 p-4 sm:p-5 {careful ? 'border-chiral/50' : ''}" aria-live="polite">
        <p class="micro flex flex-wrap items-center gap-x-3 gap-y-1 text-text-faint">
          <span class="flex items-center gap-1.5 {step.kind === 'person' ? 'text-bridge' : 'text-chiral'}"><KindIcon class="h-3.5 w-3.5" />{step.kind === 'person' ? 'YOUR STEP' : KIND_LABEL[step.kind]}</span>
          <span>STEP {at + 1} OF {run.steps.length}</span>
          <span class={STEP_TONE[slot.state]}>{STEP_LABEL[slot.state] || slot.state}</span>
        </p>
        <h3 class="mt-2 text-[20px] font-bold leading-snug text-white sm:text-[22px]">{step.title}</h3>
        {#if careful}
          <p class="mt-2 flex items-start gap-2 border border-chiral/50 bg-chiral-dim px-3 py-2 text-[13px] text-white"><TriangleAlert class="mt-0.5 h-4 w-4 shrink-0 text-chiral" />Careful: this changes the {run.target?.kind === 'android' ? 'phone' : 'machine'}, so it only starts when you press Run for it.</p>
        {/if}
        {#if step.warning}<p class="mt-2 flex items-start gap-2 text-[13px] text-chiral"><TriangleAlert class="mt-0.5 h-4 w-4 shrink-0" />{step.warning}</p>{/if}
        {#if step.text}
          <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
          <div class="{PROSE} mt-3" onclick={follow}>{@html stepHtml(step.text)}</div>
        {/if}
        {#if step.kind !== 'person'}
          <p class="mt-3 break-words font-mono text-[12px] text-text-dim">{actionLabel(step)}{paramWords(step, catalog) ? ` · ${paramWords(step, catalog)}` : ''}</p>
        {/if}
        {#if slot.output}{@render output(slot.output)}{/if}

        {#if skipping}
          <form class="mt-4 flex flex-wrap gap-2" onsubmit={(e) => { e.preventDefault(); act('skip', { reason }, 'Step skipped'); }}>
            <input bind:value={reason} maxlength="300" placeholder="Why is it skipped?" class="{INPUT} min-w-[12rem] flex-1" aria-label="Why it is skipped" />
            <button type="submit" class={BTN} disabled={busy || !reason.trim()}><SkipForward class="h-3.5 w-3.5" /> SKIP IT</button>
            <button type="button" class={BTN} onclick={() => (skipping = false)}>CANCEL</button>
          </form>
        {:else if step.kind === 'person'}
          <form class="mt-4" onsubmit={(e) => { e.preventDefault(); act('confirm', { answer }); }}>
            {#if step.ask}
              <label class="mb-3 block">
                <span class="micro mb-1 block text-bridge">{step.ask.toUpperCase()}</span>
                <input bind:value={answer} maxlength="2000" class={INPUT} />
              </label>
            {/if}
            <div class="flex flex-wrap gap-2">
              <button type="submit" class={BTN_PRIMARY} disabled={busy}><Check class="h-4 w-4" /> DONE</button>
              <button type="button" class={BTN} onclick={() => (skipping = true)}><SkipForward class="h-3.5 w-3.5" /> SKIP</button>
            </div>
          </form>
        {:else if slot.state === 'running'}
          <p class="micro mt-4 flex items-center gap-2 text-chiral"><LoaderCircle class="h-4 w-4 animate-spin" />THE BOX IS ON IT</p>
        {:else}
          <div class="mt-4 flex flex-wrap gap-2">
            {#if slot.state === 'failed' || slot.state === 'interrupted'}
              <button class={BTN_PRIMARY} disabled={busy || working} onclick={() => act('retry')}><RotateCcw class="h-4 w-4" /> TRY AGAIN</button>
            {:else}
              <button class={BTN_PRIMARY} disabled={busy || working} onclick={() => act('run')}><Play class="h-4 w-4 fill-current" /> RUN THIS STEP</button>
              {#if !careful}
                <button class={BTN} disabled={busy || working} onclick={() => act('run-through')} title="Runs this step and the ones after it, up to the next that needs you or is careful"><FastForward class="h-3.5 w-3.5" /> RUN UNTIL IT NEEDS ME</button>
              {/if}
            {/if}
            <button class={BTN} disabled={busy} onclick={() => (skipping = true)}><SkipForward class="h-3.5 w-3.5" /> SKIP</button>
          </div>
        {/if}
      </section>
    {:else if run.state === 'done'}
      <section class="glass mb-6 p-4 text-center">
        <p class="micro text-live">EVERY STEP IS DONE</p>
        <p class="mt-1 text-[13px] text-text-dim">Finished {when(run.ended)}. What each step did is kept below.</p>
      </section>
    {:else if run.state === 'stopped'}
      <section class="glass mb-6 p-4 text-center">
        <p class="micro text-text-faint">THIS RUN WAS STOPPED</p>
        <p class="mt-1 text-[13px] text-text-dim">Start the deployment again for a new run. What was done is kept below.</p>
      </section>
    {/if}

    <h3 class="micro mb-2 text-text-faint">EVERY STEP</h3>
    <ol class="border border-hairline">
      {#each run.deployment.steps as s, i (s.id)}
        {@const r = run.steps[i]}
        {@const open = openStep === s.id}
        {@const more = r.output || r.answer || r.reason}
        <li class="border-b border-hairline-faint last:border-b-0 {i === at && run.state === 'active' ? 'bg-white/[0.03]' : ''}">
          <button class="flex w-full items-start gap-3 px-3 py-2.5 text-left" aria-expanded={open} disabled={!more} onclick={() => (openStep = open ? '' : s.id)}>
            <span class="micro w-6 shrink-0 pt-0.5 text-text-faint">{i + 1}</span>
            <span class="min-w-0 flex-1">
              <span class="block text-[14px] leading-snug {r.state === 'done' ? 'text-white' : 'text-text-dim'}">{s.title}</span>
              <span class="micro mt-0.5 flex flex-wrap gap-x-2 text-text-faint">
                <span class={s.kind === 'person' ? 'text-bridge' : ''}>{KIND_LABEL[s.kind]}</span>
                {#if isCareful(s)}<span class="text-chiral">CAREFUL</span>{/if}
                {#if r.by && r.ended}<span>{r.by.toUpperCase()} · {ago(r.ended).toUpperCase()}</span>{/if}
                {#if r.answer}<span class="normal-case text-text-dim">“{r.answer.length > 60 ? `${r.answer.slice(0, 60)}…` : r.answer}”</span>{/if}
              </span>
            </span>
            <span class="micro shrink-0 pt-0.5 {STEP_TONE[r.state]}">{STEP_LABEL[r.state] || r.state}</span>
          </button>
          {#if open}
            <div class="px-3 pb-3 pl-12">
              {#if r.answer}<p class="text-[13px] text-text-dim"><span class="micro text-bridge">ANSWER</span> {r.answer}</p>{/if}
              {#if r.reason}<p class="text-[13px] text-text-dim"><span class="micro text-text-faint">SKIPPED BECAUSE</span> {r.reason}</p>{/if}
              {#if r.output}{@render output(r.output)}{/if}
            </div>
          {/if}
        </li>
      {/each}
    </ol>
    {#if run.deployment.requires}<p class="mt-3 text-[12px] text-text-dim">This deployment needed “{nameOf(run.deployment.requires)}” finished first.</p>{/if}
  {/if}
</div>
