// The "back this up" flow (components/BackupDialog.svelte): what was dropped, what to do with
// it, where, and the compression sample, then the job running. Two ways in:
//
// - a folder dropped on Storage (any browser, or the desktop app's main window): the page
//   has the files, so it samples them through the box and sends them itself (lib/backup.js);
// - a folder dropped on the desktop app's Uploads & Downloads window: the app has its path on
//   this computer, so `castled backup-analyze` samples it and `castled backup-send` sends it
//   from the disk, carrying on after a restart (app/src-tauri/src/backups.rs).
//
// Jobs run by this page are kept in `live` with what they last said, so the jobs list can show
// their progress between the box's answers.

import { store } from './store.svelte.js';
import { analyzeItems, measureSample, sendFromBrowser, defaultParent, againstAdvice, sameFolder } from './backup.js';
import { isHostId, hostPath } from './computer.js';

const isDesktop = () => typeof window !== 'undefined' && !!window.__TAURI_INTERNALS__;

async function invoke(cmd, args) {
  const { invoke: call } = await import('@tauri-apps/api/core');
  return call(cmd, args);
}

class BackupFlow {
  /** null, or { kind: 'browser' | 'local', name, total, files, folders, byType, lists, leftOut, ... } */
  open = $state(null);
  mode = $state('backup'); // backup | copy
  route = $state('vault');
  parent = $state('');
  /** Whether a place was chosen (or is the person's own default): Start waits for one. */
  placed = $state(false);
  folder = $state('');
  sample = $state(null); // the box's verdict (castled/src/sample.rs SampleResult)
  sampling = $state(false);
  compression = $state('store');
  /** Choosing compression against the sample's advice needs this second tap. */
  confirmed = $state(false);
  fits = $state(null); // { free, need, fits }
  error = $state('');
  starting = $state(false);
  /** Jobs this page is sending: id → the last thing they said. */
  live = $state({});
  /** Jobs this page paused (or the box went away from): id → { job, analysis }, to carry on without picking the folder again. */
  paused = $state.raw({});
  /** Jobs asked to pause: they stop once the file under way is in. */
  pausing = new Set();

  analysis = null; // the browser's analysis, files and all (not reactive: it holds File objects)
  sampleStep = null;
  items = null;
  local = '';

  get boxCall() {
    const a = store.adapter;
    return a?.isBox && typeof a.call === 'function' ? (path, init) => a.call(path, init) : null;
  }

  reset() {
    this.mode = 'backup';
    this.route = 'vault';
    this.parent = defaultParent({ backups: store.files?.backups, myFolder: store.myFolder?.id });
    this.placed = !!this.parent;
    this.sample = null;
    this.sampling = false;
    this.compression = 'store';
    this.confirmed = false;
    this.fits = null;
    this.error = '';
    this.starting = false;
    this.analysis = null;
    this.sampleStep = null;
    this.items = null;
    this.local = '';
  }

  /** A folder dropped on a page: look at it, then sample it through the box. */
  async fromItems(items) {
    this.reset();
    this.items = items;
    const started = Date.now();
    const analysis = analyzeItems(items);
    analysis.started = started;
    analysis.ended = Date.now();
    this.analysis = analysis;
    this.folder = analysis.name;
    this.open = { kind: 'browser', name: analysis.name, total: analysis.total, files: analysis.files.length, folders: analysis.folders.length, byType: analysis.byType.slice(0, 6), lists: analysis.lists, leftOut: analysis.leftOut };
    this.checkFits();
    const call = this.boxCall;
    if (!call || !analysis.files.length) return;
    this.sampling = true;
    try {
      const { result, slices, started: s, ended } = await measureSample(call, analysis);
      if (this.analysis !== analysis) return;
      this.takeSample(result);
      this.sampleStep = { key: 'sample', step: 'sample', state: 'done', started: s, ended, bytes: result.sampleIn, files: slices, detail: result.warning || `${result.recommended} recommended`, result };
    } catch (err) {
      if (this.analysis === analysis) this.error = `The sample could not be measured: ${err?.message || err}`;
    } finally {
      if (this.analysis === analysis) this.sampling = false;
    }
  }

