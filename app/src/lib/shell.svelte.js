// Shell state: which section is showing, who is using the app, and the two shell menus
// (the section wheel, top right; the people menu, top left).

import { store } from './store.svelte.js';
import { alerts } from './alerts.svelte.js';
import { stableWaiting } from './stable-waiting.svelte.js';
import { door } from './door.svelte.js';
import { torrentNotices } from './torrents.svelte.js';
import { SECTIONS, DEFAULT_SECTION, sectionById } from './sections.js';
import { DEMO_USERS, DEMO_PIN, OWNER, DemoArcade, DemoClones, DemoNetwork, DemoBox, DemoSecurity, DemoTheater } from './demo-shell.js';
import { DemoPresence } from './demo-presence.js';
import { DemoContacts } from './demo-contacts.js';
import { DemoCalendar } from './demo-calendar.js';
import { DemoComms } from './demo-comms.js';
import { DemoLinks } from './demo-links.js';
import { DemoPhoenix } from './demo-phoenix.js';
import { DemoWallet } from './demo-wallet.js';
import { prefs } from './prefs.svelte.js';
import { SHOWCASE, readOnly } from './showcase.js';

import { isDesktopApp, readBox } from './box.js';
import { AppWindow } from '@lucide/svelte';
import { isHeld, visibleSections, storagePlaces, cleanGrants, appKey } from './grants.js';
import { openLink, openOutside } from './outside.js';
import { cleanFiles, cleanSpaces } from './storage-root.js';
import { demoFiles } from './demo.js';
import { CLOUD_URL } from './cloud.js';

const SECTION_KEY = 'castle-section';
/** The box adapter whose box was last told this device's key (once per sign-in). */
let enrolled = null;
const WRONG_PIN = 'Wrong PIN';

/** The section an address names (/?section=security), or null. */
function linkedSection() {
  const linked = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('section');
  return SECTIONS.some((s) => s.id === linked) ? linked : null;
}

function readSection() {
  if (!SHOWCASE && isDesktopApp() && !readBox()) return 'home';
  // A link can name the section to open, e.g. /demo?section=security.
  const linked = typeof location === 'undefined' ? null : new URLSearchParams(location.search).get('section');
  if (SECTIONS.some((s) => s.id === linked)) return linked;
  if (linked === 'box') return 'home'; // Box moved into Home > Specs: old links still land there
  // Settings > Look and feel > Open Castle in: a named section wins over "where I left off".
  const start = prefs.get('look.startSection');
  if (SECTIONS.some((s) => s.id === start)) return start;
  try {
    const saved = sessionStorage.getItem(SECTION_KEY);
    return SECTIONS.some((s) => s.id === saved) ? saved : DEFAULT_SECTION;
  } catch {
    return DEFAULT_SECTION;
  }
}

/** Sections a member (not an admin) may open; the box refuses them the rest anyway. */
const MEMBER_SECTIONS = ['home', 'storage', 'transfers', 'calendar', 'wallet', 'settings'];
const TONES = ['chiral', 'bridge', 'violet', 'live'];
const ROLE_WORDS = { admin: 'Admin', member: 'Member' };

class Shell {
  section = $state(readSection());
  /** The people on the connected box, and who this device is signed in as (people.rs). */
  people = $state([]);
  me = $state(null);
  /** The box has said who this device is (loadPeople). Until then a box's device is treated as a member's. */
  peopleKnown = $state(false);
  /**
   * What this session may open, as the box says it (GET /me): { admin, door, grants, apps }.
   * null in the demo, with no box, and on a box from before permissions (then: admin or member).
   */
  access = $state(null);
  /** This session came through a castle's public door, with a Castle account. */
  viaDoor = $state(!!store.adapter.door);
  /** The section the address asked for, when it is not part of this person's access (App shows the page that says so). */
  refused = $state(null);
  wheelOpen = $state(false);
  userMenuOpen = $state(false);
  userId = $state(null); // null = the first person in `users`

  // Demo stand-ins, kept for the whole visit so a pretend launch survives a section change.
  // Each goes through readOnly: in the showcase build only their reads work (showcase.js
  // explains how to add a new one).
  demoArcade = readOnly(new DemoArcade());
  demoClones = readOnly(new DemoClones());
  demoNetwork = readOnly(new DemoNetwork());
  demoBox = readOnly(new DemoBox());
  demoSecurity = readOnly(new DemoSecurity());
  demoTheater = readOnly(new DemoTheater());
  demoPresence = readOnly(new DemoPresence());
  demoContacts = readOnly(new DemoContacts());
  demoCalendar = readOnly(new DemoCalendar());
  demoComms = readOnly(new DemoComms());
  demoLinks = readOnly(new DemoLinks());
  demoPhoenix = readOnly(new DemoPhoenix());
  demoWallet = readOnly(new DemoWallet());

