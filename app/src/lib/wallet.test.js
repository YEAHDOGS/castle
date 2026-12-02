import { test } from 'node:test';
import assert from 'node:assert/strict';
import { luhn, groupsOfFour, guessNetwork, cleanExpiry, parseMoney, money, generatePassword, randomBelow, CHARSETS, payeeKey, topPlaces } from './wallet.js';

test('the Luhn test passes test card numbers and catches a wrong digit', () => {
  for (const good of ['4111 1111 1111 1111', '5555555555554444', '378282246310005', '6011111111111117', '3530111333300000']) assert.ok(luhn(good), good);
  for (const bad of ['4111 1111 1111 1112', '5555555555554445', '1234', '', '4111 1111 1111 11']) assert.ok(!luhn(bad), bad);
});

test('card numbers show in groups of four and their network is guessed', () => {
  assert.equal(groupsOfFour('4111111111111111'), '4111 1111 1111 1111');
  assert.equal(groupsOfFour('37828224631'), '3782 8224 631');
  assert.equal(guessNetwork('4111'), 'visa');
  assert.equal(guessNetwork('5555 5555'), 'mastercard');
  assert.equal(guessNetwork('2221000000000009'), 'mastercard');
  assert.equal(guessNetwork('3782'), 'amex');
  assert.equal(guessNetwork('6011'), 'discover');
  assert.equal(guessNetwork('3530'), 'jcb');
  assert.equal(guessNetwork('9999'), '');
});

test('expiry and money read the ways people type them', () => {
  assert.equal(cleanExpiry('7/29'), '07/29');
  assert.equal(cleanExpiry('12 / 2031'), '12/31');
  assert.equal(cleanExpiry('13/29'), '');
  assert.equal(parseMoney('1,234.56'), 123456);
  assert.equal(parseMoney('(40.00)'), -4000);
  assert.equal(parseMoney('-$5'), -500);
  assert.equal(parseMoney('abc'), null);
  assert.equal(money(-123456), '−$1,234.56');
});

test('the generator gives the length asked, one of each chosen set, and nothing else', () => {
  for (let i = 0; i < 50; i++) {
    const pw = generatePassword({ length: 16, lower: true, upper: false, digits: true, symbols: false });
    assert.equal(pw.length, 16);
    assert.ok([...pw].every((c) => CHARSETS.lower.includes(c) || CHARSETS.digits.includes(c)), pw);
    assert.ok([...pw].some((c) => CHARSETS.digits.includes(c)), pw);
  }
  // Rejection sampling: a draw past the last whole multiple is drawn again.
  const draws = [2 ** 32 - 1, 7];
  assert.equal(randomBelow(10, (buf) => (buf[0] = draws.shift())), 7);
});

test('payees keep one key from charge to charge, as the box makes them', () => {
  // The same cases as money.rs payees_keep_one_key_from_charge_to_charge.
  assert.equal(payeeKey('STREAMFLIX.COM 866-000-0000 CA'), 'streamflix ca');
  assert.equal(payeeKey('Streamflix.com 12/03 CA'), 'streamflix ca');
  assert.equal(payeeKey('SQ *CORNER CAFE 0042'), 'corner cafe');
  assert.equal(payeeKey('POS PURCHASE Grocery Town #123'), 'grocery town');
  assert.equal(payeeKey('12345 678'), '12345 678', 'all digits: the first words as they are');
  assert.equal(payeeKey(''), '');
});

test('places add up money out by payee, the most spent first', () => {
  const txns = [
    { description: 'SQ *CORNER CAFE 0042', amount: -450, category: 'Dining' },
    { description: 'Corner Cafe', amount: -500, category: 'Dining' },
    { description: 'POS PURCHASE Grocery Town #123', amount: -6000, category: 'Groceries' },
    { description: 'Payroll', amount: 100000, category: 'Income' },
    { description: 'Transfer to savings', amount: -50000, category: 'Transfers' },
    { description: 'Refund Grocery Town', amount: 300, category: 'Groceries' },
  ];
  assert.deepEqual(topPlaces(txns), [
    { key: 'grocery town', name: 'Grocery Town', spent: 6000, visits: 1 },
    { key: 'corner cafe', name: 'Corner Cafe', spent: 950, visits: 2 },
  ]);
  assert.equal(topPlaces(txns, { limit: 1 }).length, 1);
  assert.deepEqual(topPlaces([]), []);
});
