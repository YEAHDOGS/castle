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

/** @returns {string[]} the engines a box reading says it has, by name: ['Docker', 'QEMU']. */
export function enginesOf(host) {
  return host ? ENGINE_NAMES.filter(([key]) => host[key]).map(([, name]) => name) : [];
}

/**
 * Whether a box can run machines, from its reading of /clones/host.
 * @param {null | { on: boolean, loopback: boolean, folder: boolean, docker: boolean, qemu: boolean, pwsh: boolean }} host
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
  if (!host.pwsh) return { ready: false, off: false, reason: `PowerShell 7 (pwsh) is not installed on ${place}. Machines are set up with it.` };
  if (!host.docker && !host.qemu) return { ready: false, off: false, reason: `Neither Docker nor QEMU is installed on ${place}. Install Docker Desktop for containers, or QEMU for virtual machines.` };
  return { ready: true, off: !host.on, reason: '' };
}

/**
 * The ways Automation Stable can run from this device.
 * @param {object} facts
 * @param {'desktop' | 'android' | 'ios' | 'web'} facts.device
 * @param {boolean} [facts.online] what the device says of its internet
 * @param {null | { state: 'checking' } | { state: 'none', problem?: string } | { state: 'ok', url: string, host: object | null }} [facts.local]
 *   the desktop app's own box: what /clones/host said there, or why there is none
 * @param {null | { state: 'checking' | 'ok' | 'unreachable', url: string, name?: string, host?: object | null }} [facts.box]
 *   the box this device is connected to
 * @returns {{ modes: Array<{ id: 'here' | 'box', title: string, ready: boolean, off: boolean, checking: boolean, reason: string, engines: string[], note: string }>, guide: boolean, offline: boolean }}
 *   `guide`: no way is ready and none is still being checked, so the section shows how to get one
 */
export function clonesModes({ device, online = true, local = null, box = null }) {
  const modes = [];
  const same = !!(local?.url && box?.url && local.url === box.url);

  // No reading at all (the demo) means no box of this computer's to offer.
  if (device === 'desktop' && local) {
    const host = same && box.state === 'ok' ? (box.host ?? local.host) : local.host;
    const base = { id: 'here', title: 'On this computer', note: 'Machines run on this computer. What they download stays here.' };
    if (local.state === 'checking') modes.push({ ...base, ready: false, off: false, checking: true, reason: '', engines: [] });
    else if (local.state === 'none') {
      modes.push({ ...base, ready: false, off: false, checking: false, reason: local.problem || 'The Castle app runs no box on this computer.', engines: [] });
    } else modes.push({ ...base, ...readiness(host, 'here'), checking: false, engines: enginesOf(host) });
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
    } else modes.push({ ...base, ...readiness(box.host ?? null, 'box'), checking: false, engines: enginesOf(box.host) });
  }

  const guide = !modes.some((m) => m.ready || m.checking);
  return { modes, guide, offline: !online };
}

/**
 * The mode to show: the one remembered if it can be used, else the first ready one (this
 * computer before a box), else the first there is. (A mode picked on the screen just now is
 * shown even when it is not ready, to say why.)
 * @returns {'here' | 'box' | ''}
 */
export function pickMode(modes, asked) {
  if (modes.some((m) => m.id === asked && (m.ready || m.checking))) return asked;
  return (modes.find((m) => m.ready) || modes.find((m) => m.checking) || modes[0])?.id || '';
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
