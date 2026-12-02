import { test } from 'node:test';
import assert from 'node:assert/strict';
import { cardsPage } from './theater-cards.js';
import { cardPager, everyCard, withItem } from './theater-pager.js';

const libraries = [{ id: 'films', name: 'Films', kind: 'movies', audience: 'everyone' }];
const film = (n) => ({ id: `f${n}`, library: 'films', kind: 'movie', title: `Film ${n}`, show: '', artist: '', album: '', folder: '', genre: '', tags: [], year: 0, added: n, season: 0, episode: 0, track: 0 });
const items = Array.from({ length: 1200 }, (_, i) => film(i + 1));

/** A box: `cards` answers pages, or fails with a status like an older box. */
function box({ status = 0 } = {}) {
  const asked = { cards: 0, items: 0 };
  return {
    asked,
    async theaterCards(query) {
      asked.cards += 1;
      if (status) throw Object.assign(new Error(`Box error ${status}`), { status });
      return cardsPage(items, libraries, query);
    },
    async theaterItems() {
      asked.items += 1;
      return items;
    },
    async theater() {
      return { libraries };
    },
  };
}

test('a box with pages is asked for each page, never for its whole list', async () => {
  const b = box();
  const page = cardPager(b);
  const first = await page({ kind: 'movies', limit: 60 });
  assert.deepEqual([first.total, first.cards.length], [1200, 60]);
  await page({ kind: 'movies', offset: 60, limit: 60 });
  assert.deepEqual(b.asked, { cards: 2, items: 0 });
});

test('an older box (404) is read whole once, and pages come out the same', async () => {
  const b = box({ status: 404 });
  const page = cardPager(b);
  const first = await page({ kind: 'movies', sort: 'added', limit: 12 });
  assert.deepEqual([first.total, first.cards[0].title], [1200, 'Film 1200']);
  const second = await page({ kind: 'movies', offset: 12, limit: 12 });
  assert.equal(second.cards[0].title, 'Film 13'); // A to Z by number
  assert.deepEqual(b.asked, { cards: 1, items: 1 });
});

test('any other failure is passed on, not hidden', async () => {
  await assert.rejects(cardPager(box({ status: 500 }))({ kind: 'movies' }), /Box error 500/);
});

test('every card of a view comes in full pages', async () => {
  const b = box();
  const all = await everyCard(cardPager(b), { kind: 'movies' });
  assert.equal(all.length, 1200);
  assert.equal(new Set(all.map((c) => c.key)).size, 1200);
  assert.equal(b.asked.cards, 3); // 500 + 500 + 200
});

test('an edited item takes its place in the cards that hold it', () => {
  const cards = [
    { key: 'a', items: [film(1), film(2)], lead: film(1) },
    { key: 'b', items: [film(3)], lead: film(3) },
  ];
  const edited = { ...film(1), title: 'Renamed' };
  const next = withItem(cards, edited);
  assert.equal(next[0].lead.title, 'Renamed');
  assert.equal(next[0].items[0].title, 'Renamed');
  assert.equal(next[1], cards[1]);
});
