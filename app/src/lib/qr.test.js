// node --test src/lib/qr.test.js
//
// The QR encoder against known vectors. The whole-symbol vectors were made with the
// python-qrcode library (8.2), byte mode, level M, each of the eight masks forced: for every
// text and mask the two must agree on every square. Each is kept as the first 16 hex digits
// of the SHA-256 of the symbol's rows ("0101…" per row, joined by newlines), and one small
// symbol is written out in full so a failure can be looked at.
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { qrMatrix, qrSvg, qrPath, correction, formatBits, versionBits, capacity, dataFor, codewordsFor, penalty, QR_MAX_BYTES } from './qr.js';

const rowsOf = (modules) => modules.map((row) => row.map((m) => (m ? '1' : '0')).join(''));
const hashOf = (modules) => createHash('sha256').update(rowsOf(modules).join('\n')).digest('hex').slice(0, 16);

const VECTORS = [
  { text: 'Castle', version: 1, hashes: ['e15b2e3e846f94b7', '83e9d47af59e633e', '219dc8f395b7b54f', '52c71d4b0c489aa8', 'dfcf9d4bebf8649c', '32296228054bac66', '2878f8b553e68d11', '85b5cbec2c9b1d60'] },
  { text: 'https://c.dogs.red/home/invite?k=Zm9vYmFyYmF6cXV4MTIzNDU2Nzg5MA', version: 5, hashes: ['a80d039fce335fe7', '107811fe27c7445b', '038cc01c6653861e', 'c44a41db19dc685c', '5f4db19a1a67eb14', 'cca630cd174c1e3b', '9b896ffb31cc85fb', 'f8878de9c62d3250'] },
  // 121 characters: the first version that carries version information.
  { text: `https://c.dogs.red/the-longest-castle-name-allowed/invite?k=${'Ab3dEf6hIj9lMn2pQr5tUv8xYz1'.repeat(2)}0123456`, version: 7, hashes: ['09b564a4123faef8', '51e6364c8622b68d', 'fde046e1a8a3b01f', '9d5d0211bc1f75b8', '40786777909a7d76', '04c9b710cb473eac', '1028e61a86d2fc23', '8b13d17b0918347e'] },
  // Text outside ASCII goes in as UTF-8.
  { text: 'Castillo de la señora \u{1F3F0} café', version: 3, hashes: ['513832ebf5cb6208', 'c50239a9d05f4271', 'a24bcf95e8a9fec4', 'cd20956d218c17c5', '7c880f780af14023', 'bb209c454d12f149', '9c30326e39835f81', 'c46a0c4f0fcd77f5'] },
  // Version 10: a 16-bit length, and blocks of two sizes.
  { text: `https://c.dogs.red/claim?code=${'K7QW-9XPL-'.repeat(16)}END`, version: 10, hashes: ['b2ff93671f00564f', '2d31406746d9ef5c', 'c009f81a441af49b', '6a4e7750229b7b0c', '3f867b55aa0315b8', '5b10dfd67137ed06', '2a6e086b0ebb7cc0', '575e86b2d17c6b7e'] },
  // Digits stay in byte mode here (a reader does not mind).
  { text: '0123456789', version: 1, hashes: ['dcceac5fc5aaa1af', '6762f26f5034b491', '86687c587edbc878', '350f556972d865a1', 'a470fdbb571ae9ca', '1b9778d36d6f1df3', '5837159a85fdc403', '606c0dae34455788'] },
];

const CASTLE_MASK_2 = [
  '111111100100001111111', '100000100111001000001', '101110101011101011101', '101110101000001011101', '101110101011101011101', '100000101100101000001', '111111101010101111111',
  '000000001011100000000', '101111100100101111100', '010111000100100100101', '100101110001010011110', '001111001010000111111', '101000111011010011000', '000000001011111100100',
  '111111100110101101010', '100000101011111001101', '101110101100100001010', '101110101000100111100', '101110101011010000100', '100000100100000101100', '111111101111010010010',
];

test('every square agrees with the reference encoder, for every mask', () => {
  for (const v of VECTORS) {
    v.hashes.forEach((hash, mask) => {
      const made = qrMatrix(v.text, { mask });
      assert.equal(made.version, v.version, `${v.text}: version`);
      assert.equal(made.size, v.version * 4 + 17);
      assert.equal(hashOf(made.modules), hash, `${v.text}: mask ${mask}`);
    });
  }
});

test('"Castle" with mask 2, written out', () => {
  assert.deepEqual(rowsOf(qrMatrix('Castle', { mask: 2 }).modules), CASTLE_MASK_2);
});

test('Reed-Solomon: the textbook block', () => {
  // "HELLO WORLD" at 1-M, the worked example every QR tutorial uses.
  const data = [32, 91, 11, 120, 209, 114, 220, 77, 67, 64, 236, 17, 236, 17, 236, 17];
  assert.deepEqual(correction(data, 10), [196, 35, 39, 119, 235, 215, 231, 226, 93, 23]);
});

