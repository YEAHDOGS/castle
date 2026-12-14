<!-- JoinPrompt: Approve / Deny, shown to an admin the moment the box hears that someone is
     waiting at the public door (lib/door.svelte.js, castled/src/door.rs):
       - "New member wishes to join", from an invite or the castle's page,
       - "Link your Castle account as Owner", after the Owner opened their link,
       - "New device wants to open Money24", for a sensitive app on the box,
       - "New device wants in", for a device nobody allowed yet coming through castle.dogs.red
         (castled/src/door/devices.rs): who, the device, where from, when, and the code its
         own screen shows.
     LATER puts one aside until the next; it stays in Settings > People. -->
<script>
  import { fly } from 'svelte/transition';
  import { UserPlus, Crown, MonitorSmartphone } from '@lucide/svelte';
  import { door, deviceKey, accessKey } from '../lib/door.svelte.js';
  import { providerWords } from '../lib/cloud.js';
  import { SECTIONS } from '../lib/sections.js';
  import { DEFAULT_GRANTS, grantsLine } from '../lib/grants.js';
  import { reducedMotion, DUR, expoOut } from '../lib/motion.js';

  const motion = () => (reducedMotion() ? { duration: 0 } : { duration: DUR.UI, easing: expoOut, y: -12, opacity: 0 });
  const how = (request) => providerWords(request.providers).join(', ');
  // What Approve gives: the invite's own choice, else what every invite gives.
  const gets = (request) => grantsLine(request.grants || request.presetGrants || DEFAULT_GRANTS, SECTIONS, door.registry);
  const clock = (secs) => new Date(secs * 1000).toLocaleTimeString(undefined, { hour: 'numeric', minute: '2-digit' });
  // Someone new comes in with the device they asked from: until it has shown itself, wait.
  const needsDevice = (request) => request.role !== 'owner' && !request.local && !request.joiningDevice;
</script>

{#if door.prompts.length || door.devicePrompts.length || door.accessPrompts.length}
  <div class="fixed inset-x-3 bottom-[calc(var(--strip)+5rem)] z-[61] flex flex-col gap-2 sm:inset-x-auto sm:right-4 sm:top-16 sm:bottom-auto sm:w-96" aria-live="assertive">
    {#each door.prompts as request (request.person)}
      {@const owner = request.role === 'owner'}
      {@const title = owner ? 'Link your Castle account as Owner' : 'New member wishes to join'}
      <div transition:fly={motion()} class="glass border border-chiral/50 p-4" role="alertdialog" aria-label={title} style="box-shadow: 0 8px 32px rgba(0,0,0,.55)">
        <div class="flex items-start gap-3">
          {#if owner}<Crown size={18} class="mt-0.5 shrink-0 text-chiral" />{:else}<UserPlus size={18} class="mt-0.5 shrink-0 text-chiral" />{/if}
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-bold text-white">{title}</p>
            <p class="mt-0.5 truncate text-[13px] text-text-dim">
              {request.name || 'Someone'}{how(request) ? ` · signed in with ${how(request)}` : ''}{!owner && request.label ? ` · invite for ${request.label}` : ''}
            </p>
            {#if owner}<p class="mt-1 text-[12px] leading-relaxed text-text-dim">Confirm only if this is you: that account will list this castle.</p>{:else}<p class="mt-1 text-[12px] leading-relaxed text-text-dim">Gets {gets(request)}</p>{/if}
            {#if request.joiningDevice}
              <p class="mt-1 text-[12px] leading-relaxed text-text-dim">{[request.joiningDevice.device, request.joiningDevice.place].filter(Boolean).join(' · ')} · code <span class="font-mono text-white">{request.joiningDevice.code}</span></p>
            {:else if needsDevice(request)}
              <p class="mt-1 text-[12px] leading-relaxed text-text-faint">Waiting for their device.</p>
            {/if}
          </div>
        </div>
        <div class="mt-3 grid grid-cols-[1fr_1fr_auto] gap-2">
          <button class="micro expo t-hover h-10 bg-chiral font-bold text-black disabled:opacity-40" disabled={door.busy === request.person || needsDevice(request)} onclick={() => door.decide(request, true)}>{owner ? 'CONFIRM' : 'APPROVE'}</button>
          <button class="micro expo t-hover h-10 border border-hairline text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === request.person} onclick={() => door.decide(request, false)}>DENY</button>
          <button class="micro expo t-hover h-10 px-3 text-text-faint hover:text-white" onclick={() => door.dismiss(request)} title="Decide later in Invites">LATER</button>
        </div>
      </div>
    {/each}
    {#each door.devicePrompts as device (deviceKey(device))}
      {@const app = door.appTitle(device.app)}
      <div transition:fly={motion()} class="glass border border-chiral/50 p-4" role="alertdialog" aria-label={`New device wants to open ${app}`} style="box-shadow: 0 8px 32px rgba(0,0,0,.55)">
        <div class="flex items-start gap-3">
          <MonitorSmartphone size={18} class="mt-0.5 shrink-0 text-chiral" />
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-bold text-white">New device wants to open {app}</p>
            <p class="mt-0.5 text-[13px] text-text-dim">{[device.name || 'Someone', device.device, device.address].filter(Boolean).join(' · ')}</p>
          </div>
        </div>
        <div class="mt-3 grid grid-cols-[1fr_1fr_auto] gap-2">
          <button class="micro expo t-hover h-10 bg-chiral font-bold text-black disabled:opacity-40" disabled={door.busy === deviceKey(device)} onclick={() => door.decideDevice(device, true)}>APPROVE</button>
          <button class="micro expo t-hover h-10 border border-hairline text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === deviceKey(device)} onclick={() => door.decideDevice(device, false)}>DENY</button>
          <button class="micro expo t-hover h-10 px-3 text-text-faint hover:text-white" onclick={() => door.dismissDevice(device)} title="Decide later in Settings > People">LATER</button>
        </div>
      </div>
    {/each}
    {#each door.accessPrompts as device (accessKey(device))}
      <div transition:fly={motion()} class="glass border border-chiral/50 p-4" role="alertdialog" aria-label="New device wants in" style="box-shadow: 0 8px 32px rgba(0,0,0,.55)">
        <div class="flex items-start gap-3">
          <MonitorSmartphone size={18} class="mt-0.5 shrink-0 text-chiral" />
          <div class="min-w-0 flex-1">
            <p class="text-[14px] font-bold text-white">New device wants in</p>
            <p class="mt-0.5 text-[13px] text-text-dim">{[device.name || device.person, device.device, device.place, clock(device.at)].filter(Boolean).join(' · ')}</p>
            <p class="mt-1 text-[12px] text-text-dim">Code <span class="font-mono text-white">{device.code}</span></p>
          </div>
        </div>
        <div class="mt-3 grid grid-cols-[1fr_1fr_auto] gap-2">
          <button class="micro expo t-hover h-10 bg-chiral font-bold text-black disabled:opacity-40" disabled={door.busy === accessKey(device)} onclick={() => door.decideAccess(device, 'allow')}>ALLOW</button>
          <button class="micro expo t-hover h-10 border border-hairline text-text-dim hover:border-red-400/60 hover:text-red-400 disabled:opacity-40" disabled={door.busy === accessKey(device)} onclick={() => door.decideAccess(device, 'deny')}>DENY</button>
          <button class="micro expo t-hover h-10 px-3 text-text-faint hover:text-white" onclick={() => door.dismissAccess(device)} title="Decide later in Security">LATER</button>
        </div>
      </div>
    {/each}
  </div>
{/if}
