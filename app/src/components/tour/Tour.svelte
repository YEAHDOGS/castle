<!-- Tour: the tutorial of the section showing, as a stepper (Steps.svelte), plus the full
     Tour started from the person menu. This follows the section, so a first visit to one
     starts its tutorial; only sections this person may open (shell.sections) ever start
     one, and the full Tour is built from that same list. During the full Tour, each step
     opens its section. The state is tour.svelte.js, the words are steps.js. Renders
     nothing while the tour is off, so the everyday app never pays for it. -->
<script>
  import { untrack } from 'svelte';
  import { shell } from '../../lib/shell.svelte.js';
  import { store } from '../../lib/store.svelte.js';
  import { tour } from './tour.svelte.js';
  import Steps from './Steps.svelte';

  // Only the section is watched: what arrive() reads of the tour must not run this again.
  $effect(() => {
    const section = shell.section;
    const allowed = shell.sections.filter((s) => !s.app).map((s) => s.id);
    const adapter = store.adapter;
    untrack(() => tour.arrive(section, allowed, adapter));
  });

  // The full Tour walks the castle: open the section the current step is about.
  $effect(() => {
    if (tour.mode !== 'overview' || !tour.on) return;
    const go = tour.steps()[tour.at]?.go;
    if (go && go !== shell.section) untrack(() => shell.setSection(go));
  });
</script>

{#if tour.on}
  <Steps />
{/if}
