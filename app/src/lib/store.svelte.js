// DriveStore — all drive state + actions in one reactive class.
// The UI is a thin skin over this. Keyboard shortcuts call these directly,
// so everything here must feel instant: no awaits that block the first paint.

import { alerts } from './alerts.svelte.js';
import { torrentNotices } from './torrents.svelte.js';
import { startingAdapter, fixedDemoAdapter, connectBox, signInPerson, signInByTailnet, takeConnectLink, isDesktopApp, localBox, onTunnel, whenSignedOut, dropSession, upgradeKnownBoxes, doorAdapter } from './box.js';
import { endAccount, markReenter } from './account-store.js';
import { ruleInPlace } from './grants.js';
import { notMadeYet } from './box-words.js';
import { categoryFolder, distinguishNames } from './core-folders.js';
import { clearOutageCache } from './outage.js';
import { door } from './door.svelte.js';
import { music } from './music.svelte.js';
import { SvelteSet } from 'svelte/reactivity';
import { uid } from './format.js';
import { ask } from './ask.svelte.js';
import { prefs as devicePrefs } from './prefs.svelte.js';
import { HOST_ROOT, COMPUTER_NAME, isHostId, hostTrail, hostParent, hostPath, hostId } from './computer.js';
import { SYSTEM_RULE, gatherSystem, groupParent, isSystemGroup, systemOnly } from './system-files.js';

// How long before asking the box again while it reads a drive's names for a first search.
const SEARCH_AGAIN_MS = 2000;
// A folder that answers faster than this shows no loading line at all.
const LOADING_SHOWN_AFTER_MS = 300;
// What may be done in a folder nobody has given a type: everything.
const OPEN_RULE = { rule: 'open', add: true, change: true };
/** Asked before a copy leaves the person's encrypted private space (castled copy_items). */
const UNSEAL_QUESTION = (n) =>
  `${n > 1 ? `These ${n} items leave` : 'This leaves'} your private space. The copy will not be encrypted: everyone who can open the folder it goes to can read it. Your own stays locked. Copy it out?`;
const SYSTEM_SAYS = 'These are system files the drive keeps: they can be viewed, and nothing in them can be changed.';
const SEALED_SAYS ='This folder is sealed: it can be viewed, and nothing in it can be changed.';
const ADD_ONLY_SAYS = 'This folder only takes new files: what is in it cannot be changed or removed.';
// How often a running copy is asked how far it is.
const JOBS_EVERY_MS = 1000;
import { isBucketId, bucketTrail } from './bucket.js';
import { addTransfers, updateTransfer, clearEnded } from './transfers.js';
import { fromPicked, planFolders, folderOf, batchName } from './dropped.js';
import { SHOWCASE, REFUSED, onRefused, refused } from './showcase.js';
import { insideNote } from './inside-search.js';
import { tileRank, cleanHidden, sharedItems, sharedRank } from './storage-root.js';

export const VIEWS = ['drive', 'computer', 'bucket', 'shared', 'recent', 'starred', 'trash'];
export const SORT_KEYS = ['name', 'size', 'modified'];
export const SORT_LABELS = { name: 'NAME', size: 'SIZE', modified: 'MODIFIED' };

// ---- per-session drive prefs (sort + density). sessionStorage only, no PII. ----
const PREFS_KEY = 'castle-drive-prefs';
const GENERIC_ERROR = 'Something went wrong';
/** What the app's shell says when this build carries no box (the phone app): never shown. */
const NO_BOX_INSIDE = 'has no box inside it';
const NO_BUCKET = 'Connect a bucket first';
const BUCKET_DELETE_ONE = 'Delete this from the bucket? It is gone for good, and its public link stops working.';
const BUCKET_DISCONNECT = 'Disconnect this bucket? Its files stay where they are; the box forgets the keys.';
// Actions that change the drive. Each is wrapped below so a failure (box unreachable, name
// taken, token rejected) becomes a toast and a fresh listing instead of a silent dead end.
const GUARDED_ACTIONS = [
  'newFolder', 'commitRename', 'trashSelection', 'restoreSelection', 'deleteForeverSelection',
  'toggleStar', 'markSystem', 'moveSelection', 'uploadItems', 'openCategory', 'showFolders', 'setView', 'openNode', 'goUp', 'goToCrumb', 'setQuery', 'setSearchInside',
  'climb', 'openHost', 'revealHost', 'speedTest', 'copySelection', 'starSelection',
];
// The showcase (see showcase.js) refuses these before they start: no rename box opens, no
// file picker appears, nothing is half done. The adapter refuses the same calls as well.
const SHOWCASE_REFUSED = [
  'newFolder', 'startRename', 'trashSelection', 'restoreSelection', 'deleteForeverSelection',
  'toggleStar', 'moveSelection', 'uploadFiles', 'uploadItems', 'speedTest', 'connect', 'signOut', 'enterCastle', 'leaveCastle',
  'copySelection', 'starSelection', 'openPicker',
];
// Said after the page starts again clean, when it was signed out (see wipe).
const NOTICE_KEY = 'castle-notice';
const SIGNED_OUT_HERE = 'Signed out. This device no longer opens the box.';
const SIGNED_OUT_UNHEARD = 'Signed out here, but the box did not answer: sign this device out from Security on another one, or the box does after 30 days unused.';
// How often coming back to the app asks the box whether this device is still signed in.
const RECHECK_MS = 30_000;
// The desktop app signs in to the box on its own computer by itself. After Sign out it does
// not, until someone connects again: this names the box it stays out of.
const STAY_OUT_KEY = 'castle-stay-signed-out';
// Set when someone signs out of, or leaves, a castle they entered with a Castle account: the
// app then stays on the Welcome screen instead of going back into the box on this computer.
const WELCOME_KEY = 'castle-stay-at-welcome';
const LEFT_CASTLE = 'You left the castle. Pick one to open.';

function readPrefs() {
  try {
    return JSON.parse(sessionStorage.getItem(PREFS_KEY)) || {};
  } catch {
    return {};
  }
}
function writePrefs(prefs) {
  try {
    sessionStorage.setItem(PREFS_KEY, JSON.stringify(prefs));
  } catch {
    /* storage full/blocked — prefs just won't persist */
  }
}

class DriveStore {
  adapter = startingAdapter();
  /** Set while the page drops everything and starts again (see wipe). */
  wiping = false;
  /** Goes up with every other adapter, so the app asks again who this is, even at the same address. */
  accountRun = $state(0);
  /**
   * The app has finished starting: it has tried the box it remembers and the one on this
   * computer. Until then "not connected" is not known, and the Welcome screen waits.
   */
  booted = $state(false);
  /**
   * What this person may open in Storage, when they are held to a list (a member with
   * permissions, or anyone who came through the public door): [{ id, name, mode }], set by
   * shell.loadPeople from the box's answer (lib/grants.js). null: no such list, as before.
   */
  places = $state(null);
  /** When the box last said this device is still signed in. */
  verifiedAt = 0;
  /** Signed in as a member, not an admin: the computer's drives and the bucket are not theirs (shell.loadPeople). */
  member = $state(false);
  /**
   * Master on this device, as the box says it: { may, on, until, needsPassword }. Off, the box
   * shows everyone (the Owner too) only their own files and what is shared with them; on, the
   * box's administrative storage as well: the rest of the vault, This computer, the bucket.
   * null on a backend without Master (the demo, a browser-only drive, an older box).
   * The box decides on every call; this only says what to offer.
   */
  master = $state(this.adapter.isBox ? { may: false, on: false, until: null, needsPassword: true } : null);
  masterTimer = null;
  /** The person's own folder in My Drive ({ id, name }) on a box (shell.loadPeople). */
  myFolder = $state(null);
  /**
   * On a box with a storage root (lib/storage-root.js): { home, shared, private } ids. My
   * Drive's top is then the person's eight folders and Shared; null on a box without one.
   */
  files = $state(null);
  boxUrl = $state(this.adapter.isBox ? this.adapter.url : null); // null = not on a box
  isDemo = $state(!!this.adapter.isDemo); // true on /demo: fixed sample files, nothing saved
  connectOpen = $state(false);

  view = $state('drive');
  path = $state([{ id: 'root', name: 'My Drive' }]);
  items = $state([]);
  /** The storage meter, as the box last said it ({ used, quota }): quota is null for someone not an admin. */
  stats = $state(null);
  selected = new SvelteSet(); // reactive: add/delete/clear update the UI
  focusId = $state(null);
  selAnchor = null;
  viewMode = $state('grid'); // 'grid' | 'list' — density toggle (compact grid / comfortable list)
  sortKey = $state('name'); // 'name' | 'size' | 'modified'
  sortDir = $state(1); // 1 = ascending, -1 = descending
  query = $state('');
  renamingId = $state(null);
  previewId = $state(null);
  /** A line under "Results for": the box is still reading the drive, or there are more results than shown. */
  searchNote = $state('');
  searchAgain = null;
  /** The search box looks inside text files instead of at names. */
  searchInside = $state(false);
  /** What may be done in the open folder: its type (sealed, add, open) and what that allows. */
  rule = $state(OPEN_RULE);
  /** Picking several things by tapping (a phone has no Ctrl key): on after a long press. */
  selecting = $state(false);
  /** The "where to?" list for a move or a copy: { mode: 'move' | 'copy', ids }. */
  picker = $state(null);
  /** Copies the box is making or has just finished. */
  jobs = $state([]);
  jobsTimer = null;
  /** Uploads and downloads this device is doing or has done in this visit (transfers.js). */
  transfers = $state([]);
  /** A view is being read from the box; `loadingSlow` once that has taken long enough to say so. */
  loading = $state(false);
  loadingSlow = $state(false);
  loadingTimer = null;
  refreshRun = 0;
  /** The search on screen was begun from the folder tiles (setQuery). */
  searchedFromFolders = false;
  /** What is on screen now ({ view, path, query }), to return to when a load is cancelled. */
  shown = null;
  previewsStop = null;
  menu = $state(null); // { x, y, id } — context menu
  newMenuOpen = $state(false);
  /** The uploads-and-downloads drawer (TransfersPanel), from the top bar, in any section. */
  transfersOpen = $state(false);
  toasts = $state([]);
  dragDepth = $state(0);
  slideDir = $state(1); // folder drill direction for transitions
  columnsProvider = null; // set by FileBrowser: () => visible columns
  // This computer: { vault, separator, drives, gone, at } from the box, or null when this
  // backend has no computer to show (a browser-only drive) or the box does not allow it.
  computer = $state(null);
  computerOff = $state(''); // why not, in words, when the box said no
  testing = $state(null); // "<drive path>|write" or "|read" while a speed test runs
  // A cloud bucket: { connected, endpoint, bucket, publicUrl, keyId, quota } from the box, or
  // null when this backend has none to offer (a browser-only drive, the demo).
  bucket = $state(null);
  uploading = $state(0); // files on their way to the bucket right now

