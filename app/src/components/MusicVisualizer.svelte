<!-- MusicVisualizer: a picture of the sound that is playing. Bars for how loud each pitch is
     (low notes on the left), rising from the bottom in Castle's orange and cyan, with the
     wave of the sound itself drawn across them.

     It reads the player's analyser and draws only while it is on screen and the song is
     playing. With motion reduced in Settings it draws one still frame. -->
<script>
  import { music } from '../lib/music.svelte.js';
  import { reducedMotion } from '../lib/motion.js';

  const BARS = 48;
  const GAP = 2;
  // Bars are spread over pitch by ear (each a fixed ratio above the last), not evenly, or
  // the left third would hold all the music.
  const LOW_HZ = 40;
  const HIGH_HZ = 15000;
  const ORANGE = '#ff6a00';
  const CYAN = '#00d7ff';
  const WAVE = 'rgba(255, 255, 255, 0.55)';
  const FALL = 0.06; // how far a bar drops each frame once the sound under it goes

  let canvas = $state(null);
  let levels = new Float32Array(BARS);

  /** The slice of the analyser's bins that makes up bar `i`. */
  function binsFor(i, binCount, sampleRate) {
    const hz = (n) => LOW_HZ * Math.pow(HIGH_HZ / LOW_HZ, n / BARS);
    const perBin = sampleRate / 2 / binCount;
    const from = Math.min(binCount - 1, Math.floor(hz(i) / perBin));
    return [from, Math.max(from + 1, Math.min(binCount, Math.ceil(hz(i + 1) / perBin)))];
  }

  function draw(analyser, bins, wave) {
    const ctx = canvas.getContext('2d');
    const ratio = Math.min(window.devicePixelRatio || 1, 2);
    const [w, h] = [canvas.clientWidth, canvas.clientHeight];
    if (canvas.width !== Math.round(w * ratio) || canvas.height !== Math.round(h * ratio)) {
      canvas.width = Math.round(w * ratio);
      canvas.height = Math.round(h * ratio);
    }
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.clearRect(0, 0, w, h);

    analyser.getByteFrequencyData(bins);
    const fill = ctx.createLinearGradient(0, h, 0, 0);
    fill.addColorStop(0, ORANGE);
    fill.addColorStop(1, CYAN);
    ctx.fillStyle = fill;
    const width = (w - GAP * (BARS - 1)) / BARS;
    for (let i = 0; i < BARS; i++) {
      const [from, to] = binsFor(i, bins.length, analyser.context.sampleRate);
      let loudest = 0;
      for (let b = from; b < to; b++) loudest = Math.max(loudest, bins[b]);
      const level = loudest / 255;
      levels[i] = Math.max(level, levels[i] - FALL);
      const tall = Math.max(2, levels[i] * h * 0.92);
      ctx.fillRect(i * (width + GAP), h - tall, width, tall);
    }

    analyser.getByteTimeDomainData(wave);
    ctx.strokeStyle = WAVE;
    ctx.lineWidth = 1.5;
    ctx.beginPath();
    for (let x = 0; x < wave.length; x++) {
      const y = h * 0.5 + ((wave[x] - 128) / 128) * h * 0.3;
      if (x === 0) ctx.moveTo(0, y);
      else ctx.lineTo((x / (wave.length - 1)) * w, y);
    }
    ctx.stroke();
  }

  $effect(() => {
    const analyser = music.analyser;
    if (!canvas || !analyser) return;
    const bins = new Uint8Array(analyser.frequencyBinCount);
    const wave = new Uint8Array(analyser.fftSize);
    if (reducedMotion() || !music.playing) {
      draw(analyser, bins, wave);
      return;
    }
    let frame = requestAnimationFrame(function tick() {
      draw(analyser, bins, wave);
      frame = requestAnimationFrame(tick);
    });
    return () => cancelAnimationFrame(frame);
  });
</script>

<canvas bind:this={canvas} class="h-full w-full" aria-hidden="true"></canvas>
