<!-- PhoneTasks: the tasks a docked phone runs on its own (castled/src/docked/tasks.rs), opened
     from its card in Docked phones.

     A task is one line for the phone's own shell, as with adb shell: open an app, tap, type,
     wait. On Start the box pushes the saved list to the phone and starts it there, once or
     again and again; it keeps running when the cable call ends and when the box restarts.
     Stop ends it. The end of what it printed is read back every few seconds while this is open.

     Ready-made lines fill in the usual ones; Screen > Words shows where things are to tap.
     The list is the admin's own (only admins reach these calls); the box's activity record
     keeps how many tasks were saved, never the lines.

     source: where Automation Stable reads from. phone: the docked phone, as the list read it. -->
<script>
  import { every } from '../../lib/poll.svelte.js';
  import { Play, Square, Save, Plus, Trash2, ChevronUp, ChevronDown, ListChecks } from '@lucide/svelte';
  import { INPUT, BTN, BTN_STOP, LABEL } from '../../lib/clones-ui.js';
  import { STEPS, stepFor, forSave, same, problem as listProblem, logLine, runLabel, MAX_TASKS } from '../../lib/phone-tasks.js';

  let { source, phone } = $props();

  const REFRESH_MS = 5000;
  const RUN_TONE = { RUNNING: 'text-live', STOPPED: 'text-text-faint', 'NOT ASKED': 'text-text-faint' };

  let saved = $state(null); // { tasks, restart } as the box keeps them
  let run = $state({ running: null, log: [] }); // as the phone last said
  let form = $state({ tasks: [], restart: false });
  let problem = $state('');
  let busy = $state(''); // 'save' | 'start' | 'stop' while the box is asked
  let logBox = $state();

  const serial = $derived(phone.id);
  const changed = $derived(Boolean(saved) && !same(form, saved));
  const wrong = $derived(listProblem(form.tasks));
  const count = $derived(forSave(form.tasks).length);
  const label = $derived(runLabel(run.running));

  /** Takes in what the box answered. The form follows the saved list unless it has changes of its own. */
  function apply(view, replaceForm) {
    const keep = !replaceForm && saved && !same(form, saved);
    saved = { tasks: view.tasks || [], restart: Boolean(view.restart) };
    // A save answers without asking the phone (running is null): what the phone last said stands.
    if (view.running != null) run = { running: view.running, log: view.log || [] };
    if (!keep) form = { tasks: saved.tasks.map((t) => ({ ...t })), restart: saved.restart };
  }

  async function read(from, which, first) {
    try {
      const view = await from.dockedTasks(which);
      if (from !== source || which !== serial) return;
      apply(view, first);
      problem = '';
    } catch (err) {
      if (from === source && which === serial) problem = err?.message || 'The phone\'s tasks could not be read';
    }
  }

  $effect(() => {
    const from = source;
    const which = serial;
    saved = null;
    run = { running: null, log: [] };
    read(from, which, true);
    return every('stable.phone-tasks', () => read(from, which, false), REFRESH_MS);
  });

  // The newest log line stays in sight.
  $effect(() => {
    run.log.length;
    if (logBox) logBox.scrollTop = logBox.scrollHeight;
  });

  async function act(kind, call) {
    busy = kind;
    try {
      apply(await call(), true);
      problem = '';
    } catch (err) {
      problem = err?.message || 'The box did not do that';
    } finally {
      busy = '';
    }
  }

  const save = () => act('save', () => source.dockedTasksSave(serial, forSave(form.tasks), form.restart));

  // Start runs what is on screen: unsaved changes are saved first.
  const start = () =>
    act('start', async () => {
      if (changed) await source.dockedTasksSave(serial, forSave(form.tasks), form.restart);
      return source.dockedTasksStart(serial);
    });

  const stop = () => act('stop', () => source.dockedTasksStop(serial));

  function add(id) {
    if (form.tasks.length >= MAX_TASKS) return;
    form.tasks.push(id ? stepFor(id) : { name: '', command: '' });
  }

  function move(i, by) {
    const j = i + by;
    if (j < 0 || j >= form.tasks.length) return;
    const [task] = form.tasks.splice(i, 1);
    form.tasks.splice(j, 0, task);
  }
</script>

