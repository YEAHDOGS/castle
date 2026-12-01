// The demo's Theater pages follow the box's rules: these are castled/src/theater/cards.rs's
// tests, asked of app/src/lib/theater-cards.js.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cardsPage, natural, groupings } from './theater-cards.js';

const lib = (id, kind, audience) => ({ id, name: id, kind, audience });
const item = (fields) => ({ title: '', show: '', artist: '', album: '', folder: '', genre: '', tags: [], year: 0, added: 0, season: 0, episode: 0, track: 0, ...fields });
const film = (id, title, year, added) => item({ id, library: 'films', kind: 'movie', title, year, added });
const q = (kind, more = {}) => ({ kind, ...more });
const titles = (page) => page.cards.map((c) => c.title);

test('titles sort as people read them', () => {
  assert.deepEqual(['part 10', 'Part 2', 'alpha', 'Part 1'].sort(natural), ['alpha', 'Part 1', 'Part 2', 'part 10']);
});

test('a page is one kind, sorted and cut where asked', () => {
  const libraries = [lib('films', 'movies', 'everyone'), lib('pics', 'photos', 'everyone')];
  const items = Array.from({ length: 130 }, (_, i) => film(`f${i + 1}`, `Film ${i + 1}`, 0, i + 1));
  items.push(item({ id: 'p1', library: 'pics', kind: 'photo', title: 'Beach' }));
  const first = cardsPage(items, libraries, q('movies'));
  assert.deepEqual([first.total, first.offset, first.cards.length], [130, 0, 60]);
  assert.deepEqual(titles(first).slice(0, 2), ['Film 1', 'Film 2']);
  const last = cardsPage(items, libraries, q('movies', { offset: 120, limit: 60 }));
  assert.deepEqual([last.cards.length, last.cards[9].title], [10, 'Film 130']);
  // Past the end is an empty page, and a huge limit is held to the most a page holds.
  assert.equal(cardsPage(items, libraries, q('movies', { offset: 999 })).cards.length, 0);
  assert.equal(cardsPage(items, libraries, q('movies', { limit: 10000 })).cards.length, 130);
  assert.equal(cardsPage(items, libraries, q('movies', { sort: 'added' })).cards[0].title, 'Film 130');
  // A search narrows before the page is cut.
  assert.deepEqual(titles(cardsPage(items, libraries, q('movies', { q: 'film 12' }))), ['Film 12', 'Film 112', 'Film 120', 'Film 121', 'Film 122', 'Film 123', 'Film 124', 'Film 125', 'Film 126', 'Film 127', 'Film 128', 'Film 129']);
});

test('people see only their libraries, and children no adults-only items', () => {
  const libraries = [lib('films', 'movies', 'everyone'), lib('late', 'movies', 'adults')];
  const items = [{ ...film('a', 'Grown up film', 2000, 1), adultsOnly: true }, film('b', 'Cartoon', 2001, 2), { ...film('c', 'Late film', 2002, 3), library: 'late' }];
  const seen = (role) => titles(cardsPage(items, libraries, q('movies', { role })));
  assert.deepEqual(seen('Admin'), ['Cartoon', 'Grown up film', 'Late film']);
  assert.deepEqual(seen(''), ['Cartoon', 'Grown up film', 'Late film']);
  assert.deepEqual(seen('Member'), ['Cartoon', 'Grown up film', 'Late film']);
  assert.deepEqual(seen('Child'), ['Cartoon']);
  assert.deepEqual(seen('Guest'), ['Cartoon']);
});

test('episodes make shows, and groups count every page', () => {
  const libraries = [lib('tv', 'shows', 'everyone')];
  const ep = (id, show, season, episode, genre) => item({ id, library: 'tv', kind: 'episode', title: id, show, season, episode, genre });
  const items = [ep('e3', 'Zoo Life', 2, 1, 'Nature'), ep('e1', 'Zoo Life', 1, 1, 'Nature'), ep('e2', 'Zoo Life', 1, 2, ''), ep('x1', 'Ants', 1, 1, 'Nature'), ep('y1', 'Baking', 1, 1, '')];
  const p = cardsPage(items, libraries, q('shows', { group: 'genre', limit: 1 }));
  assert.equal(p.total, 3);
  assert.deepEqual(p.groups, [{ name: 'Nature', count: 2 }, { name: 'No genre', count: 1 }]);
  assert.deepEqual([p.cards[0].title, p.cards[0].group], ['Ants', 'Nature']);
  const zoo = cardsPage(items, libraries, q('shows', { offset: 1, limit: 1, group: 'genre' })).cards[0];
  assert.deepEqual([zoo.title, zoo.subtitle], ['Zoo Life', '2 seasons · 3 episodes']);
  assert.deepEqual(zoo.items.map((i) => i.id), ['e1', 'e2', 'e3']);
  // A grouping the kind does not offer is no grouping.
  const plain = cardsPage(items, libraries, q('shows', { group: 'folder' }));
  assert.equal(plain.group, '');
  assert.deepEqual(plain.groups, []);
  assert.deepEqual(plain.groupings, groupings('shows'));
  assert.deepEqual(plain.groupings, ['', 'genre', 'letter']);
});

test('years group newest first, with no year last', () => {
  const libraries = [lib('films', 'movies', 'everyone')];
  const items = [film('a', 'Old', 1980, 1), film('b', 'New', 2020, 2), film('c', 'Undated', 0, 3), film('d', 'Also new', 2020, 4)];
  const p = cardsPage(items, libraries, q('movies', { group: 'year' }));
  assert.deepEqual(p.groups.map((g) => g.name), ['2020', '1980', 'No year']);
  assert.deepEqual(titles(p), ['Also new', 'New', 'Old', 'Undated']);
});

test('letters put numbers under # and photos without a year by the year of their file', () => {
  const libraries = [lib('films', 'movies', 'everyone'), lib('pics', 'photos', 'everyone')];
  const films = [film('a', '12 Monkeys', 1995, 1), film('b', 'éclair', 2001, 2), film('c', 'Alien', 1979, 3)];
  assert.deepEqual(cardsPage(films, libraries, q('movies', { group: 'letter' })).groups.map((g) => g.name), ['#', 'A', 'É']);
  const shot = new Date(2019, 5, 1).getTime();
  const photos = [item({ id: 'p', library: 'pics', kind: 'photo', title: 'Beach', modified: shot }), item({ id: 'q', library: 'pics', kind: 'photo', title: 'Snow' })];
  assert.deepEqual(cardsPage(photos, libraries, q('photos', { group: 'year' })).groups, [{ name: '2019', count: 1 }, { name: 'No year', count: 1 }]);
});