  get cwd() {
    return this.path[this.path.length - 1];
  }

  get isTrash() {
    return this.view === 'trash';
  }

  get inFolders() {
    return this.view === 'drive' && this.path[0]?.id === 'core:';
  }

  get atFolders() {
    return this.inFolders && this.path.length === 1;
  }

  get coreFiles() {
    return this.inFolders && !!this.adapter.isBox;
  }

  /** In Locked: the Owner's encrypted folder (components/LockedView.svelte), which keeps its own trail. */
  get atLocked() {
    return this.view === 'locked';
  }

  showFolders() {
    this.cancelLoad();
    this.view = 'drive';
    this.path = [{ id: 'core:', name: 'Storage' }];
    this.items = [];
    this.query = '';
    this.newMenuOpen = false;
    this.clearSelection();
    return this.refresh();
  }

  async openCategory(name) {
    let id = 'core:' + name;
    if (!this.adapter.isBox) {
      const folder = categoryFolder(await this.adapter.listChildren('root'), name);
      if (folder) id = folder.id;
      else if (!SHOWCASE) id = (await this.adapter.createFolder(name, 'root')).id;
    }
    if (this.atFolders) await this.openNode({ id, name, kind: 'folder' });
  }

  /** My Drive's trail down to the person's own folder. */
  homeTrail() {
    // Held to a list of places: the first of them is the top, and there is nothing above it.
    if (this.places) return [this.places[0] ? { id: this.places[0].id, name: this.places[0].name } : { id: 'root', name: 'My Drive' }];
    const top = { id: 'root', name: 'My Drive' };
    return this.adapter.isBox && this.myFolder ? [top, this.myFolder] : [top];
  }

  /** This device may open the box's administrative storage now. */
  get adminStorage() {
    return this.master ? !!this.master.on : !this.member;
  }

  /** A view with folders to walk through: My Drive, This computer, or the bucket. */
  get browsing() {
    return this.view === 'drive' || this.view === 'computer' || this.view === 'bucket';
  }

  /** In the bucket view with no bucket connected: the page that asks for one. */
  get atBucketDoor() {
    return this.view === 'bucket' && !this.bucket?.connected;
  }

  /** On the drive list at the top of This computer. */
  get atComputerTop() {
    return this.view === 'computer' && this.cwd.id === HOST_ROOT;
  }

  /** The "../" tile: at the top of My Drive (up into the computer) and in any computer folder. */
  get canClimb() {
    if (this.query) return false;
    if (this.view === 'drive') return !this.inFolders && this.path.length === 1 && !!this.computer;
    if (this.view === 'bucket') return this.path.length > 1;
    return this.view === 'computer' && this.cwd.id !== HOST_ROOT;
  }

  /** Where "../" leads, by name. */
  get climbName() {
    if (this.view === 'drive') {
      const up = this.computer ? hostTrail(hostParent(this.computer.vault)) : [];
      return up.length ? up[up.length - 1].name : COMPUTER_NAME;
    }
    return this.path.length > 1 ? this.path[this.path.length - 2].name : '';
  }

  /** "Recycle Bin" on Windows, "bin" elsewhere. */
  get binName() {
    return this.computer?.separator === '/' ? 'the bin' : 'the Recycle Bin';
  }

  /** Boot: restore session prefs, then load the current view. */
  async init() {
    try {
      await this.start();
    } finally {
      this.booted = true;
    }
  }

  async start() {
    whenSignedOut((message, why) => this.lostSession(message, why));
    this.sayNotice();
    if (!this.isDemo) upgradeKnownBoxes();
    const prefs = readPrefs();
    if (SORT_KEYS.includes(prefs.sortKey)) this.sortKey = prefs.sortKey;
    if (prefs.sortDir === 1 || prefs.sortDir === -1) this.sortDir = prefs.sortDir;
    // This visit's choice wins; otherwise Settings > Storage > Show files as.
    this.viewMode = prefs.viewMode === 'grid' || prefs.viewMode === 'list' ? prefs.viewMode : devicePrefs.get('storage.fileView');
    const link = takeConnectLink();
    if (link) {
      try {
        await this.connect(link.url, link.token);
        return;
      } catch (err) {
        this.toast(err?.message || GENERIC_ERROR);
      }
    }
    if (await this.connectLocalBox()) return;
    // A box remembered by an older version of the app, with its token: traded for a session
    // of this device's own, so the token is no longer kept here.
    if (this.adapter.isBox && !this.adapter.session && !this.adapter.cookie) {
      try {
        await this.connect(this.adapter.url, this.adapter.token, { quiet: true });
        return;
      } catch {
        /* not answering now: the next start tries again */
      }
    }
    this.loadComputer();
    this.loadBucket();
    try {
      await this.refresh();
    } catch (err) {
      this.toast(err?.message || GENERIC_ERROR);
    }
  }

  /** What the page was asked to say when it started again (see wipe). */
  sayNotice() {
    try {
      const notice = sessionStorage.getItem(NOTICE_KEY);
      if (!notice) return;
      sessionStorage.removeItem(NOTICE_KEY);
      this.toast(notice);
    } catch {
      /* storage blocked: nothing to say */
    }
  }

  /**
   * In the desktop app: sign in again to the box the app runs on this computer, when that is
   * the box this device already remembers. A device that remembers no box opens on Welcome,
   * as castle.dogs.red does (sign in with a Castle account); the box on this computer is then
   * reached through the Local box emergency sign-in, and Automation Stable runs machines on it
   * from inside any castle. Skipped on /demo, in a browser, and for any other remembered box.
   * @returns {Promise<boolean>} true when it connected
   */
  async connectLocalBox() {
    if (this.isDemo || !isDesktopApp()) return false;
    const stop = await onTunnel(({ event }) => {
      if (event === 'login') this.toast('Sign this computer in to Tailscale in the page that just opened. Castle connects by itself when you are done.');
    }).catch(() => null);
    let box = null;
    try {
      box = await localBox();
      if (this.boxUrl !== box.url) return false;
      if (localStorage.getItem(STAY_OUT_KEY) === box.url || localStorage.getItem(WELCOME_KEY)) return false;
      await this.connect(box.url, box.token, { quiet: true });
      return true;
    } catch (err) {
      if (box?.tunnel && !box.token && err?.message === 'The box token is required') {
        // Through the tunnel the app holds no token: Tailscale vouches for this computer instead.
        try {
          await this.signInTailnet(box.url);
          return true;
        } catch (why) {
          this.toast(why?.message || GENERIC_ERROR);
          return false;
        }
      }
      const said = typeof err === 'string' ? err : err?.message || GENERIC_ERROR;
      // The phone app (and any build without the box in it) has no box of its own to start:
      // that is how it is made, not a problem to tell anyone about.
      if (!said.includes(NO_BOX_INSIDE)) this.toast(said);
      return false;
    } finally {
      stop?.();
    }
  }

  /**
   * The desktop app, after Sign out: signs in to the box on this computer again, which the
   * app can do without the token being typed. False when `url` is not that box.
   */
  async signInLocal(url) {
    if (this.isDemo || !isDesktopApp()) return false;
    try {
      const box = await localBox();
      if (box.url !== url) return false;
      await this.connect(box.url, box.token);
      return true;
    } catch {
      return false;
    }
  }

  /**
   * Signs in to a box as a person, with their name and password (castled/src/people.rs).
   * Throws with a message fit to show when they do not match.
   */
  async signInAs(url, name, password) {
    // The session this device had is being replaced on purpose: the adapter that holds it
    // must not read the change as a sign-out (box.js, stillHeld) and empty the page.
    this.adapter.guarded = false;
    const adapter = await signInPerson(url, name, password);
    if (this.isDemo) history.replaceState(null, '', '/');
    this.useAdapter(adapter);
    this.boxUrl = adapter.url;
    this.connectOpen = false;
    await this.refresh();
    this.toast(`Signed in as ${name}`);
  }

  /** Into the box at `url` over Tailscale, nothing typed (box.js, signInByTailnet). Throws with a message fit to show. */
  async signInTailnet(url) {
    this.adapter.guarded = false; // replaced on purpose, as in signInAs
    const adapter = await signInByTailnet(url);
    try {
      localStorage.removeItem(STAY_OUT_KEY);
      localStorage.removeItem(WELCOME_KEY);
    } catch {
      /* storage blocked */
    }
    if (this.isDemo) history.replaceState(null, '', '/');
    this.useAdapter(adapter);
    this.boxUrl = adapter.url;
    this.connectOpen = false;
    await this.refresh();
    this.toast('In over Tailscale');
  }