  /**
   * What a section was opened to show, when another section sent the person there:
   * { section, ... } (Contacts sends { section: 'comms', contact }, Comms sends
   * { section: 'contacts', contactId } or { section: 'contacts', draft }; a phone's Share
   * sends { section: 'links', add }). The section
   * that reads it clears it.
   */
  focus = $state(null);

  /** People on this box: the demo's, the box's accounts, or the one owner of a box without them. */
  get users() {
    if (store.isDemo) return DEMO_USERS;
    // Through the public door the box names only the person signed in, never the others.
    if (!this.people.length && this.me && this.viaDoor) return [{ id: this.me.id, name: this.me.name || 'You', role: ROLE_WORDS.member || 'Member', tone: TONES[0], locked: false }];
    if (!this.people.length) return [OWNER];
    return this.people.map((p, i) => ({ id: p.id, name: p.name, role: ROLE_WORDS[p.role] || p.role, tone: TONES[i % TONES.length], locked: p.id !== this.me?.id }));
  }

  get user() {
    if (!store.isDemo && this.me) return this.users.find((u) => u.id === this.me.id) || this.users[0];
    return this.users.find((u) => u.id === this.userId) || this.users[0];
  }

  /**
   * An admin sees every section, at home and through castle.dogs.red alike. On a box from
   * before permissions: a member has Home, Storage, Transfers, Calendar, Wallet and Settings.
   */
  get isAdmin() {
    if (store.isDemo || !store.boxUrl) return true;
    if (!this.peopleKnown) return false;
    if (this.access) return !!this.access.admin;
    if (this.viaDoor) return false;
    return !this.me || this.me.role === 'admin'; // no me: a box from before accounts, all the owner's
  }

  /** Held to permissions: a member, or anyone through the public door (lib/grants.js). */
  get held() {
    if (store.isDemo || !store.boxUrl) return false;
    return isHeld(this.access) || (this.viaDoor && !this.access);
  }

  /**
   * The sections this person may open. Granted box apps live inside the single Apps section
   * rather than taking individual spokes on the wheel.
   */
  get sections() {
    if (this.held) {
      const base = visibleSections(SECTIONS, this.access || { door: true, grants: null }).filter((s) => s.id !== 'apps');
      return this.appTiles.length ? [...base, sectionById('apps')] : base;
    }
    if (this.isAdmin) return SECTIONS;
    const own = SECTIONS.filter((s) => MEMBER_SECTIONS.includes(s.id));
    return this.appTiles.length ? [...own, sectionById('apps')] : own;
  }

  /** The apps on the box this person may open, as entries for the wheel and Home. */
  get appTiles() {
    if (store.isDemo || !store.boxUrl) return [];
    return (this.access?.apps || [])
      .filter((a) => a && typeof a.id === 'string')
      .map((a) => {
        const waiting = !!a.sensitive && a.approved === false;
        return { id: appKey(a.id), key: '', label: a.title || a.id, tagline: waiting ? 'Waiting for approval at home' : 'An app on this castle', note: waiting ? 'Waiting for approval at home' : 'Opens in your browser', icon: AppWindow, app: a, waiting };
      });
  }

  /** The castle's name in its address (castle.dogs.red/<name>), when this session knows it. */
  get castleName() {
    return store.adapter.castle || this.access?.castle || door.status?.name || '';
  }

