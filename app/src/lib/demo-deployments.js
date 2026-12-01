// Deployments in the demo: the box's real built-in deployments (read from castled/deployments/,
// so the demo never drifts from them), a pretend docked phone, and pretend runs whose machine
// steps "work" for a second or two each and answer the way a carrier Motorola would. Nothing
// leaves the page. The rules are the box's (deployments.rs): steps in order, careful steps
// never chained, a failed step retried or skipped with a reason.
//
// These methods are added to the Automation Stable's demo source (DemoClones) in demo-shell.js.

import androidClean from '../../../castled/deployments/android-clean.json';
import androidUnlockCheck from '../../../castled/deployments/android-unlock-check.json';
import androidNewSystem from '../../../castled/deployments/android-new-system.json';
import windowsPhoenix from '../../../castled/deployments/windows-phoenix.json';
import windowsEmergency from '../../../castled/deployments/windows-emergency.json';
import androidBringBack from '../../../castled/deployments/android-bring-back.json';
import { carefulByCatalog } from './deploy-ui.js';

const STEP_MS = 1400;
const LINE_MS = 350;
const DEMO_PHONE = 'DEMO-PHONE';

const WHICH = [['third-party', 'Apps a person installed'], ['all', 'Every package'], ['disabled', 'Turned off packages']];
const NEED = [['any', 'At least one is installed'], ['all', 'Every one is installed']];
const LOCK = [['unlocked', 'Unlocked'], ['locked', 'Locked']];
const REBOOT = [['system', 'Android'], ['bootloader', 'The bootloader'], ['recovery', 'Recovery']];
const ON_OFF = [['on', 'On'], ['off', 'Off']];
const SETTINGS = [['debugging', 'USB debugging'], ['developer-options', 'Developer options'], ['stay-awake', 'Stay awake while charging'], ['wifi', 'Wi-Fi'], ['bluetooth', 'Bluetooth'], ['mobile-data', 'Mobile data']];
const p = (name, label, kind, extra = {}) => ({ name, label, kind, choices: [], min: 0, max: 0, on: false, ...extra });
const choice = (name, label, choices) => p(name, label, 'choice', { choices });
const PACKAGES = p('packages', 'Package names', 'packages');

/** The box's catalog, as GET /deployments/catalog gives it. */
const CATALOG = {
  actions: [
    { id: 'android.seen', label: 'The phone is seen', about: 'The chosen phone is plugged in and has allowed this box.', target: 'android', check: true, careful: 'never', params: [] },
    { id: 'android.info', label: 'Read about the phone', about: 'Model, Android version, carrier, chip, and whether its bootloader is locked and may be unlocked.', target: 'android', check: false, careful: 'never', params: [] },
    { id: 'android.bootloader', label: 'Bootloader state', about: "Passes when the phone's bootloader is locked or unlocked, as chosen.", target: 'android', check: true, careful: 'never', params: [choice('expect', 'It should be', LOCK)] },
    { id: 'android.packages', label: 'List the apps', about: 'Lists the packages on the phone. The list is kept in the run.', target: 'android', check: false, careful: 'never', params: [choice('which', 'Which', WHICH)] },
    { id: 'android.installed', label: 'Apps are installed', about: 'Passes when any one, or every one, of these packages is on the phone.', target: 'android', check: true, careful: 'never', params: [PACKAGES, choice('need', 'Passes when', NEED)] },
    { id: 'android.uninstall', label: 'Remove apps', about: 'Removes these packages, skipping any that are not there, and reports each. For this user only, it can be undone with Bring apps back.', target: 'android', check: false, careful: 'always', params: [PACKAGES, p('forUserOnly', 'For this user only (can be undone)', 'bool', { on: true })] },
    { id: 'android.restore', label: 'Bring apps back', about: 'Puts back packages that were removed for this user, from the copy the phone keeps.', target: 'android', check: false, careful: 'never', params: [PACKAGES] },
    { id: 'android.disable', label: 'Turn apps off', about: 'Turns these packages off for this user, skipping any that are not there.', target: 'android', check: false, careful: 'always', params: [PACKAGES] },
    { id: 'android.install', label: 'Install an app', about: 'The box downloads it over HTTPS from its fixed address, records its size and SHA-256, and installs it only when the certificate it is signed with is its maker\'s.', target: 'android', check: false, careful: 'never', params: [choice('what', 'App', [['fdroid', 'F-Droid']])] },
    { id: 'android.reboot', label: 'Restart the phone', about: 'Restarts it into Android, its bootloader or recovery.', target: 'android', check: false, careful: 'sometimes', params: [choice('to', 'Into', REBOOT)] },
    { id: 'android.setting', label: 'A setting is on or off', about: 'Reads one setting and passes when it is as expected. Changes nothing.', target: 'android', check: true, careful: 'never', params: [choice('name', 'Setting', SETTINGS), choice('expect', 'It should be', ON_OFF)] },
    { id: 'android.unlock-data', label: 'Read the unlock data', about: "With the phone in its bootloader, reads Motorola's unlock data for their unlock page. Unlocks nothing.", target: 'android', check: false, careful: 'never', params: [] },
    { id: 'box.report', label: 'Attach a box report', about: "Runs one of the box's read-only inventory reports and keeps it in the run.", target: '', check: false, careful: 'never', params: [p('id', 'Report', 'report')] },
    { id: 'wait', label: 'Wait', about: 'Waits a number of seconds.', target: '', check: false, careful: 'never', params: [p('seconds', 'Seconds', 'number', { min: 1, max: 600 })] },
  ],
  reports: [
    { id: 'overview', label: 'This machine', about: 'What it is, what it runs and how it is doing' },
    { id: 'packages', label: 'Packages', about: 'Every installed package' },
    { id: 'services', label: 'Services', about: 'Every service, socket, timer and mount' },
  ],
};