  /** Switch to a real box. Throws (with a message fit to show) if the address or token is wrong. */
  async connect(url, token, { quiet = false } = {}) {
    this.adapter.guarded = false; // replaced on purpose, as in signInAs
    const adapter = await connectBox(url, token);
    try {
      localStorage.removeItem(STAY_OUT_KEY); // connecting is the way back in after Sign out
      localStorage.removeItem(WELCOME_KEY);
    } catch {
      /* storage blocked */
    }
    // Connecting from /demo leaves the demo: a reload must not land back on sample files.
    if (this.isDemo) history.replaceState(null, '', '/');
    this.useAdapter(adapter);
    this.boxUrl = adapter.url;
    this.connectOpen = false;
    await this.refresh();
    if (!quiet) this.toast('Connected');
  }

  /**
   * Into a castle with a Castle account: lib/signin.js has been through castle.dogs.red and the
   * castle's public door, and hands over a session of this device's own there. What the
   * person may open comes from the box next (shell.loadPeople), and Storage opens then.
   * @param {{ url: string, session: string, castle: string, title?: string }} inside
   */
  async enterCastle(inside) {
    this.adapter.guarded = false; // replaced on purpose, as in signInAs
    const adapter = doorAdapter(inside);
    try {
      localStorage.removeItem(WELCOME_KEY);
    } catch {
      /* storage blocked */
    }
    if (this.isDemo) history.replaceState(null, '', '/');
    this.useAdapter(adapter);
    this.boxUrl = adapter.url;
    this.connectOpen = false;
    this.toast(`Welcome to ${inside.title || inside.castle || 'the castle'}`);
  }

  /**
   * Leaves a castle entered with a Castle account, staying signed in to the account: the
   * castle's box ends this device's session, and the Welcome screen shows the castles again.
   */
  async leaveCastle() {
    const { door: throughDoor, cookie } = this.adapter;
    if (!throughDoor) return;
    await this.adapter.signOut();
    this.stayAtWelcome();
    this.wipe(LEFT_CASTLE, { leaving: !!cookie });
  }

  /** The app stays on the Welcome screen at its next start (see WELCOME_KEY). */
  stayAtWelcome() {
    try {
      localStorage.setItem(WELCOME_KEY, '1');
      // The list of castles, not straight back into the one just left (lib/account.svelte.js).
      sessionStorage.setItem('castle-auto-enter', String(Date.now()));
    } catch {
      /* storage blocked: the desktop app goes back to its own box instead */
    }
  }

  /**
   * Switches between your own data and the sample data without reloading. Going live
   * returns to the box this device remembers, or in the desktop app to the box it runs.
   * In a browser the address follows (/demo), so a reload stays in the same mode.
   */
  async setDemo(on) {
    if (on === this.isDemo || SHOWCASE) return; // the showcase is only ever the demo
    if (!isDesktopApp()) history.replaceState(null, '', (on ? '/demo' : '/') + location.search);
    this.connectOpen = false;
    if (on) {
      this.useAdapter(fixedDemoAdapter());
      this.boxUrl = null;
    } else {
      const adapter = startingAdapter();
      this.useAdapter(adapter);
      this.boxUrl = adapter.isBox ? adapter.url : null;
      if (await this.connectLocalBox()) return;
    }
    try {
      await this.refresh();
    } catch (err) {
      this.toast(err?.message || GENERIC_ERROR);
    }
  }

  /**
   * Signs this device out of the box: the box ends the session (so nothing left on this
   * device opens it again), then the page starts again clean. The box stays in this
   * device's list by its address; connecting again needs the box token.
   */
  async signOut() {
    if (!this.adapter.isBox) return;
    const url = this.adapter.url;
    const throughDoor = !!this.adapter.door;
    // In a browser the adapter is already on its way to castle.dogs.red/account?out, where the
    // Castle account itself is signed out: nothing here may send the page anywhere else.
    const leaving = !!this.adapter.cookie;
    const heard = await this.adapter.signOut({ account: throughDoor });
    if (throughDoor) {
      // Came in with a Castle account: the account is signed out on this device too, so the
      // token castle.dogs.red gave it is ended, and the app is back at Welcome.
      await endAccount();
      this.stayAtWelcome();
    } else {
      this.stayOut(url);
    }
    this.wipe(heard ? SIGNED_OUT_HERE : SIGNED_OUT_UNHEARD, { leaving });
  }

  /** The desktop app does not sign in to its own box by itself after this (see STAY_OUT_KEY). */
  stayOut(url) {
    try {
      if (isDesktopApp()) localStorage.setItem(STAY_OUT_KEY, url);
    } catch {
      /* storage blocked: the app signs in to its own box again at the next start */
    }
  }

  /**
   * The box has ended this device's session (signed out from another device, a new box
   * token, unused too long), or this device no longer holds it. Everything shown goes.
   *
   * `expired`: the box said time alone ended it. Only then does a castle's door take this
   * device straight back in. Anything else (signed out from another device, the device or the
   * way in taken back, a box that does not say) is someone's decision, or may be, and the
   * person signs in again themselves.
   */
  lostSession(message, { expired = false } = {}) {
    if (this.wiping) return;
    if (this.adapter.isBox) {
      dropSession(this.adapter.url);
      if (this.adapter.door) {
        this.stayAtWelcome();
        // Still signed in to the Castle account: straight back in, with nothing to read.
        if (expired && markReenter(this.adapter.castle)) message = '';
      } else this.stayOut(this.adapter.url); // signed out from elsewhere stays signed out
    }
    this.wipe(message);
  }

  /**
   * Drops everything the page holds from the box and starts it again from nothing. A page
   * started again has nothing in memory to show; the one left behind is emptied first, so
   * even a browser that keeps it for Back or Forward has nothing in it.
   *
   * `leaving`: the browser is already on its way to another page (signing out of the Castle
   * account). Starting this one again would cancel that and leave the account signed in, so
   * the page is emptied and left alone, and nothing is kept to say to whoever comes next.
   */
  wipe(message, { leaving = false } = {}) {
    if (this.wiping) return;
    this.wiping = true;
    try {
      if (leaving) sessionStorage.removeItem(NOTICE_KEY);
      else sessionStorage.setItem(NOTICE_KEY, message);
    } catch {
      /* storage blocked: the page starts again without saying why */
    }
    alerts.stop();
    torrentNotices.stop();
    this.adapter.dispose?.();
    this.forget();
    this.path = [{ id: 'root', name: 'My Drive' }];
    this.previewId = null;
    if (typeof document !== 'undefined') document.body.replaceChildren();
    if (!leaving && typeof location !== 'undefined') location.replace(location.pathname);
  }

  /**
   * Whether this device still holds the session the page was opened with. Asked before
   * Back shows anything, so a session wiped from storage cannot be walked back into.
   * False (and the page starts again) when it does not.
   */
  checkSession() {
    if (this.wiping) return false;
    const adapter = this.adapter;
    if (!adapter.isBox || !adapter.guarded || adapter.stillHeld()) return true;
    this.lostSession(SIGNED_OUT_HERE);
    return false;
  }

  /**
   * Asks the box whether this device is still signed in: when the page is shown again
   * (Back or Forward to it, the app brought back) and when Back is pressed. A session the
   * box has ended signs out here (box.js, lost). Not answering is not signed out.
   */
  async verifySession({ now = false } = {}) {
    if (!this.checkSession()) return;
    const adapter = this.adapter;
    if (!adapter.isBox || !adapter.session) return;
    if (!now && Date.now() - (this.verifiedAt || 0) < RECHECK_MS) return;
    this.verifiedAt = Date.now();
    try {
      await adapter.sessionCheck();
    } catch {
      /* signed out is handled by the adapter; not answering is left alone */
    }
  }

  /** Shows one person's drive. Only the demo has more than one person so far. */
  async showDriveOf(person) {
    if (!this.isDemo) return;
    this.useAdapter(fixedDemoAdapter(person));
    await this.refresh();
  }

  /**
   * Nothing of one account is left for the next: what was listed, moved, measured, playing, or
   * kept to say about the box while it does not answer. Anything still on its way for the old
   * account is not taken in either (refresh counts its runs; the rest look at the adapter).
   */
  forget() {
    this.refreshRun++;
    this.previewsStop?.abort();
    this.previewsStop = null;
    clearTimeout(this.loadingTimer);
    this.loading = false;
    this.loadingSlow = false;
    clearTimeout(this.jobsTimer);
    this.jobsTimer = null;
    clearTimeout(this.searchAgain);
    this.searchNote = '';
    this.shown = null;
    this.picker = null;
    this.transfers = [];
    this.jobs = [];
    this.items = [];
    this.stats = null;
    this.myFolder = null;
    this.files = null;
    clearOutageCache();
    door.reset();
    music.stop();
  }

  useAdapter(adapter) {
    this.adapter.dispose?.();
    this.adapter = adapter;
    this.accountRun++;
    this.forget();
    this.isDemo = !!adapter.isDemo;
    this.view = 'drive';
    this.path = [{ id: 'root', name: 'My Drive' }];
    this.query = '';
    this.previewId = null;
    this.computer = null;
    this.computerOff = '';
    this.bucket = null;
    this.places = null;
    // Another box, another person or nobody: Master starts off until that box says otherwise.
    this.takeMaster(adapter.isBox ? { may: false, on: false, until: null, needsPassword: true } : null);
    this.clearSelection();
    this.loadComputer();
    this.loadBucket();
  }