test('byte mode data: mode, length, bytes, terminator, padding', () => {
  // 0100 | 00000110 | "Castle" | 0000, then EC 11 EC 11 … to 16 codewords.
  assert.deepEqual(dataFor([...new TextEncoder().encode('Castle')], 1), [0x40, 0x64, 0x36, 0x17, 0x37, 0x46, 0xc6, 0x50, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11, 0xec, 0x11]);
  // A full symbol has no room for the terminator, and none is needed.
  const full = dataFor(new Array(14).fill(0x41), 1);
  assert.equal(full.length, 16);
  assert.equal(full[15], 0x10);
});

test('blocks are interleaved, data first', () => {
  // Version 4 at M: two blocks of 32, with 18 correction codewords each.
  const data = Array.from({ length: 64 }, (_, i) => i);
  const out = codewordsFor(data, 4);
  assert.equal(out.length, 64 + 36);
  assert.deepEqual(out.slice(0, 6), [0, 32, 1, 33, 2, 34]);
  const first = correction(data.slice(0, 32), 18);
  const second = correction(data.slice(32), 18);
  assert.deepEqual(out.slice(64, 68), [first[0], second[0], first[1], second[1]]);
});

test('format and version information: the standard\'s tables', () => {
  // ISO/IEC 18004, Annex C: level M with masks 0 to 7.
  const FORMAT_M = ['101010000010010', '101000100100101', '101111001111100', '101101101001011', '100010111111001', '100000011001110', '100111110010111', '100101010100000'];
  FORMAT_M.forEach((bits, mask) => assert.equal(formatBits(mask).toString(2).padStart(15, '0'), bits, `mask ${mask}`));
  // Annex D: versions 7 to 10.
  assert.equal(versionBits(7), 0x07c94);
  assert.equal(versionBits(8), 0x085bc);
  assert.equal(versionBits(9), 0x09a99);
  assert.equal(versionBits(10), 0x0a4d3);
});

test('how much each version holds', () => {
  assert.deepEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10].map(capacity), [14, 26, 42, 62, 84, 106, 122, 152, 180, 213]);
  assert.equal(QR_MAX_BYTES, 213);
  assert.equal(qrMatrix('a'.repeat(120)).version, 7); // a 120-character address
  assert.equal(qrMatrix('a'.repeat(213)).version, 10);
  assert.throws(() => qrMatrix('a'.repeat(214)), /too long/);
  assert.throws(() => qrMatrix('é'.repeat(107)), /too long/); // 214 bytes of UTF-8
});

test('the mask is picked by the standard\'s penalty rules', () => {
  // An empty 21 x 21 grid: rule 1 gives 19 for each of 42 lines, rule 2 gives 3 for each of
  // 400 blocks, rule 4 gives 100 for being all light.
  const empty = Array.from({ length: 21 }, () => new Array(21).fill(false));
  assert.equal(penalty(empty), 42 * 19 + 400 * 3 + 100);
  // A finder-like run with four light squares after it costs 40.
  const row = '10111010000'.split('').map((c) => c === '1');
  const one = Array.from({ length: 11 }, (_, y) => (y === 0 ? row : row.map((_, x) => (x + y) % 2 === 0)));
  const without = Array.from({ length: 11 }, (_, y) => row.map((_, x) => (x + y) % 2 === 0));
  assert.ok(penalty(one) >= penalty(without) + 40);
  for (const v of VECTORS) {
    const picked = qrMatrix(v.text);
    const scores = v.hashes.map((_, mask) => penalty(qrMatrix(v.text, { mask }).modules));
    assert.equal(picked.mask, scores.indexOf(Math.min(...scores)), v.text);
  }
});

test('the SVG: dark on light, a quiet zone, nothing from the text in the markup', () => {
  const svg = qrSvg('Castle', { title: 'Scan this to join "my" castle' });
  assert.match(svg, /^<svg xmlns="http:\/\/www\.w3\.org\/2000\/svg" viewBox="0 0 29 29"/); // 21 + 4 + 4
  assert.match(svg, /<rect width="29" height="29" fill="#fff"\/>/);
  assert.match(svg, /aria-label="Scan this to join &quot;my&quot; castle"/);
  assert.ok(!svg.includes('Castle"') && !svg.includes('<script'));
  // The path covers exactly the dark squares.
  const { modules } = qrMatrix('Castle');
  const dark = modules.flat().filter(Boolean).length;
  const covered = [...qrPath(modules).matchAll(/h(\d+)v1/g)].reduce((sum, m) => sum + Number(m[1]), 0);
  assert.equal(covered, dark);
  assert.ok(qrPath(modules, 0).startsWith('M0 0h7v1h-7z'));
});
