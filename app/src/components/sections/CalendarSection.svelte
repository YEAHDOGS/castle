<!-- CalendarSection: the signed-in person's own calendar, kept on the box.
     Month, Week, Day and Agenda views; Back, Today and Next move through time. An event has a
     name, a time or whole days, a place, notes, reminders and a repeat. A repeating event can
     lose one time ("not this Thursday") without changing the rest.

     The box works out every repeat (castled/src/calendar.rs) and the page only lays out the
     times it answers (lib/calendar.js). A phone's .ics comes in, and the calendar goes out
     as an .ics any phone or calendar app opens. -->
<script>
  import { CalendarDays, CalendarRange, CalendarClock, ListOrdered, ChevronLeft, ChevronRight, Plus, X, Repeat, MapPin, Bell, Upload, Download, Trash2, CircleSlash, LoaderCircle } from '@lucide/svelte';
  import { fade, scale } from 'svelte/transition';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { modalIn } from '../../lib/motion.js';
  import { WEEKDAYS, monthGrid, weekDays, range, step, title as viewTitle, byDay, whenOn, repeatWords, reminderWords, draftFor, setAllDay, today, parts, addDays } from '../../lib/calendar.js';
  import { askToNotify } from '../../lib/reminders.js';
  import SectionFrame from '../SectionFrame.svelte';
  import Notice from '../Notice.svelte';

  const VIEW_ITEMS = [
    { id: 'month', label: 'Month', icon: CalendarDays },
    { id: 'week', label: 'Week', icon: CalendarRange },
    { id: 'day', label: 'Day', icon: CalendarClock },
    { id: 'agenda', label: 'Agenda', icon: ListOrdered },
  ];
  const REMINDER_CHOICES = [0, 10, 30, 60, 24 * 60, 7 * 24 * 60];
  const MONTH_CHIPS = 3;

  // A link may name the view: /?section=calendar&view=agenda
  const linked = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('view');
  let view = $state(VIEW_ITEMS.some((v) => v.id === linked) ? linked : 'month');
  let day = $state(today());
  let times = $state([]);
  let events = $state([]);
  let loading = $state(true);
  let problem = $state('');
  let editing = $state(null); // a draft event in the editor
  let editingAt = $state(''); // the start of the one time it was opened from, for "skip this one"
  let saving = $state(false);
  let importing = $state(false);
  let fileInput = $state(null);

  const source = $derived(shell.calendarSource);
  const person = $derived(shell.user.id);
  const span = $derived(range(view, day));
  const days = $derived(byDay(times));
  const now = today();

  async function load() {
    if (!source) return;
    const want = { ...span };
    loading = true;
    try {
      const [found, all] = await Promise.all([source.calendar(person, want.from, want.to), source.calendarEvents(person)]);
      if (want.from !== span.from || want.to !== span.to) return; // moved on meanwhile
      times = found;
      events = all;
      problem = '';
    } catch (err) {
      problem = err?.message || 'The box did not answer.';
    } finally {
      loading = false;
    }
  }

  $effect(() => {
    void span.from;
    void span.to;
    void source;
    void person;
    load();
  });

  function openNew(on = day) {
    editingAt = '';
    editing = draftFor(on);
  }

  function openTime(o) {
    const e = events.find((x) => x.id === o.id);
    if (!e) return;
    editingAt = o.repeats ? o.start : '';
    editing = structuredClone($state.snapshot(e));
    if (!editing.repeat) editing.repeat = { every: '', interval: 1, until: '', count: 0, skip: [] };
  }

  async function save() {
    if (!editing.title.trim()) return store.toast('Give the event a name');
    saving = true;
    try {
      const kept = await source.calendarSave(person, $state.snapshot(editing));
      store.toast(editing.id ? 'Saved' : `${kept.title} added`);
      // A reminder can show outside Castle too: ask once, from this click (lib/reminders.js).
      if (kept.reminders?.length) askToNotify();
      editing = null;
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be saved');
    } finally {
      saving = false;
    }
  }

  async function remove() {
    const words = editing.repeat.every ? `Delete ${editing.title} and every time it repeats?` : `Delete ${editing.title}?`;
    if (!(await ask(words, { yes: 'Delete', danger: true }))) return;
    try {
      await source.calendarDelete(person, [editing.id]);
      store.toast('Deleted');
      editing = null;
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be deleted');
    }
  }

  async function skipOne() {
    try {
      await source.calendarSkip(person, editing.id, editingAt);
      store.toast('That one time is taken out');
      editing = null;
      await load();
    } catch (err) {
      store.toast(err?.message || 'That could not be changed');
    }
  }

  async function importFile(file) {
    if (!file) return;
    importing = true;
    try {
      const r = await source.calendarImport(person, file);
      const bits = [`${r.added} added`, r.updated ? `${r.updated} already here` : '', r.skipped ? `${r.skipped} could not be read` : '', r.simplified ? `${r.simplified} repeats kept simpler` : ''].filter(Boolean);
      store.toast(bits.join(', '));
      await load();
    } catch (err) {
      store.toast(err?.message || 'That file could not be read');
    } finally {
      importing = false;
      if (fileInput) fileInput.value = '';
    }
  }

  async function exportAll() {
    try {
      const blob = await source.calendarExport(person);
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = 'calendar.ics';
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (err) {
      store.toast(err?.message || 'The calendar could not be saved');
    }
  }

  function toggleReminder(m) {
    const list = editing.reminders.includes(m) ? editing.reminders.filter((x) => x !== m) : [...editing.reminders, m];
    editing.reminders = list.sort((a, b) => a - b);
  }

  const agendaDays = $derived([...days.keys()].filter((d) => d >= span.from && d <= span.to).sort());
  const subtitle = $derived(viewTitle(view, day));
  const inputClass = 'h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none';
</script>

{#snippet chip(o, on)}
  <button class="block w-full truncate px-1.5 py-0.5 text-left text-[12px] {o.allDay ? 'bg-chiral/20 text-white' : 'text-text-dim hover:text-white'}" onclick={(e) => { e.stopPropagation(); openTime(o); }} title={`${o.title} · ${whenOn(o, on)}`}>
    {#if !o.allDay}<span class="mr-1 tabular-nums text-text-faint">{whenOn(o, on).split(' to ')[0]}</span>{/if}{o.title}
  </button>
{/snippet}

{#snippet row(o, on)}
  <li>
    <button class="flex w-full items-start gap-3 px-3 py-2.5 text-left hover:bg-white/[0.03]" onclick={() => openTime(o)}>
      <span class="micro w-24 shrink-0 pt-0.5 tabular-nums sm:w-40 {o.allDay ? 'text-chiral' : 'text-text-faint'}">{whenOn(o, on).toUpperCase()}</span>
      <span class="min-w-0 flex-1">
        <span class="block truncate text-[14px] font-medium text-white">{o.title}</span>
        {#if o.place}<span class="flex items-center gap-1 truncate text-[12px] text-text-faint"><MapPin class="h-3 w-3 shrink-0" />{o.place}</span>{/if}
      </span>
      {#if o.repeats}<Repeat class="mt-1 h-3.5 w-3.5 shrink-0 text-text-faint" aria-label="Repeats" />{/if}
      {#if o.reminders?.length}<Bell class="mt-1 h-3.5 w-3.5 shrink-0 text-text-faint" aria-label="Has a reminder" />{/if}
    </button>
  </li>
{/snippet}

{#snippet dayList(on)}
  {@const list = days.get(on) || []}
  {#if !list.length}
    <p class="px-3 py-2.5 text-[13px] text-text-faint">Nothing on.</p>
  {:else}
    <ul class="divide-y divide-hairline-faint">{#each list as o (o.id + o.start)}{@render row(o, on)}{/each}</ul>
  {/if}
{/snippet}

{#snippet toolbar()}
  <div class="mb-4 flex flex-wrap items-center gap-2">
    <button class="grid h-9 w-9 place-items-center border border-hairline text-text-dim hover:text-white" onclick={() => (day = step(view, day, -1))} aria-label="Back"><ChevronLeft class="h-4 w-4" /></button>
    <button class="micro expo t-hover h-9 border border-hairline px-3 text-text-dim hover:text-white" onclick={() => (day = today())}>TODAY</button>
    <button class="grid h-9 w-9 place-items-center border border-hairline text-text-dim hover:text-white" onclick={() => (day = step(view, day, 1))} aria-label="Next"><ChevronRight class="h-4 w-4" /></button>
    <p class="order-first w-full min-w-0 truncate text-[15px] font-medium text-white sm:order-none sm:ml-1 sm:w-auto sm:flex-1">{subtitle}</p>
    {#if loading}<LoaderCircle class="h-4 w-4 animate-spin text-text-faint" aria-label="Loading" />{/if}
    <button class="micro expo t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white disabled:opacity-50" onclick={() => fileInput?.click()} disabled={importing} title="Add events from a phone's or another calendar's .ics file"><Upload class="h-3.5 w-3.5" />IMPORT</button>
    <button class="micro expo t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white" onclick={exportAll} title="Save the calendar as an .ics file a phone opens"><Download class="h-3.5 w-3.5" />EXPORT</button>
    <button class="micro expo t-hover flex h-9 items-center gap-1.5 bg-chiral px-3 font-bold text-black hover:opacity-90" onclick={() => openNew()}><Plus class="h-3.5 w-3.5" />NEW EVENT</button>
    <input bind:this={fileInput} type="file" accept=".ics,text/calendar" class="hidden" onchange={(e) => importFile(e.currentTarget.files?.[0])} />
  </div>
{/snippet}

<SectionFrame title="Calendar" subtitle="Your events, kept at home" tag={store.isDemo ? 'SAMPLE DATA' : ''} items={VIEW_ITEMS} active={view} onselect={(id) => (view = id)}>
  {#if !source}
    <Notice icon={CalendarDays} title="NO BOX CONNECTED">The calendar lives on a Castle box. Connect one in Settings.</Notice>
  {:else}
    {@render toolbar()}
    {#if problem}<p class="mb-3 text-[13px] text-chiral">{problem}</p>{/if}

    {#if view === 'month'}
      <div class="glass overflow-x-auto">
        <div class="grid min-w-[640px] grid-cols-7">
          {#each WEEKDAYS as w (w)}<p class="micro border-b border-hairline-faint px-2 py-1.5 text-text-faint">{w.toUpperCase()}</p>{/each}
          {#each monthGrid(day).flat() as cell (cell.date)}
            {@const list = days.get(cell.date) || []}
            <div class="min-h-24 border-b border-r border-hairline-faint p-1 {cell.inMonth ? '' : 'opacity-40'}" role="group" aria-label={cell.date}>
              <button class="mb-0.5 grid h-6 min-w-6 place-items-center px-1 text-[12px] tabular-nums {cell.date === now ? 'bg-chiral font-bold text-black' : 'text-text-dim hover:text-white'}" onclick={() => { day = cell.date; view = 'day'; }} aria-label={`Open ${cell.date}`}>{parts(cell.date).d}</button>
              {#each list.slice(0, MONTH_CHIPS) as o (o.id + o.start)}{@render chip(o, cell.date)}{/each}
              {#if list.length > MONTH_CHIPS}
                <button class="micro px-1.5 text-text-faint hover:text-white" onclick={() => { day = cell.date; view = 'day'; }}>+{list.length - MONTH_CHIPS} MORE</button>
              {/if}
            </div>
          {/each}
        </div>
      </div>
    {:else if view === 'week'}
      <div class="grid gap-3 md:grid-cols-7">
        {#each weekDays(day) as on, i (on)}
          {@const list = days.get(on) || []}
          <section class="glass min-w-0">
            <button class="micro flex w-full items-center justify-between border-b border-hairline-faint px-3 py-2 {on === now ? 'text-chiral' : 'text-text-faint'} hover:text-white" onclick={() => { day = on; view = 'day'; }}>
              <span>{WEEKDAYS[i].toUpperCase()}</span><span class="tabular-nums">{parts(on).d}</span>
            </button>
            {#if !list.length}<p class="px-3 py-2 text-[12px] text-text-faint">Free</p>{/if}
            <div class="p-1">{#each list as o (o.id + o.start)}{@render chip(o, on)}{/each}</div>
          </section>
        {/each}
      </div>
    {:else if view === 'day'}
      <div class="glass">{@render dayList(day)}</div>
      <button class="micro mt-3 text-chiral hover:underline" onclick={() => openNew(day)}>+ ADD TO THIS DAY</button>
    {:else}
      {#if !agendaDays.length && !loading}
        <Notice icon={ListOrdered} title="NOTHING COMING UP">Nothing in the next 30 days. Add an event, or import a phone's calendar.</Notice>
      {/if}
      <div class="flex flex-col gap-4">
        {#each agendaDays as on (on)}
          <section>
            <p class="micro mb-1 {on === now ? 'text-chiral' : 'text-text-faint'}">{on === now ? 'TODAY' : on === addDays(now, 1) ? 'TOMORROW' : viewTitle('day', on).toUpperCase()}</p>
            <div class="glass">{@render dayList(on)}</div>
          </section>
        {/each}
      </div>
    {/if}
  {/if}
</SectionFrame>

{#if editing}
  <div class="fixed inset-0 z-[60] grid place-items-center bg-black/70 p-4" transition:fade={{ duration: 150 }}>
    <div class="w-full max-w-xl" in:scale={modalIn()} role="dialog" aria-modal="true" aria-label={editing.id ? `Edit ${editing.title}` : 'New event'}>
      <form class="flex max-h-[90dvh] w-full flex-col border border-hairline bg-void" onsubmit={(e) => { e.preventDefault(); save(); }}>
        <header class="flex items-center gap-3 border-b border-hairline px-4 py-3">
          <p class="micro flex-1 truncate text-white">{editing.id ? `EDIT ${editing.title.toUpperCase()}` : 'NEW EVENT'}</p>
          <button type="button" class="grid h-8 w-8 place-items-center text-text-dim hover:text-white" onclick={() => (editing = null)} aria-label="Cancel" data-nav-back><X class="h-4 w-4" /></button>
        </header>
        <div class="grid min-h-0 flex-1 gap-3 overflow-y-auto px-4 py-4">
          <label class="grid gap-1">
            <span class="micro text-text-faint">NAME</span>
            <input bind:value={editing.title} placeholder="Piano lesson" class={inputClass} />
          </label>
          <label class="flex items-center gap-2 text-[14px] text-text-dim">
            <input type="checkbox" checked={editing.allDay} onchange={(e) => (editing = setAllDay(editing, e.currentTarget.checked))} />
            All day
          </label>
          <div class="grid grid-cols-2 gap-3">
            <label class="grid gap-1">
              <span class="micro text-text-faint">{editing.allDay ? 'FIRST DAY' : 'STARTS'}</span>
              <input type={editing.allDay ? 'date' : 'datetime-local'} bind:value={editing.start} class={inputClass} />
            </label>
            <label class="grid gap-1">
              <span class="micro text-text-faint">{editing.allDay ? 'LAST DAY' : 'ENDS'}</span>
              <input type={editing.allDay ? 'date' : 'datetime-local'} bind:value={editing.end} class={inputClass} />
            </label>
          </div>
          <label class="grid gap-1">
            <span class="micro text-text-faint">PLACE</span>
            <input bind:value={editing.place} placeholder="Where" class={inputClass} />
          </label>
          <fieldset class="grid gap-2">
            <legend class="micro mb-1 text-text-faint">REPEATS</legend>
            <div class="flex flex-wrap items-center gap-2 text-[14px] text-text-dim">
              <select bind:value={editing.repeat.every} class={inputClass} aria-label="Repeats">
                <option value="">Does not repeat</option>
                <option value="day">Every day</option>
                <option value="week">Every week</option>
                <option value="month">Every month</option>
                <option value="year">Every year</option>
              </select>
              {#if editing.repeat.every}
                <span>every</span>
                <input type="number" min="1" max="999" bind:value={editing.repeat.interval} class="{inputClass} w-20" aria-label="Every how many" />
                <span>{editing.repeat.every}{editing.repeat.interval > 1 ? 's' : ''}</span>
              {/if}
            </div>
            {#if editing.repeat.every}
              <div class="flex flex-wrap items-center gap-2 text-[14px] text-text-dim">
                <span>until</span>
                <input type="date" bind:value={editing.repeat.until} class={inputClass} aria-label="Until" />
                <span>or</span>
                <input type="number" min="0" max="5000" bind:value={editing.repeat.count} class="{inputClass} w-24" aria-label="How many times (0 for no limit)" />
                <span>times (0 for no limit)</span>
              </div>
              <p class="text-[12px] text-text-faint">{repeatWords(editing.repeat)}{editing.repeat.skip?.length ? ` · ${editing.repeat.skip.length} taken out` : ''}</p>
            {/if}
          </fieldset>
          <fieldset class="grid gap-1.5">
            <legend class="micro mb-1 text-text-faint">REMIND ME</legend>
            <div class="flex flex-wrap gap-1.5">
              {#each REMINDER_CHOICES as m (m)}
                <button type="button" class="micro border px-2.5 py-1.5 {editing.reminders.includes(m) ? 'border-chiral text-chiral' : 'border-hairline text-text-dim hover:text-white'}" aria-pressed={editing.reminders.includes(m)} onclick={() => toggleReminder(m)}>{reminderWords(m).toUpperCase()}</button>
              {/each}
            </div>
          </fieldset>
          <label class="grid gap-1">
            <span class="micro text-text-faint">NOTES</span>
            <textarea bind:value={editing.notes} rows="3" placeholder="Anything to remember" class="border border-hairline bg-white/[0.03] px-3 py-2 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none"></textarea>
          </label>
        </div>
        <footer class="flex flex-wrap items-center gap-2 border-t border-hairline px-4 py-3">
          {#if editing.id}
            <button type="button" class="micro expo t-hover flex h-10 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-red-400" onclick={remove}><Trash2 class="h-3.5 w-3.5" />DELETE</button>
            {#if editingAt}
              <button type="button" class="micro expo t-hover flex h-10 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white" onclick={skipOne} title={`Take out only ${editingAt.replace('T', ' at ')}`}><CircleSlash class="h-3.5 w-3.5" />NOT THIS TIME</button>
            {/if}
          {/if}
          <span class="flex-1"></span>
          <button type="button" class="micro expo t-hover h-10 border border-hairline px-4 text-text-dim hover:text-white" onclick={() => (editing = null)}>CANCEL</button>
          <button type="submit" class="micro expo t-hover h-10 bg-chiral px-5 font-bold text-black hover:opacity-90 disabled:opacity-50" disabled={saving}>{saving ? 'SAVING…' : 'SAVE'}</button>
        </footer>
      </form>
    </div>
  </div>
{/if}