  /** Keeps what the box said about Master, and asks again when it turns itself off. */
  takeMaster(master) {
    clearTimeout(this.masterTimer);
    this.masterTimer = null;
    this.master = master;
    const left = master?.on && master.until ? master.until - Date.now() : 0;
    // setTimeout holds at most about 24 days; Master lasts hours.
    if (left > 0 && left < 2 ** 31) this.masterTimer = setTimeout(() => this.loadMaster(), left + 1000);
  }

  /** Asks the box about Master on this device, then shows or hides what goes with it. */
  async loadMaster() {
    const adapter = this.adapter;
    if (typeof adapter.master !== 'function') {
      this.takeMaster(null);
      return;
    }
    let next;
    try {
      next = await adapter.master();
    } catch {
      return; // not answering now: what is shown stays, and the box still decides each call
    }
    if (adapter !== this.adapter) return; // switched box while asking
    const was = !!this.master?.on;
    this.takeMaster(next);
    await this.masterChanged(was);
  }

  /**
   * Turns Master on (with the person's own password) or off for this device. Throws with
   * words fit to show beside the form.
   */
  async setMaster(on, password = '') {
    if (SHOWCASE) throw new Error(REFUSED);
    const adapter = this.adapter;
    const was = !!this.master?.on;
    const next = await adapter.masterSet(on, password);
    if (adapter !== this.adapter) return;
    this.takeMaster(next);
    await this.masterChanged(was);
    this.toast(next.on ? 'Master is on for this device' : 'Master is off');
  }

  /** After Master went on or off: the drives and the bucket come or go, and the open folder is read again. */
  async masterChanged(was) {
    const on = !!this.master?.on;
    if (!on && (this.view === 'computer' || this.view === 'bucket')) {
      this.view = 'drive';
      this.path = this.homeTrail();
      this.clearSelection();
    }
    await Promise.all([this.loadComputer(), this.loadBucket()]);
    if (on === was) return;
    try {
      // In My Drive the folder that was open may be one Master showed: back to the top.
      if (!on && this.view === 'drive' && !this.inFolders && this.path.length > 1) this.path = this.homeTrail();
      await this.refresh();
    } catch (err) {
      this.toast(err?.message || GENERIC_ERROR);
    }
  }

  savePrefs() {
    writePrefs({ sortKey: this.sortKey, sortDir: this.sortDir, viewMode: this.viewMode });
  }

  /** Sort control: name → size → modified, ascending + descending. */
  cycleSortKey() {
    this.sortKey = SORT_KEYS[(SORT_KEYS.indexOf(this.sortKey) + 1) % SORT_KEYS.length];
    this.savePrefs();
    this.resort();
  }

  toggleSortDir() {
    this.sortDir = -this.sortDir;
    this.savePrefs();
    this.resort();
  }

  /** Density toggle: compact grid ↔ comfortable list. */
  setViewMode(mode) {
    if (mode !== 'grid' && mode !== 'list') return;
    this.viewMode = mode;
    this.savePrefs();
  }

  /** Re-run the current item order after a sort/direction change (no fetch). */
  resort() {
    // bind: sort calls the comparison bare, and without its store it throws on the first pair,
    // which is why changing the sort used to do nothing until the folder was opened again.
    this.items = [...this.items].sort(this.compareNodes.bind(this));
    const ids = new Set(this.items.map((i) => i.id));
    for (const id of [...this.selected]) if (!ids.has(id)) this.selected.delete(id);
    if (this.focusId && !ids.has(this.focusId)) this.focusId = null;
    if (this.renamingId && !ids.has(this.renamingId)) this.renamingId = null;
  }

  compareNodes(a, b) {
    if (this.view === 'recent') return b.modified - a.modified;
    // Shared, in one place: the shared folder, the spaces, the links, then the rest.
    if (this.view === 'shared' && sharedRank(a) !== sharedRank(b)) return sharedRank(a) - sharedRank(b);
    // My Drive's top under a storage root: the eight folders and Shared keep their own order.
    const ra = tileRank(a);
    const rb = tileRank(b);
    if (ra >= 0 || rb >= 0) return ra < 0 ? 1 : rb < 0 ? -1 : ra - rb;
    // System files sits first at the top of its folder, apart from everything that is theirs.
    if (!!a.group !== !!b.group) return a.group ? -1 : 1;
    // Starred things come first in their folder, whatever the sort.
    if (!!a.starred !== !!b.starred) return a.starred ? -1 : 1;
    const dir = this.sortDir;
    if (this.sortKey === 'name') {
      if (a.kind !== b.kind) return a.kind === 'folder' ? -1 : 1;
      return dir * a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
    }
    if (this.sortKey === 'size') {
      const sa = a.kind === 'folder' ? -1 : a.size || 0;
      const sb = b.kind === 'folder' ? -1 : b.size || 0;
      if (sa !== sb) return dir * (sa - sb);
      return a.name.localeCompare(b.name, undefined, { sensitivity: 'base' });
    }
    // modified
    if (a.modified !== b.modified) return dir * (a.modified - b.modified);
    if (a.kind !== b.kind) return a.kind === 'folder' ? -1 : 1;
    return 0;
  }

  /**
   * Reads what the open view should show. Only the newest call counts: opening another
   * folder, going back or cancelling abandons one that is still waiting on the box, so a
   * slow folder never holds the screen. Pictures are fetched after the files are shown.
   */
  async refresh() {
    const run = ++this.refreshRun;
    this.previewsStop?.abort();
    this.loading = true;
    // Shown only for a wait a person would notice, so a fast folder does not flash it.
    clearTimeout(this.loadingTimer);
    this.loadingTimer = setTimeout(() => {
      if (run === this.refreshRun && this.loading) this.loadingSlow = true;
    }, LOADING_SHOWN_AFTER_MS);
    let items;
    let rule = OPEN_RULE;
    try {
      [items, rule] = await Promise.all([this.readView(), this.readRule()]);
    } finally {
      if (run === this.refreshRun) {
        this.loading = false;
        this.loadingSlow = false;
        clearTimeout(this.loadingTimer);
      }
    }
    if (run !== this.refreshRun) return;
    items.sort(this.compareNodes.bind(this));
    this.items = items;
    this.rule = rule;
    this.shown = { view: this.view, path: this.path, query: this.query };
    // drop selection/focus for nodes that vanished
    const ids = new Set(items.map((i) => i.id));
    for (const id of [...this.selected]) if (!ids.has(id)) this.selected.delete(id);
    if (this.focusId && !ids.has(this.focusId)) this.focusId = null;
    if (this.renamingId && !ids.has(this.renamingId)) this.renamingId = null;
    this.startPreviews();
  }

  /** Fills in thumbnails and text previews one by one, until the view changes. */
  startPreviews() {
    if (typeof this.adapter.loadPreviews !== 'function') return;
    const stop = new AbortController();
    this.previewsStop = stop;
    this.adapter.loadPreviews(
      this.items,
      (id, preview) => {
        const file = this.items.find((i) => i.id === id);
        if (file) Object.assign(file, preview);
      },
      stop.signal,
    );
  }

  /**
   * Gives up on a view that is still loading and goes back to what is on screen: the
   * Cancel beside the loading line, and Back while something is loading.
   */
  cancelLoad() {
    if (!this.loading) return false;
    this.refreshRun += 1;
    this.loading = false;
    this.loadingSlow = false;
    clearTimeout(this.loadingTimer);
    if (this.shown) {
      this.view = this.shown.view;
      this.path = this.shown.path;
      this.query = this.shown.query;
    }
    return true;
  }

  /** The open folder's type. A view that is not one folder (Recent, a search) leaves it to the box. */
  async readRule() {
    if (this.atFolders || this.atLocked) return { ...OPEN_RULE, add: false, change: false };
    if (this.view === 'computer' && isSystemGroup(this.cwd.id)) return SYSTEM_RULE;
    if (!this.browsing || (!this.inFolders && this.query.trim()) || typeof this.adapter.folderRule !== 'function') return this.heldTo(OPEN_RULE);
    try {
      return this.heldTo(await this.adapter.folderRule(this.cwd.id));
    } catch {
      return this.heldTo(OPEN_RULE); // an older box knows no types: it allows what it always did
    }
  }

  /**
   * The folder's own rule, narrowed to what this person was given there: looking only in a
   * place shared to read, adding but not changing through the public door (lib/grants.js).
   * The box refuses the rest whatever the app offers; this keeps the buttons honest.
   */
  heldTo(rule) {
    if (!this.places || this.view !== 'drive') return rule;
    return ruleInPlace(rule, this.places, this.path[0]?.id);
  }

  /** New things may be put in the open folder. */
  get canAdd() {
    // Never from Locked: what is added there goes through its own page, encrypted. An upload
    // here would put it, readable, in whatever folder was open before.
    return !this.atFolders && !this.atLocked && !(this.inFolders && this.loading) && this.rule.add;
  }

  /**
   * What is in the open folder may be renamed, moved or removed, and nothing picked is a
   * folder with a type of its own (sealed, add only, system): those stay where they are.
   */
  get canChange() {
    return this.rule.change && !this.pickedKept;
  }

  /** A picked folder that has a type of its own, so it cannot be renamed, moved or removed. */
  get pickedKept() {
    const focused = this.coreFiles && !this.selected.size && this.focusId;
    if (!focused && !this.selected.size) return null;
    return this.items.find((n) => (this.selected.has(n.id) || n.id === focused) && (this.coreFiles || n.kind === 'folder') && n.rule && n.rule !== 'open') || null;
  }

