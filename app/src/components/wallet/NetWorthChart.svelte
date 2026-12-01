<!-- NetWorthChart: net worth over time as a line, drawn in SVG from the balance entries. The
     drawing stretches to any width; the words around it are ordinary text, so they never do. -->
<script>
  import { money, showDate } from '../../lib/wallet.js';

  let { series = [] } = $props();

  const W = 600;
  const H = 180;
  const PAD = 6;
  let hover = $state(null);

  const points = $derived.by(() => {
    if (series.length < 2) return [];
    const times = series.map((p) => new Date(p.date).getTime());
    const values = series.map((p) => p.net);
    const [t0, t1] = [Math.min(...times), Math.max(...times)];
    let [v0, v1] = [Math.min(...values), Math.max(...values)];
    if (v0 === v1) [v0, v1] = [v0 - 1, v1 + 1];
    return series.map((p, i) => ({ ...p, x: PAD + ((times[i] - t0) / (t1 - t0 || 1)) * (W - 2 * PAD), y: PAD + (1 - (p.net - v0) / (v1 - v0)) * (H - 2 * PAD) }));
  });
  const line = $derived(points.map((p, i) => `${i ? 'L' : 'M'}${p.x.toFixed(1)},${p.y.toFixed(1)}`).join(' '));
  const area = $derived(points.length ? `${line} L${points.at(-1).x.toFixed(1)},${H} L${points[0].x.toFixed(1)},${H} Z` : '');
  const high = $derived(series.length ? Math.max(...series.map((p) => p.net)) : 0);
  const low = $derived(series.length ? Math.min(...series.map((p) => p.net)) : 0);
  const change = $derived(series.length >= 2 ? series.at(-1).net - series[0].net : 0);

  function move(e) {
    if (!points.length) return;
    const box = e.currentTarget.getBoundingClientRect();
    const x = ((e.clientX - box.left) / box.width) * W;
    hover = points.reduce((best, p) => (Math.abs(p.x - x) < Math.abs(best.x - x) ? p : best), points[0]);
  }
</script>

{#if points.length}
  <div>
    <div class="flex flex-wrap items-baseline justify-between gap-x-4 gap-y-1 text-[12px]">
      <span class="text-text-dim">{hover ? `${showDate(hover.date)} · ${money(hover.net, { whole: true })}` : `${showDate(series[0].date)} to ${showDate(series.at(-1).date)}`}</span>
      <span class={change >= 0 ? 'text-live' : 'text-chiral'}>{money(change, { whole: true, sign: true })} over this time</span>
    </div>
    <svg
      viewBox="0 0 {W} {H}"
      preserveAspectRatio="none"
      class="mt-2 block h-44 w-full touch-none"
      role="img"
      aria-label={`Net worth from ${money(series[0].net, { whole: true })} to ${money(series.at(-1).net, { whole: true })}`}
      onpointermove={move}
      onpointerleave={() => (hover = null)}
    >
      <defs>
        <linearGradient id="nw-fill" x1="0" y1="0" x2="0" y2="1">
          <stop offset="0" stop-color="var(--color-bridge)" stop-opacity="0.28" />
          <stop offset="1" stop-color="var(--color-bridge)" stop-opacity="0" />
        </linearGradient>
      </defs>
      {#each [0.25, 0.5, 0.75] as f (f)}
        <line x1="0" x2={W} y1={H * f} y2={H * f} stroke="rgba(255,255,255,0.06)" vector-effect="non-scaling-stroke" />
      {/each}
      <path d={area} fill="url(#nw-fill)" />
      <path d={line} fill="none" stroke="var(--color-bridge)" stroke-width="2" vector-effect="non-scaling-stroke" stroke-linejoin="round" />
      {#if hover}
        <line x1={hover.x} x2={hover.x} y1="0" y2={H} stroke="rgba(255,255,255,0.25)" vector-effect="non-scaling-stroke" />
      {/if}
    </svg>
    <div class="mt-1 flex justify-between text-[11px] text-text-faint">
      <span>Low {money(low, { whole: true })}</span>
      <span>High {money(high, { whole: true })}</span>
    </div>
  </div>
{:else}
  <p class="text-[13px] text-text-dim">Add balances on two or more dates to see how your net worth changes.</p>
{/if}
