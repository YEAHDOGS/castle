// The sections of Castle, in wheel order. Each one is its own interface.
// While the dial is open, a section's first letter turns to it (sections that share one
// take turns, alphabetically: lib/dial-keys.js), and the digits 1 to 9 open them in wheel
// order.

import { House, HardDrive, BrainCircuit, Gamepad2, Clapperboard, MessagesSquare, BookUser, Bookmark, Boxes, Flame, Globe, ShieldCheck, Settings, Wallet, ArrowUpDown, CalendarDays, UserPlus, LayoutGrid } from '@lucide/svelte';

export const SECTIONS = [
  { id: 'home', label: 'Home', tagline: 'The box at a glance', icon: House },
  { id: 'storage', label: 'Storage', tagline: 'Files, photos and backups', icon: HardDrive },
  { id: 'ai', label: 'AI', tagline: 'DOGS AI: images, video, audio and chat', icon: BrainCircuit },
  { id: 'arcade', label: 'Arcade', tagline: 'Your game library', icon: Gamepad2 },
  { id: 'theater', label: 'Theater', tagline: 'Films, shows, music and photos', icon: Clapperboard },
  { id: 'comms', label: 'Comms', tagline: 'Texts, calls, email and chats, kept', icon: MessagesSquare },
  { id: 'contacts', label: 'Contacts', tagline: 'Everyone you know, backed up', icon: BookUser },
  { id: 'wallet', label: 'Wallet', tagline: 'Cards, keys, accounts and receipts', icon: Wallet },
  { id: 'links', label: 'Links and Downloads', tagline: 'Downloads to the box, links for later, saved pages', icon: Bookmark },
  // Was "Clones". The id stays `clones`: it is in saved settings, links and the box's own routes.
  { id: 'clones', label: 'Automation Stable', tagline: 'Machines, docked phones and automations', icon: Boxes },
  { id: 'phoenix', label: 'Phoenix', tagline: 'Free up space, set up a fresh PC', icon: Flame },
  { id: 'network', label: 'Network', tagline: 'Live traffic, speed and your provider', icon: Globe },
  // After the first nine, so the digit keys 1 to 9 still open what they always did.
  { id: 'transfers', label: 'Transfers', tagline: 'Uploads, downloads, copies and the disks right now', icon: ArrowUpDown },
  { id: 'calendar', label: 'Calendar', tagline: 'Your events and what is on next', icon: CalendarDays },
  { id: 'apps', label: 'Apps', tagline: 'Apps running on this castle', icon: LayoutGrid },
  { id: 'invites', label: 'Invites', tagline: 'Invite links, permissions and join requests', icon: UserPlus, adminOnly: true },
  { id: 'security', label: 'Security', tagline: 'Checks, the activity record and audits', icon: ShieldCheck },
  { id: 'settings', label: 'Settings', tagline: 'Connections and everything configurable', icon: Settings },
];

export const DEFAULT_SECTION = 'home';

export const sectionById = (id) => SECTIONS.find((s) => s.id === id) || SECTIONS[0];
