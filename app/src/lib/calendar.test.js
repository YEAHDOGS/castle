// node --test src/lib/calendar.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { addDays, addMonths, weekday, monthGrid, range, step, title, byDay, daysCovered, whenOn, clock, repeatWords, reminderWords, draftFor, setAllDay, today } from './calendar.js';

test('days roll over months and years', () => {
  assert.equal(addDays('2026-12-31', 1), '2027-01-01');
  assert.equal(addDays('2028-03-01', -1), '2028-02-29');
  assert.equal(addMonths('2027-01-31', 1), '2027-02-28');
  assert.equal(addMonths('2026-12-15', -12), '2025-12-15');
  assert.equal(weekday('2026-12-01'), 1); // a Tuesday
  assert.equal(weekday('2026-12-06'), 6); // a Sunday
});

test('a month view is six weeks from the Monday before the first', () => {
  const grid = monthGrid('2026-12-17');
  assert.equal(grid.length, 6);
  assert.equal(grid[0][0].date, '2026-11-30');
  assert.equal(grid[0][0].inMonth, false);
  assert.equal(grid[0][1].date, '2026-12-01');
  assert.equal(grid[5][6].date, '2027-01-10');
  assert.deepEqual(range('month', '2026-12-17'), { from: '2026-11-30', to: '2027-01-10' });
  assert.deepEqual(range('week', '2026-12-03'), { from: '2026-11-30', to: '2026-12-06' });
  assert.deepEqual(range('day', '2026-12-03'), { from: '2026-12-03', to: '2026-12-03' });
});

test('back and next move by the view, and titles read plainly', () => {
  assert.equal(step('month', '2026-12-31', 1), '2027-01-31');
  assert.equal(step('week', '2026-12-31', -1), '2026-12-24');
  assert.equal(step('day', '2026-12-31', 1), '2027-01-01');
  assert.equal(title('month', '2026-12-01'), 'December 2026');
  assert.equal(title('week', '2026-12-03'), 'Nov 30 to Dec 6, 2026');
  assert.equal(title('week', '2026-12-30'), 'Dec 28, 2026 to Jan 3, 2027');
  assert.equal(title('day', '2026-12-01'), 'Tuesday, December 1, 2026');
});

test('times land on every day they cover, whole days first', () => {
  const trip = { id: 't', title: 'Trip', start: '2026-12-20', end: '2026-12-22', allDay: true };
  const party = { id: 'p', title: 'Party', start: '2026-12-21T22:00', end: '2026-12-22T01:00', allDay: false };
  const late = { id: 'l', title: 'Late show', start: '2026-12-21T21:00', end: '2026-12-22T00:00', allDay: false };
  assert.deepEqual(daysCovered(late), ['2026-12-21']);
  const days = byDay([party, late, trip]);
  assert.deepEqual(days.get('2026-12-21').map((o) => o.id), ['t', 'l', 'p']);
  assert.deepEqual(days.get('2026-12-22').map((o) => o.id), ['t', 'p']);
  assert.equal(days.get('2026-12-23'), undefined);
  assert.equal(whenOn(party, '2026-12-21'), '10:00 PM to later');
  assert.equal(whenOn(party, '2026-12-22'), 'Until 1:00 AM');
  assert.equal(whenOn(trip, '2026-12-21'), 'All day');
  assert.equal(clock('2026-12-21T00:05'), '12:05 AM');
  assert.equal(clock('2026-12-21T12:30'), '12:30 PM');
});

test('repeats and reminders in plain words', () => {
  assert.equal(repeatWords({ every: '' }), '');
  assert.equal(repeatWords({ every: 'week', interval: 1 }), 'Every week');
  assert.equal(repeatWords({ every: 'week', interval: 2, until: '2027-03-01' }), 'Every 2 weeks, until Mar 1, 2027');
  assert.equal(repeatWords({ every: 'month', interval: 1, count: 3, until: '2027-03-01' }), 'Every month, 3 times');
  assert.equal(reminderWords(0), 'At the start');
  assert.equal(reminderWords(15), '15 minutes before');
  assert.equal(reminderWords(120), '2 hours before');
  assert.equal(reminderWords(1440), '1 day before');
  assert.equal(reminderWords(10080), '1 week before');
});

test('a new event starts at the next hour today, or 9 AM another day', () => {
  const now = new Date(2026, 11, 1, 14, 20);
  assert.equal(today(now), '2026-12-01');
  const d = draftFor('2026-12-01', now);
  assert.equal(d.start, '2026-12-01T15:00');
  assert.equal(d.end, '2026-12-01T16:00');
  assert.equal(draftFor('2026-12-05', now).start, '2026-12-05T09:00');
  const lateNight = draftFor('2026-12-01', new Date(2026, 11, 1, 22, 40));
  assert.equal(lateNight.end, '2026-12-02T00:00');
  const allDay = setAllDay(d, true);
  assert.deepEqual([allDay.start, allDay.end, allDay.allDay], ['2026-12-01', '2026-12-01', true]);
  assert.equal(setAllDay(allDay, false).start, '2026-12-01T09:00');
});
