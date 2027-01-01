import test from 'node:test';
import assert from 'node:assert/strict';
import { localLogPage, logFilters } from './global-log.js';

test('a log date includes both ends of the local day and excludes the next midnight', () => {
  const filters = logFilters('2026-12-28', '', {});
  const entries = ['2026-12-29T00:00:00', '2026-12-28T23:59:59', '2026-12-28T00:00:00', '2026-12-27T23:59:59']
    .map((date) => ({ at: +new Date(date) }));
  assert.deepEqual(localLogPage(entries, { ...filters, limit: 25 }).entries, entries.slice(1, 3));
});

test('search uses displayed labels and details before pagination and respects categories', () => {
  const filters = logFilters('', ' File WRITTEN ', { 'files.write': 'File written' });
  const entries = [
    { group: 'files', action: 'files.write' },
    { group: 'app', detail: 'File written' },
    { group: 'files', detail: 'another file written' },
  ];
  assert.equal(filters.actions, 'files.write');
  assert.deepEqual(localLogPage(entries, { ...filters, group: 'files', offset: 1, limit: 1 }),
    { entries: [entries[2]], total: 2 });
});