  /** A folder dropped on the desktop app's Uploads & Downloads window, by its path. */
  async fromPath(path) {
    this.reset();
    this.open = { kind: 'local', name: path.split(/[\\/]/).filter(Boolean).pop() || path, path, total: 0, files: 0, folders: 0, byType: [], lists: [], leftOut: [] };
    this.folder = this.open.name;
    this.sampling = true;
    try {
      const { local, summary } = await invoke('backup_analyze', { path });
      if (this.open?.path !== path) return;
      this.local = local;
      this.open = { ...this.open, name: summary.name, total: summary.total, files: summary.files, folders: summary.folders, byType: (summary.byType || []).slice(0, 6), lists: summary.lists || [], leftOut: summary.leftOut || [] };
      this.folder = summary.folder || summary.name;
      this.takeSample(summary.sample);
      this.checkFits();
    } catch (err) {
      if (this.open?.path === path) this.error = String(err?.message || err);
    } finally {
      if (this.open?.path === path) this.sampling = false;
    }
  }

  takeSample(result) {
    this.sample = result;
    this.compression = result?.recommended || 'store';
    this.confirmed = false;
  }

  choose(id) {
    this.compression = id;
    this.confirmed = false;
  }

  /** Whether Start may go: a place that fits, and a second tap for compression against advice. */
  get blocked() {
    if (!this.open || this.starting || this.sampling) return 'wait';
    if (!this.placed) return 'Pick where it goes';
    if (!this.folder.trim()) return 'Name the folder';
    if (this.fits && !this.fits.fits) return 'It will not fit there';
    if (againstAdvice(this.sample, this.compression) && !this.confirmed) return 'confirm';
    return '';
  }

  /** The FolderPicker's answer: a folder in My Drive or on the box's computer. */
  pickedPlace(id) {
    if (isHostId(id)) {
      this.route = 'host';
      this.parent = hostPath(id);
    } else {
      this.route = 'vault';
      this.parent = id === 'root' ? '' : id;
    }
    this.placed = true;
    this.checkFits();
  }

  pickPlace() {
    store.picker = { mode: 'backup', ids: [], start: 'root', onpick: (id) => this.pickedPlace(id) };
  }

  /** Asks the box how much room there is where the job would go. */
  async checkFits() {
    const call = this.boxCall;
    if (!call || !this.open || !this.placed) return;
    const ask = { route: this.route, parent: this.parent, bytes: this.open.total, files: this.open.files };
    try {
      const answer = await (await call('/backups/fits', { method: 'POST', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(ask) })).json();
      if (this.parent === ask.parent && this.route === ask.route) {
        this.fits = answer;
        this.error = '';
      }
    } catch (err) {
      if (this.parent !== ask.parent || this.route !== ask.route) return;
      this.fits = null;
      this.error = err?.message || 'The box could not say how much room there is';
    }
  }

  /** The vault folder a job goes into, made when it is not there yet ("backups"). */
  async ensureParent() {
    if (this.route !== 'vault' || !this.parent) return;
    // Only the missing end is made: the folders above it (People/<you>) may not be listable.
    const parts = this.parent.split('/');
    let have = parts.length;
    while (have > 0 && !(await store.adapter.get(parts.slice(0, have).join('/')))) have--;
    for (let i = have; i < parts.length; i++) {
      const id = parts.slice(0, i + 1).join('/');
      const made = await store.adapter.createFolder(parts[i], i ? parts.slice(0, i).join('/') : 'root');
      if (made.id !== id) throw new Error(`${id} could not be made (it came out as ${made.id})`);
    }
  }

  /** Starts the job: the desktop app sends a folder it has the path of; otherwise this page does. */
  async start() {
    if (this.blocked) return;
    this.starting = true;
    // Asked now, while the tap counts as the person's: a long job says when it is verified or failed.
    try {
      if (typeof Notification !== 'undefined' && Notification.permission === 'default') Notification.requestPermission().catch(() => {});
    } catch {
      // No notifications here: the toasts say it.
    }
    this.error = '';
    try {
      await this.ensureParent();
      const job = { mode: this.mode, route: this.route, parent: this.parent, folder: this.folder.trim(), compression: this.compression, sample: this.sample, sampleStep: this.sampleStep };
      if (this.open.kind === 'local') {
        await invoke('backup_start', { local: this.local, boxUrl: store.adapter.url, bearer: store.adapter.token, mode: job.mode, route: job.route, parent: job.parent, folder: job.folder, compression: job.compression });
        store.toast(`Backing up ${job.folder} from this computer`);
      } else {
        this.runInPage(job);
        store.toast(`Backing up ${job.folder}: keep this page open until it is sent`);
      }
      this.open = null;
    } catch (err) {
      this.error = err?.message || String(err);
    } finally {
      this.starting = false;
    }
  }