  /** Why a change was not started, in the folder's own words. */
  whyNot() {
    if (this.rule.change && this.pickedKept) return this.pickedKept.rule === 'system' ? SYSTEM_SAYS : `${this.pickedKept.name} is ${this.pickedKept.rule === 'add' ? 'add only' : 'sealed'}: it stays where it is.`;
    return this.rule.rule === 'add' ? ADD_ONLY_SAYS : this.rule.rule === 'system' ? SYSTEM_SAYS : SEALED_SAYS;
  }

  async readView() {
    if (this.atFolders || this.atLocked) return [];
    if (this.inFolders) {
      const items = await this.adapter.listChildren(this.cwd.id);
      if (this.coreFiles && this.path.length === 2) distinguishNames(items);
      const q = this.query.trim().toLowerCase();
      return q ? items.filter((item) => item.name.toLowerCase().includes(q)) : items;
    }
    let items;
    if (this.view === 'computer') {
      items = await this.listComputer();
    } else if (this.view === 'bucket') {
      items = await this.listBucket();
    } else if (this.query.trim() && this.searchInside && typeof this.adapter.searchText === 'function') {
      items = await this.searchText(() => this.adapter.searchText(this.query.trim()));
    } else if (this.query.trim()) {
      items = await this.adapter.search(this.query);
    } else if (this.view === 'drive') {
      items = await this.adapter.listChildren(this.cwd.id).catch((err) => {
        if (notMadeYet(err, this.cwd.id, this.myFolder)) return [];
        throw err;
      });
    } else if (this.view === 'shared') {
      items = await this.sharedView();
    } else if (this.view === 'recent') {
      items = await this.adapter.recent(20);
    } else if (this.view === 'starred') {
      items = await this.starredItems();
    } else if (this.view === 'trash') {
      items = (await this.adapter.all()).filter((n) => n.trashed);
    }
    return items;
  }

  /**
   * Shared, in one place: the castle's shared folder, the shared spaces this person is in,
   * and what they shared by link (storage-root.js sharedItems). Only what the box lets them
   * open is in `all()`, so nothing of a space they are not in can show.
   */
  async sharedView() {
    const adapter = this.adapter;
    const [nodes, links, spaces] = await Promise.all([
      adapter.all(),
      typeof adapter.shares === 'function' ? adapter.shares().catch(() => []) : [],
      this.files ? this.files.spaces || [] : this.spacesOf(adapter),
    ]);
    if (adapter !== this.adapter) return [];
    const shared = this.files?.shared || (adapter.isBox ? 'Shared' : null);
    return sharedItems(nodes, { shared, spaces, links: (Array.isArray(links) ? links : []).map((l) => l?.id).filter((id) => typeof id === 'string') });
  }

  /** The shared spaces on a box without a storage root, from /spaces: [{ id: 'Spaces/<id>', name }]. */
  async spacesOf(adapter) {
    if (typeof adapter.spaces !== 'function') return [];
    try {
      const list = await adapter.spaces();
      return (Array.isArray(list) ? list : []).filter((s) => typeof s?.id === 'string').map((s) => ({ id: `Spaces/${s.id}`, name: s.name || s.id }));
    } catch {
      return [];
    }
  }

  /** What this person starred, from the box (each person's own, on every device), the
   *  computer's files included; a box too old to say gives the vault's from the whole tree. */
  async starredItems() {
    if (typeof this.adapter.starred === 'function') {
      try {
        return await this.adapter.starred();
      } catch {
        // an older box: no /starred yet
      }
    }
    return (await this.adapter.all()).filter((n) => n.starred && !n.trashed);
  }

  /** The open computer folder, filtered by the search box and the hidden-files setting. */
  async listComputer() {
    if (this.cwd.id === HOST_ROOT) {
      await this.loadComputer();
      return [];
    }
    const asked = this.query.trim();
    if (asked && this.searchInside && typeof this.adapter.hostSearchText === 'function') {
      const at = this.cwd.id;
      return this.searchText(() => this.adapter.hostSearchText(at, asked));
    }
    if (asked && typeof this.adapter.hostSearch === 'function') return this.searchComputer(asked);
    this.searchNote = '';
    // System files is gathered from the real folder above it: list that, keep its system folders.
    const inGroup = isSystemGroup(this.cwd.id);
    let items = await this.adapter.listChildren(inGroup ? groupParent(this.cwd.id) : this.cwd.id);
    if (inGroup) return systemOnly(items);
    items = gatherSystem(items, this.cwd.id);
    if (!devicePrefs.get('storage.showHidden')) items = items.filter((n) => n.group || !n.hidden);
    const q = asked.toLowerCase();
    return q ? items.filter((n) => n.name.toLowerCase().includes(q)) : items;
  }

  /**
   * The search box on a box's computer files looks through everything under the open folder,
   * however deep, not only the folder itself. The first search of a drive waits while the
   * box reads the drive's names; it is asked again every couple of seconds until it is ready.
   */
  async searchComputer(q) {
    const at = this.cwd.id;
    const found = await this.adapter.hostSearch(at, q);
    if (!found.ready) {
      this.searchNote = 'The box is reading every name on this drive. The first search of a drive takes a minute or two.';
      clearTimeout(this.searchAgain);
      this.searchAgain = setTimeout(() => {
        if (this.view === 'computer' && this.cwd.id === at && this.query.trim() === q) this.refresh();
      }, SEARCH_AGAIN_MS);
      return [];
    }
    this.searchNote = found.more ? 'Showing the closest 300. Add a word to narrow it down.' : '';
    return devicePrefs.get('storage.showHidden') ? found.results : found.results.filter((n) => !n.hidden);
  }

  /** A search inside files: its results, and a note when it stopped early or found nothing. */
  async searchText(ask) {
    const found = await ask();
    this.searchNote = insideNote(found);
    return found.results;
  }

  /** The search box can look inside files here (My Drive's views, or a computer folder). */
  get canSearchInside() {
    if (this.inFolders) return false;
    if (this.view === 'computer') return !this.atComputerTop && typeof this.adapter.hostSearchText === 'function';
    return this.view !== 'bucket' && this.view !== 'trash' && !this.atLocked && typeof this.adapter.searchText === 'function';
  }

  async setSearchInside(on) {
    this.searchInside = on;
    this.searchNote = '';
    await this.refresh();
  }

  /** The open bucket folder, filtered by the search box. Nothing while no bucket is connected. */
  async listBucket() {
    if (!this.bucket?.connected) return [];
    const items = await this.adapter.listChildren(this.cwd.id);
    const q = this.query.trim().toLowerCase();
    return q ? items.filter((n) => n.name.toLowerCase().includes(q)) : items;
  }

  /** Asks the box whether it has a bucket. Leaves `bucket` null when this backend has none to offer. */
  async loadBucket() {
    const adapter = this.adapter;
    if (!adapter.bucketStatus || !this.adminStorage) {
      this.bucket = null;
      return;
    }
    try {
      const status = await adapter.bucketStatus();
      if (adapter === this.adapter) this.bucket = status;
    } catch {
      if (adapter === this.adapter) this.bucket = null; // an older box: no bucket view
    }
  }

  /** Connects a bucket. Throws with words fit to show beside the form. */
  async connectBucket(details) {
    if (SHOWCASE) throw new Error(REFUSED);
    this.bucket = await this.adapter.bucketConnect(details);
    this.path = bucketTrail('', this.bucket.bucket);
    await this.refresh();
    this.toast('Bucket connected');
  }

  /** The box forgets the bucket's keys; the files in it stay where they are. */
  async disconnectBucket() {
    if (!(await ask(BUCKET_DISCONNECT, { yes: 'Disconnect' }))) return;
    this.bucket = await this.adapter.bucketDisconnect();
    this.path = bucketTrail('');
    this.clearSelection();
    await this.refresh();
    this.toast('Bucket disconnected');
  }

  /**
   * Asks the box about the computer's drives. Says so when a drive has just been plugged in.
   * Leaves `computer` null when this backend has none or the box does not allow it.
   */
  async loadComputer() {
    if (!this.adapter.hostDrives || !this.adminStorage) {
      this.computer = null;
      this.computerOff = '';
      return;
    }
    const adapter = this.adapter;
    try {
      const next = await adapter.hostDrives();
      if (adapter !== this.adapter) return; // switched box while asking
      const before = this.computer ? new Set(this.computer.drives.map((d) => d.key)) : null;
      if (before) {
        for (const drive of next.drives) {
          if (drive.removable && !before.has(drive.key)) this.toast(`${drive.name} plugged in`);
        }
      }
      this.computer = next;
      this.computerOff = '';
    } catch (err) {
      if (adapter !== this.adapter) return;
      this.computer = null;
      // Refused while this device thought Master was on: it ran out, or the Owner took it
      // back. The box is asked, and what goes with Master is put away without a word here.
      if (err?.status === 403 && this.master?.on) {
        this.computerOff = '';
        this.loadMaster();
        return;
      }
      this.computerOff = err?.message || GENERIC_ERROR;
    }
  }

  /** "../": from the top of My Drive into the folder the vault is in, then up and up. */
  async climb() {
    if (!this.canClimb) return;
    if (this.view === 'drive') {
      await this.openHost(hostParent(this.computer.vault), -1);
      return;
    }
    this.slideDir = -1;
    this.path = this.path.slice(0, -1);
    this.clearSelection();
    await this.refresh();
  }

