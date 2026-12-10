<!-- AppsPanel: the apps on this box that open through the castle's public door, at
     castle.dogs.red/<castle>/apps/<id> (the box's registry, castled), who may open each, and the
     devices waiting to open a sensitive one. Nobody may open an app until an admin gives it to
     them (Permissions, under People); a sensitive one also needs each new device approved
     here, and that approval ends with the device's session. Shown only on a box with apps. -->
<script>
  import { AppWindow, ShieldAlert, MonitorSmartphone } from '@lucide/svelte';
  import { door, deviceKey } from '../../lib/door.svelte.js';

  const when = (s) => (s ? new Date(s * 1000).toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' }) : '');
  /** Who is granted an app, as the box says it: a list of names or of { name }, or a count. */
  function grantedWords(granted) {
    if (Array.isArray(granted)) {
      const names = granted.map((g) => (typeof g === 'string' ? g : g?.name || g?.id || '')).filter(Boolean);
      return names.length ? `Open to ${names.join(', ')}` : 'Open to nobody yet';
    }
    if (typeof granted === 'number') return granted ? `Open to ${granted} ${granted === 1 ? 'person' : 'people'}` : 'Open to nobody yet';
    return '';
  }
</script>

{#if door.registry.length || door.devicesWaiting.length}
  <section class="glass mb-4 p-5" aria-label="Apps on this castle">
    <h2 class="text-[15px] font-bold text-white">Apps on this castle</h2>
    <p class="mt-1 text-[13px] leading-relaxed text-text-dim">
      Each opens at castle.dogs.red/{door.status?.name || 'your-castle'}/apps/&lt;app&gt;, for you and the people you give it to under
      Permissions; an owner-only app opens for you alone. A sensitive app also asks you here the first time each device opens it.
    </p>
    {#if door.registry.length}
      <ul class="mt-3 border border-hairline">
        {#each door.registry as app (app.id)}
          <li class="flex items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
            <AppWindow size={16} class="shrink-0 text-text-faint" />
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">{app.title || app.id}</p>
              <p class="micro truncate text-text-faint">/APPS/{app.id.toUpperCase()}/{grantedWords(app.granted) ? ` · ${grantedWords(app.granted).toUpperCase()}` : ''}</p>
            </div>
            {#if app.ownerOnly}<span class="micro flex shrink-0 items-center gap-1 text-system" title="Opens for the Owner only, whatever anyone's permissions say">OWNER ONLY</span>{/if}
            {#if app.sensitive}<span class="micro flex shrink-0 items-center gap-1 text-chiral"><ShieldAlert size={12} /> SENSITIVE</span>{/if}
          </li>
        {/each}
      </ul>
    {/if}
    {#if door.devicesWaiting.length}
      <h3 class="micro mt-5 text-text-faint">DEVICES WAITING</h3>
      <ul class="mt-2 border border-hairline">
        {#each door.devicesWaiting as device (deviceKey(device))}
          <li class="flex flex-wrap items-center gap-3 border-b border-hairline-faint px-3 py-2.5 last:border-0">
            <MonitorSmartphone size={16} class="shrink-0 text-chiral" />
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">{device.name || 'Someone'} wants to open {door.appTitle(device.app)}</p>
              <p class="micro truncate text-text-faint">{[device.device, device.address, when(device.asked)].filter(Boolean).join(' · ').toUpperCase()}</p>
            </div>
            <button class="micro expo t-hover h-8 bg-chiral px-3 font-bold text-black disabled:opacity-40" disabled={door.busy === deviceKey(device)} onclick={() => door.decideDevice(device, true)}>APPROVE</button>
            <button class="micro expo t-hover h-8 border border-hairline px-3 text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === deviceKey(device)} onclick={() => door.decideDevice(device, false)}>DENY</button>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
{/if}
