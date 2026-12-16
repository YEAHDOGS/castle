// Where Automation Stable can run machines from this device, worked out from plain facts so
// it can be tested on its own (clones-modes.test.js).
//
// Three ways it works:
//   1. On this computer: the Castle desktop app (Windows, macOS, Linux) runs a box of its own
//      here. Machines run on this computer with its Docker or QEMU, and what they download
//      stays here.
//   2. On the box: any Castle app or browser connected to a box that can run machines. They
//      run on the box, what they download stays there, and their screens come to this device,
//      with controls (on-screen buttons on a phone).
//   3. Neither: a phone or a browser with no such box. Nothing to run; the section says how to
//      get there.
// A desktop app connected to another box offers 1 and 2 side by side. It works offline too:
// the box on this computer needs no internet, only a new system's first download does.
//
// Where machines run is the person's choice and stays it: a place that cannot run machines
// right now says why and offers the other one, and only a press moves to it.

/** The engines a box reading names, as words for the screen. */
const ENGINE_NAMES = [
  ['docker', 'Docker'],
  ['qemu', 'QEMU'],
];

/**
 * What this device is.
 * @param {{ app: boolean, ua: string }} facts `app`: inside the Castle app (Tauri); `ua`: the user agent
 * @returns {'desktop' | 'android' | 'ios' | 'web'}
 */
export function deviceKind({ app, ua = '' }) {
  if (!app) return 'web';
  if (/Android/i.test(ua)) return 'android';
  if (/iPhone|iPad|iPod/i.test(ua)) return 'ios';
  return 'desktop';
}

/** Whether a box can use a tool now. A box that says how each one is (`tools`) is taken at that. */
const usable = (host, key) => (host.tools?.[key] ? host.tools[key].state === 'ready' : !!host[key]);

/** @returns {string[]} the engines a box reading says it can use, by name: ['Docker', 'QEMU']. */
export function enginesOf(host) {
  return host ? ENGINE_NAMES.filter(([key]) => usable(host, key)).map(([, name]) => name) : [];
}

/**
 * What to know about a box that can run machines: one engine is there but off, or slow.
 * @returns {string[]} sentences, in the box's own words
 */
export function cautions(host) {
  if (!host?.tools) return [];
  return ENGINE_NAMES.map(([key]) => host.tools[key]).filter((t) => t?.detail && t.state !== 'missing').map((t) => t.detail);
}

const cap = (text) => text[0].toUpperCase() + text.slice(1);

/**
 * Whether a box can run machines, from its reading of /clones/host.
 * @param {null | { on: boolean, loopback: boolean, folder: boolean, docker: boolean, qemu: boolean, pwsh: boolean, tools?: object }} host
 *   null for a box too old to say: it is tried as it always was
 * @param {'here' | 'box'} where this computer, or a box elsewhere
 * @returns {{ ready: boolean, off: boolean, reason: string }} `off`: ready, but Automation Stable has
 *   to be turned on first (the box finds its clonewars folder)
 */
export function readiness(host, where) {
  if (!host) return { ready: true, off: false, reason: '' };
  const place = where === 'here' ? 'this computer' : 'the box';
  if (!host.on && !host.folder) {
    return {
      ready: false,
      off: false,
      reason:
        where === 'here'
          ? 'The Castle app on this computer has no clonewars folder. Update the app, or name the folder as "clonewars" in its box.json.'
          : 'The box has no clonewars folder. Start it with --clonewars and the folder, or from a Castle checkout.',
    };
  }
  if (!host.loopback) {
    return { ready: false, off: false, reason: 'The box listens on the network, so it does not start machines. Run it on 127.0.0.1 and reach it through the tunnel.' };
  }
  const tools = host.tools || {};
  if (!usable(host, 'pwsh')) {
    const old = tools.pwsh?.state === 'too_old' ? tools.pwsh.detail : '';
    return { ready: false, off: false, reason: old ? `${cap(place)}: ${old}` : `PowerShell 7 (pwsh) is not installed on ${place}. Machines are set up with it.` };
  }
  if (!usable(host, 'docker') && !usable(host, 'qemu')) {
    // There but off, or not for this account: that is what to mend, not another install.
    const docker = tools.docker?.state !== 'missing' && tools.docker?.detail;
    if (docker) return { ready: false, off: false, reason: `${cap(place)}: ${docker}` };
    return { ready: false, off: false, reason: `Neither Docker nor QEMU is installed on ${place}. Install Docker Desktop for containers, or QEMU for virtual machines.` };
  }
  return { ready: true, off: !host.on, reason: '' };
}

/**
 * The ways Automation Stable can run from this device.
 * @param {object} facts
 * @param {'desktop' | 'android' | 'ios' | 'web'} facts.device
 * @param {boolean} [facts.online] what the device says of its internet
 * @param {null | { state: 'checking' } | { state: 'none', problem?: string } | { state: 'ok' | 'paused', url: string, host: object | null, problem?: string }} [facts.local]
 *   the desktop app's own box: what /clones/host said there, or why there is none
 * @param {null | { state: 'checking' | 'ok' | 'unreachable' | 'paused', url: string, name?: string, host?: object | null, problem?: string }} [facts.box]
 *   the box this device is connected to. `paused`: it answers, and says in `problem` why it runs
 *   no machines now (a hosted Windows castle with nobody signed in)
 * @param {string} [facts.asked] the place the person picked. A box that was picked and is not
 *   connected is still listed, as `gone`, so nothing starts anywhere else in its place
 * @returns {{ modes: Array<{ id: 'here' | 'box', title: string, ready: boolean, off: boolean, checking: boolean, reason: string, engines: string[], note: string, cautions?: string[], paused?: boolean, gone?: boolean }>, guide: boolean, offline: boolean }}
 *   `guide`: no way is ready, none is paused and none is still being checked, so the section
 *   shows how to get one
 */
