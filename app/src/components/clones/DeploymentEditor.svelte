<!-- DeploymentEditor: makes a deployment of the box's own, or changes one. A deployment is a
     name, what it is for, what it runs against, and steps in order. A step is a person's
     (instructions in Markdown, maybe a question) or the box's: one action from the box's
     catalog with a small form for its settings, or a check that passes or fails. There is no
     way to type a command: the box refuses anything not in its catalog (deployments.rs).

     initial: the deployment to change, a copy to start from, or null. catalog: the box's
     actions and reports. deployments: all of them, for "needs first". -->
<script>
  import { untrack } from 'svelte';
  import { X, Plus, Trash2, Save, ArrowUp, ArrowDown, TriangleAlert, Hand, Cpu, CircleCheck } from '@lucide/svelte';
  import { INPUT, AREA, BTN, BTN_PRIMARY, LABEL, words } from '../../lib/clones-ui.js';
  import { TARGETS, carefulByCatalog } from '../../lib/deploy-ui.js';

  let { initial, catalog, deployments, busy, onsave, onclose } = $props();

  const KINDS = [
    { id: 'person', label: 'YOU', icon: Hand },
    { id: 'action', label: 'THE BOX', icon: Cpu },
    { id: 'check', label: 'CHECK', icon: CircleCheck },
  ];
  const actions = $derived(catalog?.actions || []);

  /** The form keeps package lists as text; they go to the box as lists. */
  function toForm(d) {
    return {
      id: d?.id || '',
      name: d?.name || '',
      purpose: d?.purpose || '',
      target: d?.target ?? 'android',
      requires: d?.requires || '',
      steps: (d?.steps || []).map((s) => ({ ...s, params: { ...s.params }, packagesText: (s.params?.packages || []).join('\n'), key: Math.random() })),
    };
  }

  // The editor works on its own copy, made once when it opens.
  let form = $state(untrack(() => toForm(initial)));
  let problem = $state('');

  const fits = (a, kind) => (a.target === '' || a.target === form.target) && (kind !== 'check' || a.check);
  const entryOf = (s) => actions.find((a) => a.id === s.action);
  const others = $derived(deployments.filter((d) => d.id !== form.id && (d.target === form.target)));

  function defaults(entry) {
    const params = {};
    for (const p of entry?.params || []) {
      if (p.kind === 'choice') params[p.name] = p.choices[0][0];
      else if (p.kind === 'bool') params[p.name] = p.on;
      else if (p.kind === 'number') params[p.name] = p.min;
      else if (p.kind === 'report') params[p.name] = catalog?.reports?.[0]?.id || '';
    }
    return params;
  }

  function addStep(kind) {
    const first = actions.find((a) => fits(a, kind));
    form.steps.push({
      id: '', kind, title: '', text: '', warning: '', ask: '', careful: false, key: Math.random(),
      action: kind === 'person' ? '' : first?.id || '', params: kind === 'person' ? {} : defaults(first), packagesText: '',
    });
  }

  function setKind(s, kind) {
    s.kind = kind;
    if (kind === 'person') {
      s.action = '';
      s.params = {};
      return;
    }
    if (!entryOf(s) || !fits(entryOf(s), kind)) pickAction(s, actions.find((a) => fits(a, kind))?.id || '');
  }

  function pickAction(s, id) {
    s.action = id;
    s.params = defaults(entryOf(s));
    s.packagesText = '';
  }

  function move(i, by) {
    const j = i + by;
    if (j < 0 || j >= form.steps.length) return;
    const [s] = form.steps.splice(i, 1);
    form.steps.splice(j, 0, s);
  }

  function save() {
    problem = '';
    if (!form.name.trim()) return (problem = 'Give it a name.');
    if (!form.steps.length) return (problem = 'Add at least one step.');
    const steps = [];
    for (const [i, s] of form.steps.entries()) {
      if (!s.title.trim()) return (problem = `Step ${i + 1} needs a title.`);
      const out = { id: s.id || '', kind: s.kind, title: s.title, text: s.text || '', warning: s.warning || '', ask: s.kind === 'person' ? s.ask || '' : '', careful: s.kind !== 'person' && !!s.careful, action: '', params: {} };
      if (s.kind !== 'person') {
        const entry = entryOf(s);
        if (!entry || !fits(entry, s.kind)) return (problem = `Step ${i + 1}: choose what the box does.`);
        out.action = entry.id;
        for (const p of entry.params) {
          if (p.kind === 'packages') out.params[p.name] = words(s.packagesText);
          else if (p.kind === 'number') out.params[p.name] = Number(s.params[p.name]);
          else out.params[p.name] = s.params[p.name];
        }
      }
      steps.push(out);
    }
    onsave({ id: form.id, name: form.name, purpose: form.purpose, target: form.target, requires: form.requires, steps });
  }