/** What the pretend phone has on it before anything is removed. */
const DEMO_INSTALLED = [
  'com.android.chrome', 'com.android.settings', 'com.android.vending', 'com.facebook.appmanager', 'com.facebook.services', 'com.facebook.system',
  'com.google.android.apps.maps', 'com.google.android.apps.photos', 'com.google.android.apps.messaging', 'com.google.android.dialer', 'com.google.android.gm',
  'com.google.android.gms', 'com.google.android.gsf', 'com.google.android.googlequicksearchbox', 'com.google.android.inputmethod.latin', 'com.google.android.safetycore',
  'com.google.android.webview', 'com.google.android.youtube', 'com.dish.wireless.installer', 'com.aura.oobe.motorola', 'com.motorola.launcher3', 'com.motorola.camera3',
];

/** Fills in what the box fills in on save: step ids, defaults, careful marks. */
function normalise(d, builtin) {
  const steps = d.steps.map((s, i) => {
    const entry = CATALOG.actions.find((a) => a.id === s.action);
    const params = { ...(s.params || {}) };
    for (const prm of entry?.params || []) {
      if (params[prm.name] !== undefined) continue;
      if (prm.kind === 'choice') params[prm.name] = prm.choices[0][0];
      else if (prm.kind === 'bool') params[prm.name] = prm.on;
      else if (prm.kind === 'number') params[prm.name] = prm.min;
    }
    const kind = s.kind;
    return {
      id: s.id || `s${i + 1}`, kind, title: s.title.trim(), text: s.text || '', warning: s.warning || '', ask: s.ask || '',
      action: kind === 'person' ? '' : s.action, params: kind === 'person' ? {} : params,
      careful: kind !== 'person' && (!!s.careful || carefulByCatalog(s.action, params)),
    };
  });
  return { id: d.id || '', name: d.name.trim(), purpose: d.purpose || '', target: d.target || '', requires: d.requires || '', builtin, steps };
}

const BUILT_IN = [androidClean, androidUnlockCheck, androidNewSystem, windowsPhoenix, windowsEmergency, androidBringBack].map((d) => normalise(d, true));

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const now = () => Date.now();
const fail = (msg) => Promise.reject(new Error(msg));
const automatic = (s) => s.kind === 'action' || s.kind === 'check';
const current = (run) => run.steps.findIndex((s) => s.state !== 'done' && s.state !== 'skipped');

