import { test } from 'node:test';
import assert from 'node:assert/strict';
import { luhn, groupsOfFour, guessNetwork, cleanExpiry, parseMoney, money, generatePassword, randomBelow, CHARSETS } from './wallet.js';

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
