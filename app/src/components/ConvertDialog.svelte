<!-- ConvertDialog: one file into another format, from its menu (lib/convert). Pick what it
     should become, then Make a copy or Replace. What this device makes shows here while it is
     made; what the castle makes goes to the line at the bottom, and this closes at once. -->
<script>
  import { untrack } from 'svelte';
  import { X, LoaderCircle } from '@lucide/svelte';
  import { fade, fly } from 'svelte/transition';
  import { store } from '../lib/store.svelte.js';
  import { isHostId } from '../lib/computer.js';
  import { reducedMotion } from '../lib/motion.js';
  import { converting } from '../lib/convert/open.svelte.js';
  import { FORMATS, endingOf, kindOf, nameAs, notes, offers, sizes, whyNothing } from '../lib/convert/rules.js';
  import { convertFile } from '../lib/convert/run.js';
  import { makeHere } from '../lib/convert/make.js';

  const STEP_WORDS = { reading: 'READING THE FILE', making: 'CONVERTING', saving: 'SAVING TO YOUR CASTLE', replacing: 'PUTTING THE ORIGINAL IN THE BIN' };
  const GROUPS = { Picture: 'PICTURE', Video: 'VIDEO', Sound: 'SOUND ONLY', Document: 'DOCUMENT' };

  const node = $derived(converting.node);
  let look = $state(null);
  let heic = $state(false);
  let error = $state('');
  let untouched = $state(false);
  let to = $state('');
  let lines = $state(0);
  let step = $state(''); // '' until a button is pressed
  let fraction = $state(0);
  let stopper = null;
  let run = 0;

  const offered = $derived(look && look.add !== false ? offers(node?.name || '', look, { heic }) : []);
  // The file's own kind first: a video is most often wanted as another video.
  const kind = $derived(look?.kind || kindOf(node?.name || ''));
  const groups = $derived(
    Object.entries(GROUPS)
      .map(([id, label]) => ({ id, label: id === 'Sound' && kind === 'sound' ? 'SOUND' : label, list: offered.filter((o) => FORMATS[o.to].group === id) }))
      .filter((g) => g.list.length)
      .sort((a, b) => Number(b.id.toLowerCase() === kind) - Number(a.id.toLowerCase() === kind)),
  );
  const chosen = $derived(node && offered.find((o) => o.to === to));
  const heights = $derived(chosen ? sizes(node.name, to, look) : []);
  const said = $derived(chosen ? notes(node.name, to, look) : []);
  const bin = $derived(node && isHostId(node.id) ? store.binName : 'Trash');
  // Once it is being saved it is seen through: stopping halfway would leave the person guessing.
  const stoppable = $derived(step === 'reading' || step === 'making');

  $effect(() => {
    const file = node;
    if (file) untrack(() => start(file));
  });

  async function start(file) {
    const mine = ++run;
    look = null;
    untouched = false;
    error = to = step = '';
    lines = fraction = 0;
    try {
      const [answer, reads] = await Promise.all([askBox(file), readsHeicHere(file)]);
      if (mine !== run) return;
      heic = reads;
      look = { size: file.size, ...answer };
    } catch (err) {
      if (mine === run) error = err?.message || 'That file could not be read';
    }
  }

  async function askBox(file) {
    try {
      return await store.adapter.convertLook(file.id);
    } catch (err) {
      // A castle from before this has no such route: what this device makes still works,
      // as a copy. (A file that is gone is a 404 with words.)
      if (err?.status === 404 && !err.body) return { castle: [], replace: false, old: true };
      throw err;
    }
  }

  async function readsHeicHere(file) {
    return ['heic', 'heif'].includes(endingOf(file.name)) && (await import('../lib/convert/picture.js')).readsHeic();
  }

  function choose(format) {
    to = format;
    lines = sizes(node.name, format, look)[0] || 0;
    error = '';
  }

  async function go(replace) {
    const mine = run;
    const adapter = store.adapter;
    const name = node.name;
    stopper = new AbortController();
    error = '';
    step = 'reading';
    try {
      const made = await convertFile({
        adapter,
        node,
        look,
        offer: chosen,
        lines,
        replace,
        make: makeHere,
        signal: stopper.signal,
        onStep: (now, part = 0) => {
          step = now;
          fraction = part;
        },
      });
      if (adapter !== store.adapter) return; // another account now
      if (made.job) {
        store.jobs = [made.job, ...store.jobs.filter((j) => j.id !== made.job.id)];
        store.followJobs();
        if (store.selecting) store.clearSelection();
      } else {
        store.toast(replace ? `${made.name} is ready. The original is in ${bin}` : `${made.name} is ready`);
        await showMade(made.name);
      }
      if (mine === run) shut();
    } catch (err) {
      if (mine !== run) return;
      untouched = step !== 'replacing'; // from there the box's own words say what is where
      step = '';
      if (!err?.stopped) error = err?.message || `${name} could not be converted`;
      store.refresh().catch(() => {}); // a copy may be there already
    }
  }

  /**
   * The folder read again, with the new file marked where it can be seen. Not after a long
   * press: there a marked file counts as picked, and the next press would add to it.
   */
  async function showMade(name) {
    const picking = store.selecting;
    store.clearSelection();
    try {
      await store.refresh();
    } catch {
      return; // the toast has said it is ready
    }
    const made = store.items.find((i) => i.name === name && i.kind === 'file');
    if (made && !picking) store.select(made.id);
  }

  /** The person closes it, or stops what is being made. */
  function close() {
    if (step && !stoppable) return;
    stopper?.abort();
    shut();
  }

  function shut() {
    run++;
    converting.node = null;
  }

  // Capturing, so Escape closes this and not what is under it.
  function onKey(e) {
    if (!node || e.key !== 'Escape') return;
    e.preventDefault();
    e.stopPropagation();
    close();
  }
