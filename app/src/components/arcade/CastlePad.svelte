<!-- CastlePad: the buttons on the screen for a game the castle plays (CastlePlayer), laid out
     as that console's own pad (padOf in lib/arcade-stream.js). A finger may slide from one button
     to the next, press two that touch, and roll around the cross; each finger is its own. -->
<script>
  import { BIT, dpadBits, stickAt, fromControls } from '../../lib/arcade-stream.js';

  /** pad: from padOf; upright: the screen is taller than wide; onhold: called with each new pad state. */
  let { pad, upright = false, onhold } = $props();

  const SLACK = 10; // pixels around a button that still press it
  const ROLL = 0.3; // how near a second button (of its size) must be to be pressed as well

  let root;
  /** pointer id -> { on: 'dpad' | 'left' | 'right' | 'button', from?: element } */
  const fingers = new Map();
  let pressed = $state.raw(new Set()); // controls held, for how they look
  let dpad = $state(0);
  let sticks = $state.raw({ left: [0, 0], right: [0, 0] });

  const controls = new Map(); // element -> control
  function button(node, control) {
    controls.set(node, control);
    return { destroy: () => controls.delete(node) };
  }

  /**
   * Says at once that a touch is the pad's. Until a page does, Chrome holds back everything
   * that comes over the network for a tenth of a second, in case the finger begins to scroll:
   * the picture stood still at every press (measured: 117 ms to see a press, 28 without).
   */
  function claim(node) {
    const take = (e) => e.cancelable && e.preventDefault();
    node.addEventListener('touchstart', take, { passive: false });
    return { destroy: () => node.removeEventListener('touchstart', take) };
  }

  /** The buttons under a finger: the one it is on, and one it overlaps. */
  function under(x, y) {
    const near = [];
    for (const [node, control] of controls) {
      const box = node.getBoundingClientRect();
      const dx = Math.max(box.left - x, 0, x - box.right);
      const dy = Math.max(box.top - y, 0, y - box.bottom);
      const gap = Math.hypot(dx, dy);
      if (gap <= SLACK + box.width * ROLL) near.push({ control, gap, size: box.width });
    }
    near.sort((a, b) => a.gap - b.gap);
    if (!near.length || near[0].gap > SLACK) return [];
    // Only between two main buttons does one finger mean both.
    return near.slice(0, 2).filter((n, i) => i === 0 || (n.gap <= n.size * ROLL && n.control.at && near[0].control.at && near[0].gap > 0)).map((n) => n.control);
  }

  const places = new Map(); // what a finger holds: pointer id -> { controls, dpad, stick }
  function place(id, finger, x, y) {
    if (finger.on === 'button') return places.set(id, { controls: under(x, y) });
    const box = finger.from.getBoundingClientRect();
    const dx = (x - box.left - box.width / 2) / (box.width / 2);
    const dy = (y - box.top - box.height / 2) / (box.height / 2);
    places.set(id, finger.on === 'dpad' ? { dpad: dpadBits(dx, dy) } : { stick: finger.on, at: stickAt(dx, dy) });
  }

  function say() {
    const held = new Set();
    const now = { left: [0, 0], right: [0, 0] };
    let cross = 0;
    for (const p of places.values()) {
      p.controls?.forEach((c) => held.add(c));
      cross |= p.dpad || 0;
      if (p.stick) now[p.stick] = p.at;
    }
    const more = [...held].some((c) => !pressed.has(c)) || (cross & ~dpad) !== 0;
    if (more) navigator.vibrate?.(8);
    pressed = held;
    dpad = cross;
    sticks = now;
    onhold(fromControls(held, cross, now.left, now.right));
  }

  function down(e) {
    const from = e.target.closest?.('[data-on]');
    const on = from?.dataset.on || (under(e.clientX, e.clientY).length ? 'button' : '');
    if (!on) return;
    e.preventDefault();
    // So the finger is followed wherever it goes, and its end is heard.
    root.setPointerCapture?.(e.pointerId);
    const finger = { on, from };
    fingers.set(e.pointerId, finger);
    place(e.pointerId, finger, e.clientX, e.clientY);
    say();
  }
  function moved(e) {
    const finger = fingers.get(e.pointerId);
    if (!finger) return;
    place(e.pointerId, finger, e.clientX, e.clientY);
    say();
  }
  function up(e) {
    if (!fingers.delete(e.pointerId)) return;
    places.delete(e.pointerId);
    say();
  }

  const lit = (bit) => (dpad >> bit) & 1;
</script>