<section class="mt-4 border-t border-hairline-faint pt-4" aria-label="Tasks on {phone.name || 'the phone'}">
  <header class="mb-2 flex items-center gap-2">
    <ListChecks class="h-4 w-4 shrink-0 text-text-faint" strokeWidth={1.75} />
    <p class="micro flex-1 text-text-faint">TASKS ON THIS PHONE{count ? ` · ${count}` : ''}</p>
    <span class="micro {RUN_TONE[label]}">{label}</span>
  </header>
  <p class="mb-3 text-[12px] leading-relaxed text-text-dim">
    The box runs these lines on the phone itself, one after another, as with adb shell. They keep going when the cable call ends and when the box restarts.
  </p>

  {#if !saved && !problem}
    <p class="micro text-text-faint">ASKING THE BOX</p>
  {:else if saved}
    {#if form.tasks.length}
      <ol class="space-y-2">
        {#each form.tasks as task, i (i)}
          <li class="border border-hairline-faint bg-black/30 p-2">
            <div class="mb-2 flex items-center gap-2">
              <span class="micro w-5 shrink-0 text-center text-text-faint">{i + 1}</span>
              <input bind:value={task.name} placeholder="what it is" aria-label="Task {i + 1} name" class="{INPUT} !h-9 min-w-0 flex-1" />
              <button type="button" class="{BTN} !h-9 !px-2" aria-label="Move task {i + 1} up" disabled={i === 0} onclick={() => move(i, -1)}><ChevronUp class="h-3.5 w-3.5" /></button>
              <button type="button" class="{BTN} !h-9 !px-2" aria-label="Move task {i + 1} down" disabled={i === form.tasks.length - 1} onclick={() => move(i, 1)}><ChevronDown class="h-3.5 w-3.5" /></button>
              <button type="button" class="{BTN} !h-9 !px-2" aria-label="Remove task {i + 1}" onclick={() => form.tasks.splice(i, 1)}><Trash2 class="h-3.5 w-3.5" /></button>
            </div>
            <input bind:value={task.command} spellcheck="false" autocapitalize="off" placeholder="input tap 540 1200" aria-label="Task {i + 1} line" class="{INPUT} !h-9 font-mono !text-[12px]" />
          </li>
        {/each}
      </ol>
    {:else}
      <p class="text-[13px] text-text-dim">No tasks yet. Add one below.</p>
    {/if}

    <p class="{LABEL} mt-3">ADD</p>
    <div class="flex flex-wrap gap-1.5">
      {#each STEPS as step (step.id)}
        <button type="button" class="{BTN} !h-8 !px-2.5" title={step.hint || step.command} disabled={form.tasks.length >= MAX_TASKS} onclick={() => add(step.id)}>{step.label.toUpperCase()}</button>
      {/each}
      <button type="button" class="{BTN} !h-8 !px-2.5" disabled={form.tasks.length >= MAX_TASKS} onclick={() => add('')}><Plus class="h-3.5 w-3.5" /> BLANK</button>
    </div>
    <p class="mt-2 text-[12px] leading-relaxed text-text-dim">
      To open another app, put its package name in the line. Taps are in the phone's pixels: Screen, then Words, shows where things are. In typed text a space is <span class="font-mono">%s</span>.
    </p>

    <label class="mt-3 flex items-center gap-2 text-[13px] text-text-dim">
      <input type="checkbox" bind:checked={form.restart} class="accent-chiral" /> When the tasks finish, run them again (5 seconds apart)
    </label>

    {#if wrong}
      <p class="mt-2 text-[12px] text-chiral">{wrong}</p>
    {/if}

    <div class="mt-3 flex flex-wrap gap-2">
      <button type="button" class={BTN} disabled={!changed || Boolean(wrong) || Boolean(busy)} onclick={save}>
        <Save class="h-3.5 w-3.5" /> {busy === 'save' ? 'SAVING' : changed ? 'SAVE' : 'SAVED'}
      </button>
      {#if run.running}
        <button type="button" class={BTN_STOP} disabled={Boolean(busy)} onclick={stop}><Square class="h-3.5 w-3.5" /> {busy === 'stop' ? 'STOPPING' : 'STOP'}</button>
      {:else}
        <button type="button" class={BTN_STOP} disabled={!count || Boolean(wrong) || Boolean(busy) || phone.state !== 'ready'} onclick={start} title={changed ? 'Saves, then starts on the phone' : 'Starts on the phone'}>
          <Play class="h-3.5 w-3.5" /> {busy === 'start' ? 'STARTING' : changed ? 'SAVE AND START' : 'START'}
        </button>
      {/if}
    </div>
    {#if run.running && changed}
      <p class="mt-2 text-[12px] text-text-dim">The phone keeps running the list it was started with until you stop and start it again.</p>
    {/if}
  {/if}

  {#if problem}
    <p class="mt-2 text-[12px] text-chiral">{problem}</p>
  {/if}

  {#if run.log.length}
    <p class="{LABEL} mt-4">LAST LINES FROM THE PHONE</p>
    <div bind:this={logBox} class="max-h-48 overflow-y-auto border border-hairline-faint bg-black/50 px-3 py-2 font-mono text-[11px] leading-relaxed">
      {#each run.log as raw, i (i)}
        {@const line = logLine(raw)}
        {#if line.castle}
          <p class="text-white">{#if line.time}<span class="mr-2 text-text-faint">{line.time}</span>{/if}{line.text}</p>
        {:else}
          <p class="break-all text-text-dim">{line.text}</p>
        {/if}
      {/each}
    </div>
  {/if}
</section>
