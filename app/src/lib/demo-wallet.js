// The demo's Wallet: one made-up person's cards, keys, accounts, receipts and coupons, in
// the shapes the box answers (castled/src/wallet.rs). Every name, number and key here is
// invented: the cards are the public test numbers every payment form accepts, the banks
// are "Example Bank" and "Sample Credit Union", and the keys say EXAMPLE in them.
// Dates are made from today, so every view has something current to show. Changes stay
// until a reload (the showcase build refuses them, see showcase.js).

import { luhn, guessNetwork, digitsOf, daysUntil, expiryDays, today } from './wallet.js';

const DAY = 24 * 60 * 60 * 1000;
const DEBT = ['credit', 'loan'];
const TRANSFERS = 'Transfers';
const SECRET_FIELDS = ['number', 'cvc', 'password', 'totp', 'secret', 'text'];

const ymd = (date) => today(date);
const daysFrom = (n, from = new Date()) => {
  const d = new Date(from.getFullYear(), from.getMonth(), from.getDate());
  d.setDate(d.getDate() + n);
  return ymd(d);
};
const monthOf = (date) => date.slice(0, 7);
const prevMonth = (ym) => {
  const [y, m] = ym.split('-').map(Number);
  const d = new Date(y, m - 2, 1);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, '0')}`;
};
const addMonths = (date, n) => {
  const [y, m, d] = date.split('-').map(Number);
  const out = new Date(y, m - 1 + n, Math.min(d, 28));
  return ymd(out);
};
const copy = (v) => structuredClone(v);
const fail = (msg) => Promise.reject(new Error(msg));

/** A small, repeatable random, so the demo's numbers are the same every visit. */
function seeded(seed) {
  let s = seed;
  return () => {
    s = (s * 1664525 + 1013904223) % 4294967296;
    return s / 4294967296;
  };
}

const RULES = [
  { contains: 'payroll', category: 'Income' },
  { contains: 'transfer', category: TRANSFERS },
  { contains: 'payment thank you', category: TRANSFERS },
  { contains: 'rent', category: 'Housing' },
  { contains: 'market', category: 'Groceries' },
  { contains: 'cafe', category: 'Dining' },
  { contains: 'noodle', category: 'Dining' },
  { contains: 'fuel', category: 'Transport' },
  { contains: 'transit', category: 'Transport' },
  { contains: 'streamflix', category: 'Subscriptions' },
  { contains: 'tunebox', category: 'Subscriptions' },
  { contains: 'clouddrive', category: 'Subscriptions' },
  { contains: 'domain', category: 'Subscriptions' },
  { contains: 'store', category: 'Shopping' },
  { contains: 'barn', category: 'Shopping' },
  { contains: 'power', category: 'Utilities' },
  { contains: 'internet', category: 'Utilities' },
  { contains: 'pharmacy', category: 'Health' },
];

function categorise(rules, description, amount) {
  const lower = description.toLowerCase();
  const rule = rules.find((r) => lower.includes(r.contains.toLowerCase()));
  if (rule) return rule.category;
  return amount > 0 ? 'Income' : 'Other';
}

const payeeKey = (description) => description.toLowerCase().replace(/[^a-z ]/g, ' ').replace(/\s+/g, ' ').trim().split(' ').slice(0, 3).join(' ');

function buildItems(now) {
  const soon = new Date(now.getFullYear(), now.getMonth(), 1); // runs out at the end of this month
  const later = new Date(now.getFullYear() + 3, 5, 1);
  const exp = (d) => `${String(d.getMonth() + 1).padStart(2, '0')}/${String(d.getFullYear()).slice(-2)}`;
  const t = now.getTime();
  return [
    { id: 'c1', kind: 'card', label: 'Everyday Visa', colour: '#1e3a8a', network: 'visa', number: '4111111111111111', last4: '1111', expiry: exp(later), cvc: '123', nameOnCard: 'ALEX SAMPLE', postcode: '00000', notes: 'The one for groceries.', created: t - 400 * DAY, updated: t - 20 * DAY },
    { id: 'c2', kind: 'card', label: 'Travel Mastercard', colour: '#7c2d12', network: 'mastercard', number: '5555555555554444', last4: '4444', expiry: exp(soon), cvc: '321', nameOnCard: 'ALEX SAMPLE', postcode: '00000', notes: 'Renewal card is in the mail.', created: t - 900 * DAY, updated: t - 90 * DAY },
    { id: 'c3', kind: 'card', label: 'Store card', colour: '#065f46', network: 'amex', number: '', last4: '0005', expiry: exp(later), cvc: '', nameOnCard: '', postcode: '', notes: 'Only the last four are kept.', created: t - 200 * DAY, updated: t - 200 * DAY },
    { id: 'l1', kind: 'login', label: 'Example Bank', site: 'examplebank.example', address: 'https://examplebank.example/login', username: 'alex.sample', password: 'Tide-Lantern-42-Orbit', totp: 'JBSWY3DPEHPK3PXP', notes: '', created: t - 300 * DAY, updated: t - 30 * DAY },
    { id: 'l2', kind: 'login', label: 'Sample Credit Union', site: 'samplecu.example', address: 'https://samplecu.example', username: 'asample', password: 'q7#Rk2!vNw9pLm', notes: 'Security question answer: a made-up word.', created: t - 250 * DAY, updated: t - 250 * DAY },
    { id: 'l3', kind: 'login', label: 'Streamflix', site: 'streamflix.example', address: 'https://streamflix.example', username: 'alex@example.com', password: 'popcorn-Comet-88', notes: '', created: t - 100 * DAY, updated: t - 100 * DAY },
    { id: 'k1', kind: 'key', label: 'Payments test key', keyKind: 'api', secret: 'sk_test_EXAMPLE0000000000000000000000', notes: 'Test mode only.', created: t - 60 * DAY, updated: t - 60 * DAY },
    { id: 'k2', kind: 'key', label: 'Laptop SSH key', keyKind: 'ssh', secret: '-----BEGIN OPENSSH PRIVATE KEY-----\nEXAMPLEEXAMPLEEXAMPLEEXAMPLEEXAMPLE\nNOTAREALKEYNOTAREALKEYNOTAREALKEY00\n-----END OPENSSH PRIVATE KEY-----', notes: '', created: t - 500 * DAY, updated: t - 500 * DAY },
    { id: 'k3', kind: 'key', label: 'Hardware wallet words', keyKind: 'recovery', secret: 'example sample demo words only never real twelve placeholder harbor lemon violet quiet', notes: 'Paper copy in the safe.', created: t - 700 * DAY, updated: t - 700 * DAY },
    { id: 'k4', kind: 'key', label: 'Home Wi-Fi', keyKind: 'wifi', secret: 'castle-guest-EXAMPLE', notes: 'Network: Example-Home', created: t - 30 * DAY, updated: t - 30 * DAY },
    { id: 'k5', kind: 'key', label: 'Photo editor licence', keyKind: 'licence', secret: 'EXMPL-0000-1111-2222-3333', notes: '', created: t - 150 * DAY, updated: t - 150 * DAY },
    { id: 'n1', kind: 'note', label: 'Gym locker', text: 'Combination 12-34-56 (sample).', notes: '', created: t - 10 * DAY, updated: t - 10 * DAY },
  ];
}

const ACCOUNTS = [
  { id: 'chk', name: 'Everyday checking', kind: 'checking', institution: 'Example Bank', last4: '1234', currency: 'USD' },
  { id: 'sav', name: 'Rainy day savings', kind: 'savings', institution: 'Example Bank', last4: '5678', currency: 'USD' },
  { id: 'cc', name: 'Credit card', kind: 'credit', institution: 'Sample Credit Union', last4: '1111', currency: 'USD' },
  { id: 'brk', name: 'Index funds', kind: 'brokerage', institution: 'Example Brokerage', last4: '9012', currency: 'USD' },
  { id: 'ret', name: 'Retirement', kind: 'retirement', institution: 'Example Brokerage', last4: '3456', currency: 'USD' },
  { id: 'loan', name: 'Car loan', kind: 'loan', institution: 'Sample Credit Union', last4: '7788', currency: 'USD' },
];

// What the two investment accounts hold; today's balance of each is their total.
const HOLDINGS = [
  { id: 'h1', account: 'brk', symbol: 'VTI', name: 'Total stock market fund', shares: 80, price: 28540, cost: 1850000 },
  { id: 'h2', account: 'brk', symbol: 'VXUS', name: 'International stock fund', shares: 95, price: 6215, cost: 560000 },
  { id: 'h3', account: 'brk', symbol: '', name: 'Cash', shares: 1, price: 266375, cost: 0 },
  { id: 'h4', account: 'ret', symbol: '', name: 'Target date 2055 fund', shares: 410.5, price: 12315, cost: 4600000 },
  { id: 'h5', account: 'ret', symbol: 'BND', name: 'Total bond fund', shares: 120, price: 7280, cost: 900000 },
];
const HOLDS = ['brokerage', 'retirement'];
const holdingValue = (h) => Math.round(h.shares * h.price);

function buildBalances(now) {
  const out = [];
  const start = { chk: 420000, sav: 1500000, cc: 180000, brk: 2600000, ret: 5200000, loan: 1450000 };
  const step = { chk: 15000, sav: 50000, cc: -4000, brk: 45000, ret: 60000, loan: -38000 };
  const rand = seeded(7);
  for (let m = 12; m >= 0; m--) {
    const date = daysFrom(-m * 30, now);
    for (const a of ACCOUNTS) {
      const wobble = a.kind === 'brokerage' || a.kind === 'retirement' ? Math.round((rand() - 0.4) * 120000) : Math.round((rand() - 0.5) * 20000);
      out.push({ id: `b-${a.id}-${m}`, account: a.id, date, amount: Math.max(0, start[a.id] + step[a.id] * (12 - m) + wobble), source: m === 0 ? 'import' : 'typed' });
    }
  }
  return out;
}

function buildTransactions(now) {
  const out = [];
  const rand = seeded(42);
  let n = 0;
  const add = (account, date, amount, description, memo = '') => {
    if (date > ymd(now)) return;
    out.push({ id: `t${++n}`, account, date, amount, description, memo, category: categorise(RULES, description, amount), manual: false, receipt: null });
  };
  const first = new Date(now.getFullYear(), now.getMonth() - 5, 1);
  for (let m = 0; m < 6; m++) {
    const base = new Date(first.getFullYear(), first.getMonth() + m, 1);
    const on = (day) => ymd(new Date(base.getFullYear(), base.getMonth(), day));
    add('chk', on(1), 240000, 'PAYROLL EXAMPLE EMPLOYER');
    add('chk', on(15), 240000, 'PAYROLL EXAMPLE EMPLOYER');
    add('chk', on(1), -165000, 'RENT SAMPLE PROPERTIES');
    add('chk', on(3), -50000, 'TRANSFER TO SAVINGS');
    add('sav', on(3), 50000, 'TRANSFER FROM CHECKING');
    add('chk', on(18), -38000, 'SAMPLE CU LOAN PAYMENT TRANSFER');
    add('chk', on(9), -Math.round(7000 + rand() * 4000), 'CITY POWER CO');
    add('chk', on(14), -6500, 'FAST INTERNET EXAMPLE');
    add('cc', on(5), -1549, 'STREAMFLIX.EXAMPLE');
    add('cc', on(12), -1099, 'TUNEBOX MUSIC');
    add('cc', on(20), -299, 'CLOUDDRIVE STORAGE');
    add('chk', on(22), -Math.round(90000 + rand() * 30000), 'SAMPLE CU PAYMENT THANK YOU');
    for (let w = 0; w < 4; w++) {
      add('cc', on(2 + w * 7), -Math.round(6000 + rand() * 8000), 'GREEN BASKET MARKET');
      add('cc', on(4 + w * 7), -Math.round(600 + rand() * 1400), w % 2 ? 'CORNER CAFE' : 'NOODLE HOUSE');
      if (w % 2 === 0) add('cc', on(6 + w * 7), -Math.round(3500 + rand() * 2500), 'FUEL STOP 0042');
    }
    if (rand() > 0.3) add('cc', on(17), -Math.round(2000 + rand() * 9000), 'EVERYTHING STORE ONLINE');
    if (rand() > 0.6) add('cc', on(25), -Math.round(1200 + rand() * 3000), 'NEIGHBORHOOD PHARMACY');
  }
  // A yearly charge: about a year ago and about three weeks ago.
  add('cc', daysFrom(-386, now), -1800, 'DOMAIN NAMES EXAMPLE');
  add('cc', daysFrom(-21, now), -1800, 'DOMAIN NAMES EXAMPLE');
  // The headphones on the receipt.
  add('cc', daysFrom(-10, now), -8999, 'EVERYTHING STORE #221');
  return out.sort((a, b) => (a.date < b.date ? 1 : -1));
}

function receiptPicture(store, total) {
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="360" height="560" viewBox="0 0 360 560"><rect width="360" height="560" fill="#f5f5f4"/>
<text x="180" y="60" text-anchor="middle" font-family="monospace" font-size="22" fill="#111">${store}</text>
<text x="180" y="88" text-anchor="middle" font-family="monospace" font-size="13" fill="#555">SAMPLE RECEIPT</text>
<text x="30" y="160" font-family="monospace" font-size="15" fill="#222">WIRELESS HEADPHONES</text><text x="330" y="160" text-anchor="end" font-family="monospace" font-size="15" fill="#222">${total}</text>
<line x1="30" y1="420" x2="330" y2="420" stroke="#999" stroke-dasharray="4 4"/>
<text x="30" y="450" font-family="monospace" font-size="17" fill="#111">TOTAL</text><text x="330" y="450" text-anchor="end" font-family="monospace" font-size="17" fill="#111">${total}</text></svg>`;
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

