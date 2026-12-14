<!-- DoorAccessView: "Through castle.dogs.red". The devices this castle's box lets in that way
     (castled/src/door/devices.rs), each with Revoke, the new ones waiting for Allow or Deny,
     and the newest calls that came through: who, on which device, from where, what kind, let
     through or not. castle.dogs.red only carries calls; the box decides, and keeps this.
     An Owner sees everyone's, an admin members', a member their own. -->
<script>
  import { onMount } from 'svelte';
  import { MonitorSmartphone, Check, X } from '@lucide/svelte';
  import { door, accessKey } from '../../lib/door.svelte.js';
  import { ask } from '../../lib/ask.svelte.js';
  import { every } from '../../lib/poll.svelte.js';

  const REFRESH_MS = 60_000;
  const BUTTON = 'expo t-hover micro h-9 shrink-0 border border-hairline px-3 font-bold text-white transition-colors hover:border-chiral/60 disabled:opacity-40';

  let loaded = $state(false);

  const devices = $derived(door.access?.devices || []);
  const waiting = $derived(door.accessWaiting);
  const recent = $derived(door.access?.recent || []);
  const others = $derived(devices.some((d) => d.person !== devices[0]?.person));

  const when = (secs) => {
    const date = new Date(secs * 1000);
    return date.toDateString() === new Date().toDateString()
      ? date.toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' })
      : date.toLocaleString(undefined, { month: 'short', day: 'numeric', hour: 'numeric', minute: '2-digit' });
  };

  async function revoke(device) {
    const yes = await ask(`Revoke ${device.device}? It is signed out now and must be allowed again.`, { yes: 'Revoke', danger: true });
    if (yes) door.decideAccess(device, 'revoke');
  }

  onMount(() => {
    door.loadAccess().finally(() => (loaded = true));
    return every('door.access', () => door.loadAccess(), REFRESH_MS);
  });
</script>

{#if !door.access}
  <p class="text-[13px] text-text-dim">{loaded ? 'Nothing comes through castle.dogs.red on this box.' : 'Reading'}</p>
{:else}
  {#if waiting.length}
    <div class="glass border border-chiral/50 p-4">
      <h2 class="text-[15px] font-bold text-white">Waiting</h2>
      <ul class="mt-3 border border-hairline">
        {#each waiting as device (accessKey(device))}
          <li class="flex flex-wrap items-center gap-3 border-b border-hairline-faint px-3 py-3 last:border-0">
            <MonitorSmartphone class="h-5 w-5 shrink-0 text-chiral" strokeWidth={1.75} />
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">{device.device}</p>
              <p class="truncate text-[11px] text-text-dim">{[device.name || device.person, device.place, when(device.at)].filter(Boolean).join(' · ')}</p>
              <p class="text-[11px] text-text-faint">Code <span class="font-mono text-white">{device.code}</span></p>
            </div>
            <button class="expo t-hover micro h-9 shrink-0 bg-chiral px-4 font-bold text-black disabled:opacity-40" disabled={door.busy === accessKey(device)} onclick={() => door.decideAccess(device, 'allow')}>ALLOW</button>
            <button class={BUTTON} disabled={door.busy === accessKey(device)} onclick={() => door.decideAccess(device, 'deny')}>DENY</button>
          </li>
        {/each}
      </ul>
    </div>
  {/if}

  <div class="glass p-4 {waiting.length ? 'mt-3' : ''}">
    <h2 class="text-[15px] font-bold text-white">Devices</h2>
    <p class="mt-1 text-[13px] text-text-dim">Only these come in through castle.dogs.red.</p>
    {#if devices.length}
      <ul class="mt-3 border border-hairline">
        {#each devices as device (accessKey(device))}
          <li class="flex flex-wrap items-center gap-3 border-b border-hairline-faint px-3 py-3 last:border-0">
            <MonitorSmartphone class="h-5 w-5 shrink-0 {device.current ? 'text-live' : device.active ? 'text-chiral' : 'text-text-faint'}" strokeWidth={1.75} />
            <div class="min-w-0 flex-1">
              <p class="truncate text-[14px] font-semibold text-white">
                {device.device}{#if device.current}<span class="micro ml-2 text-live">THIS DEVICE</span>{:else if device.active}<span class="micro ml-2 text-chiral">SIGNED IN</span>{/if}
              </p>
              <p class="truncate text-[11px] text-text-dim">{[others ? device.name || device.person : '', device.place, `allowed ${when(device.at)}`, device.by ? `by ${device.by}` : ''].filter(Boolean).join(' · ')}</p>
              <p class="text-[11px] text-text-faint">Code <span class="font-mono">{device.code}</span></p>
            </div>
            <button class="{BUTTON} hover:border-red-400/60 hover:text-red-400" disabled={door.busy === accessKey(device)} onclick={() => revoke(device)}>REVOKE</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="mt-3 text-[13px] text-text-dim">None yet.</p>
    {/if}
  </div>

  <div class="glass mt-3 overflow-x-auto p-4">
    <h2 class="text-[15px] font-bold text-white">Recent</h2>
    {#if recent.length}
      <table class="mt-3 w-full text-left text-[13px]">
        <thead class="micro text-text-faint">
          <tr><th class="pb-2 pr-3 font-normal">WHEN</th><th class="pb-2 pr-3 font-normal">WHO</th><th class="pb-2 pr-3 font-normal">DEVICE</th><th class="pb-2 pr-3 font-normal">FROM</th><th class="pb-2 pr-3 font-normal">WHAT</th><th class="pb-2 font-normal"></th></tr>
        </thead>
        <tbody>
          {#each recent as line, i (i)}
            <tr class="border-t border-hairline-faint align-top">
              <td class="whitespace-nowrap py-2 pr-3 text-text-dim">{when(line.at)}</td>
              <td class="py-2 pr-3 text-white">{line.person || 'Unknown'}</td>
              <td class="max-w-[14rem] truncate py-2 pr-3 text-text-dim">{line.device || ''}</td>
              <td class="max-w-[14rem] truncate py-2 pr-3 text-text-dim">{line.place || ''}</td>
              <td class="whitespace-nowrap py-2 pr-3 text-text-dim">{line.category}{line.count > 1 ? ` × ${line.count}` : ''}</td>
              <td class="py-2">
                {#if line.allowed}<Check class="h-4 w-4 text-live" aria-label="Let through" />{:else}<X class="h-4 w-4 text-chiral" aria-label="Refused" />{/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    {:else}
      <p class="mt-3 text-[13px] text-text-dim">Nothing yet.</p>
    {/if}
  </div>
{/if}