/** Each demo source gets its own state, made the first time a deployment method is used. */
function state(src) {
  if (!src.deploy) {
    src.deploy = { custom: [], runs: [], installed: new Set(DEMO_INSTALLED), seq: 0 };
    // One finished run, so "past runs" has something in it.
    const d = BUILT_IN[1];
    const at = now() - 26 * 3600 * 1000;
    src.deploy.runs.push({
      id: 'demo-past', deployment: structuredClone(d), target: { kind: 'android', id: DEMO_PHONE, name: 'moto g - 2025' }, state: 'done', by: 'owner', started: at, ended: at + 9 * 60 * 1000,
      steps: d.steps.map((s, i) => ({ state: 'done', by: 'owner', started: at + i * 50_000, ended: at + i * 50_000 + 20_000, output: s.kind === 'person' ? '' : 'Done (sample).', answer: s.ask ? (s.id === 'oem-unlocking' ? 'Greyed out' : 'Your device does not qualify for bootloader unlocking.') : '', reason: '', data: null })),
    });
    // And one under way, stopped at its first careful step.
    const clean = BUILT_IN[0];
    const begun = now() - 12 * 60 * 1000;
    const said = {
      seen: 'The phone answers and has allowed this box.',
      info: pretend(clean.steps[2], src.deploy).output,
      before: pretend(clean.steps[3], src.deploy).output,
    };
    src.deploy.runs.push({
      id: 'demo-now', deployment: structuredClone(clean), target: { kind: 'android', id: DEMO_PHONE, name: 'moto g - 2025' }, state: 'active', by: 'owner', started: begun, ended: 0,
      steps: clean.steps.map((s, i) => (i < 5
        ? { state: 'done', by: 'owner', started: begun + i * 60_000, ended: begun + i * 60_000 + 15_000, output: said[s.id] || '', answer: s.ask ? 'Nothing else' : '', reason: '', data: null }
        : { state: 'waiting', by: '', started: 0, ended: 0, output: '', answer: '', reason: '', data: null })),
    });
  }
  return src.deploy;
}

/** What each machine step "does" on the pretend phone: lines said along the way, then the outcome. */
function pretend(step, st) {
  const pkgs = step.params.packages || [];
  const has = (x) => st.installed.has(x);
  switch (step.action) {
    case 'android.seen':
      return { lines: [], ok: true, output: 'The phone answers and has allowed this box.' };
    case 'android.info':
      return {
        lines: [], ok: true,
        output: 'Phone: motorola moto g - 2025\nAndroid 16 (SDK 36), build demo\nCarrier: a carrier\nChip: mt6835, arm64-v8a\nBootloader: locked\nUnlocking supported: no\nOEM unlocking switch: off\nGeneric system images (Treble): supported',
        data: { maker: 'motorola', model: 'moto g - 2025', android: '16', bootloader: 'locked', unlockSupported: false, oemUnlockingOn: false, treble: true },
      };
    case 'android.bootloader': {
      const ok = step.params.expect === 'locked';
      return { lines: [], ok, output: ok ? 'The bootloader is locked.' : 'The bootloader is locked. This step needs it unlocked.' };
    }
    case 'android.packages': {
      const list = [...st.installed].sort();
      return { lines: [], ok: true, output: `${list.length} packages in all.\n${list.join('\n')}`, data: { total: list.length, packages: list } };
    }
    case 'android.installed': {
      // The pretend person installed what the deployment hoped for.
      return { lines: [], ok: true, output: pkgs.map((x, i) => `${x}: ${i === 0 ? 'installed' : 'not installed'}`).join('\n') };
    }
    case 'android.uninstall':
    case 'android.disable': {
      const word = step.action === 'android.disable' ? 'turned off' : 'removed';
      const lines = pkgs.map((x) => (has(x) ? `${x}: ${word}` : `${x}: not on this phone, skipped`));
      const changed = pkgs.filter(has);
      changed.forEach((x) => st.installed.delete(x));
      return { lines, ok: true, output: `${changed.length} ${word}, ${pkgs.length - changed.length} skipped, 0 failed.` };
    }
    case 'android.restore': {
      const lines = pkgs.map((x) => (has(x) ? `${x}: already there` : `${x}: brought back`));
      pkgs.forEach((x) => st.installed.add(x));
      return { lines, ok: true, output: `${lines.filter((l) => l.endsWith('back')).length} brought back.` };
    }
    case 'android.install':
      st.installed.add('org.fdroid.fdroid');
      return { lines: ['Downloading F-Droid from https://f-droid.org/F-Droid.apk', 'Downloaded 12.4 MB, SHA-256 (not checked in the demo)'], ok: true, output: 'F-Droid is installed.' };
    case 'android.reboot':
      return { lines: [`Asked the phone to restart into ${step.params.to === 'system' ? 'Android' : step.params.to === 'bootloader' ? 'its bootloader' : 'recovery'}.`], ok: true, output: step.params.to === 'bootloader' ? 'The phone is in its bootloader.' : '' };
    case 'android.setting':
      return { lines: [], ok: step.params.expect === 'on', output: `${(SETTINGS.find((x) => x[0] === step.params.name) || ['', 'It'])[1]} is on.` };
    case 'android.unlock-data':
      return { lines: [], ok: true, output: 'Unlock data, as one line for Motorola\'s page:\n3A85040213513423#4C4D355631323030373731363031303332323239#BD000000000 (sample)', data: { unlockData: 'sample' } };
    case 'box.report':
      return { lines: [], ok: true, output: '42 rows (sample).' };
    case 'wait':
      return { lines: [], ok: true, output: `Waited ${step.params.seconds} seconds (the demo does not really wait).` };
    default:
      return { lines: [], ok: false, output: 'The box does not know how to do this.' };
  }
}

