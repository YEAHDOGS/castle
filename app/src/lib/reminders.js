// Calendar reminders that pop up. The box keeps each event's reminders (minutes before the
// start, castled/src/calendar.rs); while Castle is open, this checks once a minute what is
// coming up and shows each reminder when its time comes: inside Castle, and as a system
// notification too when the device allows them.
//
// Times are the house's clock time, 'YYYY-MM-DDTHH:MM', read on this device's clock. A
// whole-day event reminds at 9 in the morning: on its day, or the days before it asks for.

/** A whole-day event's reminders come at this hour. */
export const ALL_DAY_HOUR = 9;
/** Reminders missed while Castle was closed still show when they are at most this old. */
export const CATCH_UP_MS = 15 * 60 * 1000;
/** How often Castle looks at what is coming up. */
export const EVERY_MS = 60 * 1000;
/** Far enough ahead for a reminder a week before, with a day to spare. */
export const AHEAD_DAYS = 8;
const STORE_KEY = 'castle.reminders';
const DAY_MS = 24 * 60 * 60 * 1000;

/** A clock time or a day as this device's milliseconds. */
export function localMs(time) {
  const [y, m, d] = time.slice(0, 10).split('-').map(Number);
  const [hh, mm] = time.length > 10 ? time.slice(11, 16).split(':').map(Number) : [0, 0];
  return new Date(y, m - 1, d, hh, mm).getTime();
}

/** When a reminder `minutes` before an occurrence comes, in milliseconds. */
export function remindAt(o, minutes) {
  if (o.allDay) {
    const days = Math.ceil(minutes / (24 * 60));
    const [y, m, d] = o.start.slice(0, 10).split('-').map(Number);
    return new Date(y, m - 1, d - days, ALL_DAY_HOUR, 0).getTime();
  }
  return localMs(o.start) - minutes * 60 * 1000;
}

/** Each reminder's own key: the same event, time and reminder never shows twice. */
export const reminderKey = (o, minutes) => `${o.id}|${o.start}|${minutes}`;

/**
 * The reminders whose time came after `since` and by `now`, not shown before, soonest first.
 * `shown` is a Set of keys.
 */
export function dueReminders(occurrences, since, now, shown) {
  const due = [];
  for (const o of occurrences) {
    for (const minutes of o.reminders || []) {
      const at = remindAt(o, minutes);
      const key = reminderKey(o, minutes);
      if (at > since && at <= now && !shown.has(key)) due.push({ key, at, minutes, occurrence: o });
    }
  }
  return due.sort((a, b) => a.at - b.at);
}

function plainTime(time) {
  const [hh, mm] = time.slice(11, 16).split(':').map(Number);
  const h = hh % 12 || 12;
  return mm ? `${h}:${String(mm).padStart(2, '0')} ${hh < 12 ? 'AM' : 'PM'}` : `${h} ${hh < 12 ? 'AM' : 'PM'}`;
}

/** What a reminder says: "Book club in 1 hour", "Trash out now", "Dad's birthday tomorrow". */
export function reminderText(o, now) {
  if (o.allDay) {
    const days = Math.round((localMs(o.start.slice(0, 10)) - localMs(dayString(now))) / DAY_MS);
    if (days <= 0) return `${o.title} today`;
    if (days === 1) return `${o.title} tomorrow`;
    return `${o.title} in ${days} days`;
  }
  const left = Math.round((localMs(o.start) - now) / 60000);
  if (left <= 0) return `${o.title} now`;
  if (left < 60) return `${o.title} in ${left} minute${left === 1 ? '' : 's'}`;
  if (left < 24 * 60 && left % 60 === 0) return `${o.title} in ${left / 60} hour${left === 60 ? '' : 's'}`;
  const sameDay = o.start.slice(0, 10) === dayString(now);
  return `${o.title} ${sameDay ? 'at' : `on ${o.start.slice(5, 10).replace('-', '/')} at`} ${plainTime(o.start)}`;
}

function dayString(ms) {
  const d = new Date(ms);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}-${String(d.getDate()).padStart(2, '0')}`;
}

/** What was shown and when Castle last looked, kept on this device. */
export function readState(storage) {
  try {
    const kept = JSON.parse(storage?.getItem(STORE_KEY) || '{}');
    return { checked: Number(kept.checked) || 0, shown: kept.shown && typeof kept.shown === 'object' ? kept.shown : {} };
  } catch {
    return { checked: 0, shown: {} };
  }
}

/** Keeps the state, forgetting reminders shown more than two days ago. */
export function writeState(storage, state, now) {
  const shown = Object.fromEntries(Object.entries(state.shown).filter(([, at]) => now - at < 2 * DAY_MS));
  try {
    storage?.setItem(STORE_KEY, JSON.stringify({ checked: state.checked, shown }));
  } catch {
    // Storage full or refused: reminders still show, they may just show again after a reload.
  }
}

/**
 * Looks once: asks `load()` for what is coming up, calls `show(text, reminder)` for each
 * reminder due, and remembers it. Returns how many showed.
 */
export async function checkOnce({ load, show, storage, now = Date.now() }) {
  const state = readState(storage);
  const since = Math.max(state.checked, now - CATCH_UP_MS);
  const occurrences = await load();
  const due = dueReminders(occurrences, since, now, new Set(Object.keys(state.shown)));
  for (const r of due) {
    show(reminderText(r.occurrence, now), r);
    state.shown[r.key] = now;
  }
  state.checked = now;
  writeState(storage, state, now);
  return due.length;
}

/** How long the calendar read from the box is reused before it is read again. */
export const RELOAD_MS = 15 * 60 * 1000;

/**
 * Looks now and once a minute until the returned function is called. A failed look is skipped.
 * The minute's look is made on this device: the calendar itself is read from the box at most
 * every `reload` (2026-12-14: reading it every minute through castle.dogs.red, all day and with
 * the window hidden, helped use up the free Cloudflare quota).
 */
export function watchReminders({ load, show, storage, every = EVERY_MS, reload = RELOAD_MS, now = Date.now }) {
  let busy = false;
  let kept = null;
  let keptAt = 0;
  const cached = async () => {
    if (!kept || now() - keptAt >= reload) {
      kept = await load();
      keptAt = now();
    }
    return kept;
  };
  const look = async () => {
    if (busy) return;
    busy = true;
    try {
      await checkOnce({ load: cached, show, storage });
    } catch {
      // No box, signed out, or the calendar is not on this box yet: try again next minute.
    } finally {
      busy = false;
    }
  };
  look();
  const timer = setInterval(look, every);
  return () => clearInterval(timer);
}

/** A system notification as well, when this device allows them. */
export function notifyDevice(text, { body = '', tag = '' } = {}) {
  try {
    if (typeof Notification !== 'undefined' && Notification.permission === 'granted') new Notification(text, { body, tag: tag || undefined });
  } catch {
    // Some webviews refuse page notifications: the reminder inside Castle still shows.
  }
}

/** Asks once whether Castle may show system notifications (needs a click to ask from). */
export function askToNotify() {
  try {
    if (typeof Notification !== 'undefined' && Notification.permission === 'default') Notification.requestPermission();
  } catch {
    // Not offered here.
  }
}
