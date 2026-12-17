<script>
  import { Activity, ChevronLeft, ChevronRight, RotateCcw, Images } from '@lucide/svelte';

  import { approvedPictures, photoType } from '../../lib/home-prefs-media.js';

  let { admin, handle, box, root, accountKey, approvals, checkedAt, choose, invalidate, showStats = $bindable(false), children } = $props();
  const scenes = [
    ['Sunset', '#262543', '#dc7859', '#ffcf89', '#58394c'],
    ['Moonrise', '#101733', '#455696', '#d7ecff', '#262b59'],
    ['Morning mist', '#154453', '#72b8b4', '#fff5c6', '#285461'],
  ];
  let index = $state(0);
  let photos = $state.raw([]);
  let image = $state('');
  let ready = $state(false);
  const memoryCount = $derived(root ? Math.max(1, photos.length) : 0);
  const count = $derived(memoryCount + scenes.length);
  const current = $derived(index < count ? index : 0);
  const photo = $derived(photos[current]);
  const memory = $derived(current < memoryCount);
  const cover = ['Memories', '#181936', '#b27488', '#ffe6bb', '#463352'];
  const scene = $derived(memory ? cover : scenes[current - memoryCount]);
  const label = $derived(photo ? 'Memory ' + (current + 1) + ' / ' + photos.length : scene[0]);

  $effect(() => {
    // Only keep a photo while this exact account and approval list are current.
    accountKey;
    approvals;
    photos = [];
    index = 0;
  });

  $effect(() => {
    if (!root || !approvals?.length || !checkedAt) return;
    const controller = new AbortController();
    const { signal } = controller;
    approvedPictures(box, root, accountKey, approvals, signal).then((next) => {
      if (signal.aborted) return;
      if (photos.map((p) => p.token).join() !== next.map((p) => p.token).join()) {
        photos = next;
        index = 0;
      }
    }).catch((error) => {
      if (signal.aborted) return;
      photos = [];
      invalidate(error);
    });
    return () => controller.abort();
  });

  $effect(() => {
    image = '';
    ready = false;
    if (!photo || !root || !approvals?.includes(photo.token)) return;
    const controller = new AbortController();
    const { signal } = controller;
    let url;
    const path = photo.size <= 8 * 1024 * 1024 ? box.fileUrl(photo.id) : box.thumbUrl(photo.id);
    box.call(path, { signal, within: 20_000 }).then((response) => response.blob()).then((blob) => {
      if (!signal.aborted && blob.size && photoType(blob.type)) {
        url = URL.createObjectURL(blob);
        image = url;
      }
    }).catch((error) => { if (!signal.aborted) invalidate(error); });
    return () => {
      controller.abort();
      if (url) URL.revokeObjectURL(url);
    };
  });

  const flipped = $derived(admin && showStats);
</script>

