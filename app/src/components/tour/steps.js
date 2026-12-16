// The tutorials: what each section's pop-ups say and what they point at, in the order they
// are stepped through. A section has four at most (MAX_STEPS in tour.svelte.js cuts a longer
// list short); a section with no entry has no tutorial.
//
//   id      names the step (keys its words as they change)
//   title   two or three words, set large
//   text    one or two short sentences. Few words: nobody reads walls of text.
//   demo    a sentence added to the text while sample data is showing (the demo, the showcase)
//   target  the data-tour attribute of the element it points at (set in the shell components).
//           A step with no target sits in the middle of the screen: it is about the whole thing.
//   or      a stand-in target when the first is not on screen (the rail is hidden on a phone;
//           Storage's bottom tabs and SectionFrame's chips stand in for it)
//   side    which side of the target the pop-up prefers (place.js moves it when there is no room)
//   at      where along the target's edge the tail lands, 0 to 1 (default: the middle)
//   go      (overview steps only) the section to open while this step shows
//
// Castle's voice: plain words, no exclamation marks. No real people's names.

const bar = (id, title, text, extra = {}) => ({ id, target: 'topbar', side: 'bottom', at: 0.3, title, text, ...extra });
const rail = (id, title, text, extra = {}) => ({ id, target: 'sidebar', or: 'tabs', side: 'right', at: 0.5, title, text, ...extra });
const mid = (id, title, text, extra = {}) => ({ id, title, text, ...extra });

export const TOURS = {
  home: [
    { id: 'castle', title: 'This is Castle', text: 'Your own home server. Files, films, messages and games live on a box in your house, not a company cloud.', demo: 'This is sample data and nothing is kept, so tap anything.' },
    { id: 'wheel', target: 'wheel', side: 'bottom', at: 0.5, title: 'Turn the wheel', text: 'Every section lives here. Tap the corner button and pick one.' },
    { id: 'tiles', target: 'tile-storage', side: 'bottom', at: 0.5, title: 'Tiles open sections', text: 'Each tile opens a section and says how it is doing right now.' },
    mid('hosting', 'You own the box', 'Castle runs on a computer at home. Phones, desktops and the website are just windows onto it.'),
  ],
  storage: [
    { id: 'folders', title: 'Start with a folder', text: 'Storage opens on big tiles: Documents, Music, Photos, Videos, Games and the rest. Each gathers files from every drive in the box.', demo: 'Sample files only: open anything.' },
    mid('shared', 'Shared is for everyone', 'Shared has its own colour. What you put there, everyone in the castle can see. Your own folders stay yours.'),
    mid('add', 'Add files', 'Drag files in, or tap New. On a phone, share to Castle. Uploads show in Transfers.'),
    bar('search-storage', 'Find it fast', 'Search, sort and switch between big tiles and a list, up here.'),
  ],
  theater: [
    rail('rail-theater', 'Your libraries', 'Films, shows, music and photos, from folders on the box. Pick a library here.'),
    mid('posters', 'Tap a poster', 'A film opens its details. A show or album opens its page. Then Play.'),
    mid('player', 'Watching and listening', 'Pause, skip ten seconds, subtitles and full screen in the player. Music keeps playing while you browse.'),
  ],
  comms: [
    bar('topbar-comms', 'Conversations', 'One person, one channel. Open one and read it like a phone.'),
    rail('rail-comms', 'Channels', 'Texts, calls, email, Discord and Messenger, kept on the box. Bring old ones in by uploading an export.'),
    mid('safe', 'Kept at home', 'Messages live on your box, off the phone that gets lost or replaced.'),
  ],
  clones: [
    rail('rail-clones', 'The Stable', 'Boxes, docked phones, deployments and automations. Pick a view here.'),
    mid('docked', 'Docked phones', 'Phones plugged into the box can run tasks for you. Watch or steer one from its screen.'),
    mid('automations', 'Automations', 'Saved steps the box runs on its machines and phones. Start one, watch it, read its results.'),
  ],
  links: [
    rail('rail-links', 'Saved and fetched', 'Downloads, links for later, torrents and saved pages. Pick one here.'),
    mid('save', 'Save a page', 'Paste an address, or share one from a phone. The box keeps its words and pictures, recipes included.'),
    mid('downloads', 'Downloads land here', 'Ask the box to fetch a file and it arrives on the box, ready in Storage.'),
  ],
  calendar: [
    rail('rail-calendar', 'Month to agenda', 'Month, Week, Day and Agenda. Pick how much time you see.'),
    mid('events', 'Tap a day', 'Add an event, set a reminder, repeat it. Reminders pop up while Castle is open.'),
    mid('yours', 'Your events', 'Everyone with Calendar sees their own events. Share by inviting people to one.'),
  ],
  contacts: [
    rail('rail-contacts', 'Everyone you know', 'Everyone, Starred, Birthdays and Duplicates. Pick a list here.'),
    mid('card', 'One card per person', 'Numbers, email, addresses and notes. Tap a person to message or call from Comms.'),
    mid('backup', 'Backed up at home', 'Contacts live on the box. Export a card any time to take it elsewhere.'),
  ],
  wallet: [
    rail('rail-wallet', 'Vault and accounts', 'Overview, Vault, Accounts, Spending, Subscriptions, Receipts and Coupons.'),
    mid('locked', 'Locked, only yours', 'Cards, keys and codes sit behind your lock, and only you can open them.'),
    mid('money', 'Money at a glance', 'Balances, spending and subscriptions in one place. Reveal a secret only when you need it.'),
  ],
  ai: [
    mid('dogs-ai', 'DOGS AI', 'Make images, video and audio, and chat. It runs on your box, in its own window here.'),
    mid('models', 'Your models', 'The models on the box are the ones you can use. In the demo these are samples and nothing runs.'),
  ],
  arcade: [
    rail('rail-arcade', 'Consoles and saves', 'One row per console, plus Saves. Pick a system here.'),
    mid('play', 'Open, then play', 'Tap a game for its card, then Play. Saves and old versions sit on the same card.'),
    mid('shuffle', 'No choosing?', 'Shuffle deals a random game. Steam games can be kept on the box for every PC at home.'),
  ],
  phoenix: [
    rail('rail-phoenix', 'Clean or set up', 'This PC, a plugged-in phone, or setting up a fresh PC. Pick one here.'),
    mid('scan', 'Scan first', 'A scan only looks. Tick what may go, then confirm. Nothing is deleted before that.'),
    mid('setup', 'A fresh PC, ready', 'Pick apps and Phoenix builds the script that installs them.'),
  ],
  network: [
    rail('rail-network', 'Watch the network', 'Live traffic, this device, speed, provider, DNS and the devices at home.'),
    mid('live', 'Live means now', 'See what the box is sending and receiving, and how fast it can go.'),
  ],
  security: [
    rail('rail-security', 'Checks and records', 'Overview, logs, access, machines and audits. Pick a view here.'),
    mid('record', 'What happened, kept', 'Sign-ins, changes and checks are written down. If a check fails, it says what to do.'),
  ],
  settings: [
    rail('rail-settings', 'Setting groups', 'People, connections, look and more. Pick a group here. Each row says where it lives: this device, or the box.'),
    mid('look', 'Make it yours', 'Colours, motion and where Castle opens. The tutorial lives here too: show it again any time.'),
    mid('tour-entry', 'The full Tour', 'The person menu, top left, has a Tour button that walks every section you can use.'),
  ],
  apps: [
    mid('apps', 'Apps on this castle', 'Extra apps the owner put on the box. Tap one and it opens in your browser.'),
    mid('waiting', 'Some apps wait', 'A careful app asks the owner to approve this device first. It says so on its tile.'),
  ],
  invites: [
    mid('invite', 'Invite someone', 'Make a link, choose how long it lasts and what the person may see. Send the link or show its code to scan.'),
    mid('requests', 'Requests land here', 'When someone asks to join, approve or deny them here, and set what they can open.'),
    mid('revoke', 'Change your mind', 'Any invite can be revoked, and any person’s access can be changed later in Settings.'),
  ],
  transfers: [
    rail('rail-transfers', 'Moving right now', 'Uploads, downloads and copies, on this device and on the box. Disks show here too.'),
    mid('watch', 'Watch it finish', 'Big files keep going here while you use Castle. A finished one opens where it landed.'),
  ],
};

