// Theater's list a page at a time from wherever the list lives. The box answers
// GET /theater/cards (castled/src/theater/cards.rs) and the demo the same way. A box older
// than that call answers 404: then its whole list is read once and the pages are worked out
// here by the same rules (theater-cards.js), so Theater still works against it.

import { cardsPage, MAX_LIMIT } from './theater-cards.js';

/**
 * A function that answers one page for a query { kind, q, sort, group, role, offset, limit }:
 * { total, offset, cards, groups, sort, group, groupings }. Make a new one after the
 * libraries change, so an older box's list is read again.
 */
export function cardPager(source) {
  let whole = null; // a promise of { items, libraries } once the box is known to be older
  return async function page(query) {
    if (!whole) {
      try {
        return await source.theaterCards(query);
      } catch (err) {
        if (err?.status !== 404 && err?.status !== 405) throw err;
        whole = Promise.all([source.theaterItems(), source.theater()]).then(([items, overview]) => ({ items, libraries: overview.libraries }));
        whole.catch(() => (whole = null));
      }
    }
    const { items, libraries } = await whole;
    return cardsPage(items, libraries, query);
  };
}

/** Every card of a query, a full page at a time. */
export async function everyCard(page, query) {
  const cards = [];
  for (;;) {
    const next = await page({ ...query, offset: cards.length, limit: MAX_LIMIT });
    cards.push(...next.cards);
    if (!next.cards.length || cards.length >= next.total) return cards;
  }
}

/** The cards again with `updated` in place of the item of the same id, in each card's items and lead. */
export function withItem(cards, updated) {
  return cards.map((card) => {
    if (!card.items.some((i) => i.id === updated.id)) return card;
    return { ...card, items: card.items.map((i) => (i.id === updated.id ? updated : i)), lead: card.lead.id === updated.id ? updated : card.lead };
  });
}