<section class="panorama" aria-label="Castle overview">
  <div class="faces" class:flipped>
    <div class="landscape" inert={flipped} style:--sky={scene[1]} style:--horizon={scene[2]} style:--sun={scene[3]} style:--ridge={scene[4]}>
      <svg viewBox="0 0 960 300" preserveAspectRatio="xMaxYMid meet" aria-hidden="true">
        <circle cx="742" cy="135" r="106" fill="var(--sun)" opacity=".08"/>
        <circle cx="742" cy="135" r="82" fill="var(--sun)" opacity=".13"/>
        <circle cx="742" cy="135" r="61" fill="var(--sun)"/>
        <path fill="var(--ridge)" opacity=".52" d="M0 170L310 102 424 171 513 126 549 139 591 102 700 185 825 143 862 155 960 85V300H0Z"/>
        <path fill="var(--ridge)" d="M0 120L330 145 446 202 540 165 670 219 752 187 788 201 960 127V300H0Z"/>
        <g fill="#121928">
          <path d="M540 300L583 255 638 236 663 198 698 183 753 190 783 224 854 247 960 194V300Z"/>
          <path d="M664 206V142H660L676 110 692 142H687V156H694V112H688L707 68 726 112H720V134H732V121H728L743 91 758 121H754V160H760V153H767V160H773V208Z"/>
          <path d="M707 74V48L736 55 707 62" stroke="#121928" stroke-width="2"/>
          {#each [2,18,39,61,79,111,140,166,202,236,275,315,359,389,415,449,474,512,552,585,817,847,868,899,932,953] as x}
            <path transform={`translate(${x} ${x > 800 ? 252-(x-800)*.45 : 160+x*.18}) scale(${0.6+(x%11)/10})`} d="M0 -42L-10 -17H-6L-15 0H-10L-21 22H21L10 0H15L6 -17H10Z"/>
          {/each}
          <path d="M0 145L592 251 810 250 960 174V300H0Z"/>
        </g>
        <path stroke="var(--sun)" stroke-width="4" d="M676 150v8m31-38v9m36 2v8m-36 21v11"/>
        <path fill="none" stroke="#222234" stroke-width="2" d="M557 84q7-2 12 4 3-7 10-8m-53 22q6-2 10 3 3-6 9-7m35-32q5-1 8 3 3-5 8-6"/>
      </svg>
      {#if image && root && photo}
        {#key image}
          <img class:ready src={image} alt="" onload={() => ready = true} onerror={() => ready = false}/>
        {/key}
      {/if}
      <div class="copy">
        <p class="micro">{memory ? 'MEMORIES' : 'CASTLE / HOME'}</p>
        <h2>Welcome home{handle ? ', ' + handle : ''}</h2>
        {#if memory}
          <button class="choose" onclick={choose}><Images size={15}/>Choose photos or an album</button>
        {/if}
      </div>
      <div class="scenes">
        <button aria-label="Previous scene" onclick={() => index = (current + count - 1) % count}><ChevronLeft size={17}/></button>
        <span aria-live="polite">{label}</span>
        <button aria-label="Next scene" onclick={() => index = (current + 1) % count}><ChevronRight size={17}/></button>
      </div>
    </div>
    {#if admin}
      <div class="reverse" inert={!flipped}>{@render children()}</div>
    {/if}
  </div>
  {#if admin}
    <button class="flip" aria-expanded={flipped} onclick={() => showStats = !showStats}>
      {#if flipped}<RotateCcw size={15}/> Back to Home{:else}<Activity size={15}/> System stats{/if}
    </button>
  {/if}
</section>

<style>
  .panorama { position:relative; perspective:1400px; margin-bottom: .875rem; color:white; container-type:inline-size }
  .faces { display:grid; transform-style:preserve-3d; transition:transform .55s cubic-bezier(.2,.7,.2,1) }
  .flipped { transform:rotateX(180deg) }
  .landscape,.reverse { grid-area:1/1; min-width:0; backface-visibility:hidden; border:1px solid #ffffff18; overflow:hidden }
  .landscape { position:relative; display:flex; align-items:center; min-height:clamp(240px,23cqw,350px); background:linear-gradient(var(--sky),var(--horizon) 70%); }
  img { position:absolute; inset:0; width:100%; height:100%; object-fit:cover; opacity:0 }
  img.ready { opacity:1 }
  .choose { display:flex; align-items:center; gap:8px; margin-top:18px; padding:0 14px; font-size:13px; font-weight:600; border:1px solid #ffffff45; background:#080c17aa }
  .choose:hover { background:#182132; border-color:#ffffffa0 }
  svg { position:absolute; right:0; height:100%; width:auto; max-width:none }
  .landscape::after { content:''; position:absolute; inset:0; background:linear-gradient(90deg,#090d1af5, #0b1020ad 32%,transparent 70%),linear-gradient(transparent 65%,#070b16aa) }
  .copy { position:relative; z-index:1; width:60%; padding:32px 0 68px 4cqw }
  h2 { font-size:clamp(1.7rem,4cqw,4rem); font-weight:650; letter-spacing:-.045em; line-height:1.08; margin-top:12px; overflow-wrap:anywhere; text-wrap:balance }
  .reverse { transform:rotateX(180deg); background:#0b0e14; padding:18px 18px 66px; display:grid; align-content:center }
  .scenes,.flip { position:absolute; bottom:16px; display:flex; align-items:center; gap:8px; border-radius:99px; background:#080c17aa; border:1px solid #ffffff38; font-size:12px; font-weight:600 }
  .scenes { right:16px; z-index:1 }
  .scenes span { min-width:76px; text-align:center }
  button { display:grid; place-items:center; min-width:38px; height:38px; border-radius:99px; cursor:pointer }
  button:hover { background:#333c50 }
  .flip { left:4cqw; padding:0 14px }
  @container (max-width:550px) {
    .copy { width:94%; padding-left:16px; text-shadow:0 2px 8px #060914 }
    .choose { font-size:12px; padding:0 10px }
    svg { right:-75px; width:auto }
    .scenes span { position:absolute; clip-path:inset(50%); width:1px; height:1px; overflow:hidden }
    .reverse { padding:8px 8px 66px }
  }
  @media (prefers-reduced-motion:reduce) { .faces { transition:none } }
  :global([data-motion='reduced']) .faces { transition:none }
</style>