  /** Opens a folder on the computer by its path; '' opens the drive list. */
  async openHost(path, dir = 1) {
    this.view = 'computer';
    this.query = '';
    this.slideDir = dir;
    this.path = hostTrail(path);
    this.clearSelection();
    await this.refresh();
  }

  /** Hides one of the eight folders from My Drive's top, or shows it again (storage-root.js). */
  async setFolderHidden(name, hidden) {
    if (!this.files || typeof this.adapter.hideFolder !== 'function') return;
    try {
      const got = await this.adapter.hideFolder(name, hidden);
      this.files = { ...this.files, hidden: cleanHidden(got?.hidden) };
      this.toast(hidden ? `${name} is hidden from My Drive. It is still there, and search still finds it` : `${name} is back in My Drive`);
    } catch (e) {
      this.toast(e?.message || 'That could not be changed');
    }
    await this.refresh();
  }

  /** The Owner marks a folder as a system folder for everyone (view only, under System files), or unmarks it. */
  async markSystem(node, on) {
    if (!isHostId(node?.id) || typeof this.adapter.hostSystemMark !== 'function') return;
    try {
      await this.adapter.hostSystemMark(hostPath(node.id), on);
      this.toast(on ? `${node.name} is a system folder now, for everyone` : `${node.name} is no longer a system folder`);
    } catch (e) {
      this.toast(e?.message || 'That could not be changed');
    }
    await this.refresh();
  }

  /** Opens the folder a file on the computer is in, with the file picked and in view (Theater's Show in Storage). */
  async revealHost(path) {
    await this.openHost(hostParent(path));
    const id = hostId(path);
    if (!this.items.some((i) => i.id === id)) return this.toast('That file is not in its folder any more');
    this.select(id);
    this.selAnchor = id;
    this.focusId = id;
    this.ensureVisible(id);
  }

  /** Times a drive. `write` false reads only, for a drive that cannot be written. */
  async speedTest(drive, write = true) {
    if (this.testing) return;
    this.testing = `${drive.path}|${write ? 'write' : 'read'}`;
    try {
      const result = await this.adapter.hostSpeedTest(drive.path, write);
      const read = `read ${result.readMbps} MB/s`;
      this.toast(result.writeMbps != null ? `${drive.name}: write ${result.writeMbps} MB/s, ${read}` : `${drive.name}: ${read}`);
      await this.loadComputer();
    } finally {
      this.testing = null;
    }
  }

  // ---------- navigation ----------
  async setView(v) {
    const deep = (v === 'computer' && !this.atComputerTop) || (v === 'bucket' && this.path.length > 1) || (v === 'drive' && (this.inFolders || this.path.length > this.homeTrail().length));
    if (this.view === v && !deep) return;
    this.view = v;
    this.slideDir = 1;
    if (v === 'drive') this.path = this.homeTrail();
    if (v === 'computer') this.path = hostTrail('');
    else if (v === 'bucket') this.path = bucketTrail('', this.bucket?.bucket || undefined);
    // Recent, Starred and the rest add new files to My Drive, never to a computer folder or a bucket.
    else if (isHostId(this.cwd.id) || isBucketId(this.cwd.id)) this.path = [{ id: 'root', name: 'My Drive' }];
    this.query = '';
    this.clearSelection();
    await this.refresh();
  }

  /**
   * Opens one of the places a held person was given (lib/grants.js storagePlaces): it is the
   * top of the trail, with nothing above it.
   */
  async openPlace(id) {
    const place = this.places?.find((p) => p.id === id);
    if (!place) return;
    this.view = 'drive';
    this.slideDir = 1;
    this.path = [{ id: place.id, name: place.name }];
    this.query = '';
    this.clearSelection();
    await this.refresh();
  }

  /**
   * Opens a folder that has its own row in the rail beside My Drive (the Private space, the
   * shared folder): My Drive, then it.
   */
  async openBeside(id, name) {
    if (!id) return;
    this.view = 'drive';
    this.slideDir = 1;
    this.path = [{ id: 'root', name: 'My Drive' }, { id, name }];
    this.query = '';
    this.clearSelection();
    await this.refresh();
  }

  async openNode(node) {
    if (!node) return;
    // A folder found by a search can be many levels down: open it by its whole path, so the
    // trail above the files shows where it is.
    if (node.kind === 'folder' && node.group) {
      this.view = 'computer';
      this.query = '';
      this.slideDir = 1;
      this.path = [...this.path, { id: node.id, name: node.name, group: true }];
      this.clearSelection();
      await this.refresh();
      return;
    }
    // From search or Starred: open a computer folder at its own place, trail and all.
    if (node.kind === 'folder' && isHostId(node.id) && (this.query.trim() || this.view === 'starred')) {
      await this.openHost(hostPath(node.id));
      return;
    }
    // The Shared tile at My Drive's top opens Shared, in one place (sharedView).
    if (node.kind === 'folder' && node.tile === 'shared' && this.view === 'drive' && this.path.length === 1 && !this.query.trim() && !this.places) {
      await this.setView('shared');
      return;
    }
    // From Shared: a vault folder (the shared folder, a space) opens under My Drive, not under the
    // trail of whatever was open before.
    if (node.kind === 'folder' && !isHostId(node.id) && !isBucketId(node.id) && this.view === 'shared' && !this.places) {
      await this.openBeside(node.id, node.name);
      return;
    }
    if (node.kind === 'folder') {
      this.view = isHostId(node.id) ? 'computer' : isBucketId(node.id) ? 'bucket' : 'drive';
      this.query = '';
      this.slideDir = 1;
      this.path = [...this.path, { id: node.id, name: node.name }];
      this.clearSelection();
      await this.refresh();
    } else {
      this.previewId = node.id;
    }
  }

  async goUp() {
    if (!this.browsing || this.query) return;
    if (this.path.length <= 1) {
      if (this.canClimb) await this.climb(); // Backspace at the top of My Drive is "../" too
      return;
    }
    this.slideDir = -1;
    this.path = this.path.slice(0, -1);
    this.clearSelection();
    await this.refresh();
  }

  async goToCrumb(i) {
    if (!this.browsing) return;
    this.slideDir = -1;
    this.path = this.path.slice(0, i + 1);
    this.query = '';
    this.clearSelection();
    await this.refresh();
  }

  // ---------- selection ----------
  select(id, additive = false, range = false) {
    if (range && this.selAnchor) {
      const ids = this.items.map((i) => i.id);
      const a = ids.indexOf(this.selAnchor);
      const b = ids.indexOf(id);
      if (a !== -1 && b !== -1) {
        const [lo, hi] = [Math.min(a, b), Math.max(a, b)];
        for (let k = lo; k <= hi; k++) this.selected.add(ids[k]);
      }
    } else if (additive) {
      this.selected.has(id) ? this.selected.delete(id) : this.selected.add(id);
    } else {
      this.selected.clear();
      this.selected.add(id);
    }
    this.focusId = id;
    if (!range) this.selAnchor = id;
  }

  selectAll() {
    this.selected.clear();
    for (const item of this.items) this.selected.add(item.id);
    if (this.items.length) this.focusId = this.items[0].id;
  }

  clearSelection() {
    this.selected.clear();
    this.focusId = null;
    this.selAnchor = null;
    this.selecting = false;
  }

  /** Starts picking by tapping, with `id` picked first: a long press on a phone. */
  startSelecting(id) {
    this.selecting = true;
    this.menu = null;
    if (id) {
      this.selected.add(id);
      this.focusId = id;
      this.selAnchor = id;
    }
  }

  /** Moves focus through the files. Returns false at the edge (nothing that way), so
      focus can leave the grid for the rail, the bar or the "../" tile. */
  moveFocus(key, extend = false) {
    if (!this.items.length) return false;
    const ids = this.items.map((i) => i.id);
    let idx = ids.indexOf(this.focusId);
    if (idx === -1) idx = 0;
    const cols = this.viewMode === 'grid' ? (this.columnsProvider?.() || 4) : 1;
    const row = Math.floor(idx / cols);
    const lastRow = Math.floor((ids.length - 1) / cols);
    if (key === 'ArrowRight') {
      if (cols === 1 || idx % cols === cols - 1 || idx === ids.length - 1) return false;
      idx += 1;
    } else if (key === 'ArrowLeft') {
      if (cols === 1 || idx % cols === 0) return false;
      idx -= 1;
    } else if (key === 'ArrowDown') {
      if (row === lastRow) return false;
      idx = Math.min(idx + cols, ids.length - 1);
    } else if (key === 'ArrowUp') {
      if (row === 0) return false;
      idx -= cols;
    } else return false;
    const id = ids[idx];
    if (extend) {
      if (!this.selAnchor) this.selAnchor = this.focusId || ids[0];
      this.select(id, false, true);
    } else {
      this.select(id);
    }
    this.focusId = id;
    this.ensureVisible(id);
    return true;
  }

  /** Auto-scroll the node into view and hand it DOM focus (roving tabindex). */
  ensureVisible(id) {
    const reveal = () => {
      const el = document.querySelector(`[data-node="${id}"]`);
      el?.scrollIntoView({ block: 'nearest' });
      if (document.activeElement?.closest?.('[data-kb]')) el?.focus({ preventScroll: true });
      return !!el;
    };
    // At once when the file is on screen, so a quick second key starts from it; a frame
    // later when it is still being drawn (just created, just uploaded).
    if (!reveal()) requestAnimationFrame(reveal);
  }