  /** Plain upload instead, as a drop did before backups (the page's own uploads). */
  justUpload() {
    const items = this.items;
    this.open = null;
    if (items) store.uploadItems(items).catch((err) => store.toast(err?.message || 'The upload failed'));
  }

  /**
   * Carries on a job this page was sending before it was reloaded (or another page was): the
   * folder is picked again, checked to be the same one, and what the box has is not sent again.
   */
  async carryOn(job, items) {
    const call = this.boxCall;
    if (!call) return;
    const analysis = analyzeItems(items);
    const wrong = sameFolder(job, analysis);
    if (wrong) {
      store.toast(wrong);
      return;
    }
    try {
      const view = await (await call(`/backups/${encodeURIComponent(job.id)}?files=1`)).json();
      if (view.state !== 'sending') {
        store.toast(`${job.name} is not waiting to be sent any more`);
        return;
      }
      this.runInPage({ route: view.route, folder: view.name, mode: view.mode }, analysis, view);
      store.toast(`Carrying on with ${view.name}: keep this page open until it is sent`);
    } catch (err) {
      store.toast(err?.message || 'The box could not say where this job is');
    }
  }

  /** Pauses a job this page is sending, once the file under way is in. */
  pause(id) {
    this.pausing.add(id);
  }

  /** Carries on a job this page paused, with the folder it still has. */
  async resumePaused(id) {
    const held = this.paused[id];
    if (!held) return;
    const { [id]: _, ...rest } = this.paused;
    this.paused = rest;
    try {
      const view = await (await this.boxCall(`/backups/${encodeURIComponent(id)}?files=1`)).json();
      if (view.state !== 'sending') return store.toast(`${view.name} is not waiting to be sent any more`);
      this.runInPage(held.job, held.analysis, view);
    } catch (err) {
      this.paused = { ...this.paused, [id]: held };
      store.toast(err?.message || 'The box could not say where this job is');
    }
  }

  runInPage(job, analysis = this.analysis, resume = null) {
    const call = this.boxCall;
    let id = resume?.id || '';
    const say = (e) => {
      if (e.job) id = e.job;
      if (id) this.live = { ...this.live, [id]: { ...e, at: Date.now() } };
    };
    const hold = () => {
      if (id) this.paused = { ...this.paused, [id]: { job: { route: job.route, folder: job.folder, mode: job.mode }, analysis } };
    };
    sendFromBrowser({ call, analysis, job, resume, say, stopped: () => this.pausing.has(id) })
      .then((seen) => {
        store.toast(seen.report || `${job.folder} is verified`);
        this.notify(`${job.folder} is verified`, seen.report || '');
      })
      .catch((err) => {
        if (err?.stopped) {
          hold();
          store.toast(`${job.folder} is paused: Resume it from Transfers > Backups`);
          return;
        }
        if (err?.away) {
          hold();
          // Nothing failed: the box went away (or this device was signed out) mid-job.
          store.toast(`${job.folder} stopped where it was: ${err?.message || 'the box is away'}. Carry it on from Transfers > Backups.`);
          this.notify(`${job.folder} is waiting for the box`, 'Carry it on from Transfers > Backups.');
          return;
        }
        store.toast(`The backup of ${job.folder} failed: ${err?.message || err}`);
        this.notify(`The backup of ${job.folder} failed`, err?.message || '');
      })
      .finally(() => {
        if (id) {
          this.pausing.delete(id);
          const { [id]: _, ...rest } = this.live;
          this.live = rest;
        }
      });
  }

  notify(title, body) {
    try {
      if (typeof Notification !== 'undefined' && Notification.permission === 'granted') new Notification(title, { body });
    } catch {
      // A browser without notifications: the toast said it.
    }
  }
}

export const backupFlow = new BackupFlow();
export { isDesktop, invoke };