async function work(src, run, i, chain) {
  const st = state(src);
  for (;;) {
    const step = run.deployment.steps[i];
    const slot = run.steps[i];
    const result = pretend(step, st);
    await sleep(STEP_MS / 2);
    for (const line of result.lines) {
      slot.output = slot.output ? `${slot.output}\n${line}` : line;
      await sleep(LINE_MS);
    }
    await sleep(STEP_MS / 2);
    slot.state = result.ok ? 'done' : 'failed';
    slot.ended = now();
    if (result.output) slot.output = slot.output ? `${slot.output}\n${result.output}` : result.output;
    slot.data = result.data || null;
    if (run.state === 'active' && current(run) < 0) Object.assign(run, { state: 'done', ended: now() });
    const next = current(run);
    if (!result.ok || !chain || run.state !== 'active' || next < 0) return;
    const n = run.deployment.steps[next];
    if (!automatic(n) || n.careful || run.steps[next].state !== 'waiting') return;
    Object.assign(run.steps[next], { state: 'running', by: slot.by, started: now(), ended: 0, output: '', data: null });
    i = next;
  }
}

const summary = (r) => ({
  id: r.id, deployment: r.deployment.id, name: r.deployment.name, target: r.target, state: r.state, started: r.started, ended: r.ended,
  done: r.steps.filter((s) => s.state === 'done' || s.state === 'skipped').length, total: r.steps.length,
  current: current(r) >= 0 ? r.deployment.steps[current(r)].title : '',
});