  /** Type-ahead: jump to the first node matching the typed prefix (Drive behavior).
      A fast repeated single char cycles through its matches. */
  jumpToPrefix(char) {
    if (!this.items.length || char.length !== 1) return;
    const now = Date.now();
    if (now - (this.typeAt || 0) > 900) this.typeBuffer = '';
    this.typeAt = now;
    const c = char.toLowerCase();
    this.typeBuffer = (this.typeBuffer || '') + c;
    if (this.typeBuffer.length > 24) this.typeBuffer = c;
    const buf = this.typeBuffer;

    let target = null;
    if (buf.length === 1) {
      // cycle through matches on repeat
      const matches = this.items.filter((n) => n.name.toLowerCase().startsWith(buf));
      if (matches.length) {
        const ids = matches.map((m) => m.id);
        const cur = ids.indexOf(this.focusId);
        target = matches[(cur + 1) % matches.length];
      }
    } else {
      target = this.items.find((n) => n.name.toLowerCase().startsWith(buf)) || null;
    }
    if (target) {
      this.select(target.id);
      this.ensureVisible(target.id);
    }
  }

  activateFocus() {
    const node = this.items.find((i) => i.id === this.focusId);
    if (node) this.openNode(node);
  }

  // ---------- mutations (all instant-feeling) ----------
  async newFolder() {
    if (this.atComputerTop) return this.toast('Open a drive first');
    if (this.atBucketDoor) return this.toast(NO_BUCKET);
    if (!this.canAdd) return this.toast(SEALED_SAYS);
    const node = await this.adapter.createFolder('New folder', this.cwd.id);
    this.query = '';
    await this.refresh();
    // appear + editable in the same beat
    this.select(node.id);
    this.renamingId = node.id;
  }

  startRename(id = this.focusId) {
    if (!id) return;
    this.menu = null;
    if (this.browsing && !this.canChange) return this.toast(this.whyNot());
    this.renamingId = id;
  }

  async commitRename(id, name) {
    if (this.renamingId !== id) return; // Enter then blur both commit: only the first one counts
    const clean = (name || '').trim();
    this.renamingId = null;
    if (!clean) { await this.refresh(); return; } // Esc/empty → keep old name
    const node = await this.adapter.get(id);
    if (node && node.name !== clean) {
      await this.adapter.rename(id, clean);
      this.toast('Renamed');
    }
    await this.refresh();
  }

  cancelRename() {
    this.renamingId = null;
  }

  targets() {
    // selection if the focused node is selected, else the focus alone
    if (this.selected.size) return [...this.selected];
    return this.focusId ? [this.focusId] : [];
  }

  async trashSelection() {
    const ids = this.targets();
    if (!ids.length) return;
    if (this.browsing && !this.canChange) return this.toast(this.whyNot());
    if (this.coreFiles || isBucketId(ids[0])) return this.deleteForeverSelection(); // a bucket has no trash
    for (const id of ids) await this.adapter.trash(id);
    this.clearSelection();
    this.menu = null;
    await this.refresh();
    const where = isHostId(ids[0]) ? this.binName : 'Trash';
    this.toast(ids.length > 1 ? `${ids.length} moved to ${where}` : `Moved to ${where}`);
  }

  async restoreSelection() {
    const ids = this.targets();
    if (!ids.length) return;
    for (const id of ids) await this.adapter.restore(id);
    this.clearSelection();
    this.menu = null;
    await this.refresh();
    this.toast('Restored');
  }

  async deleteForeverSelection() {
    const ids = this.targets();
    if (!ids.length) return;
    const inBucket = isBucketId(ids[0]);
    const one = inBucket ? BUCKET_DELETE_ONE : 'Delete this for good? This cannot be undone.';
    const question = ids.length > 1 ? `Delete ${ids.length} items for good? This cannot be undone.` : one;
    // What is in a bucket may be live on a website, so that delete is always asked about.
    if ((this.coreFiles || inBucket || devicePrefs.get('storage.confirmDelete')) && !(await ask(question, { yes: 'Delete forever', danger: true }))) return;
    for (const id of ids) await this.adapter.deleteForever(id);
    this.clearSelection();
    this.menu = null;
    await this.refresh();
    this.toast('Deleted forever');
  }

  async toggleStar(id = this.focusId) {
    if (!id) return;
    const node = await this.adapter.toggleStar(id);
    this.menu = null;
    await this.refresh();
    if (node) this.toast(node.starred ? 'Starred' : 'Unstarred');
  }

  /** Stars everything picked; when all of it is starred already, unstars it. */
  async starSelection() {
    const picked = this.items.filter((i) => this.targets().includes(i.id));
    if (!picked.length) return;
    const allStarred = picked.every((i) => i.starred);
    for (const item of picked) {
      if (!!item.starred === allStarred) await this.adapter.toggleStar(item.id);
    }
    this.menu = null;
    await this.refresh();
    this.toast(allStarred ? 'Unstarred' : picked.length > 1 ? `${picked.length} starred` : 'Starred');
  }

  async moveSelection(targetFolderId) {
    const ids = this.targets();
    if (!ids.length) return;
    for (const id of ids) await this.adapter.move(id, targetFolderId);
    this.clearSelection();
    await this.refresh();
    this.toast(ids.length > 1 ? `${ids.length} moved` : 'Moved');
  }

  /** Opens the "where to?" list for what is picked. */
  openPicker(mode) {
    const ids = this.targets();
    this.menu = null;
    if (!ids.length) return;
    if (mode === 'move' && this.browsing && !this.canChange) return this.toast(this.whyNot());
    this.picker = { mode, ids };
  }

  /** The folder chosen in the "where to?" list. */
  async pickedFolder(targetFolderId) {
    const mode = this.picker?.mode;
    const onpick = this.picker?.onpick;
    this.picker = null;
    // Something else asked where (Links and Downloads: where a download goes).
    if (onpick) return onpick(targetFolderId);
    if (mode === 'move') await this.moveSelection(targetFolderId);
    else if (mode === 'copy') await this.copySelection(targetFolderId);
  }

  /** Starts a copy on the box and follows it until it ends. */
  async copySelection(targetFolderId) {
    const ids = this.targets();
    if (!ids.length) return;
    let job;
    try {
      job = await this.adapter.copy(ids, targetFolderId);
    } catch (err) {
      // Out of your private space the copy is not encrypted: the box waits for a yes.
      if (!err?.body?.unseal) throw err;
      if (!(await ask(UNSEAL_QUESTION(ids.length), { yes: 'Copy it out' }))) return;
      job = await this.adapter.copy(ids, targetFolderId, { unseal: true });
    }
    this.clearSelection();
    this.jobs = [job, ...this.jobs.filter((j) => j.id !== job.id)];
    this.toast(ids.length > 1 ? `Copying ${ids.length} items` : 'Copying');
    this.followJobs();
  }

  /**
   * Converts a video into a kept copy that plays here, on command only (never while
   * playing). `target` is a Storage id (vault or computer) or { host: path } from Theater.
   */
  async convert(target, quality = '720') {
    this.menu = null;
    if (typeof this.adapter.convert !== 'function') return this.toast('Converting needs a Castle box');
    const which = typeof target === 'string' ? (isHostId(target) ? { host: hostPath(target) } : { id: target }) : target;
    try {
      const job = await this.adapter.convert(which, quality);
      this.jobs = [job, ...this.jobs.filter((j) => j.id !== job.id)];
      this.toast(`Converting ${job.name}: it will be saved as ${job.to}`);
      this.followJobs();
    } catch (err) {
      this.toast(err?.message || 'That file could not be converted');
    }
  }

  /** Asks the box about its copies and conversions once a second, only while one runs. */
  followJobs() {
    clearTimeout(this.jobsTimer);
    const adapter = this.adapter;
    this.jobsTimer = setTimeout(async () => {
      let jobs;
      try {
        jobs = await adapter.jobs();
      } catch {
        return; // the box went away: its copies are its own business now
      }
      if (adapter !== this.adapter) return; // another account now: not theirs to see
      const wasRunning = new Set(this.jobs.filter((j) => j.state === 'running').map((j) => j.id));
      this.jobs = jobs;
      for (const job of jobs) {
        if (!wasRunning.has(job.id) || job.state === 'running') continue;
        const converting = job.what === 'convert';
        if (job.state === 'done') this.toast(converting ? `Converted: ${job.to} is ready${job.replaces ? '. The original is in the bin' : ''}` : `Copied ${job.name} to ${job.to}`);
        else if (job.state === 'failed') this.toast(job.error || (converting ? 'The conversion failed' : 'The copy failed'));
        else this.toast(converting ? 'Conversion stopped' : 'Copy stopped');
        if (this.browsing) this.refresh().catch(() => {});
      }
      if (jobs.some((j) => j.state === 'running')) this.followJobs();
    }, JOBS_EVERY_MS);
  }

  /** Asks the box for its copies and conversions now (the Transfers section asks on its own beat). */
  async loadJobs() {
    const adapter = this.adapter;
    if (typeof adapter.jobs !== 'function') return;
    const jobs = await adapter.jobs();
    if (adapter === this.adapter) this.jobs = jobs;
  }

  /** Reads the storage meter. A box that does not answer leaves the last reading. */
  async loadStats() {
    const adapter = this.adapter;
    try {
      const stats = await adapter.stats();
      if (adapter === this.adapter) this.stats = stats;
    } catch {
      /* not answering now */
    }
  }

  /** Writes down transfers this device starts; answers their ids, in the same order. */
  trackTransfers(items) {
    const ids = items.map(() => uid());
    this.transfers = addTransfers(this.transfers, items.map((t, i) => ({ ...t, id: ids[i] })));
    return ids;
  }

