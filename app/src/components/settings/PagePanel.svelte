<!-- PagePanel: the castle's own page at castle.dogs.red/<castle>, what a visitor who is not in it
     sees. The Owner writes it here and sees it as they type; Save sends it to the box, which
     checks it and passes it on to castle.dogs.red (lib/page.js has the limits and the preview's
     markdown). Unpublished, the address shows only the castle's name, "A private castle" and
     Sign in. -->
<script>
  import { onMount } from 'svelte';
  import { LoaderCircle, ImagePlus, X, Globe, EyeOff } from '@lucide/svelte';
  import { cleanPage, pageProblems, renderBody, blankPage, accentInk, PAGE_LIMITS, PAGE_THEMES, COVER_WIDTH } from '../../lib/page.js';
  import { door } from '../../lib/door.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { openOutside } from '../../lib/outside.js';
  import { CLOUD_URL } from '../../lib/cloud.js';

  const THEME_WORDS = { auto: 'As the visitor’s device', light: 'Light', dark: 'Dark' };
  const QUALITIES = [0.85, 0.75, 0.6, 0.45, 0.3];

  let page = $state(blankPage());
  let saved = $state(JSON.stringify(blankPage()));
  let loading = $state(true);
  let saving = $state(false);
  let error = $state('');
  let previewTheme = $state('dark'); // what "auto" is shown as here
  let fileInput = $state(null);

  const clean = $derived(cleanPage(page));
  const problems = $derived(pageProblems(page));
  const dirty = $derived(JSON.stringify(clean) !== saved);
  const name = $derived(door.status?.name || '');
  const shown = $derived(clean.title || name || 'Your castle');
  const body = $derived(renderBody(clean.body));
  const dark = $derived(clean.theme === 'dark' || (clean.theme === 'auto' && previewTheme === 'dark'));

  onMount(async () => {
    try {
      const answer = await store.adapter.doorPage();
      page = cleanPage(answer?.page ?? answer);
      saved = JSON.stringify(cleanPage(page));
    } catch (err) {
      // A box from before the page: nothing to show yet, and Save will say what is wrong.
      if (err?.status !== 404) error = err?.message || 'The page could not be read';
    }
    loading = false;
  });

  async function save() {
    if (problems.length) return;
    saving = true;
    error = '';
    try {
      await store.adapter.doorPageSave(clean);
      saved = JSON.stringify(clean);
      store.toast(clean.published ? 'Your castle’s page is saved and showing at castle.dogs.red' : 'Saved. The page stays private until you publish it.');
    } catch (err) {
      error = err?.message || 'The page could not be saved';
    }
    saving = false;
  }

  /** A picture made into a WebP no wider than COVER_WIDTH, smaller until it fits in 300 KB. */
  async function pickCover(event) {
    const file = event.currentTarget.files?.[0];
    event.currentTarget.value = '';
    if (!file) return;
    try {
      const bitmap = await createImageBitmap(file);
      const scale = Math.min(1, COVER_WIDTH / bitmap.width);
      const canvas = document.createElement('canvas');
      canvas.width = Math.round(bitmap.width * scale);
      canvas.height = Math.round(bitmap.height * scale);
      canvas.getContext('2d').drawImage(bitmap, 0, 0, canvas.width, canvas.height);
      bitmap.close?.();
      for (const quality of QUALITIES) {
        const url = canvas.toDataURL('image/webp', quality);
        if (!url.startsWith('data:image/webp')) throw new Error('This device cannot make WebP pictures');
        if (url.length <= PAGE_LIMITS.cover) {
          page.cover = url;
          return;
        }
      }
      store.toast('That picture is too detailed to fit in 300 KB. Try a smaller one.');
    } catch (err) {
      store.toast(err?.message || 'That picture could not be read');
    }
  }

  async function view() {
    if (!(await openOutside(`${CLOUD_URL}/${encodeURIComponent(name)}`))) store.toast(`Open castle.dogs.red/${name} in a browser`);
  }

  const count = (value, max) => `${String(value || '').length} / ${max}`;
</script>