{#snippet stick(side)}
  <div class="stick" data-on={side} aria-label={side === 'left' ? 'Left stick' : 'Right stick'} role="img">
    <div class="cap" style:transform={`translate(${sticks[side][0] * 45}%, ${sticks[side][1] * 45}%)`}></div>
  </div>
{/snippet}

{#snippet cross()}
  <div class="cross" data-on="dpad" aria-label="Direction pad" role="img">
    <svg viewBox="0 0 90 90" aria-hidden="true">
      <path d="M31 4h28v27h27v28H59v27H31V59H4V31h27z" class="shape" />
      <path d="M45 11l8 11H37z" class="way" class:lit={lit(BIT.up)} />
      <path d="M45 79l8-11H37z" class="way" class:lit={lit(BIT.down)} />
      <path d="M11 45l11 8V37z" class="way" class:lit={lit(BIT.left)} />
      <path d="M79 45l-11 8V37z" class="way" class:lit={lit(BIT.right)} />
    </svg>
  </div>
{/snippet}

{#snippet shoulders(list)}
  <div class="shoulders">
    {#each list as control (control.label)}
      <div class="shoulder" class:lit={pressed.has(control)} use:button={control} role="button" tabindex="-1" aria-label={control.label}>{control.label}</div>
    {/each}
  </div>
{/snippet}

<!-- svelte-ignore a11y_no_static_element_interactions -->
<div
  bind:this={root}
  use:claim
  class="pad"
  class:upright
  onpointerdown={down}
  onpointermove={moved}
  onpointerup={up}
  onpointercancel={up}
  onlostpointercapture={up}
  oncontextmenu={(e) => e.preventDefault()}
>
  <div class="side">
    {@render shoulders(pad.left)}
    {#if pad.stick}{@render stick('left')}{/if}
    {@render cross()}
  </div>
  <div class="middle">
    {#each pad.middle as control (control.label)}
      <div class="small" class:lit={pressed.has(control)} use:button={control} role="button" tabindex="-1" aria-label={control.label}>{control.label}</div>
    {/each}
  </div>
  <div class="side right">
    {@render shoulders(pad.right)}
    <div class="face">
      {#each pad.face as control (control.label)}
        <div
          class="key"
          class:lit={pressed.has(control)}
          class:little={control.small}
          style:left={`${control.at[0] * 33.4}%`}
          style:top={`${control.at[1] * 33.4}%`}
          style:--key={control.colour || '#ffffff'}
          use:button={control}
          role="button"
          tabindex="-1"
          aria-label={control.label}
        >
          {control.label}
        </div>
      {/each}
    </div>
    {#if pad.stick2}{@render stick('right')}{/if}
  </div>
</div>

<style>
  /* One measure for the whole pad: as large as a thumb likes, never so large that the two
     sides meet. Held sideways it lies over the picture's edges; upright it is under it. */
  .pad {
    --u: min(34vh, 21vw, 170px);
    position: absolute;
    inset: 0;
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    padding: 0 max(14px, env(safe-area-inset-right)) max(12px, env(safe-area-inset-bottom)) max(14px, env(safe-area-inset-left));
    touch-action: none;
    user-select: none;
    -webkit-user-select: none;
    -webkit-touch-callout: none;
  }
  .pad.upright {
    --u: min(19vh, 38vw, 190px);
    position: relative;
    inset: auto;
    flex: 1;
    min-height: 0;
  }
  .side {
    display: flex;
    flex-direction: column;
    align-items: flex-start;
    gap: calc(var(--u) * 0.1);
  }
  .side.right {
    align-items: flex-end;
  }
  .middle {
    display: flex;
    flex-wrap: wrap;
    justify-content: center;
    gap: 8px;
    align-self: flex-end;
    max-width: 34vw;
  }
  .upright .middle {
    position: absolute;
    left: 50%;
    bottom: max(8px, env(safe-area-inset-bottom));
    transform: translateX(-50%);
    max-width: none;
    flex-wrap: nowrap;
  }
  .upright .side {
    padding-bottom: 46px;
  }
  .shoulders {
    display: flex;
    gap: 8px;
  }
  .right .shoulders {
    flex-direction: row-reverse;
  }
  .shoulder,
  .small,
  .key {
    display: grid;
    place-items: center;
    color: rgba(255, 255, 255, 0.82);
    background: rgba(20, 22, 26, 0.42);
    border: 1.5px solid rgba(255, 255, 255, 0.3);
    font-weight: 700;
    line-height: 1;
  }
  .shoulder {
    min-width: calc(var(--u) * 0.44);
    height: calc(var(--u) * 0.28);
    padding: 0 8px;
    border-radius: 8px;
    font-size: 12px;
  }
  .small {
    height: 30px;
    padding: 0 10px;
    border-radius: 15px;
    font-size: 10px;
    letter-spacing: 0.04em;
  }
  .face {
    position: relative;
    width: var(--u);
    height: var(--u);
  }
  .key {
    position: absolute;
    width: 33%;
    height: 33%;
    border-radius: 50%;
    color: var(--key);
    border-color: color-mix(in srgb, var(--key) 55%, transparent);
    font-size: calc(var(--u) * 0.15);
  }
  .key.little {
    font-size: calc(var(--u) * 0.095);
  }
  .shoulder.lit,
  .small.lit,
  .key.lit {
    background: color-mix(in srgb, var(--key, #fff) 45%, transparent);
    color: #fff;
    border-color: #fff;
  }
  .cross,
  .stick {
    width: var(--u);
    height: var(--u);
  }
  .shape {
    fill: rgba(20, 22, 26, 0.42);
    stroke: rgba(255, 255, 255, 0.3);
    stroke-width: 1.4;
  }
  .way {
    fill: rgba(255, 255, 255, 0.45);
  }
  .way.lit {
    fill: var(--color-chiral);
  }
  .stick {
    display: grid;
    place-items: center;
    border-radius: 50%;
    background: rgba(20, 22, 26, 0.36);
    border: 1.5px solid rgba(255, 255, 255, 0.24);
  }
  .cap {
    width: 46%;
    height: 46%;
    border-radius: 50%;
    background: rgba(255, 255, 255, 0.22);
    border: 1.5px solid rgba(255, 255, 255, 0.5);
    pointer-events: none;
  }
  .cross svg {
    width: 100%;
    height: 100%;
    pointer-events: none;
  }
  /* A pad with a stick and a cross on one side: both smaller, so both fit. */
  .side:has(.stick) .stick,
  .side:has(.stick) .cross,
  .side:has(.stick) .face {
    --u: min(27vh, 17vw, 140px);
    width: var(--u);
    height: var(--u);
  }
  .upright .side:has(.stick) .stick,
  .upright .side:has(.stick) .cross,
  .upright .side:has(.stick) .face {
    --u: min(16vh, 34vw, 160px);
  }
</style>