// One short blurb per section for the full Tour, in the words of its own tutorial's first step.
const BLURBS = {
  home: ['Home', 'The box at a glance: what is running, how full, what needs you.'],
  storage: ['Storage', 'Big folder tiles first: Documents, Music, Photos, Videos, Games and more. Shared is its own colour.'],
  theater: ['Theater', 'Films, shows, music and photos from the box. Tap a poster, then Play.'],
  comms: ['Comms', 'Texts, calls, email and chats, kept on the box instead of a lost phone.'],
  clones: ['Automation Stable', 'Machines and docked phones that run automations for you.'],
  links: ['Links & Downloads', 'Save pages and links for later; the box downloads files for you.'],
  calendar: ['Calendar', 'Events and reminders for everyone in the castle.'],
  contacts: ['Contacts', 'Everyone you know, backed up on the box.'],
  wallet: ['Wallet', 'Cards, keys, accounts and receipts, locked and only yours.'],
  ai: ['AI', 'DOGS AI on your box: images, video, audio and chat.'],
  arcade: ['Arcade', 'Your games and their saves, ready to play.'],
  phoenix: ['Phoenix', 'Clean up a PC or phone, or set a fresh PC up.'],
  network: ['Network', 'Live traffic, speed and the devices at home.'],
  security: ['Security', 'Checks, sign-ins and the record of what happened.'],
  settings: ['Settings', 'People, connections and how Castle looks on this device.'],
  apps: ['Apps', 'Extra apps the owner put on this castle.'],
  invites: ['Invites & people', 'Invite links, what each person may open, and join requests.'],
  transfers: ['Transfers', 'Uploads and downloads, watched while they move.'],
};

/**
 * The full Tour: a welcome, one step per section the person may open (in the given order),
 * what self-hosting means, and a goodbye. Sections they cannot use never appear.
 * @param {{ id: string }[]} sections the sections this person may open (shell.sections)
 */
export function overviewSteps(sections) {
  const steps = [mid('welcome', 'Welcome to Castle', 'A short walk through everything your castle does. Skip any time, top right.')];
  for (const s of sections || []) {
    const blurb = BLURBS[s.id];
    if (!blurb) continue;
    steps.push({ id: `go-${s.id}`, go: s.id, title: blurb[0], text: blurb[1] });
  }
  steps.push(mid('hosting', 'Your box, your rules', 'Castle is self-hosted: it runs on a computer in your home and your things stay there. The owner looks after the box; everyone else just uses it.'));
  steps.push(mid('bye', 'That is Castle', 'Reopen this Tour any time from the person menu, top left. Each section also teaches itself on a first visit.'));
  return steps;
}