</script>

<svelte:document onkeydown={(e) => { if (e.key === 'Escape' && !e.defaultPrevented) { e.preventDefault(); onclose(); } }} />

<div class="fixed inset-0 z-50 grid place-items-center bg-black/75 p-2 sm:p-4" role="dialog" aria-modal="true" aria-label="Deployment">
  <form class="hud-corners max-h-[94dvh] w-full max-w-3xl space-y-5 overflow-auto bg-panel-solid p-4 sm:p-5" onsubmit={(e) => { e.preventDefault(); save(); }}>
    <header class="flex items-center gap-3">
      <h2 class="flex-1 text-[18px] font-bold text-white">{form.id ? `Change ${initial?.name}` : initial ? 'New deployment from a copy' : 'New deployment'}</h2>
      <button type="button" class={BTN} onclick={onclose} aria-label="Close"><X class="h-4 w-4" /></button>
    </header>

    <div class="grid gap-3 sm:grid-cols-2">
      <label class="block sm:col-span-2"><span class={LABEL}>NAME</span><input bind:value={form.name} maxlength="80" class={INPUT} /></label>
      <label class="block sm:col-span-2"><span class={LABEL}>WHAT IT IS FOR</span><textarea bind:value={form.purpose} maxlength="600" rows="2" class="{AREA} font-sans text-[13px]"></textarea></label>
      <label class="block">
        <span class={LABEL}>RUNS AGAINST</span>
        <select bind:value={form.target} class={INPUT}>
          {#each TARGETS as t (t.id)}<option value={t.id} class="bg-black">{t.label}</option>{/each}
        </select>
      </label>
      <label class="block">
        <span class={LABEL}>NEEDS FIRST (OPTIONAL)</span>
        <select bind:value={form.requires} class={INPUT}>
          <option value="" class="bg-black">Nothing</option>
          {#each others as d (d.id)}<option value={d.id} class="bg-black">{d.name}</option>{/each}
        </select>
      </label>
    </div>
    {#if form.target !== 'android' && form.steps.some((s) => s.kind !== 'person' && entryOf(s)?.target === 'android')}
      <p class="flex gap-2 text-[13px] text-chiral"><TriangleAlert class="mt-0.5 h-4 w-4 shrink-0" />Some steps work on an Android phone, so this deployment has to run against one.</p>
    {/if}

    <section>
      <h3 class="micro mb-2 text-white">STEPS</h3>
      <ol class="space-y-3">
        {#each form.steps as s, i (s.key)}
          {@const entry = entryOf(s)}
          {@const alwaysCareful = s.kind !== 'person' && carefulByCatalog(s.action, s.params)}
          <li class="border border-hairline p-3">
            <div class="flex flex-wrap items-center gap-2">
              <span class="micro w-6 text-text-faint">{i + 1}</span>
              <div class="flex flex-1 flex-wrap gap-1" role="radiogroup" aria-label="Who does step {i + 1}">
                {#each KINDS as k (k.id)}
                  <button type="button" role="radio" aria-checked={s.kind === k.id} class="{BTN} h-8 px-2 {s.kind === k.id ? '!border-chiral/70 !text-chiral' : ''}" onclick={() => setKind(s, k.id)}><k.icon class="h-3.5 w-3.5" />{k.label}</button>
                {/each}
              </div>
              <button type="button" class="{BTN} h-8 px-2" disabled={i === 0} aria-label="Move up" onclick={() => move(i, -1)}><ArrowUp class="h-3.5 w-3.5" /></button>
              <button type="button" class="{BTN} h-8 px-2" disabled={i === form.steps.length - 1} aria-label="Move down" onclick={() => move(i, 1)}><ArrowDown class="h-3.5 w-3.5" /></button>
              <button type="button" class="{BTN} h-8 px-2" aria-label="Remove step {i + 1}" onclick={() => form.steps.splice(i, 1)}><Trash2 class="h-3.5 w-3.5" /></button>
            </div>
            <label class="mt-2 block"><span class={LABEL}>TITLE</span><input bind:value={s.title} maxlength="120" class={INPUT} /></label>

            {#if s.kind === 'person'}
              <label class="mt-2 block">
                <span class={LABEL}>INSTRUCTIONS (MARKDOWN: **BOLD**, LISTS, [LINKS](https://…))</span>
                <textarea bind:value={s.text} maxlength="8000" rows="4" class={AREA}></textarea>
              </label>
              <label class="mt-2 block"><span class={LABEL}>ASK FOR A SHORT ANSWER (OPTIONAL)</span><input bind:value={s.ask} maxlength="200" placeholder="What did the site say?" class={INPUT} /></label>
            {:else}
              <label class="mt-2 block">
                <span class={LABEL}>{s.kind === 'check' ? 'WHAT IT CHECKS' : 'WHAT THE BOX DOES'}</span>
                <select value={s.action} onchange={(e) => pickAction(s, e.currentTarget.value)} class={INPUT}>
                  {#each actions.filter((a) => fits(a, s.kind)) as a (a.id)}<option value={a.id} class="bg-black">{a.label}</option>{/each}
                </select>
              </label>
              {#if entry}<p class="mt-1 text-[12px] leading-relaxed text-text-dim">{entry.about}</p>{/if}
              {#each entry?.params || [] as p (p.name)}
                {#if p.kind === 'packages'}
                  <label class="mt-2 block">
                    <span class={LABEL}>{p.label.toUpperCase()}, ONE PER LINE</span>
                    <textarea bind:value={s.packagesText} rows="3" spellcheck="false" autocapitalize="off" placeholder="com.example.app" class={AREA}></textarea>
                  </label>
                {:else if p.kind === 'choice'}
                  <label class="mt-2 block">
                    <span class={LABEL}>{p.label.toUpperCase()}</span>
                    <select bind:value={s.params[p.name]} class={INPUT}>
                      {#each p.choices as c (c[0])}<option value={c[0]} class="bg-black">{c[1]}</option>{/each}
                    </select>
                  </label>
                {:else if p.kind === 'bool'}
                  <label class="mt-2 flex items-center gap-2 text-[13px] text-white"><input type="checkbox" bind:checked={s.params[p.name]} class="accent-chiral" />{p.label}</label>
                {:else if p.kind === 'number'}
                  <label class="mt-2 block"><span class={LABEL}>{p.label.toUpperCase()} ({p.min} TO {p.max})</span><input type="number" min={p.min} max={p.max} bind:value={s.params[p.name]} class={INPUT} /></label>
                {:else if p.kind === 'report'}
                  <label class="mt-2 block">
                    <span class={LABEL}>{p.label.toUpperCase()}</span>
                    <select bind:value={s.params[p.name]} class={INPUT}>
                      {#each catalog?.reports || [] as r (r.id)}<option value={r.id} class="bg-black">{r.label}</option>{/each}
                    </select>
                  </label>
                {/if}
              {/each}
              <label class="mt-2 flex items-center gap-2 text-[13px] text-white" title={alwaysCareful ? 'The box always treats this one as careful' : ''}>
                <input type="checkbox" checked={alwaysCareful || s.careful} disabled={alwaysCareful} onchange={(e) => (s.careful = e.currentTarget.checked)} class="accent-chiral" />
                Careful: never run it by chaining, only on its own press{alwaysCareful ? ' (always, for this action)' : ''}
              </label>
            {/if}
            <details class="mt-2" open={!!s.warning}>
              <summary class="micro cursor-pointer text-text-faint hover:text-white">A WARNING TO SHOW (OPTIONAL)</summary>
              <input bind:value={s.warning} maxlength="1200" class="{INPUT} mt-1" />
            </details>
          </li>
        {/each}
      </ol>
      <div class="mt-3 flex flex-wrap gap-2">
        <button type="button" class={BTN} onclick={() => addStep('person')}><Plus class="h-3.5 w-3.5" /> A STEP FOR YOU</button>
        <button type="button" class={BTN} disabled={!actions.length} onclick={() => addStep('action')}><Plus class="h-3.5 w-3.5" /> A STEP FOR THE BOX</button>
        <button type="button" class={BTN} disabled={!actions.length} onclick={() => addStep('check')}><Plus class="h-3.5 w-3.5" /> A CHECK</button>
      </div>
      <p class="mt-2 text-[12px] leading-relaxed text-text-dim">The box only does what is in its list, with settings it checks. There is no step that runs a command you type.</p>
    </section>

    {#if problem}<p class="text-[13px] text-chiral" role="alert">{problem}</p>{/if}
    <div class="flex flex-wrap justify-end gap-2">
      <button type="button" class={BTN} onclick={onclose}>CANCEL</button>
      <button type="submit" class={BTN_PRIMARY} disabled={busy}><Save class="h-4 w-4" /> SAVE</button>
    </div>
  </form>
</div>