</script>

<svelte:window onkeydowncapture={onKey} />

{#if node}
  <div class="fixed inset-0 z-[75] flex items-end justify-center md:items-center" role="dialog" aria-modal="true" aria-label="Convert">
    <div class="absolute inset-0 bg-black/70" transition:fade={{ duration: reducedMotion() ? 0 : 160 }} onclick={() => { if (!step) close(); }} role="presentation"></div>
    <div class="relative flex max-h-[85dvh] w-full flex-col border border-hairline bg-panel-solid md:max-w-lg" transition:fly={{ y: 60, duration: reducedMotion() ? 0 : 240 }}>
      <div class="flex shrink-0 items-center gap-2 border-b border-hairline px-3 py-2.5">
        <p class="micro shrink-0 pl-1 text-chiral">CONVERT</p>
        <p class="min-w-0 flex-1 truncate px-1 text-[13px] text-white">{node.name}</p>
        <button class="expo t-hover p-2 text-text-dim hover:text-white disabled:opacity-25" onclick={close} disabled={!!step && !stoppable} aria-label="Close"><X class="h-4 w-4" /></button>
      </div>

      {#if step}
        <div class="grid min-h-[12rem] place-items-center px-5 py-6" role="status">
          <div class="w-full max-w-xs text-center">
            <LoaderCircle class="mx-auto h-6 w-6 animate-spin text-chiral" />
            <p class="micro mt-4 text-text-dim">{STEP_WORDS[step]}</p>
            <div class="mt-3 h-0.5 w-full bg-white/[0.08]"><div class="h-full bg-chiral" style:width="{Math.round(fraction * 100)}%"></div></div>
            <button data-autofocus class="micro expo t-hover mt-5 h-10 border border-hairline px-5 font-bold text-white hover:border-white/30 disabled:opacity-25" onclick={close} disabled={!stoppable}>STOP</button>
          </div>
        </div>
      {:else}
        <div class="min-h-[12rem] flex-1 overflow-y-auto px-4 py-4">
          {#if !look && !error}
            <div class="grid h-40 place-items-center"><LoaderCircle class="h-6 w-6 animate-spin text-text-faint" aria-label="Looking at the file" /></div>
          {:else if look && !offered.length}
            <p class="text-[14px] leading-relaxed text-text-dim">{whyNothing(node.name, look)}</p>
          {/if}
          {#each groups as group (group.id)}
            {#if groups.length > 1}<p class="micro mb-2 mt-4 text-text-faint first:mt-0">{group.label}</p>{/if}
            <div class="grid grid-cols-2 gap-2 sm:grid-cols-3" role="group" aria-label={group.label}>
              {#each group.list as offer, i (offer.to)}
                <button
                  class="expo t-hover border px-3 py-2.5 text-left {to === offer.to ? 'border-chiral bg-chiral/10' : 'border-hairline hover:border-white/30'}"
                  data-autofocus={group === groups[0] && i === 0 ? true : undefined}
                  aria-pressed={to === offer.to}
                  onclick={() => choose(offer.to)}
                >
                  <span class="block text-[14px] font-semibold text-white">{FORMATS[offer.to].label}</span>
                  <span class="block text-[11px] leading-snug text-text-dim">{FORMATS[offer.to].hint}</span>
                </button>
              {/each}
            </div>
          {/each}
        </div>

        {#if chosen || error}
          <div class="shrink-0 border-t border-hairline p-3">
            {#if error}<p class="mb-3 px-1 text-[13px] leading-relaxed text-red-400" role="alert">{error}{#if untouched}<span class="block text-text-dim">The original is as it was.</span>{/if}</p>{/if}
            {#if chosen}
              <p class="truncate px-1 text-[13px] text-white">{nameAs(node.name, to)}</p>
              {#each said as line (line)}<p class="px-1 pt-1 text-[12px] leading-relaxed text-text-dim">{line}</p>{/each}
              <p class="px-1 pt-1 text-[12px] leading-relaxed text-text-dim">{look.replace ? `Replace puts the original in ${bin}, where you can get it back.` : 'The original stays: it cannot be replaced in this folder.'}</p>
              {#if heights.length}
                <div class="mt-3 flex flex-wrap items-center gap-2 px-1" role="group" aria-label="Size">
                  <span class="micro text-text-faint">SIZE</span>
                  {#each heights as height (height)}
                    <button class="micro expo t-hover h-9 border px-3 text-white {lines === height ? 'border-chiral bg-chiral/10' : 'border-hairline hover:border-white/30'}" aria-pressed={lines === height} onclick={() => (lines = height)}>{height ? `${height}P` : 'SAME AS NOW'}</button>
                  {/each}
                </div>
              {/if}
              <div class="mt-3 flex gap-2">
                <button class="micro expo t-hover h-12 flex-1 bg-chiral font-bold text-black hover:brightness-110" onclick={() => go(false)}>MAKE A COPY</button>
                {#if look.replace}
                  <button class="micro expo t-hover h-12 flex-1 border border-hairline font-bold text-white hover:border-white/30" onclick={() => go(true)}>REPLACE</button>
                {/if}
              </div>
            {/if}
          </div>
        {/if}
      {/if}
    </div>
  </div>
{/if}