function buildReceipts(now) {
  return [
    { id: 'r1', store: 'Everything Store', date: daysFrom(-10, now), total: 8999, paidWith: 'c1', returnBy: daysFrom(20, now), warrantyUntil: daysFrom(355, now), notes: 'Wireless headphones, black.', file: { mime: 'image/svg+xml', size: 1820 }, txn: null },
    { id: 'r2', store: 'Hardware Barn', date: daysFrom(-75, now), total: 12950, paidWith: 'cc', returnBy: daysFrom(-45, now), warrantyUntil: daysFrom(655, now), notes: 'Cordless drill and two batteries.', file: null, txn: null },
    { id: 'r3', store: 'Green Basket Market', date: daysFrom(-3, now), total: 8412, paidWith: 'c1', returnBy: '', warrantyUntil: '', notes: '', file: null, txn: null },
    { id: 'r4', store: 'Phone Shop Example', date: daysFrom(-340, now), total: 39900, paidWith: 'c2', returnBy: '', warrantyUntil: daysFrom(25, now), notes: 'Phone, one-year warranty.', file: null, txn: null },
  ];
}

function buildCoupons(now) {
  return [
    { id: 'p1', store: 'Green Basket Market', offer: '$5 off $25 or more', code: 'SAVE5NOW', expires: daysFrom(3, now), used: false, notes: '', file: null },
    { id: 'p2', store: 'Everything Store', offer: '20% off one item', code: 'EXAMPLE20', expires: daysFrom(25, now), used: false, notes: 'Not on electronics.', file: null },
    { id: 'p3', store: 'Noodle House', offer: 'Free dumplings with two mains', code: '', expires: null, used: false, notes: 'Show the card at the till.', file: null },
    { id: 'p4', store: 'Corner Cafe', offer: 'Free coffee', code: 'BEAN-FREE', expires: daysFrom(-4, now), used: false, notes: '', file: null },
    { id: 'p5', store: 'Fuel Stop', offer: '10¢ off a gallon', code: 'FUEL10', expires: daysFrom(40, now), used: true, notes: '', file: null },
  ];
}

