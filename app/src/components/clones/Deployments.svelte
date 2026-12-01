<!-- Deployments: plans for getting a machine the way it should be, as steps in order. Some
     steps are a person's (read, do, press Done), some are the box's (remove these apps,
     restart the phone), and some are checks. The list shows the built-in deployments and the
     box's own; a deployment's page shows its steps as a timeline, its past runs, and Start
     (choosing the docked phone when it runs against one); a run has a page of its own
     (DeploymentRun). The box keeps everything and does the work (castled/src/deployments.rs);
     a deployment made here can only use the box's fixed list of actions.

     source: where Automation Stable reads from. -->
<script>
  import { untrack } from 'svelte';
  import { ListChecks, Plus, Play, Copy, Pencil, Trash2, ChevronLeft, Smartphone, Monitor, Server, Hand, Cpu, CircleCheck, TriangleAlert, LoaderCircle, Lock } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { shell } from '../../lib/shell.svelte.js';
  import { backStep } from '../../lib/back.js';
  import { BTN, BTN_PRIMARY } from '../../lib/clones-ui.js';
  import { TARGET_LABEL, KIND_LABEL, RUN_LABEL, RUN_TONE, isCareful, paramWords, ago, stepHtml, PROSE } from '../../lib/deploy-ui.js';
  import Notice from '../Notice.svelte';
  import DeploymentRun from './DeploymentRun.svelte';
  import DeploymentEditor from './DeploymentEditor.svelte';

  let { source } = $props();

  const CONFIRM_MS = 4000;
  const TARGET_ICON = { android: Smartphone, pc: Monitor, box: Server, '': ListChecks };
  const KIND_ICON = { person: Hand, action: Cpu, check: CircleCheck };

  let deployments = $state(null);
  let runs = $state([]);
  let catalog = $state(null);
  let problem = $state('');
  let busy = $state(false);
  let page = $state({ kind: 'list' }); // { kind: 'list' } | { kind: 'deployment', id } | { kind: 'run', id }
  let editing = $state(null); // { initial } while the editor is open
  let confirming = $state('');
  let starting = $state(null); // { phones, chosen } while choosing a phone
  let openStep = $state(''); // the timeline step whose instructions are shown

  const shown = $derived(page.kind === 'deployment' ? deployments?.find((d) => d.id === page.id) : null);
  const builtIn = $derived((deployments || []).filter((d) => d.builtin));
  const mine = $derived((deployments || []).filter((d) => !d.builtin));
  const active = $derived(runs.filter((r) => r.state === 'active'));
  const runsOf = (id) => runs.filter((r) => r.deployment === id);
  const nameOf = (id) => deployments?.find((d) => d.id === id)?.name || id;

  async function load(from = source) {
    try {
      const [list, past] = await Promise.all([from.deployments(), from.deploymentRuns()]);
      if (from !== source) return;
      deployments = list;
      runs = past;
      problem = '';
    } catch (err) {
      if (from === source) problem = err?.message || 'Deployments could not be read';
    }
  }

  async function needCatalog() {
    if (!catalog) {
      try {
        catalog = await source.deploymentCatalog();
      } catch {
        /* the timeline shows actions by id until it is there */
      }
    }
    return catalog;
  }

  // A link can open a deployment (?deployment=id) or a run (?run=id) straight away.
  const linked = new URLSearchParams(location.search);
  const firstPage = linked.get('run') ? { kind: 'run', id: linked.get('run') } : linked.get('deployment') ? { kind: 'deployment', id: linked.get('deployment') } : { kind: 'list' };

  $effect(() => {
    const from = source;
    untrack(() => {
      deployments = null;
      catalog = null;
      page = firstPage;
      load(from);
      needCatalog();
    });
  });

  // Back goes up a page: a run or a deployment to the list.
  $effect(() =>
    backStep(() => {
      if (starting) {
        starting = null;
        return true;
      }
      if (page.kind === 'list') return false;
      goUp();
      return true;
    }),
  );

  function goUp() {
    if (page.kind === 'run') {
      const run = runs.find((r) => r.id === page.id);
      page = run && deployments?.some((d) => d.id === run.deployment) ? { kind: 'deployment', id: run.deployment } : { kind: 'list' };
    } else {
      page = { kind: 'list' };
    }
    load();
  }

  async function act(call, done) {
    busy = true;
    try {
      const out = await call();
      if (done) store.toast(done);
      return out;
    } catch (err) {
      store.toast(err?.message || 'That did not work');
      return null;
    } finally {
      busy = false;
    }
  }

  /** Start: a phone deployment first asks which docked phone. */
  async function start(d) {
    if (d.target !== 'android') return begin(d, '');
    busy = true;
    try {
      const docked = await source.docked();
      const phones = (docked?.phones || []).filter((p) => p.state !== 'offline');
      if (!docked?.available) store.toast(docked?.reason || 'The box cannot talk to phones yet');
      else if (!phones.length) store.toast('No phone is plugged into the box');
      else if (phones.length === 1 && phones[0].state === 'ready') return begin(d, phones[0].id);
      else starting = { phones, chosen: phones[0].id };
    } catch (err) {
      store.toast(err?.message || 'The docked phones could not be read');
    } finally {
      busy = false;
    }
  }

  async function begin(d, phone) {
    starting = null;
    const run = await act(() => source.deploymentStart(d.id, phone), 'Started');
    if (run) {
      runs = [{ id: run.id, deployment: d.id, name: d.name, target: run.target, state: run.state, started: run.started, done: 0, total: run.steps.length }, ...runs];
      page = { kind: 'run', id: run.id };
    }
  }

  function copyOf(d) {
    editing = { initial: { ...$state.snapshot(d), id: '', builtin: false, name: `${d.name} (my copy)` } };
  }

  const change = (d) => (editing = { initial: $state.snapshot(d) });

  /** A castle: link in a step's instructions opens that section of Castle. */
  function follow(e) {
    const link = e.target.closest?.('a[data-section]');
    if (!link) return;
    e.preventDefault();
    shell.openWith(link.dataset.section, link.dataset.view ? { view: link.dataset.view } : {});
  }

  async function save(def) {
    const saved = await act(() => source.deploymentSave(def), def.id ? 'Saved' : 'Deployment made');
    if (!saved) return;
    editing = null;
    await load();
    page = { kind: 'deployment', id: saved.id };
  }

  function twice(id, run) {
    if (confirming !== id) {
      confirming = id;
      setTimeout(() => confirming === id && (confirming = ''), CONFIRM_MS);
      return;
    }
    confirming = '';
    run();
  }

  async function remove(d) {
    if (await act(() => source.deploymentDelete(d.id), 'Deployment removed')) {
      page = { kind: 'list' };
      load();
    }
  }

  const counts = (d) => {
    const you = d.steps.filter((s) => s.kind === 'person').length;
    return `${d.steps.length} STEPS · ${you} FOR YOU · ${d.steps.length - you} BY THE BOX`;
  };