export function clonesModes({ device, online = true, local = null, box = null, asked = '' }) {
  const modes = [];
  const same = !!(local?.url && box?.url && local.url === box.url);

  // No reading at all (the demo) means no box of this computer's to offer.
  if (device === 'desktop' && local) {
    // The connected box is this one: what it said last counts.
    const facts = same && (box.state === 'ok' || box.state === 'paused') ? { ...box, host: box.host ?? local.host } : local;
    const base = { id: 'here', title: 'On this computer', note: 'Machines run on this computer. What they download stays here.' };
    if (local.state === 'checking') modes.push({ ...base, ready: false, off: false, checking: true, reason: '', engines: [] });
    else if (local.state === 'none') {
      modes.push({ ...base, ready: false, off: false, checking: false, reason: local.problem || 'The Castle app runs no box on this computer.', engines: [] });
    } else if (facts.state === 'paused') {
      modes.push({ ...base, ready: false, off: false, checking: false, paused: true, engines: [], reason: facts.problem || 'Automation Stable is paused on this computer.' });
    } else modes.push({ ...base, ...readiness(facts.host, 'here'), checking: false, engines: enginesOf(facts.host), cautions: cautions(facts.host) });
  }

  if (box && !same) {
    const base = {
      id: 'box',
      title: `On ${box.name || 'the box'}`,
      note: 'Machines run on the box. What they download stays there; their screens come here, with controls.',
    };
    if (box.state === 'checking') modes.push({ ...base, ready: false, off: false, checking: true, reason: '', engines: [] });
    else if (box.state === 'unreachable') {
      modes.push({ ...base, ready: false, off: false, checking: false, engines: [], reason: online ? 'The box does not answer.' : 'This device is offline and the box does not answer.' });
    } else if (box.state === 'paused') {
      modes.push({ ...base, ready: false, off: false, checking: false, paused: true, engines: [], reason: box.problem || 'Automation Stable is paused on the box.' });
    } else modes.push({ ...base, ...readiness(box.host ?? null, 'box'), checking: false, engines: enginesOf(box.host), cautions: cautions(box.host) });
  } else if (asked === 'box' && modes.length) {
    modes.push({
      id: 'box',
      title: 'On the box',
      note: '',
      ready: false,
      off: false,
      checking: false,
      gone: true,
      engines: [],
      reason: same ? 'You picked a box elsewhere, and this app is connected to the one on this computer.' : 'You picked the box, and this app is not connected to one.',
    });
  }

  const guide = !modes.some((m) => m.ready || m.checking || m.paused);
  return { modes, guide, offline: !online };
}

/**
 * The mode to show: the one the person picked, whether or not it can run machines now (it
 * says why when it cannot: machines never start somewhere that was not picked). With nothing
 * picked yet, the first ready one (this computer before a box), else the first there is.
 * @returns {'here' | 'box' | ''}
 */
export function pickMode(modes, asked) {
  if (modes.some((m) => m.id === asked)) return asked;
  return (modes.find((m) => m.ready) || modes.find((m) => m.checking) || modes[0])?.id || '';
}

/** The places to offer by name when the one picked cannot run machines: those that can. */
export function otherWays(modes, mode) {
  return modes.filter((m) => m.id !== mode && m.ready).map((m) => ({ id: m.id, label: `Switch to ${m.title.replace(/^On /, '')}` }));
}

/** How long a start whose answer was lost keeps its key: pressed again by then, it is the same start. */
const SAME_START_MS = 2 * 60 * 1000;

/**
 * Keys for starts, so one that is sent twice starts once. The box gives a start it knows by
 * its key the run it already has. A key lasts until the box has answered; when the answer was
 * lost (no reply, or a 5xx from something in between), pressing the same start again soon
 * sends the same key.
 * @param {() => string} make a new key
 * @param {() => number} [now]
 * @returns {<T>(what: string, start: (key: string) => Promise<T>) => Promise<T>}
 */
export function startKeys(make, now = Date.now) {
  const lost = new Map();
  return async (what, start) => {
    const before = lost.get(what);
    const key = before && now() - before.at < SAME_START_MS ? before.key : make();
    lost.delete(what);
    try {
      return await start(key);
    } catch (err) {
      if (!err?.status || err.status >= 500) lost.set(what, { key, at: now() });
      throw err;
    }
  };
}

/**
 * How to get Automation Stable running, for a device that has no way to now.
 * @returns {string[]} steps, one sentence or two each
 */
export function guideSteps(device) {
  const box = 'Connect to a Castle box that can run machines: one with Docker or QEMU, and PowerShell 7. Machines run on the box, what they download stays there, and their screens come here with controls.';
  if (device === 'desktop') {
    return [
      'Install Docker Desktop (for containers) or QEMU (for virtual machines), and PowerShell 7, on this computer. Then open this section again.',
      box,
    ];
  }
  return [
    'Install the Castle app on a Windows or Linux computer that has Docker or QEMU. Machines then run on that computer.',
    box,
    ...(device === 'android' || device === 'ios' ? ['A phone cannot run machines itself. It shows their screens and drives them, with on-screen buttons.'] : []),
  ];
}
