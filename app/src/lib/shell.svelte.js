// Shell state: which section is showing, who is using the app, and the two shell menus
// (the section wheel, top right; the people menu, top left).

import { store } from './store.svelte.js';
import { alerts } from './alerts.svelte.js';
import { door } from './door.svelte.js';
import { torrentNotices } from './torrents.svelte.js';
import { SECTIONS, DEFAULT_SECTION } from './sections.js';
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

const SECTION_KEY = 'castle-section';
const WRONG_PIN = 'Wrong PIN';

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
    if (!this.people.length) return [OWNER];
    return this.people.map((p, i) => ({ id: p.id, name: p.name, role: ROLE_WORDS[p.role] || p.role, tone: TONES[i % TONES.length], locked: p.id !== this.me?.id }));
  }

  get user() {
    if (!store.isDemo && this.me) return this.users.find((u) => u.id === this.me.id) || this.users[0];
    return this.users.find((u) => u.id === this.userId) || this.users[0];
  }

  /** An admin sees every section; a member Home, Storage, Transfers, Calendar, Wallet and Settings. */
  get isAdmin() {
    if (store.isDemo || !store.boxUrl) return true;
    if (!this.peopleKnown) return false;
    return !this.me || this.me.role === 'admin'; // no me: a box from before accounts, all the owner's
  }

  get sections() {
    return this.isAdmin ? SECTIONS : SECTIONS.filter((s) => MEMBER_SECTIONS.includes(s.id));
  }

  /** Asks the box who this device is signed in as, and who else is on it. */
  async loadPeople() {
    const adapter = store.adapter;
    this.peopleKnown = false;
    if (store.isDemo || typeof adapter.people !== 'function') {
      this.people = [];
      this.me = null;
      store.member = false;
      this.peopleKnown = true;
      return;
    }
    try {
      const { me, people } = await adapter.people();
      this.people = people || [];
      this.me = me || null;
    } catch {
      // A box from before accounts: one owner.
      this.people = [];
      this.me = null;
    }
    this.peopleKnown = true;
    store.member = !this.isAdmin;
    // Storage opens in the person's own folder (Documents, Music, Pictures, ...), not the vault's top.
    store.myFolder = this.me && !store.isDemo ? { id: `People/${this.me.id}`, name: this.me.name || 'My files' } : null;
    alerts.follow(adapter, this.isAdmin);
    door.follow(this.isAdmin);
    torrentNotices.follow(adapter, this.isAdmin);
    // Master (store.master): whether this device may open the box's administrative storage.
    // It was off while nobody was known; the drives and the bucket follow what the box says now.
    await store.loadMaster();
    if (store.member && !this.sections.some((s) => s.id === this.section)) this.setSection('storage');
    if (store.myFolder && store.view === 'drive' && store.path.length === 1) {
      store.path = store.homeTrail();
      try {
        await store.refresh();
      } catch (err) {
        store.toast(err?.message || 'Could not open your files');
      }
    }
  }

  setSection(id) {
    if (!this.sections.some((s) => s.id === id)) return;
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