  /**
   * Opens an app on the box. Its path (`/apps/<id>/`) is under the castle's door, which lives
   * at castle.dogs.red/<castle>: in a browser already at that door it opens in this tab.
   * Anywhere else (the installed app, the private door at home) it opens at its public
   * address, castle.dogs.red/<castle>/apps/<id>/, in the browser: the door checks the person
   * there, and for a sensitive app the device too.
   */
  async openApp(app) {
    this.wheelOpen = false;
    const path = typeof app.path === 'string' && /^\/apps\/[a-z0-9-]{1,32}\/$/.test(app.path) ? app.path : `/apps/${encodeURIComponent(app.id)}/`;
    const atDoor = this.viaDoor && !isDesktopApp() && typeof location !== 'undefined' && !!store.boxUrl && location.href.startsWith(`${store.boxUrl}/`);
    if (atDoor) {
      location.assign(store.boxUrl + path);
      return;
    }
    const castle = this.castleName;
    // In over Tailscale (castle.dogs.red may be down): straight from the box at its own
    // address, where the box lets the Owner's own devices in (castled door/apps.rs, tailnet_proxy).
    if (castle && !this.viaDoor && /^https:\/\/[a-z0-9-]+\.[a-z0-9-]+\.ts\.net$/i.test(store.boxUrl || '')) {
      const at = `${store.boxUrl}/${encodeURIComponent(castle)}${path}`;
      if (!(await openLink(at))) store.toast(`Open ${at} in a browser`);
      return;
    }
    if (!castle) {
      store.toast(`${app.title || app.id} opens from your castle's address at castle.dogs.red, under /apps/${app.id}/`);
      return;
    }
    // The browser has a sign-in of its own, which ends after two hours unused: the app, signed
    // in through the door, hands this person's sign-in over so the app opens without asking.
    const handed = typeof store.adapter.handoff === 'function' ? await store.adapter.handoff(`/${castle}${path}`) : null;
    const opened = await openOutside(handed || `${CLOUD_URL}/${encodeURIComponent(castle)}${path}`);
    if (!opened) store.toast(`Open castle.dogs.red/${castle}${path} in a browser`);
    else if (app.sensitive && app.approved === false) store.toast(`${app.title || app.id} asks an admin at home to approve this device first.`);
  }

  /** Asks the box who this device is signed in as, and who else is on it. */
  async loadPeople() {
    const adapter = store.adapter;
    this.peopleKnown = false;
    this.viaDoor = !!adapter.door;
    this.refused = null;
    if (store.isDemo || typeof adapter.people !== 'function') {
      this.people = [];
      this.me = null;
      this.access = null;
      store.member = false;
      store.places = null;
      // The demo shows a storage root too (lib/demo.js), so its tiles can be seen without a box.
      store.files = store.isDemo ? cleanFiles(demoFiles(this.user)) : null;
      this.peopleKnown = true;
      return;
    }
    // What this session may open (the box decides; an older box has no such call), and who
    // is on the box.
    const [access, listed] = await Promise.all([
      typeof adapter.me === 'function' ? adapter.me().catch(() => undefined) : null,
      adapter.people().catch(() => null),
    ]);
    if (adapter !== store.adapter) return; // switched box while asking
    this.people = listed?.people || [];
    this.me = listed?.me || null;
    if (access && typeof access === 'object') {
      const person = access.person || (access.id ? { id: access.id, name: access.name, ...(access.handle ? { handle: access.handle } : {}) } : null);
      this.access = { admin: !!access.admin, door: !!access.door, grants: cleanGrants(access.grants), apps: Array.isArray(access.apps) ? access.apps : [], castle: typeof access.castle === 'string' ? access.castle : '', person };
      if (!this.me && person?.id) this.me = { id: person.id, name: person.name || '', role: access.admin ? 'admin' : 'member' };
    } else if (adapter.door) {
      // The door did not say (not answering just now): nothing is offered until it does.
      this.access = { admin: false, door: true, grants: cleanGrants(null), apps: [], castle: adapter.castle || '', person: null, unknown: access === undefined };
    } else {
      this.access = null;
    }
    this.peopleKnown = true;
    // On a private way in (the castle computer, Tailscale, at home) the Owner's device is
    // theirs through castle.dogs.red too: the box is told its key, once per sign-in.
    if (!adapter.door && typeof adapter.enrollDevice === 'function' && enrolled !== adapter) {
      enrolled = adapter;
      adapter.enrollDevice();
    }
    store.member = !this.isAdmin;
    // A box with a storage root (lib/storage-root.js): My Drive's top is the person's eight
    // folders and Shared, and their Private space has its own row.
    store.files = cleanFiles(access && typeof access === 'object' ? access.files : null);
    // Held to permissions: Storage shows the places that were given, and opens in the first.
    store.places = this.held ? storagePlaces(this.access?.grants, this.me?.id || '', store.files, cleanSpaces(access?.spaces)) : null;
    // Storage opens in the person's own folder (Documents, Music, Pictures, ...), not the vault's
    // top; with a storage root, My Drive's top is already theirs.
    store.myFolder = this.me && !store.isDemo && !this.held && !store.files ? { id: `People/${this.me.id}`, name: this.me.name || 'My files' } : null;
    alerts.follow(adapter, this.isAdmin);
    stableWaiting.follow(adapter, this.isAdmin);
    door.follow(this.isAdmin);
    torrentNotices.follow(adapter, this.isAdmin);
    // Master (store.master): whether this device may open the box's administrative storage.
    // It was off while nobody was known; the drives and the bucket follow what the box says now.
    await store.loadMaster();
    this.landOnAllowed();
    const opensElsewhere = store.places ? store.places.length > 0 : !!store.myFolder || !!store.files;
    if (opensElsewhere && store.view === 'drive' && !store.inFolders && store.path.length === 1) {
      store.path = store.homeTrail();
      try {
        await store.refresh();
      } catch (err) {
        store.toast(err?.message || 'Could not open your files');
      }
    }
  }