/** Mixed into DemoClones. Reads: deployments, deploymentCatalog, deploymentRuns, deploymentRun, docked. */
export const demoDeployments = {
  async docked() {
    return {
      available: true, reason: '',
      phones: [{ id: DEMO_PHONE, name: 'moto g - 2025', state: 'ready', android: '16', battery: 82, charging: true, chargeMilliamps: 1500, celsius: 31.5, awake: false, screenOnAgo: 5400, screenOffAgo: 5100, touchedAgo: 5160, up: 86400 * 3, wifi: true, bluetooth: false, reached: now() }],
    };
  },

  async deployments() {
    return structuredClone([...BUILT_IN, ...state(this).custom]);
  },

  async deploymentCatalog() {
    return structuredClone(CATALOG);
  },

  async deploymentSave(def) {
    const st = state(this);
    if (BUILT_IN.some((b) => b.id === def.id)) return fail('Built-in deployments cannot be changed. Copy one to start your own.');
    if (!def.name?.trim()) return fail('A deployment needs a name on one line');
    if (!def.steps?.length) return fail('A deployment has between 1 and 60 steps');
    for (const [i, s] of def.steps.entries()) {
      if (!s.title?.trim()) return fail(`Step ${i + 1} needs a title on one line`);
      if (s.kind !== 'person' && !CATALOG.actions.some((a) => a.id === s.action)) return fail(`Step ${i + 1}: that is not something the box knows how to do`);
      for (const x of s.params?.packages || []) if (!/^[A-Za-z][A-Za-z0-9._]*$/.test(x)) return fail(`Step ${i + 1}: “${x}” is not a package name (letters, digits, dots and underscores only)`);
      if (s.kind !== 'person' && CATALOG.actions.find((a) => a.id === s.action).params.some((prm) => prm.kind === 'packages') && !(s.params?.packages || []).length) return fail(`Step ${i + 1} needs a list of package names`);
    }
    const saved = normalise({ ...def, id: def.id || `c-demo${++st.seq}` }, false);
    const at = st.custom.findIndex((c) => c.id === saved.id);
    if (at >= 0) st.custom[at] = saved;
    else st.custom.push(saved);
    return structuredClone(saved);
  },

  async deploymentDelete(id) {
    const st = state(this);
    if (BUILT_IN.some((b) => b.id === id)) return fail('Built-in deployments cannot be removed.');
    st.custom = st.custom.filter((c) => c.id !== id);
    return { ok: true };
  },

  async deploymentStart(id, phone = '') {
    const st = state(this);
    const d = [...BUILT_IN, ...st.custom].find((x) => x.id === id);
    if (!d) return fail('not found');
    if (d.target === 'android' && phone !== DEMO_PHONE) return fail('That phone is not plugged into the box.');
    if (d.requires && !st.runs.some((r) => r.deployment.id === d.requires && r.state === 'done' && r.target.id === phone)) {
      return fail(`Finish “${[...BUILT_IN, ...st.custom].find((x) => x.id === d.requires)?.name}” on this phone first.`);
    }
    const target = d.target === 'android' ? { kind: 'android', id: phone, name: 'moto g - 2025' } : { kind: d.target, id: '', name: d.target === 'box' ? 'This box' : d.target === 'pc' ? 'A PC' : '' };
    const run = {
      id: `demo-${++st.seq}`, deployment: structuredClone(d), target, state: 'active', by: 'owner', started: now(), ended: 0,
      steps: d.steps.map(() => ({ state: 'waiting', by: '', started: 0, ended: 0, output: '', answer: '', reason: '', data: null })),
    };
    st.runs.push(run);
    return structuredClone(run);
  },

  async deploymentRuns(deployment = '') {
    return state(this).runs.filter((r) => !deployment || r.deployment.id === deployment).map(summary).reverse();
  },

  async deploymentRun(id) {
    const run = state(this).runs.find((r) => r.id === id);
    return run ? structuredClone(run) : fail('not found');
  },

  async deploymentStep(runId, stepId, act, extra = {}) {
    const run = state(this).runs.find((r) => r.id === runId);
    if (!run) return fail('not found');
    if (run.state !== 'active') return fail('This run has ended.');
    const i = run.deployment.steps.findIndex((s) => s.id === stepId);
    if (i < 0) return fail('not found');
    if (run.steps[i].state === 'running') return fail('That step is running. Wait for it to finish.');
    if (current(run) !== i) return fail('Steps go in order, and the run is not on that one.');
    const step = run.deployment.steps[i];
    const slot = run.steps[i];
    if (act === 'confirm') {
      if (step.kind !== 'person') return fail('The box does this step: run it, do not confirm it.');
      Object.assign(slot, { state: 'done', by: 'owner', started: slot.started || now(), ended: now(), answer: (extra.answer || '').trim() });
      if (current(run) < 0) Object.assign(run, { state: 'done', ended: now() });
    } else if (act === 'skip') {
      if (!(extra.reason || '').trim()) return fail('Say why this step is skipped.');
      Object.assign(slot, { state: 'skipped', by: 'owner', ended: now(), reason: extra.reason.trim() });
      if (current(run) < 0) Object.assign(run, { state: 'done', ended: now() });
    } else if (act === 'run' || act === 'run-through' || act === 'retry') {
      if (!automatic(step)) return fail('This step is for a person: confirm it with Done.');
      const ready = act === 'retry' ? slot.state === 'failed' || slot.state === 'interrupted' : slot.state === 'waiting';
      if (!ready) return fail(act === 'retry' ? 'Only a step that failed or was interrupted is tried again.' : 'This step has already been tried: retry it or skip it.');
      if (act === 'run-through' && step.careful) return fail('This step is careful, so it never runs by itself. Start it on its own.');
      Object.assign(slot, { state: 'running', by: 'owner', started: now(), ended: 0, output: '', reason: '', data: null });
      work(this, run, i, act === 'run-through');
    } else {
      return fail('unknown step action');
    }
    return structuredClone(run);
  },

  async deploymentStop(runId) {
    const run = state(this).runs.find((r) => r.id === runId);
    if (!run) return fail('not found');
    if (run.state !== 'active') return fail('This run has already ended.');
    Object.assign(run, { state: 'stopped', ended: now() });
    return structuredClone(run);
  },
};