<section class="glass mb-4 p-5" aria-label="Your castle's page">
  <div class="flex flex-wrap items-start gap-3">
    <div class="min-w-0 flex-1">
      <h2 class="text-[15px] font-bold text-white">Your castle’s page</h2>
      <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
        What someone sees at <span class="text-white">castle.dogs.red/{name || 'your-castle'}</span> before they are in: yours to write. Members who
        are approved go straight past it.
      </p>
    </div>
    {#if name}
      <button class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:text-white" onclick={view}>VIEW IT</button>
    {/if}
  </div>

  {#if loading}
    <p class="mt-3 flex items-center gap-2 text-[13px] text-text-dim"><LoaderCircle size={14} class="animate-spin" /> Reading the page…</p>
  {:else}
    <div class="mt-4 grid gap-5 lg:grid-cols-2">
      <!-- the form -->
      <div class="grid content-start gap-3">
        <label class="flex items-center gap-2 text-[14px] text-white">
          <input type="checkbox" bind:checked={page.published} class="accent-[var(--color-chiral)]" />
          Published
          <span class="micro text-text-faint">{page.published ? 'ANYONE WITH THE ADDRESS SEES IT' : 'ONLY THE NAME AND SIGN IN SHOW'}</span>
        </label>
        <label class="grid gap-1">
          <span class="micro flex justify-between text-text-faint"><span>TITLE</span><span>{count(page.title, PAGE_LIMITS.title)}</span></span>
          <input bind:value={page.title} maxlength={PAGE_LIMITS.title} placeholder={name || 'Our castle'} class="h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
        </label>
        <label class="grid gap-1">
          <span class="micro flex justify-between text-text-faint"><span>TAGLINE</span><span>{count(page.tagline, PAGE_LIMITS.tagline)}</span></span>
          <input bind:value={page.tagline} maxlength={PAGE_LIMITS.tagline} placeholder="A private home for our files and projects" class="h-10 border border-hairline bg-white/[0.03] px-3 text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
        </label>
        <label class="grid gap-1">
          <span class="micro flex justify-between text-text-faint"><span>THE PAGE</span><span>{count(page.body, PAGE_LIMITS.body)}</span></span>
          <textarea bind:value={page.body} maxlength={PAGE_LIMITS.body} rows="8" placeholder={'# Welcome\n\nA few words for visitors. **Bold**, *italic*,\n- lists\n- and [links](https://example.com)'} class="border border-hairline bg-white/[0.03] px-3 py-2 font-mono text-[13px] leading-relaxed text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none"></textarea>
          <span class="text-[11px] text-text-faint"># headings, **bold**, *italic*, - lists, [links](https://…). No pictures but the cover, no HTML.</span>
        </label>
        <div class="grid grid-cols-2 gap-2">
          <label class="grid gap-1">
            <span class="micro text-text-faint">COLOUR</span>
            <span class="flex h-10 items-center gap-2 border border-hairline px-2">
              <input type="color" bind:value={page.accent} class="h-7 w-9 cursor-pointer border-0 bg-transparent p-0" aria-label="Colour" />
              <input bind:value={page.accent} maxlength="7" class="min-w-0 flex-1 bg-transparent font-mono text-[13px] text-white focus:outline-none" aria-label="Colour as #rrggbb" />
            </span>
          </label>
          <label class="grid gap-1">
            <span class="micro text-text-faint">LIGHT OR DARK</span>
            <select bind:value={page.theme} class="h-10 border border-hairline bg-panel-solid px-2 text-[13px] text-white">
              {#each PAGE_THEMES as t (t)}<option value={t}>{THEME_WORDS[t]}</option>{/each}
            </select>
          </label>
        </div>
        <div class="grid gap-1">
          <span class="micro text-text-faint">COVER PICTURE</span>
          <div class="flex items-center gap-2">
            <button class="micro expo t-hover flex h-9 items-center gap-1.5 border border-hairline px-3 text-text-dim hover:text-white" onclick={() => fileInput?.click()}><ImagePlus size={13} /> {page.cover ? 'CHANGE' : 'CHOOSE'}</button>
            {#if page.cover}
              <button class="micro expo t-hover flex h-9 items-center gap-1 px-2 text-text-faint hover:text-red-400" onclick={() => (page.cover = '')}><X size={13} /> REMOVE</button>
              <span class="text-[11px] text-text-faint">{Math.round(page.cover.length / 1024)} KB of 300</span>
            {/if}
            <input bind:this={fileInput} type="file" accept="image/*" class="hidden" onchange={pickCover} />
          </div>
        </div>
        <label class="flex items-center gap-2 text-[13px] text-white">
          <input type="checkbox" bind:checked={page.showSignIn} class="accent-[var(--color-chiral)]" /> Show Sign in
        </label>
        <label class="flex items-center gap-2 text-[13px] text-white">
          <input type="checkbox" bind:checked={page.showAskToJoin} class="accent-[var(--color-chiral)]" /> Let visitors ask to join without an invite
        </label>
        {#each problems as problem (problem)}<p class="text-[13px] text-red-400" role="alert">{problem}</p>{/each}
        {#if error}<p class="text-[13px] text-red-400" role="alert">{error}</p>{/if}
        <div class="flex items-center gap-3">
          <button class="micro expo t-hover h-10 bg-chiral px-5 font-bold text-black disabled:opacity-40" disabled={saving || !dirty || problems.length > 0} onclick={save}>{saving ? 'SAVING' : 'SAVE'}</button>
          {#if dirty}<span class="micro text-text-faint">NOT SAVED YET</span>{/if}
        </div>
      </div>

      <!-- the preview: as castle.dogs.red will show it -->
      <div>
        <div class="mb-2 flex items-center justify-between">
          <span class="micro flex items-center gap-1.5 text-text-faint">{#if clean.published}<Globe size={12} /> PREVIEW{:else}<EyeOff size={12} /> PREVIEW · NOT PUBLISHED{/if}</span>
          {#if clean.theme === 'auto'}
            <span class="micro flex gap-2 text-text-faint">
              {#each ['dark', 'light'] as t (t)}
                <button class="expo t-hover {previewTheme === t ? 'text-white' : 'hover:text-white'}" aria-pressed={previewTheme === t} onclick={() => (previewTheme = t)}>{t.toUpperCase()}</button>
              {/each}
            </span>
          {/if}
        </div>
        <article class="preview" class:dark style="--accent: {clean.accent}; --accent-ink: {accentInk(clean.accent)}" aria-label="Preview of the castle's page">
          {#if clean.published}
            {#if clean.cover}<img class="cover" src={clean.cover} alt="" />{/if}
            <div class="inner">
              <h1>{shown}</h1>
              {#if clean.tagline}<p class="tagline">{clean.tagline}</p>{/if}
              <!-- renderBody escapes everything typed; only its own tags are markup -->
              {#if body}<div class="body">{@html body}</div>{/if}
              <div class="actions">
                {#if clean.showSignIn}<span class="btn primary">Sign in</span>{/if}
                {#if clean.showAskToJoin}<span class="btn">Ask to join</span>{/if}
              </div>
            </div>
          {:else}
            <div class="inner minimal">
              <h1>{name || 'Your castle'}</h1>
              <p class="tagline">A private castle</p>
              <div class="actions"><span class="btn primary">Sign in</span></div>
            </div>
          {/if}
        </article>
      </div>
    </div>
  {/if}
</section>

<style>
  .preview {
    --bg: #f7f7f5;
    --fg: #141414;
    --dim: #5a5a5a;
    --line: rgba(0, 0, 0, 0.12);
    overflow: hidden;
    border: 1px solid var(--line);
    background: var(--bg);
    color: var(--fg);
    max-height: 34rem;
    overflow-y: auto;
  }
  .preview.dark {
    --bg: #0b0d11;
    --fg: #f2f2f2;
    --dim: rgba(255, 255, 255, 0.6);
    --line: rgba(255, 255, 255, 0.1);
  }
  .cover {
    display: block;
    width: 100%;
    max-height: 11rem;
    object-fit: cover;
  }
  .inner {
    padding: 1.4rem 1.5rem 1.6rem;
  }
  .minimal {
    padding: 3rem 1.5rem;
    text-align: center;
  }
  h1 {
    font-size: 1.6rem;
    font-weight: 800;
    line-height: 1.15;
    letter-spacing: -0.01em;
    border-left: 4px solid var(--accent);
    padding-left: 0.6rem;
  }
  .minimal h1 {
    border: 0;
    padding: 0;
  }
  .tagline {
    margin-top: 0.4rem;
    color: var(--dim);
    font-size: 0.95rem;
  }
  .body {
    margin-top: 1rem;
    font-size: 0.92rem;
    line-height: 1.6;
  }
  .body :global(h2) {
    margin: 1rem 0 0.3rem;
    font-size: 1.2rem;
    font-weight: 700;
  }
  .body :global(h3),
  .body :global(h4) {
    margin: 0.9rem 0 0.25rem;
    font-size: 1rem;
    font-weight: 700;
  }
  .body :global(p) {
    margin: 0.5rem 0;
  }
  .body :global(ul),
  .body :global(ol) {
    margin: 0.5rem 0;
    padding-left: 1.3rem;
  }
  .body :global(ul) {
    list-style: disc;
  }
  .body :global(ol) {
    list-style: decimal;
  }
  .body :global(a) {
    color: var(--accent);
    text-decoration: underline;
    text-underline-offset: 0.2em;
  }
  .actions {
    display: flex;
    flex-wrap: wrap;
    gap: 0.6rem;
    margin-top: 1.3rem;
  }
  .minimal .actions {
    justify-content: center;
  }
  .btn {
    display: inline-flex;
    align-items: center;
    height: 2.5rem;
    padding: 0 1.1rem;
    border: 1px solid var(--line);
    font-size: 0.9rem;
    font-weight: 600;
  }
  .btn.primary {
    border-color: var(--accent);
    background: var(--accent);
    color: var(--accent-ink);
  }
</style>