  /**
   * After the box has said what this person may open: a section that is not theirs is left.
   * One the address itself asked for (/?section=security) gets the page that says it is not
   * part of their access; anything else (where they were last time) just moves to the first
   * section that is.
   */
  landOnAllowed() {
    if (store.isDemo || !store.boxUrl) return;
    const open = this.sections.filter((s) => !s.app);
    if (open.some((s) => s.id === this.section)) return;
    if (linkedSection() === this.section) {
      this.refused = this.section;
      return;
    }
    const first = open[0];
    if (first) this.setSection(first.id);
  }

  setSection(id) {
    const found = this.sections.find((s) => s.id === id);
    if (!found) return;
    if (found.app) {
      this.openApp(found.app);
      return;
    }
    this.refused = null;
    this.section = id;
    try {
      sessionStorage.setItem(SECTION_KEY, id);
    } catch {
      /* storage blocked: the section just won't survive a reload */
    }
  }

  /** Back to Home from anywhere, closing whichever shell menu is open. */
  goHome() {
    this.wheelOpen = false;
    this.userMenuOpen = false;
    this.setSection(DEFAULT_SECTION);
  }

  /** Live or demo. People differ between the two, so the switch lands on the first one. */
  async setDemo(on) {
    if (SHOWCASE) return; // the showcase is only ever the demo
    this.userId = null;
    this.userMenuOpen = false;
    await store.setDemo(on);
    store.toast(on ? 'Demo: sample data, nothing is saved' : store.boxUrl ? 'Live: your box' : 'Live: no box connected');
  }

  /**
   * Switches person. A locked person needs their PIN; the demo's is DEMO_PIN.
   * @returns {string | null} an error to show, or null when the switch happened
   */
  async switchUser(id, pin = '') {
    const next = this.users.find((u) => u.id === id);
    if (!next) return null;
    if (next.locked && pin !== DEMO_PIN) return WRONG_PIN;
    this.userId = id;
    this.userMenuOpen = false;
    await store.showDriveOf(next);
    store.toast(`Signed in as ${next.name}`);
    return null;
  }

  /** Where Arcade reads from: the box, the demo, or nothing (no box connected). */
  get arcadeSource() {
    if (store.isDemo) return this.demoArcade;
    return store.boxUrl ? store.adapter : null; // boxUrl is reactive; the adapter object is not
  }

  /** Where Theater reads from, by the same rule. */
  get theaterSource() {
    if (store.isDemo) return this.demoTheater;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Network reads from, by the same rule. */
  get networkSource() {
    if (store.isDemo) return this.demoNetwork;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Security reads from, by the same rule. */
  get securitySource() {
    if (store.isDemo) return this.demoSecurity;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Security's Presence view reads its radar nodes from, by the same rule. */
  /** Where Contacts reads from, by the same rule. */
  get contactsSource() {
    if (store.isDemo) return this.demoContacts;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Calendar reads from, by the same rule. */
  get calendarSource() {
    if (store.isDemo) return this.demoCalendar;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Comms reads from, by the same rule. */
  get commsSource() {
    if (store.isDemo) return this.demoComms;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Links reads from, by the same rule. */
  get linksSource() {
    if (store.isDemo) return this.demoLinks;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Phoenix reads from, by the same rule. */
  get phoenixSource() {
    if (store.isDemo) return this.demoPhoenix;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Wallet reads from, by the same rule. The box opens only the signed-in person's own. */
  get walletSource() {
    if (store.isDemo) return this.demoWallet;
    return store.boxUrl ? store.adapter : null;
  }

  /** Opens a section to show something in it (see `focus`). */
  openWith(section, focus) {
    this.focus = { section, ...focus };
    this.wheelOpen = false;
    this.setSection(section);
  }

  get presenceSource() {
    if (store.isDemo) return this.demoPresence;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where box settings and box facts come from, by the same rule. */
  get boxSource() {
    if (store.isDemo) return this.demoBox;
    return store.boxUrl ? store.adapter : null;
  }

  /** Where Automation Stable reads from, by the same rule. */
  get clonesSource() {
    if (store.isDemo) return this.demoClones;
    return store.boxUrl ? store.adapter : null; // boxUrl is reactive; the adapter object is not
  }
}

export const shell = new Shell();
