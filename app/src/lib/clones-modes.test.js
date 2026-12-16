// node --test src/lib/clones-modes.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { deviceKind, enginesOf, cautions, readiness, clonesModes, pickMode, otherWays, startKeys, guideSteps } from './clones-modes.js';

const READY = { on: true, loopback: true, folder: true, docker: true, qemu: false, pwsh: true };
const LOCAL = { state: 'ok', url: 'http://127.0.0.1:8787', host: READY };
const BOX = { state: 'ok', url: 'https://box.example.ts.net', name: 'endeavour', host: { ...READY, qemu: true } };

test('the device is told apart by the app shell and the user agent', () => {
  assert.equal(deviceKind({ app: false, ua: 'Mozilla/5.0 (Linux; Android 15)' }), 'web');
  assert.equal(deviceKind({ app: true, ua: 'Mozilla/5.0 (Linux; Android 15; Pixel 8a)' }), 'android');
  assert.equal(deviceKind({ app: true, ua: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_0)' }), 'ios');
  assert.equal(deviceKind({ app: true, ua: 'Mozilla/5.0 (Windows NT 10.0; Win64; x64)' }), 'desktop');
  assert.equal(deviceKind({ app: true, ua: 'Mozilla/5.0 (X11; Linux x86_64)' }), 'desktop');
});

test('engines are named from the reading', () => {
  assert.deepEqual(enginesOf({ docker: true, qemu: true }), ['Docker', 'QEMU']);
  assert.deepEqual(enginesOf({ docker: false, qemu: true }), ['QEMU']);
  assert.deepEqual(enginesOf(null), []);
});

test('a box is ready with pwsh, an engine, loopback and its folder', () => {
  assert.deepEqual(readiness(READY, 'box'), { ready: true, off: false, reason: '' });
  assert.equal(readiness({ ...READY, on: false }, 'box').off, true, 'off but with a folder: one click turns it on');
  assert.match(readiness({ ...READY, on: false, folder: false }, 'here').reason, /box\.json/);
  assert.match(readiness({ ...READY, loopback: false }, 'box').reason, /listens on the network/);
  assert.match(readiness({ ...READY, pwsh: false }, 'here').reason, /PowerShell 7.*this computer/);
  assert.match(readiness({ ...READY, docker: false, qemu: false }, 'box').reason, /Neither Docker nor QEMU.*the box/);
  assert.equal(readiness(null, 'box').ready, true, 'an older box that does not say is tried as before');
});

test('1. the desktop app on its own runs machines on this computer', () => {
  const { modes, guide } = clonesModes({ device: 'desktop', local: LOCAL, box: { ...LOCAL, state: 'ok' } });
  assert.deepEqual(modes.map((m) => m.id), ['here'], 'connected to its own box: one way, not two');
  assert.equal(modes[0].ready, true);
  assert.deepEqual(modes[0].engines, ['Docker']);
  assert.equal(guide, false);
});

test('1 and 2. a desktop app connected to another box offers both, side by side', () => {
  const { modes } = clonesModes({ device: 'desktop', local: LOCAL, box: BOX });
  assert.deepEqual(modes.map((m) => [m.id, m.ready]), [['here', true], ['box', true]]);
  assert.equal(modes[1].title, 'On endeavour');
  assert.deepEqual(modes[1].engines, ['Docker', 'QEMU']);
});

test('2. a phone or a browser connected to a box that runs machines uses the box', () => {
  for (const device of ['android', 'ios', 'web']) {
    const { modes, guide } = clonesModes({ device, box: BOX });
    assert.deepEqual(modes.map((m) => m.id), ['box'], device);
    assert.equal(modes[0].ready, true);
    assert.equal(guide, false);
  }
});

test('3. a phone or a browser with no box that runs machines gets the guide', () => {
  assert.equal(clonesModes({ device: 'android' }).guide, true);
  assert.equal(clonesModes({ device: 'web', box: { ...BOX, host: { ...READY, docker: false, qemu: false } } }).guide, true);
  assert.equal(clonesModes({ device: 'web', box: { ...BOX, state: 'unreachable' } }).guide, true);
  assert.equal(guideSteps('android').length, 3);
  assert.match(guideSteps('web')[0], /Castle app/);
});

test('the demo, with no reading of this computer, offers only its pretend box', () => {
  const { modes } = clonesModes({ device: 'desktop', local: null, box: { state: 'ok', url: 'demo', host: READY } });
  assert.deepEqual(modes.map((m) => m.id), ['box']);
});

test('a way still being checked holds the guide back', () => {
  assert.equal(clonesModes({ device: 'desktop', local: { state: 'checking' } }).guide, false);
  assert.equal(clonesModes({ device: 'web', box: { ...BOX, state: 'checking' } }).guide, false);
});

test('a desktop app with no box of its own still offers a box elsewhere', () => {
  const { modes, guide } = clonesModes({ device: 'desktop', local: { state: 'none', problem: 'This build of Castle has no box inside it' }, box: BOX });
  assert.deepEqual(modes.map((m) => [m.id, m.ready]), [['here', false], ['box', true]]);
  assert.equal(modes[0].reason, 'This build of Castle has no box inside it');
  assert.equal(guide, false);
});

test('offline: this computer still works; a box that does not answer says so', () => {
  const result = clonesModes({ device: 'desktop', online: false, local: LOCAL, box: { ...BOX, state: 'unreachable' } });
  assert.equal(result.offline, true);
  assert.equal(result.modes[0].ready, true);
  assert.match(result.modes[1].reason, /offline/);
  assert.equal(pickMode(result.modes, 'box'), 'box', 'the box was picked: nothing moves to this computer by itself');
  assert.deepEqual(otherWays(result.modes, 'box'), [{ id: 'here', label: 'Switch to this computer' }]);
});

test('the mode asked for always wins; with none asked for, this computer first', () => {
  const { modes } = clonesModes({ device: 'desktop', local: LOCAL, box: BOX });
  assert.equal(pickMode(modes, 'box'), 'box');
  assert.equal(pickMode(modes, ''), 'here');
  assert.equal(pickMode([], 'box'), '');
});

test('no state of either place ever moves a picked target to the other machine', () => {
  const off = { ...READY, docker: false };
  const locals = [LOCAL, { ...LOCAL, host: off }, { state: 'checking' }, { state: 'none', problem: 'no box' }];
  const boxes = [BOX, { ...BOX, host: off }, { ...BOX, state: 'checking' }, { ...BOX, state: 'unreachable' }, { ...BOX, state: 'paused', problem: 'paused' }, null, { ...LOCAL }];
  for (const asked of ['here', 'box']) {
    for (const local of locals) {
      for (const box of boxes) {
        for (const online of [true, false]) {
          const { modes } = clonesModes({ device: 'desktop', online, local, box, asked });
          assert.equal(pickMode(modes, asked), asked, JSON.stringify({ asked, local, box, online }));
          assert.ok(otherWays(modes, asked).every((w) => w.id !== asked), 'the button offers the other place');
        }
      }
    }
  }
});

test('a box that was picked and is gone is still shown, and cannot start anything', () => {
  const own = clonesModes({ device: 'desktop', local: LOCAL, box: { ...LOCAL }, asked: 'box' }).modes;
  assert.deepEqual(own.map((m) => [m.id, m.ready, !!m.gone]), [['here', true, false], ['box', false, true]]);
  assert.match(own[1].reason, /connected to the one on this computer/);
  assert.deepEqual(clonesModes({ device: 'desktop', local: LOCAL, box: { ...LOCAL }, asked: 'here' }).modes.map((m) => m.id), ['here']);
});

test('a hosted castle with nobody signed in is paused, not missing: its words, and no guide', () => {
  const said = 'Automation Stable is paused while signed out of Windows. Sign in on this computer to run jobs.';
  const { modes, guide } = clonesModes({ device: 'web', box: { ...BOX, state: 'paused', problem: said } });
  assert.deepEqual([modes[0].ready, modes[0].paused, modes[0].reason, guide], [false, true, said, false]);
  assert.deepEqual(otherWays(modes, 'box'), [], 'a browser has nowhere else');
  // The same on that computer itself, whichever of its two readings is the newer one.
  const own = { ...LOCAL, state: 'paused', host: null, problem: said };
  assert.equal(clonesModes({ device: 'desktop', local: own, box: BOX }).modes[0].reason, said);
  assert.equal(clonesModes({ device: 'desktop', local: LOCAL, box: own }).modes[0].paused, true);
  assert.equal(clonesModes({ device: 'desktop', local: own, box: { ...LOCAL } }).modes[0].ready, true, 'signed in again');
});

test('a tool that is there but cannot be used says what to do about it', () => {
  const stopped = { state: 'daemon_stopped', detail: 'Docker is installed, but its engine is not running.' };
  const missing = { state: 'missing', detail: 'QEMU is not installed.' };
  const pwsh = { state: 'ready', version: '7.5.1', detail: '' };
  const host = { ...READY, tools: { docker: stopped, qemu: missing, pwsh } };
  assert.equal(readiness(host, 'here').reason, 'This computer: Docker is installed, but its engine is not running.');
  assert.deepEqual(enginesOf(host), []);
  const slow = { ...host, qemu: true, tools: { ...host.tools, qemu: { state: 'ready', accel: 'tcg', detail: 'Machines will run very slowly.' } } };
  assert.equal(readiness(slow, 'here').ready, true);
  assert.deepEqual(enginesOf(slow), ['QEMU']);
  assert.deepEqual(cautions(slow), [stopped.detail, 'Machines will run very slowly.']);
  const old = { ...READY, pwsh: false, tools: { pwsh: { state: 'too_old', detail: 'PowerShell 7.0 is too old: 7.2 or newer is needed.' } } };
  assert.equal(readiness(old, 'box').reason, 'The box: PowerShell 7.0 is too old: 7.2 or newer is needed.');
});

test('a start whose answer was lost keeps its key for a while; an answered one does not', async () => {
  let n = 0;
  let time = 0;
  const once = startKeys(() => `key-${++n}`, () => time);
  const sent = [];
  const start = (what, err) => once(what, async (key) => {
    sent.push(key);
    if (err) throw err;
    return key;
  }).catch(() => null);
  await start('a', new Error('no answer'));
  await start('b');
  await start('a', Object.assign(new Error('gateway'), { status: 504 }));
  await start('a');
  await start('a', Object.assign(new Error('it is already running'), { status: 409 }));
  await start('a', new Error('no answer'));
  time += 3 * 60 * 1000;
  await start('a');
  assert.deepEqual(sent, ['key-1', 'key-2', 'key-1', 'key-1', 'key-3', 'key-4', 'key-5']);
});
