<!-- MediaProblem: in place of a picture that did not show, why, its number, and what to do
     (lib/media-error.js). It never stays blank: until the box has been asked again it says
     it is looking. -->
<script>
  import { TriangleAlert, Copy } from '@lucide/svelte';
  import { diagnose } from '../lib/media-error.js';

  let { url, name = '' } = $props();
  let found = $state(null);

  $effect(() => {
    const asked = url;
    found = null;
    diagnose(asked, name).then((answer) => {
      if (asked === url) found = answer;
    });
  });

  function copy() {
    if (!found) return;
    navigator.clipboard?.writeText(`${found.code}: ${found.title} (${name})`).catch(() => {});
  }
</script>

<div class="flex max-w-sm flex-col items-center gap-3 p-6 text-center" role="alert">
  <TriangleAlert class="h-8 w-8 text-chiral" strokeWidth={1.5} />
  {#if found}
    <p class="text-[15px] font-semibold text-white">{found.title}</p>
    <button class="micro expo t-hover flex items-center gap-1.5 border border-hairline px-2.5 py-1.5 text-text-dim hover:text-white" onclick={copy} title="Copy the error number">
      ERROR {found.code}<Copy class="h-3 w-3" />
    </button>
    <p class="text-[13px] leading-relaxed text-text-dim">{found.help}</p>
    {#if name}<p class="micro break-all text-text-faint">{name}</p>{/if}
  {:else}
    <p class="text-[15px] font-semibold text-white">This picture did not load</p>
    <p class="text-[13px] text-text-dim">Asking the box why…</p>
  {/if}
</div>
