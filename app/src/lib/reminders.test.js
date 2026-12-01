// node --test src/lib/reminders.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { remindAt, localMs, dueReminders, reminderText, checkOnce, readState, CATCH_UP_MS } from './reminders.js';

const at = (time) => localMs(time);
const ev = (o) => ({ id: 'e', title: 'Book club', start: '2026-12-07T19:00', end: '2026-12-07T20:00', allDay: false, place: '', repeats: false, reminders: [], ...o });

/** A stand-in for localStorage. */
function memory() {
  const kept = new Map();
  return { getItem: (k) => (kept.has(k) ? kept.get(k) : null), setItem: (k, v) => kept.set(k, String(v)) };
}

test('a reminder comes its minutes before the start; a whole day reminds at 9 AM', () => {
  assert.equal(remindAt(ev({}), 60), at('2026-12-07T18:00'));
  assert.equal(remindAt(ev({}), 0), at('2026-12-07T19:00'));
  const bday = ev({ title: "Dad's birthday", start: '2026-12-10', end: '2026-12-10', allDay: true });
  assert.equal(remindAt(bday, 0), at('2026-12-10T09:00'));
  assert.equal(remindAt(bday, 1440), at('2026-12-09T09:00'));
  assert.equal(remindAt(bday, 4320), at('2026-12-07T09:00'));
  // Across a month's end.
  assert.equal(remindAt(ev({ start: '2027-01-01', allDay: true }), 1440), at('2026-12-31T09:00'));
});

test('only reminders inside the window and not shown before are due, soonest first', () => {
  const list = [ev({ id: 'a', reminders: [60, 15] }), ev({ id: 'b', title: 'Trash out', start: '2026-12-07T18:30', reminders: [0] })];
  const due = dueReminders(list, at('2026-12-07T17:59'), at('2026-12-07T18:45'), new Set());
  assert.deepEqual(due.map((r) => r.key), ['a|2026-12-07T19:00|60', 'b|2026-12-07T18:30|0', 'a|2026-12-07T19:00|15']);
  // The window's start is left out, its end kept.
  assert.equal(dueReminders(list, at('2026-12-07T18:00'), at('2026-12-07T18:30'), new Set()).length, 1);
  assert.equal(dueReminders(list, at('2026-12-07T17:59'), at('2026-12-07T18:45'), new Set(['a|2026-12-07T19:00|60'])).length, 2);
  // Each time a repeating event happens is its own reminder.
  const weekly = [ev({ id: 'p', start: '2026-12-07T19:00', reminders: [30] }), ev({ id: 'p', start: '2026-12-14T19:00', reminders: [30] })];
  assert.equal(dueReminders(weekly, at('2026-12-14T18:00'), at('2026-12-14T18:31'), new Set(['p|2026-12-07T19:00|30'])).length, 1);
  assert.deepEqual(dueReminders([ev({ reminders: undefined })], 0, at('2027-01-01T00:00'), new Set()), []);
});

test('what a reminder says', () => {
  assert.equal(reminderText(ev({}), at('2026-12-07T18:00')), 'Book club in 1 hour');
  assert.equal(reminderText(ev({}), at('2026-12-07T17:00')), 'Book club in 2 hours');
  assert.equal(reminderText(ev({}), at('2026-12-07T18:45')), 'Book club in 15 minutes');
  assert.equal(reminderText(ev({}), at('2026-12-07T18:59')), 'Book club in 1 minute');
  assert.equal(reminderText(ev({}), at('2026-12-07T19:00')), 'Book club now');
  assert.equal(reminderText(ev({ start: '2026-12-07T19:30' }), at('2026-12-07T12:00')), 'Book club at 7:30 PM');
  assert.equal(reminderText(ev({}), at('2026-12-06T19:00')), 'Book club on 12/07 at 7 PM');
  const bday = ev({ title: "Dad's birthday", start: '2026-12-10', allDay: true });
  assert.equal(reminderText(bday, at('2026-12-10T09:00')), "Dad's birthday today");
  assert.equal(reminderText(bday, at('2026-12-09T09:00')), "Dad's birthday tomorrow");
  assert.equal(reminderText(bday, at('2026-12-07T09:00')), "Dad's birthday in 3 days");
});

test('each reminder shows once, even across reloads, and old missed ones stay quiet', async () => {
  const storage = memory();
  const list = [ev({ reminders: [60] })];
  const shown = [];
  const look = (now) => checkOnce({ load: async () => list, show: (text) => shown.push(text), storage, now });

  assert.equal(await look(at('2026-12-07T17:30')), 0);
  assert.equal(await look(at('2026-12-07T18:00')), 1);
  assert.deepEqual(shown, ['Book club in 1 hour']);
  assert.equal(await look(at('2026-12-07T18:01')), 0, 'not again a minute later');
  // A reload forgets nothing: the state is kept in storage.
  assert.equal(readState(storage).shown['e|2026-12-07T19:00|60'], at('2026-12-07T18:00'));

  // Castle closed through a reminder's time: it shows on opening if it is recent...
  const late = memory();
  const seen = [];
  await checkOnce({ load: async () => list, show: (t) => seen.push(t), storage: late, now: at('2026-12-07T18:10') });
  assert.deepEqual(seen, ['Book club in 50 minutes']);
  // ...and not when it is older than the catch-up window.
  const old = memory();
  const none = [];
  await checkOnce({ load: async () => list, show: (t) => none.push(t), storage: old, now: at('2026-12-07T18:00') + CATCH_UP_MS + 60000 });
  assert.deepEqual(none, []);
});

test('a broken stored state starts fresh', () => {
  const storage = memory();
  storage.setItem('castle.reminders', '{not json');
  assert.deepEqual(readState(storage), { checked: 0, shown: {} });
  assert.deepEqual(readState(null), { checked: 0, shown: {} });
});
