// Calendar helpers for the page: which days a month, week or day view shows, which times
// fall on each day, and plain words for a repeat. The box works out repeats
// (castled/src/calendar.rs); these only lay out what it answers.
//
// Days are 'YYYY-MM-DD' strings and times 'YYYY-MM-DDTHH:MM', the house's clock time, the
// same as the box keeps. Dates are built from their parts, never parsed by the browser, so
// no time zone moves a day.

export const VIEWS = ['month', 'week', 'day', 'agenda'];
export const WEEKDAYS = ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'];
const MONTHS = ['January', 'February', 'March', 'April', 'May', 'June', 'July', 'August', 'September', 'October', 'November', 'December'];
/** How many days the agenda shows from the day it starts. */
export const AGENDA_DAYS = 30;
const EVERY_WORD = { day: ['day', 'days'], week: ['week', 'weeks'], month: ['month', 'months'], year: ['year', 'years'] };

const pad = (n) => String(n).padStart(2, '0');

/** A day's parts as a 'YYYY-MM-DD'. Out-of-range parts roll over (day 0 is the last of the month before). */
export function dayOf(year, month, day) {
  const d = new Date(Date.UTC(year, month - 1, day));
  return `${d.getUTCFullYear()}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
}

export function parts(day) {
  const [y, m, d] = day.slice(0, 10).split('-').map(Number);
  return { y, m, d };
}

export function addDays(day, n) {
  const { y, m, d } = parts(day);
  return dayOf(y, m, d + n);
}

/** The same day `n` months on, kept inside the month (January 31 plus one is February's last). */
export function addMonths(day, n) {
  const { y, m, d } = parts(day);
  const last = parts(dayOf(y, m + n + 1, 0)).d;
  return dayOf(y, m + n, Math.min(d, last));
}

/** 0 for Monday up to 6 for Sunday. */
export function weekday(day) {
  const { y, m, d } = parts(day);
  return (new Date(Date.UTC(y, m - 1, d)).getUTCDay() + 6) % 7;
}

export const startOfWeek = (day) => addDays(day, -weekday(day));

/** The local day of a JS Date, for "today". */
export function today(now = new Date()) {
  return dayOf(now.getFullYear(), now.getMonth() + 1, now.getDate());
}

/** The six weeks a month view shows: Monday first, the month's days and its neighbours'. */
export function monthGrid(day) {
  const { y, m } = parts(day);
  const first = startOfWeek(dayOf(y, m, 1));
  return Array.from({ length: 6 }, (_, w) => Array.from({ length: 7 }, (_, i) => {
    const date = addDays(first, w * 7 + i);
    return { date, inMonth: parts(date).m === m };
  }));
}

export const weekDays = (day) => Array.from({ length: 7 }, (_, i) => addDays(startOfWeek(day), i));

/** The first and last day a view shows, to ask the box for. */
export function range(view, day) {
  if (view === 'month') {
    const grid = monthGrid(day);
    return { from: grid[0][0].date, to: grid[5][6].date };
  }
  if (view === 'week') return { from: startOfWeek(day), to: addDays(startOfWeek(day), 6) };
  if (view === 'agenda') return { from: day, to: addDays(day, AGENDA_DAYS - 1) };
  return { from: day, to: day };
}

/** Where Back and Next go from `day` in a view. */
export function step(view, day, dir) {
  if (view === 'month') return addMonths(day, dir);
  if (view === 'week') return addDays(day, 7 * dir);
  if (view === 'agenda') return addDays(day, AGENDA_DAYS * dir);
  return addDays(day, dir);
}

/** The view's title: "December 2026", "Nov 30 to Dec 6, 2026", "Tuesday, December 1, 2026". */
export function title(view, day) {
  const { y, m, d } = parts(day);
  if (view === 'month') return `${MONTHS[m - 1]} ${y}`;
  if (view === 'day') return `${['Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday', 'Sunday'][weekday(day)]}, ${MONTHS[m - 1]} ${d}, ${y}`;
  const { from, to } = range(view, day);
  const a = parts(from);
  const b = parts(to);
  const short = (p) => `${MONTHS[p.m - 1].slice(0, 3)} ${p.d}`;
  return a.y === b.y ? `${short(a)} to ${short(b)}, ${b.y}` : `${short(a)}, ${a.y} to ${short(b)}, ${b.y}`;
}

/** The days a time covers, as a list ('2026-12-24T19:00' to '2026-12-25T01:00' is two). A
 *  timed event ending at exactly midnight does not spill into the next day. */
export function daysCovered(o) {
  const first = o.start.slice(0, 10);
  let last = o.end.slice(0, 10);
  if (!o.allDay && last > first && o.end.slice(11) === '00:00') last = addDays(last, -1);
  const out = [];
  for (let day = first; day <= last && out.length < 400; day = addDays(day, 1)) out.push(day);
  return out;
}

/** Map of day -> the times on it, whole-day ones first, then by start. */
export function byDay(occurrences) {
  const map = new Map();
  for (const o of occurrences) {
    for (const day of daysCovered(o)) {
      if (!map.has(day)) map.set(day, []);
      map.get(day).push(o);
    }
  }
  for (const list of map.values()) list.sort((a, b) => (b.allDay - a.allDay) || a.start.localeCompare(b.start) || a.title.localeCompare(b.title));
  return map;
}

/** "7:00 PM" from '...T19:00'. */
export function clock(time) {
  const [h, min] = time.slice(11, 16).split(':').map(Number);
  return `${((h + 11) % 12) + 1}:${pad(min)} ${h < 12 ? 'AM' : 'PM'}`;
}

/** What a time shows beside its name on a given day: "All day", "7:00 PM", "Until 1:00 AM". */
export function whenOn(o, day) {
  if (o.allDay) return 'All day';
  const startDay = o.start.slice(0, 10);
  const endDay = o.end.slice(0, 10);
  if (startDay === day) return o.end === o.start ? clock(o.start) : `${clock(o.start)} to ${endDay === day ? clock(o.end) : 'later'}`;
  if (endDay === day) return `Until ${clock(o.end)}`;
  return 'All day';
}

/** Plain words for a repeat: "Every 2 weeks, until Mar 1, 2027", "" when it does not repeat. */
export function repeatWords(r) {
  if (!r || !EVERY_WORD[r.every]) return '';
  const n = Math.max(1, r.interval || 1);
  const [one, many] = EVERY_WORD[r.every];
  let words = n === 1 ? `Every ${one}` : `Every ${n} ${many}`;
  if (r.count > 0) words += `, ${r.count} ${r.count === 1 ? 'time' : 'times'}`;
  else if (r.until) {
    const { y, m, d } = parts(r.until);
    words += `, until ${MONTHS[m - 1].slice(0, 3)} ${d}, ${y}`;
  }
  return words;
}

/** Plain words for a reminder: "15 minutes before", "1 day before", "At the start". */
export function reminderWords(minutes) {
  if (!minutes) return 'At the start';
  for (const [size, word] of [[7 * 24 * 60, 'week'], [24 * 60, 'day'], [60, 'hour']]) {
    if (minutes % size === 0) {
      const n = minutes / size;
      return `${n} ${word}${n === 1 ? '' : 's'} before`;
    }
  }
  return `${minutes} minutes before`;
}

/** A blank event to edit, starting on `day` at the next whole hour of `now` (or 9 AM). */
export function draftFor(day, now = new Date()) {
  const hour = day === today(now) ? Math.min(23, now.getHours() + 1) : 9;
  const start = `${day}T${pad(hour)}:00`;
  const end = hour < 23 ? `${day}T${pad(hour + 1)}:00` : `${addDays(day, 1)}T00:00`;
  return { id: '', title: '', start, end, allDay: false, place: '', notes: '', repeat: { every: '', interval: 1, until: '', count: 0, skip: [] }, reminders: [] };
}

/** Switching a draft to or from whole days keeps its days and gives sensible times back. */
export function setAllDay(draft, allDay) {
  if (allDay === draft.allDay) return draft;
  if (allDay) return { ...draft, allDay, start: draft.start.slice(0, 10), end: draft.end.slice(0, 10) };
  return { ...draft, allDay, start: `${draft.start.slice(0, 10)}T09:00`, end: `${draft.end.slice(0, 10)}T10:00` };
}