export class DemoWallet {
  constructor() {
    const now = new Date();
    this.items = buildItems(now);
    this.accounts = copy(ACCOUNTS);
    this.balances = buildBalances(now);
    this.transactions = buildTransactions(now);
    this.rules = copy(RULES);
    this.dismissed = ['rent sample properties']; // shows the "not a subscription" list
    this.receipts = buildReceipts(now);
    this.coupons = buildCoupons(now);
    this.files = new Map([['r1', receiptPicture('EVERYTHING STORE', '$89.99')]]);
    this.n = 1000;
    this.holdings = HOLDINGS.map((h) => ({ ...h, priceDate: ymd(now) }));
    this.balances = this.balances.filter((b) => !(HOLDINGS.some((h) => h.account === b.account) && b.date === ymd(now)));
    for (const id of ['brk', 'ret']) this.#followHoldings(id);
  }

  #id(prefix) {
    return `${prefix}${++this.n}`;
  }

  // ------------------------------------------------------------ what the lists show

  #listed(item) {
    const has = Object.fromEntries(SECRET_FIELDS.map((f) => [f, !!item[f]]));
    return { id: item.id, kind: item.kind, label: item.label, colour: item.colour || '', network: item.network || '', last4: item.last4 || '', expiry: item.expiry || '', site: item.site || '', keyKind: item.keyKind || '', updated: item.updated, has };
  }

  #couponView(c) {
    return { id: c.id, store: c.store, offer: c.offer, expires: c.expires, used: c.used, notes: c.notes, hasCode: !!c.code, file: c.file, days: c.expires ? daysUntil(c.expires) : null };
  }

  #holdingsOf(account) {
    const list = this.holdings.filter((h) => h.account === account).map((h) => ({ ...h, value: holdingValue(h), gain: h.cost > 0 ? holdingValue(h) - h.cost : null }));
    list.sort((a, b) => b.value - a.value);
    const known = list.filter((h) => h.cost > 0);
    return {
      holdings: list,
      holdingsValue: list.reduce((s, h) => s + h.value, 0),
      holdingsCost: known.reduce((s, h) => s + h.cost, 0),
      holdingsGain: known.reduce((s, h) => s + h.gain, 0),
    };
  }

  // As on the box: today's balance of an account that holds shares is their total.
  #followHoldings(account) {
    const held = this.#holdingsOf(account);
    if (!held.holdings.length) return;
    const day = ymd(new Date());
    this.balances = this.balances.filter((b) => !(b.account === account && b.date === day && b.source === 'holdings'));
    this.balances.push({ id: this.#id('b'), account, date: day, amount: held.holdingsValue, source: 'holdings' });
  }

  #accountView(a) {
    const b = this.#latestBalance(a.id);
    const mine = this.transactions.filter((t) => t.account === a.id);
    return { ...a, debt: DEBT.includes(a.kind), balance: b ? b.amount : null, balanceDate: b ? b.date : null, latest: mine.slice(0, 3).map((t) => ({ date: t.date, description: t.description, amount: t.amount })), transactions: mine.length, holds: HOLDS.includes(a.kind), ...this.#holdingsOf(a.id) };
  }

  #latestBalance(account, upTo = null) {
    return this.balances.filter((b) => b.account === account && (!upTo || b.date <= upTo)).sort((a, b) => (a.date < b.date ? 1 : -1))[0] || null;
  }

  #netWorth(upTo = null) {
    let assets = 0;
    let debts = 0;
    let asOf = '';
    for (const a of this.accounts) {
      const b = this.#latestBalance(a.id, upTo);
      if (!b) continue;
      if (DEBT.includes(a.kind)) debts += b.amount;
      else assets += b.amount;
      if (b.date > asOf) asOf = b.date;
    }
    return { assets, debts, net: assets - debts, asOf };
  }

  #subscriptions() {
    const groups = new Map();
    for (const t of this.transactions) {
      if (t.amount >= 0 || t.category === TRANSFERS) continue;
      const key = payeeKey(t.description);
      if (!groups.has(key)) groups.set(key, []);
      groups.get(key).push(t);
    }
    const out = [];
    const todayStr = today();
    for (const [key, list] of groups) {
      const sorted = [...list].sort((a, b) => (a.date < b.date ? -1 : 1));
      const gaps = sorted.slice(1).map((t, i) => (new Date(t.date) - new Date(sorted[i].date)) / DAY);
      const last = sorted.at(-1);
      const amounts = sorted.map((t) => -t.amount);
      const similar = amounts.every((a) => Math.abs(a - amounts.at(-1)) <= amounts.at(-1) * 0.2);
      let period = '';
      if (sorted.length >= 3 && similar && gaps.every((g) => g >= 26 && g <= 35)) period = 'monthly';
      else if (sorted.length >= 2 && similar && gaps.every((g) => g >= 350 && g <= 380)) period = 'yearly';
      if (!period) continue;
      const amount = amounts.at(-1);
      const next = addMonths(last.date, period === 'monthly' ? 1 : 12);
      out.push({ key, payee: last.description, period, amount, yearly: period === 'monthly' ? amount * 12 : amount, last: last.date, next, count: sorted.length, account: last.account, category: last.category, active: daysUntil(next) > (period === 'monthly' ? -15 : -45), dismissed: this.dismissed.includes(key) });
    }
    void todayStr;
    return out.sort((a, b) => (a.next < b.next ? -1 : 1));
  }

  // ------------------------------------------------------------ reads

  async walletOverview() {
    const counts = { cards: 0, logins: 0, keys: 0, notes: 0 };
    for (const i of this.items) counts[{ card: 'cards', login: 'logins', key: 'keys', note: 'notes' }[i.kind]]++;
    Object.assign(counts, { accounts: this.accounts.length, receipts: this.receipts.length, coupons: this.coupons.filter((c) => !c.used).length });
    const attention = [];
    for (const c of this.coupons) {
      const days = c.expires ? daysUntil(c.expires) : null;
      if (!c.used && days != null && days >= 0 && days <= 14) attention.push({ kind: 'coupon', id: c.id, title: `${c.store}: ${c.offer}`, detail: 'Coupon ends', date: c.expires, days });
    }
    for (const r of this.receipts) {
      const back = r.returnBy ? daysUntil(r.returnBy) : null;
      if (back != null && back >= 0 && back <= 30) attention.push({ kind: 'return', id: r.id, title: r.store, detail: 'Return window ends', date: r.returnBy, days: back });
      const warranty = r.warrantyUntil ? daysUntil(r.warrantyUntil) : null;
      if (warranty != null && warranty >= 0 && warranty <= 45) attention.push({ kind: 'warranty', id: r.id, title: r.store, detail: 'Warranty ends', date: r.warrantyUntil, days: warranty });
    }
    for (const i of this.items) {
      const days = i.kind === 'card' ? expiryDays(i.expiry) : null;
      if (days != null && days <= 60) attention.push({ kind: 'card', id: i.id, title: i.label, detail: days < 0 ? 'Card has expired' : 'Card expires', date: '', days });
    }
    attention.sort((a, b) => a.days - b.days);
    const upcoming = this.#subscriptions().filter((s) => s.active && !s.dismissed && daysUntil(s.next) <= 14);
    return copy({ counts, netWorth: this.#netWorth(), attention, upcoming });
  }

  async walletItems() {
    return this.items.map((i) => this.#listed(i)).sort((a, b) => a.label.localeCompare(b.label));
  }

  async walletItem(id) {
    const i = this.items.find((x) => x.id === id);
    if (!i) return fail('That is not in your wallet');
    return { ...this.#listed(i), nameOnCard: i.nameOnCard || '', postcode: i.postcode || '', address: i.address || '', username: i.username || '', notes: i.notes || '', created: i.created };
  }

  /** The demo has no secrets to work codes out from: a made-up code that changes every 30 seconds. */
  async walletCode(id) {
    const item = this.items.find((x) => x.id === id);
    if (!item?.totp) return fail('This login has no authenticator secret');
    const now = Math.floor(Date.now() / 1000);
    const step = Math.floor(now / 30);
    return { code: String((step * 7919 + 104729) % 1000000).padStart(6, '0'), secondsLeft: 30 - (now % 30), period: 30 };
  }

  async walletReveal(id, field) {
    const item = this.items.find((x) => x.id === id) || this.coupons.find((x) => x.id === id);
    if (!item || !(field in item) || !item[field]) return fail('Nothing is kept there');
    return { value: item[field] };
  }

  async walletMoney(month = '') {
    const months = [...new Set(this.transactions.map((t) => monthOf(t.date)))].sort().reverse();
    // A month only days old says little: until the 8th, the month before is shown first.
    const fresh = months[0] === monthOf(today()) && new Date().getDate() < 8 && months[1];
    const chosen = month && months.includes(month) ? month : (fresh ? months[1] : months[0]) || monthOf(today());
    const prev = prevMonth(chosen);
    const spendIn = (ym) => {
      const by = new Map();
      for (const t of this.transactions) {
        if (monthOf(t.date) !== ym || t.amount >= 0 || t.category === TRANSFERS) continue;
        by.set(t.category, (by.get(t.category) || 0) - t.amount);
      }
      return by;
    };
    const now = spendIn(chosen);
    const before = spendIn(prev);
    const categories = [...new Set([...now.keys(), ...before.keys()])].map((category) => ({ category, amount: now.get(category) || 0, prev: before.get(category) || 0 })).sort((a, b) => b.amount - a.amount);
    const sum = (m) => [...m.values()].reduce((a, b) => a + b, 0);
    const monthly = months.slice(0, 6).reverse().map((ym) => {
      let income = 0;
      let spending = 0;
      for (const t of this.transactions) {
        if (monthOf(t.date) !== ym || t.category === TRANSFERS) continue;
        if (t.amount > 0) income += t.amount;
        else spending -= t.amount;
      }
      return { month: ym, income, spending };
    });
    const dates = [...new Set(this.balances.map((b) => b.date))].sort();
    const series = dates.map((date) => ({ date, ...this.#netWorth(date) })).map(({ date, assets, debts, net }) => ({ date, assets, debts, net }));
    const accounts = this.accounts.map((a) => this.#accountView(a));
    const subs = this.#subscriptions();
    return copy({
      accounts,
      netWorth: this.#netWorth(),
      series,
      months: monthly,
      spending: { month: chosen, prev, categories, total: sum(now), prevTotal: sum(before) },
      monthsWithData: months,
      categories: [...new Set([...this.rules.map((r) => r.category), 'Income', 'Other'])].sort(),
      subscriptions: subs.filter((s) => !s.dismissed),
      dismissed: subs.filter((s) => s.dismissed).map((s) => ({ key: s.key, payee: s.payee })),
    });
  }

  async walletTransactions(account = '', month = '') {
    return copy(this.transactions.filter((t) => (!account || t.account === account) && (!month || monthOf(t.date) === month)));
  }

  async walletBalances(account) {
    return copy(this.balances.filter((b) => b.account === account).sort((a, b) => (a.date < b.date ? 1 : -1)));
  }

  async walletRules() {
    return copy(this.rules);
  }

  async walletReceipts() {
    const labelOf = (id) => this.items.find((i) => i.id === id)?.label || this.accounts.find((a) => a.id === id)?.name || '';
    const receipts = this.receipts.map((r) => {
      const match = r.txn ? null : this.transactions.find((t) => t.date === r.date && t.amount === -r.total);
      return { ...r, paidWithLabel: labelOf(r.paidWith), suggest: match ? { id: match.id, date: match.date, description: match.description, amount: match.amount } : null };
    }).sort((a, b) => (a.date < b.date ? 1 : -1));
    const byMonth = new Map();
    for (const r of this.receipts) {
      const m = byMonth.get(monthOf(r.date)) || { month: monthOf(r.date), total: 0, count: 0 };
      m.total += r.total;
      m.count++;
      byMonth.set(m.month, m);
    }
    const todayStr = today();
    const ending = (field) => this.receipts.filter((r) => r[field] && r[field] >= todayStr).sort((a, b) => (a[field] < b[field] ? -1 : 1)).map((r) => r.id);
    return copy({ receipts, months: [...byMonth.values()].sort((a, b) => (a.month < b.month ? 1 : -1)), returnable: ending('returnBy'), warranty: ending('warrantyUntil') });
  }

  async walletCoupons() {
    const views = this.coupons.map((c) => this.#couponView(c));
    const soonest = (a, b) => (a.expires || '9999') < (b.expires || '9999') ? -1 : 1;
    return copy({
      active: views.filter((c) => !c.used && (c.days == null || c.days >= 0)).sort(soonest),
      expired: views.filter((c) => !c.used && c.days != null && c.days < 0).sort(soonest).reverse(),
      used: views.filter((c) => c.used),
    });
  }

  async walletFile(owner) {
    const url = this.files.get(owner);
    if (!url) return fail('No file is kept for that');
    return url;
  }

  async walletImportPreview(account, text, mapping = null) {
    const lines = String(text).split(/\r?\n/).filter((l) => l.trim());
    if (/<OFX>/i.test(text)) return { format: 'ofx', columns: [], rows: [], guess: null, parsed: [], count: 0, problems: ['The demo does not read OFX files'], balance: null };
    const rows = lines.slice(0, 8).map((l) => l.split(','));
    const columns = rows[0] || [];
    const find = (re) => columns.findIndex((c) => re.test(c));
    const guess = mapping ? { ...mapping } : { headerRow: 0, date: find(/date/i), description: find(/desc|payee|name/i), amount: find(/amount/i), debit: find(/debit/i), credit: find(/credit/i), memo: find(/memo/i), dayFirst: false, negate: false };
    const missing = guess.date < 0 ? 'choose the date column' : guess.description < 0 ? 'choose the description column' : guess.amount < 0 && guess.debit < 0 && guess.credit < 0 ? 'choose the amount column, or the debit and credit columns' : null;
    const cents = (v) => Math.round(Number(v) * 100) || 0;
    const amountOf = (r) => (guess.amount >= 0 ? cents(r[guess.amount]) : cents(r[guess.credit]) - cents(r[guess.debit])) * (guess.negate ? -1 : 1);
    // 05/01/2026 as the box reads it: month first unless the person said day first.
    const dateOf = (v = '') => {
      const m = /^(\d{1,2})\/(\d{1,2})\/(\d{4})$/.exec(v.trim());
      if (!m) return v;
      const [month, day] = guess.dayFirst ? [m[2], m[1]] : [m[1], m[2]];
      return `${m[3]}-${month.padStart(2, '0')}-${day.padStart(2, '0')}`;
    };
    const parsed = missing ? [] : rows.slice(1).map((r) => ({ date: dateOf(r[guess.date]), description: r[guess.description] || '', amount: amountOf(r) }));
    return { format: 'csv', columns, rows: rows.slice(1), guess, parsed, count: missing ? 0 : Math.max(0, lines.length - 1), problems: missing ? Math.max(0, lines.length - 1) : 0, missing, balance: null };
  }

  // ------------------------------------------------------------ writes (kept until a reload)

  async walletSave(item) {
    if (!item.label?.trim()) return fail('Give it a name');
    let found = item.id ? this.items.find((i) => i.id === item.id) : null;
    if (item.number) {
      if (!luhn(item.number)) return fail('That card number does not pass the check: look for a mistyped digit');
      item.number = digitsOf(item.number);
      item.last4 = item.number.slice(-4);
      item.network = item.network || guessNetwork(item.number);
    }
    if (!found) {
      found = { id: this.#id(item.kind[0]), created: Date.now() };
      this.items.push(found);
    }
    for (const [key, value] of Object.entries(item)) {
      if (key === 'id') continue;
      if (SECRET_FIELDS.includes(key) && value == null) continue; // null keeps what is there
      found[key] = value;
    }
    found.updated = Date.now();
    return this.#listed(found);
  }

  async walletDelete(id) {
    this.items = this.items.filter((i) => i.id !== id);
  }

  async walletAccountSave(account) {
    if (!account.name?.trim()) return fail('Give the account a name');
    const found = account.id && this.accounts.find((a) => a.id === account.id);
    if (found) Object.assign(found, account);
    else this.accounts.push({ ...account, id: this.#id('a'), currency: account.currency || 'USD' });
    return copy(found || this.accounts.at(-1));
  }

  async walletAccountDelete(id) {
    this.accounts = this.accounts.filter((a) => a.id !== id);
    this.transactions = this.transactions.filter((t) => t.account !== id);
    this.balances = this.balances.filter((b) => b.account !== id);
    this.holdings = this.holdings.filter((h) => h.account !== id);
  }

  async walletHoldingSave(holding) {
    const found = holding.id && this.holdings.find((h) => h.id === holding.id);
    const account = this.accounts.find((a) => a.id === (found ? found.account : holding.account));
    if (!account || !HOLDS.includes(account.kind)) return fail('only a brokerage or retirement account holds shares');
    if (!holding.symbol?.trim() && !holding.name?.trim()) return fail('give it a symbol or a name');
    if (!(holding.shares > 0)) return fail('the number of shares is more than nothing, like 12.5');
    const fields = { account: account.id, symbol: (holding.symbol || '').trim().toUpperCase(), name: (holding.name || '').trim(), shares: Math.round(holding.shares * 1e6) / 1e6, price: holding.price || 0, priceDate: holding.priceDate || ymd(new Date()), cost: holding.cost || 0 };
    if (found) Object.assign(found, fields);
    else this.holdings.push({ id: this.#id('h'), ...fields });
    this.#followHoldings(account.id);
    return copy(this.#accountView(account));
  }

  async walletHoldingDelete(id) {
    const found = this.holdings.find((h) => h.id === id);
    if (!found) return fail('not found');
    this.holdings = this.holdings.filter((h) => h.id !== id);
    this.#followHoldings(found.account);
    return copy(this.#accountView(this.accounts.find((a) => a.id === found.account)));
  }

  async walletBalanceAdd(account, date, amount) {
    const b = { id: this.#id('b'), account, date, amount, source: 'typed' };
    this.balances.push(b);
    return copy(b);
  }

  async walletBalanceDelete(id) {
    this.balances = this.balances.filter((b) => b.id !== id);
  }

  async walletImport(account, text, mapping = null) {
    const preview = await this.walletImportPreview(account, text);
    const g = mapping || preview.guess;
    if (!g) return { added: 0, skipped: 0, problems: preview.problems, balance: null };
    let added = 0;
    let skipped = 0;
    for (const row of preview.rows) {
      const date = row[g.date];
      const description = row[g.description] || '';
      let amount = Math.round(Number(row[g.amount]) * 100);
      if (g.negate) amount = -amount;
      if (!/^\d{4}-\d{2}-\d{2}$/.test(date || '') || !amount) {
        skipped++;
        continue;
      }
      if (this.transactions.some((t) => t.account === account && t.date === date && t.amount === amount && t.description === description)) {
        skipped++;
        continue;
      }
      this.transactions.unshift({ id: this.#id('t'), account, date, amount, description, memo: '', category: categorise(this.rules, description, amount), manual: false, receipt: null });
      added++;
    }
    return { added, skipped, problems: [], balance: null };
  }

  async walletCategory(id, category, all = false) {
    const t = this.transactions.find((x) => x.id === id);
    if (!t) return fail('That transaction is gone');
    const key = payeeKey(t.description);
    const hit = all ? this.transactions.filter((x) => payeeKey(x.description) === key) : [t];
    for (const x of hit) Object.assign(x, { category, manual: true });
    if (all) this.rules.unshift({ contains: key, category });
    return { changed: hit.length };
  }

  async walletRulesSave(rules) {
    this.rules = copy(rules);
    for (const t of this.transactions) if (!t.manual) t.category = categorise(this.rules, t.description, t.amount);
    return copy(this.rules);
  }

  async walletDismiss(key, undo = false) {
    this.dismissed = undo ? this.dismissed.filter((k) => k !== key) : [...new Set([...this.dismissed, key])];
    return { ok: true };
  }

  async walletReceiptSave(receipt) {
    if (!receipt.store?.trim()) return fail('Which store was it?');
    const found = receipt.id && this.receipts.find((r) => r.id === receipt.id);
    if (found) Object.assign(found, receipt);
    else this.receipts.push({ file: null, txn: null, ...receipt, id: this.#id('r') });
    return copy(found || this.receipts.at(-1));
  }

  async walletReceiptDelete(id) {
    this.receipts = this.receipts.filter((r) => r.id !== id);
    this.files.delete(id);
  }

  async walletReceiptLink(id, txn) {
    const r = this.receipts.find((x) => x.id === id);
    const t = this.transactions.find((x) => x.id === txn);
    if (!r || !t) return fail('That is gone');
    r.txn = txn;
    t.receipt = id;
    return { ok: true };
  }

  async walletCouponSave(coupon) {
    if (!coupon.store?.trim()) return fail('Which store is it for?');
    const found = coupon.id && this.coupons.find((c) => c.id === coupon.id);
    const clean = { ...coupon };
    if (clean.code == null) delete clean.code;
    if (found) Object.assign(found, clean);
    else this.coupons.push({ file: null, used: false, code: '', ...clean, id: this.#id('p') });
    return this.#couponView(found || this.coupons.at(-1));
  }

  async walletCouponDelete(id) {
    this.coupons = this.coupons.filter((c) => c.id !== id);
    this.files.delete(id);
  }

  async walletFileUpload(owner, file) {
    const url = URL.createObjectURL(file);
    this.files.set(owner, url);
    const meta = { mime: file.type, size: file.size };
    const target = this.receipts.find((r) => r.id === owner) || this.coupons.find((c) => c.id === owner);
    if (target) target.file = meta;
    return meta;
  }

  async walletFileDelete(owner) {
    this.files.delete(owner);
    const target = this.receipts.find((r) => r.id === owner) || this.coupons.find((c) => c.id === owner);
    if (target) target.file = null;
  }
}
