<!-- NotificationsPanel: Settings > Notifications. Whether you are told, as it happens, what each
     app hosted on the box (Money24) does in its own account: the files it writes and the
     programs it runs, all day. Off unless you turn it on, app by app. It is your choice alone,
     kept on the box (castled/src/notices.rs), so the phone's watcher and every other device
     follow it. Security > Global log keeps all of it either way; an app changing Castle's
     drives or setup, people's commands and files, and sign-ins are always told. -->
<script>
  import { untrack } from 'svelte';
  import { AppWindow } from '@lucide/svelte';
  import { store } from '../../lib/store.svelte.js';
  import { shell } from '../../lib/shell.svelte.js';
  import { SHOWCASE, refused } from '../../lib/showcase.js';

  let apps = $state(null);
  let problem = $state('');
  let saving = $state('');

  const source = $derived(shell.boxSource);

  async function load(from) {
    apps = null;
    problem = '';
    if (typeof from?.notices !== 'function') return;
    try {
      apps = (await from.notices()).apps || [];
    } catch (err) {
      problem = err?.message || 'Notifications could not be read from the box';
    }
  }

  async function change(app, tell) {
    if (SHOWCASE) return refused();
    saving = app.account;
    try {
      apps = (await source.setNotice(app.account, tell)).apps || apps;
      store.toast(tell ? `You will be told when ${app.title} writes files` : `No more notifications when ${app.title} writes files`);
    } catch (err) {
      store.toast(err?.message || 'That could not be changed');
    }
    saving = '';
  }

  $effect(() => {
    const from = source;
    untrack(() => load(from));
  });
</script>

<section class="glass mb-4 p-5" aria-label="Notifications from apps">
  <h2 class="text-[15px] font-bold text-white">Apps writing files</h2>
  <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
    Apps on this box write their own files and run their own programs all day. Castle does not notify you about that unless you turn it on
    here. It is still written in Security > Global log. Anything an app changes in Castle's drives or setup, what people do on the box,
    and sign-ins always notify you.
  </p>
  {#if problem}
    <p class="mt-3 text-[13px] text-red-400">{problem}</p>
  {:else if typeof source?.notices !== 'function'}
    <p class="mt-3 text-[12px] text-text-dim">This needs a box. Connect to one from Storage.</p>
  {:else if apps === null}
    <p class="micro mt-3 text-text-faint">READING</p>
  {:else if !apps.length}
    <p class="mt-3 text-[13px] text-text-dim">No apps on this box yet.</p>
  {:else}
    <ul class="mt-3 border border-hairline">
      {#each apps as app (app.account)}
        <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-3 last:border-0">
          <AppWindow size={16} class="shrink-0 text-text-faint" />
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-semibold text-white">Notify me when {app.title} writes files</p>
            <p class="micro mt-1 text-text-faint">{app.tell ? 'ON' : 'OFF'} · ON THE BOX · FOR YOU ONLY</p>
          </div>
          <button
            role="switch"
            aria-checked={!!app.tell}
            aria-label={`Notify me when ${app.title} writes files`}
            disabled={saving === app.account}
            onclick={() => change(app, !app.tell)}
            class="expo t-hover relative h-7 w-12 shrink-0 border transition-colors disabled:opacity-50 {app.tell ? 'border-chiral bg-chiral-dim' : 'border-hairline bg-white/[0.03]'}"
          >
            <span class="expo t-ui absolute top-1/2 h-4 w-4 -translate-y-1/2 transition-all {app.tell ? 'left-[26px] bg-chiral' : 'left-1 bg-text-faint'}"></span>
          </button>
        </li>
      {/each}
    </ul>
  {/if}
</section>