</script>

{#snippet card(d)}
  {@const Icon = TARGET_ICON[d.target] || ListChecks}
  {@const going = active.filter((r) => r.deployment === d.id).length}
  <li>
    <button onclick={() => { page = { kind: 'deployment', id: d.id }; openStep = ''; }}
      class="expo t-hover hud-corners glass flex h-full w-full flex-col p-4 text-left transition-colors hover:border-chiral/60">
      <span class="flex w-full items-start gap-3">
        <Icon class="mt-0.5 h-5 w-5 shrink-0 text-chiral" strokeWidth={1.5} />
        <span class="min-w-0 flex-1 text-[15px] font-bold leading-snug text-white">{d.name}</span>
        {#if going}<span class="mt-1.5 h-2 w-2 shrink-0 animate-pulse rounded-full bg-chiral" title="In progress"></span>{/if}
      </span>
      <span class="mt-1 flex-1"><span class="line-clamp-3 text-[12.5px] leading-relaxed text-text-dim">{d.purpose}</span></span>
      <span class="micro mt-3 flex flex-wrap gap-x-3 gap-y-1 text-text-faint">
        <span class="text-chiral">{TARGET_LABEL[d.target]?.toUpperCase()}</span>
        <span>{counts(d)}</span>
        {#if going}<span class="text-chiral">{going} IN PROGRESS</span>{/if}
      </span>
    </button>
  </li>
{/snippet}

{#snippet runRow(r)}
  <li>
    <button class="expo t-hover flex w-full flex-wrap items-center gap-x-3 gap-y-1 border-b border-hairline-faint px-3 py-2.5 text-left last:border-b-0 hover:bg-white/[0.03]" onclick={() => (page = { kind: 'run', id: r.id })}>
      <span class="min-w-0 flex-1">
        <span class="block truncate text-[14px] text-white">{r.name}</span>
        <span class="micro block truncate text-text-faint">{r.target?.name ? `${r.target.name.toUpperCase()} · ` : ''}STARTED {ago(r.started).toUpperCase()}{r.current && r.state === 'active' ? ` · ON: ${r.current.toUpperCase()}` : ''}</span>
      </span>
      <span class="micro text-text-faint">{r.done}/{r.total}</span>
      <span class="micro {RUN_TONE[r.state]}">{RUN_LABEL[r.state] || r.state}</span>
    </button>
  </li>
{/snippet}

{#if problem}
  <Notice icon={ListChecks} title="DEPLOYMENTS UNAVAILABLE">{problem}</Notice>
{:else if !deployments}
  <p class="micro text-text-faint">READING</p>
{:else if page.kind === 'run'}
  <DeploymentRun {source} id={page.id} {catalog} {nameOf} onback={goUp} />
{:else if page.kind === 'deployment' && shown}
  {@const d = shown}
  {@const Icon = TARGET_ICON[d.target] || ListChecks}
  <div class="mx-auto max-w-4xl">
    <button class="micro expo t-hover mb-3 flex items-center gap-1 text-text-faint hover:text-white" onclick={goUp}><ChevronLeft class="h-4 w-4" />ALL DEPLOYMENTS</button>
    <header class="hud-corners glass mb-5 p-4 sm:p-5">
      <div class="flex items-start gap-3">
        <span class="grid h-10 w-10 shrink-0 place-items-center border border-chiral/60 bg-chiral-dim"><Icon class="h-5 w-5 text-chiral" strokeWidth={1.5} /></span>
        <div class="min-w-0 flex-1">
          <h2 class="text-[18px] font-bold leading-snug text-white">{d.name}</h2>
          <p class="micro mt-1 flex flex-wrap gap-x-3 text-text-faint">
            <span class="text-chiral">RUNS AGAINST: {TARGET_LABEL[d.target]?.toUpperCase()}</span>
            <span>{counts(d)}</span>
            {#if d.builtin}<span class="flex items-center gap-1"><Lock class="h-3 w-3" />BUILT IN</span>{/if}
          </p>
        </div>
      </div>
      {#if d.purpose}<p class="mt-3 text-[14px] leading-relaxed text-text-dim">{d.purpose}</p>{/if}
      {#if d.requires}<p class="mt-2 text-[13px] text-bridge">Needs “{nameOf(d.requires)}” finished on the same {d.target === 'android' ? 'phone' : 'machine'} first.</p>{/if}
      <div class="mt-4 flex flex-wrap gap-2">
        <button class={BTN_PRIMARY} disabled={busy} onclick={() => start(d)}>{#if busy}<LoaderCircle class="h-4 w-4 animate-spin" />{:else}<Play class="h-4 w-4 fill-current" />{/if} START</button>
        <button class={BTN} onclick={() => copyOf(d)}><Copy class="h-3.5 w-3.5" /> COPY AS MY OWN</button>
        {#if !d.builtin}
          <button class={BTN} onclick={() => change(d)}><Pencil class="h-3.5 w-3.5" /> CHANGE</button>
          <button class={BTN} disabled={busy} onclick={() => twice(d.id, () => remove(d))}><Trash2 class="h-3.5 w-3.5" />{confirming === d.id ? 'REMOVE IT?' : ''}</button>
        {/if}
      </div>
      {#if starting}
        <div class="mt-4 border border-hairline p-3">
          <p class="micro text-white">WHICH PHONE?</p>
          <ul class="mt-2 space-y-1">
            {#each starting.phones as phone (phone.id)}
              <li>
                <label class="flex cursor-pointer items-center gap-3 py-1.5">
                  <input type="radio" name="phone" value={phone.id} bind:group={starting.chosen} class="accent-chiral" />
                  <Smartphone class="h-4 w-4 text-text-faint" />
                  <span class="min-w-0 flex-1 truncate text-[14px] text-white">{phone.name || 'Android phone'}{phone.android ? ` · Android ${phone.android}` : ''}</span>
                  {#if phone.state === 'locked'}<span class="micro text-chiral">NOT ALLOWED YET</span>{/if}
                </label>
              </li>
            {/each}
          </ul>
          <div class="mt-2 flex flex-wrap gap-2">
            <button class={BTN_PRIMARY} disabled={busy || !starting.chosen} onclick={() => begin(d, starting.chosen)}><Play class="h-4 w-4 fill-current" /> START ON THIS PHONE</button>
            <button class={BTN} onclick={() => (starting = null)}>CANCEL</button>
          </div>
        </div>
      {/if}
    </header>

    <h3 class="micro mb-2 text-text-faint">THE STEPS</h3>
    <ol class="relative mb-6 border-l border-hairline pl-0">
      {#each d.steps as s, i (s.id)}
        {@const KindIcon = KIND_ICON[s.kind] || Cpu}
        {@const open = openStep === s.id}
        <li class="relative pb-3 pl-6 last:pb-0">
          <span class="absolute -left-[9px] top-1 grid h-[18px] w-[18px] place-items-center border bg-black {s.kind === 'person' ? 'border-bridge/70' : 'border-chiral/70'}">
            <KindIcon class="h-2.5 w-2.5 {s.kind === 'person' ? 'text-bridge' : 'text-chiral'}" strokeWidth={2} />
          </span>
          <button class="w-full text-left" aria-expanded={open} onclick={() => (openStep = open ? '' : s.id)} disabled={!s.text && !s.warning && !s.ask}>
            <span class="micro flex flex-wrap gap-x-2 text-text-faint">
              <span>{i + 1}</span>
              <span class={s.kind === 'person' ? 'text-bridge' : 'text-chiral'}>{KIND_LABEL[s.kind]}</span>
              {#if isCareful(s)}<span class="flex items-center gap-1 text-chiral"><TriangleAlert class="h-3 w-3" />CAREFUL</span>{/if}
              {#if s.ask}<span>ASKS YOU SOMETHING</span>{/if}
            </span>
            <span class="mt-0.5 block text-[14.5px] leading-snug text-white">{s.title}</span>
            {#if s.kind !== 'person'}<span class="mt-0.5 block break-words font-mono text-[11.5px] text-text-dim">{catalog?.actions.find((a) => a.id === s.action)?.label || s.action}{paramWords(s, catalog) ? ` · ${paramWords(s, catalog)}` : ''}</span>{/if}
          </button>
          {#if open}
            <div class="mt-2 border border-hairline-faint bg-black/30 p-3">
              {#if s.warning}<p class="mb-2 flex gap-2 text-[13px] text-chiral"><TriangleAlert class="mt-0.5 h-4 w-4 shrink-0" />{s.warning}</p>{/if}
              <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_static_element_interactions -->
              {#if s.text}<div class={PROSE} onclick={follow}>{@html stepHtml(s.text)}</div>{/if}
              {#if s.ask}<p class="micro mt-2 text-bridge">ASKS: {s.ask.toUpperCase()}</p>{/if}
            </div>
          {/if}
        </li>
      {/each}
    </ol>

    <h3 class="micro mb-2 text-text-faint">RUNS OF THIS DEPLOYMENT</h3>
    {#if runsOf(d.id).length}
      <ul class="border border-hairline">{#each runsOf(d.id) as r (r.id)}{@render runRow(r)}{/each}</ul>
    {:else}
      <p class="text-[13px] text-text-dim">Not run yet.</p>
    {/if}
  </div>
{:else}
  <div class="mb-4 flex flex-wrap items-center gap-3">
    <p class="min-w-[14rem] flex-1 text-[13px] leading-relaxed text-text-dim">A deployment is a plan in steps: some are yours, some the box does for you, on a docked phone or on itself. Start one and the box keeps track of where you are.</p>
    <button class={BTN_PRIMARY} onclick={() => (editing = { initial: null })}><Plus class="h-4 w-4" /> NEW DEPLOYMENT</button>
  </div>

  {#if active.length}
    <h3 class="micro mb-2 text-chiral">IN PROGRESS</h3>
    <ul class="mb-5 border border-chiral/40">{#each active as r (r.id)}{@render runRow(r)}{/each}</ul>
  {/if}

  <h3 class="micro mb-2 text-text-faint">BUILT IN</h3>
  <ul class="mb-5 grid gap-3 sm:grid-cols-2 xl:grid-cols-3">{#each builtIn as d (d.id)}{@render card(d)}{/each}</ul>

  <h3 class="micro mb-2 text-text-faint">YOURS</h3>
  {#if mine.length}
    <ul class="mb-5 grid gap-3 sm:grid-cols-2 xl:grid-cols-3">{#each mine as d (d.id)}{@render card(d)}{/each}</ul>
  {:else}
    <p class="mb-5 text-[13px] text-text-dim">None yet. Make one, or open a built-in one and copy it as a start.</p>
  {/if}

  {#if runs.some((r) => r.state !== 'active')}
    <h3 class="micro mb-2 text-text-faint">PAST RUNS</h3>
    <ul class="border border-hairline">{#each runs.filter((r) => r.state !== 'active').slice(0, 20) as r (r.id)}{@render runRow(r)}{/each}</ul>
  {/if}
{/if}

{#if editing}
  {#await needCatalog() then cat}
    <DeploymentEditor initial={editing.initial} catalog={cat} deployments={deployments || []} {busy} onsave={save} onclose={() => (editing = null)} />
  {/await}
{/if}
