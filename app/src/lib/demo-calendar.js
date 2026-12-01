// The demo's calendar: the same calls as the box's (castled/src/calendar.rs), answered from a
// few sample events kept in memory. Repeats are worked out here the plain way, enough for
// the sample (the box does the real work and its tests cover the edge cases).
import { addDays, addMonths, parts, today, dayOf, weekday } from './calendar.js';

function sample(base) {
  const on = (n, time = '') => `${addDays(base, n)}${time ? `T${time}` : ''}`;
  const wed = addDays(base, (2 - weekday(base) + 7) % 7);
  const ev = (o) => ({ id: '', uid: '', title: '', place: '', notes: '', allDay: false, repeat: { every: '', interval: 1, until: '', count: 0, skip: [] }, reminders: [], source: 'Castle', added: 0, modified: 0, ...o });
  return [
    ev({ id: 'piano', title: 'Piano lesson', start: `${wed}T16:00`, end: `${wed}T16:45`, place: 'Ms. Ana, 12 Oak St', repeat: { every: 'week', interval: 1, until: '', count: 0, skip: [] }, reminders: [30], source: 'iPhone (calendar.ics)' }),
    ev({ id: 'trash', title: 'Trash and recycling out', start: on(1, '19:00'), end: on(1, '19:15'), repeat: { every: 'week', interval: 2, until: '', count: 0, skip: [] }, reminders: [0] }),
    ev({ id: 'movie', title: 'Movie night: pick from Theater', start: on(3, '19:30'), end: on(3, '22:00'), place: 'Living room', notes: 'Popcorn is in the top cupboard.' }),
    ev({ id: 'dad', title: "Dad's birthday", start: on(9), end: on(9), allDay: true, repeat: { every: 'year', interval: 1, until: '', count: 0, skip: [] }, reminders: [1440] }),
    ev({ id: 'rent', title: 'Rent due', start: dayOf(parts(base).y, parts(base).m, 1), end: dayOf(parts(base).y, parts(base).m, 1), allDay: true, repeat: { every: 'month', interval: 1, until: '', count: 0, skip: [] }, reminders: [4320] }),
    ev({ id: 'trip', title: 'Lake trip', start: on(16), end: on(18), allDay: true, place: 'Cabin', notes: 'Back Sunday night.' }),
    ev({ id: 'dentist', title: 'Dentist', start: on(-2, '10:00'), end: on(-2, '11:00'), place: 'Main St Dental' }),
  ];
}

function nth(start, every, interval, n) {
  const day = start.slice(0, 10);
  const time = start.slice(10);
  const by = n * Math.max(1, interval);
  if (every === 'day') return addDays(day, by) + time;
  if (every === 'week') return addDays(day, 7 * by) + time;
  const moved = every === 'month' ? addMonths(day, by) : addMonths(day, 12 * by);
  // A day the month does not have is left out, as the box does.
  return parts(moved).d === parts(day).d ? moved + time : null;
}

const lengthMs = (e) => new Date(e.end.length === 10 ? `${e.end}T00:00` : e.end) - new Date(e.start.length === 10 ? `${e.start}T00:00` : e.start);

function shift(time, ms, allDay) {
  const d = new Date((time.length === 10 ? `${time}T00:00` : time));
  d.setTime(d.getTime() + ms);
  const day = dayOf(d.getFullYear(), d.getMonth() + 1, d.getDate());
  return allDay ? day : `${day}T${String(d.getHours()).padStart(2, '0')}:${String(d.getMinutes()).padStart(2, '0')}`;
}

export class DemoCalendar {
  constructor() {
    this.events = sample(today());
  }

  async calendarEvents() {
    return this.events.map((e) => structuredClone(e));
  }

  async calendar(person, from, to) {
    const out = [];
    for (const e of this.events) {
      const length = lengthMs(e);
      const r = e.repeat;
      const limit = r.every ? 2000 : 1;
      let counted = 0;
      for (let n = 0; n < limit; n++) {
        const start = r.every ? nth(e.start, r.every, r.interval, n) : e.start;
        if (!start) continue;
        if (start.slice(0, 10) > to || (r.until && start.slice(0, 10) > r.until)) break;
        counted++;
        if (r.count && counted > r.count) break;
        const end = shift(start, length, e.allDay);
        if (end.slice(0, 10) < from || r.skip.includes(start)) continue;
        out.push({ id: e.id, title: e.title, start, end, allDay: e.allDay, place: e.place, repeats: !!r.every, reminders: e.reminders });
      }
    }
    return out.sort((a, b) => a.start.localeCompare(b.start) || (b.allDay - a.allDay));
  }

  async calendarUpcoming(person, days = 7, limit = 5) {
    const now = new Date();
    const stamp = `${today(now)}T${String(now.getHours()).padStart(2, '0')}:${String(now.getMinutes()).padStart(2, '0')}`;
    const list = await this.calendar(person, today(now), addDays(today(now), days));
    return list.filter((o) => (o.allDay ? o.end >= today(now) : o.end > stamp)).slice(0, limit);
  }

  async calendarSave(person, event) {
    if (!event.title?.trim()) throw new Error('an event needs a name');
    if (event.end < event.start) throw new Error('it ends before it starts');
    const kept = { ...structuredClone(event), title: event.title.trim(), modified: Date.now() };
    const at = this.events.findIndex((e) => e.id === kept.id);
    if (at >= 0) this.events[at] = { ...this.events[at], ...kept };
    else this.events.push({ ...kept, id: `demo-${Date.now().toString(36)}`, source: 'Castle', added: Date.now() });
    return structuredClone(at >= 0 ? this.events[at] : this.events.at(-1));
  }

  async calendarDelete(person, ids) {
    const before = this.events.length;
    this.events = this.events.filter((e) => !ids.includes(e.id));
    return { deleted: before - this.events.length };
  }

  async calendarSkip(person, id, start) {
    const e = this.events.find((x) => x.id === id);
    if (!e) throw new Error('that event is gone');
    if (!e.repeat.skip.includes(start)) e.repeat.skip.push(start);
    return structuredClone(e);
  }

  async calendarImport() {
    throw new Error('The demo has no box to read a calendar file into.');
  }

  async calendarExport() {
    throw new Error('The demo has no box to write a calendar file from.');
  }
}
