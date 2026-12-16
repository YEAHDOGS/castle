<!-- SealPanel: the sealed channel's key (lib/seal.js). Through castle.dogs.red: the box's code,
     whether this device has checked it, and a field to check it. At home: the code to compare. -->
<script>
  import { store } from '../../lib/store.svelte.js';
  import { isDesktopApp } from '../../lib/box.js';
  import { pins, checkCode, codeOf, unhex } from '../../lib/seal.js';

  let code = $state('');
  let checked = $state(false);
  let changed = $state(false);
  let typed = $state('');
  let wrong = $state(false);
  const door = $derived(!!store.adapter?.door);
  const castle = $derived(store.adapter?.castle || '');

  async function look() {
    try {
      if (door) {
        const pin = castle ? await pins().get(castle) : null;
        code = pin ? await codeOf(unhex(pin.key)) : '';
        checked = !!pin?.verified && !pin?.next;
        changed = !!pin?.next;
      } else if (store.boxUrl) {
        const hello = await (await fetch(`${store.boxUrl}/api/v1/hello`, { cache: 'no-store' })).json();
        code = hello?.seal?.code || '';
        checked = true;
      }
    } catch {
      code = '';
    }
  }

  $effect(() => {
    void store.boxUrl;
    look();
  });

  async function check(e) {
    e.preventDefault();
    wrong = !(await checkCode(castle, typed));
    if (!wrong) {
      typed = '';
      await look();
    }
  }
</script>

{#if code}
  <section class="glass mb-4 p-5" aria-label="Box key">
    <div class="flex flex-wrap items-center gap-3">
      <h2 class="flex-1 text-[15px] font-bold text-white">Box key</h2>
      {#if door}
        <p class="micro {checked ? 'text-live' : 'text-text-faint'}" role="status">{checked ? 'CHECKED' : changed ? 'KEY CHANGED' : 'NOT CHECKED'}</p>
      {/if}
    </div>
    {#if changed}
      <p class="mt-2 text-[13px] text-text-dim">The box answered with a new key. Type the code the box shows now.</p>
    {:else}
      <p class="mt-2 font-mono text-[15px] tracking-wider text-white">{code}</p>
    {/if}
    {#if door && !checked}
      <form class="mt-3 grid gap-2 sm:grid-cols-[1fr_auto]" onsubmit={check}>
        <input bind:value={typed} placeholder="Code shown on the box" aria-label="Code shown on the box" class="expo h-10 border border-hairline bg-white/[0.03] px-3 font-mono text-[14px] text-white placeholder:text-text-faint focus:border-chiral/60 focus:outline-none" />
        <button type="submit" disabled={!typed.trim()} class="micro expo t-hover h-10 border border-chiral/60 px-4 font-bold text-chiral hover:bg-chiral hover:text-black disabled:opacity-40">CHECK</button>
      </form>
      {#if wrong}<p class="mt-2 text-[13px] text-text-dim">Does not match. Don't use this castle here until it does.</p>{/if}
    {:else if !door}
      <p class="mt-1 text-[13px] text-text-dim">Other devices check this code.</p>
    {/if}
    {#if door && !isDesktopApp()}
      <p class="mt-2 text-[13px] text-text-dim">For the strongest privacy, use the Castle app.</p>
    {/if}
  </section>
{/if}