  setTransfer(id, state, err) {
    this.transfers = updateTransfer(this.transfers, id, { state, error: err ? err.message || String(err) : '' });
  }

  /** A download, written down, with the adapter telling how it went. */
  trackedDownload(node) {
    const [id] = this.trackTransfers([{ kind: 'download', name: node.name, size: node.size || 0, to: 'This device' }]);
    let heard = false;
    const ok = this.adapter.download(node, (state, err) => {
      heard = true;
      this.setTransfer(id, state, err);
    });
    // A drive in this browser saves at once and says nothing; one with no bytes saves nothing.
    if (!heard) this.setTransfer(id, ok ? 'done' : 'stopped', ok ? null : new Error('There is nothing to save yet'));
    return ok;
  }

  clearTransfers() {
    this.transfers = clearEnded(this.transfers);
  }

  async stopJob(id) {
    try {
      await this.adapter.jobStop(id);
    } catch (err) {
      this.toast(err?.message || GENERIC_ERROR);
    }
  }

  /**
   * Saves what is picked to this device. Files come one by one, each as it is; with `zip`,
   * or when a folder is among them, everything comes as one zip. Downloads go straight to
   * the disk where the box can give a link (box.js, downloadLink).
   */
  async downloadSelection({ zip = false } = {}) {
    const picked = this.items.filter((i) => this.targets().includes(i.id));
    this.menu = null;
    if (!picked.length) return;
    const folders = picked.some((i) => i.kind === 'folder');
    if (!this.adapter.downloadLink) {
      const files = picked.filter((i) => i.kind === 'file');
      if (!files.length) return this.toast('A folder can be downloaded only from a box');
      for (const file of files) this.trackedDownload(file);
      return this.toast(files.length > 1 ? `Downloading ${files.length} files` : 'Downloading');
    }
    try {
      if (zip || folders) {
        const link = await this.adapter.downloadLink(picked.map((i) => i.id), { zip: true });
        this.adapter.saveLink(link);
        this.trackTransfers([{ kind: 'download', name: link.name, to: 'This device', state: 'handed' }]);
        return this.toast(`Downloading ${link.name}`);
      }
      for (const file of picked) this.trackedDownload(file);
      this.toast(picked.length > 1 ? `Downloading ${picked.length} files` : 'Downloading');
    } catch (err) {
      this.toast(err?.message || GENERIC_ERROR);
    }
  }

  /** Files from a file input: "Upload files" sends them as they are, "Upload folder" with their folders. */
  uploadFiles(fileList) {
    return this.uploadItems(fromPicked(fileList));
  }

  /** Where an upload would go now, as people read it ("Shared / Photos"), or '' when nowhere. */
  get uploadPlace() {
    if (!this.browsing || this.atComputerTop || this.atBucketDoor || !this.canAdd) return '';
    return this.path.map((p) => p.name).join(' / ');
  }

  /**
   * Sends files into the open folder, each into the folder it had under what was dropped or
   * picked (lib/dropped.js): those folders are made on the box first. The box never
   * overwrites: a folder or file whose name is taken gets a new one ("Trip (2)"). Everything
   * sent together is one batch, which the box's transfer history keeps together.
   */
  async uploadItems(items) {
    if (!items.length) return;
    if (this.atComputerTop) return this.toast('Open a drive first');
    if (this.atBucketDoor) return this.toast(NO_BUCKET);
    if (!this.canAdd) return this.toast(SEALED_SAYS);
    const adapter = this.adapter; // the rest of a batch never goes on into another account
    const base = this.cwd.id;
    const where = this.path.map((p) => p.name).join(' / ');
    const batch = items.length > 1 || items.some((i) => i.path.includes('/')) ? uid() : '';
    const name = batchName(items);
    // The folders first, each in the one above it, as the box named them.
    const folderIds = new Map([['', base]]);
    const folderNames = new Map([['', where]]);
    for (const dir of planFolders(items)) {
      const parent = folderOf(dir);
      try {
        const made = await adapter.createFolder(dir.slice(parent ? parent.length + 1 : 0), folderIds.get(parent));
        folderIds.set(dir, made.id);
        folderNames.set(dir, `${folderNames.get(parent)} / ${made.name}`);
      } catch (err) {
        throw new Error(`The folder ${dir} could not be made: ${err?.message || GENERIC_ERROR}`);
      }
      if (adapter !== this.adapter) return;
    }
    const files = items.filter((i) => i.file);
    // One call per folder; the transfer list hears about every file.
    const groups = new Map();
    for (const item of files) {
      const dir = folderOf(item.path);
      if (!groups.has(dir)) groups.set(dir, []);
      groups.get(dir).push(item.file);
    }
    const toBucket = isBucketId(base);
    if (toBucket) this.uploading += files.length;
    let made = [];
    try {
      for (const [dir, group] of groups) {
        const to = folderNames.get(dir) || 'Storage';
        const ids = this.trackTransfers(group.map((f) => ({ kind: 'upload', name: f.name || 'untitled', size: f.size || 0, to, batch, batchName: name })));
        try {
          const sent = await adapter.upload(group, folderIds.get(dir), { batch, batchName: name, onEach: (i, state, err) => this.setTransfer(ids[i], state, err) });
          made = made.concat(sent);
          if (adapter !== this.adapter) return;
          for (const id of ids) if (this.transfers.find((t) => t.id === id)?.state === 'waiting') this.setTransfer(id, 'done'); // a backend that does not report each file
        } catch (err) {
          // What was not reached is not sent; the one that failed says why on the Transfers page.
          for (const id of ids) {
            const t = this.transfers.find((x) => x.id === id);
            if (t?.state === 'waiting') this.setTransfer(id, 'stopped');
            else if (t?.state === 'running') this.setTransfer(id, 'failed', err);
          }
          throw err;
        }
      }
    } finally {
      if (toBucket) this.uploading = Math.max(0, this.uploading - files.length);
      if (adapter === this.adapter && this.cwd.id === base) await this.refresh().catch(() => {});
    }
    const folders = planFolders(items).filter((d) => !d.includes('/')).length;
    this.toast(folders ? `${name} uploaded (${made.length} ${made.length === 1 ? 'file' : 'files'})` : made.length > 1 ? `${made.length} uploaded` : 'Uploaded');
    if (made.length === 1 && !folders && this.cwd.id === base) this.select(made[0].id);
  }

  download(id = this.focusId) {
    const node = this.items.find((i) => i.id === id);
    if (!node) return;
    if (node.kind === 'folder') {
      if (!this.selected.has(node.id)) this.select(node.id);
      return this.downloadSelection({ zip: true });
    }
    const ok = this.trackedDownload(node);
    this.menu = null;
    this.toast(ok ? 'Downloading' : 'Demo file — no bytes yet');
  }

  // ---------- overlays ----------
  openMenu(x, y, id) {
    this.menu = { x, y, id, key: uid() };
    if (id && !this.selected.has(id)) this.select(id);
  }

  closeMenu() {
    this.menu = null;
  }

  closePreview() {
    this.previewId = null;
  }

  /** Something of the drive's own is open over the files: Connect, the menu, a preview, a rename, New. */
  get hasOverlay() {
    return !!(this.connectOpen || this.menu || this.previewId || this.renamingId || this.newMenuOpen || this.picker);
  }

  /** Esc priority: menu → preview → rename → new-menu → selection.
      Returns false when there was nothing to close or clear. */
  escape() {
    if (this.connectOpen) { this.connectOpen = false; return true; }
    if (this.picker) { this.picker = null; return true; }
    if (this.menu) { this.closeMenu(); return true; }
    if (this.previewId) { this.closePreview(); return true; }
    if (this.renamingId) { this.cancelRename(); return true; }
    if (this.newMenuOpen) { this.newMenuOpen = false; return true; }
    if (!this.selected.size && !this.focusId) return false;
    this.clearSelection();
    return true;
  }

  /**
   * A short note at the bottom; `ms` keeps it longer (a calendar reminder stays 12 s). One at a
   * time: a new note takes the place of the one showing, never stacks on it.
   */
  toast(msg, ms = 2600) {
    if (this.toasts.some((t) => t.msg === msg)) return;
    const id = uid();
    this.toasts = [{ id, msg }];
    setTimeout(() => {
      this.toasts = this.toasts.filter((t) => t.id !== id);
    }, ms);
  }

  async setQuery(q) {
    const before = this.query.trim();
    const now = q.trim();
    // The folder tiles hold no files of their own: a search from them looks through all of My
    // Drive, and clearing it goes back to the tiles.
    if (!before) this.searchedFromFolders = !!now && this.atFolders;
    if (now && this.atFolders) this.path = this.homeTrail();
    if (before && !now && this.searchedFromFolders) return this.showFolders();
    this.query = q;
    await this.refresh();
  }

  toggleViewMode() {
    this.setViewMode(this.viewMode === 'grid' ? 'list' : 'grid');
  }

  get previewNode() {
    return this.items.find((i) => i.id === this.previewId) || null;
  }
}

for (const name of GUARDED_ACTIONS) {
  const action = DriveStore.prototype[name];
  DriveStore.prototype[name] = async function (...args) {
    try {
      return await action.apply(this, args);
    } catch (err) {
      this.toast(err?.message || GENERIC_ERROR);
      try {
        await this.refresh();
      } catch {
        this.items = []; // the box is unreachable: show nothing, not stale files
      }
    }
  };
}

if (SHOWCASE) {
  for (const name of SHOWCASE_REFUSED) {
    DriveStore.prototype[name] = async function () {
      refused();
      return false;
    };
  }
}

export const store = new DriveStore();
onRefused((msg) => store.toast(msg));
