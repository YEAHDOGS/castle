import { test } from 'node:test';
import assert from 'node:assert/strict';
import { searchTheater, searcher } from './theater-search.js';

const libraries = [
  { id: 'films', kind: 'movies', audience: 'everyone' },
  { id: 'tunes', kind: 'music', audience: 'everyone' },
];
const song = (id, title, artist, album) => ({ id, library: 'tunes', kind: 'track', title, artist, album, show: '', folder: '', genre: '', year: 0, track: 0, season: 0, episode: 0, added: 0, tags: [] });
const items = [
  { ...song('f1', 'Blue Velvet', '', ''), library: 'films', kind: 'movie', year: 1986 },
  song('s1', 'Blue Monday', 'New Order', 'Substance'),
  song('s2', 'Ceremony', 'New Order', 'Substance'),
  song('s3', 'Bluebird', 'Paul McCartney', 'Band on the Run'),
];

test('a search finds artists, songs, albums and every kind, as the box does', () => {
  const blue = searchTheater(items, libraries, { q: 'blue' });
  assert.deepEqual(blue.songs.map((s) => s.id), ['s1', 's3']);
  assert.deepEqual(blue.shelves.map((s) => s.kind), ['movies']);
  const order = searchTheater(items, libraries, { q: 'new order' });
  assert.deepEqual([order.artists[0].name, order.artists[0].songs, order.artists[0].albums], ['New Order', 2, 1]);
  assert.equal(order.shelves[0].cards[0].title, 'Substance');
  const music = searchTheater(items, libraries, { q: 'blue', kind: 'music' });
  assert.ok(music.shelves.every((s) => s.kind === 'music'));
  assert.equal(music.songs.length, 2);
});

test('a source without the search call is searched here', async () => {
  const search = searcher({ theaterItems: async () => items, theater: async () => ({ libraries }) });
  assert.equal((await search({ q: 'ceremony' })).songs[0].id, 's2');
});
