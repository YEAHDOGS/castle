// The files this device writes, read back: the parts that need no page. Pictures and the
// document formats that need a browser's XML reader are tested in a real browser.

import test from 'node:test';
import assert from 'node:assert/strict';
import { deflateRawSync, deflateSync, inflateSync as nodeInflate } from 'node:zlib';
import { wavFile } from './sound.js';
import { rateIn, soundRate } from './sound-rate.js';
import { jpegToPdf, pngToIco } from './picture.js';
import { inflateSync, strToU8, unzipSync, unzlibSync, zipSync, zlib, zlibStored } from './documents/pack.js';
import { convertDocument, parseDocument, textOf } from './documents/document.js';

const bytesOf = async (blob) => new Uint8Array(await blob.arrayBuffer());
const textIn = (bytes) => new TextDecoder('latin1').decode(bytes);
const words = (elements) => elements.map((el) => `${el.type}${el.level || ''}:${el.spans.map((s) => s.text).join('')}`);

test('a WAV keeps every channel, and says its own rate', async () => {
  const blob = await wavFile([Float32Array.of(0, 1, -1), Float32Array.of(0.5, 2, 0)], 44100);
  const bytes = await bytesOf(blob);
  const view = new DataView(bytes.buffer);
  assert.equal(bytes.length, 44 + 12);
  assert.equal(view.getUint32(4, true), bytes.length - 8);
  assert.equal(view.getUint16(22, true), 2);
  assert.deepEqual([0, 1, 2, 3, 4, 5].map((i) => view.getInt16(44 + i * 2, true)), [0, 16383, 32767, 32767, -32768, 0]);
  assert.equal(await soundRate(new Blob([bytes, new Uint8Array(64)])), 44100);
});

test('the rate is found past a song cover, and half-rate AAC is not believed', async () => {
  const frame = new Uint8Array(200);
  frame.set([0xff, 0xfb, 0x90, 0x00]); // MPEG-1 layer III, 128 kbit/s, 44.1 kHz
  assert.equal(rateIn(frame), 44100);
  const cover = new Uint8Array(100_000).fill(0xff);
  const tag = Uint8Array.of(0x49, 0x44, 0x33, 3, 0, 0, 0, (100_000 >> 14) & 127, (100_000 >> 7) & 127, 100_000 & 127);
  assert.equal(await soundRate(new Blob([tag, cover, frame])), 44100);
  const aac = new Uint8Array(100);
  aac.set([0xff, 0xf1, 0x50]); // 44.1 kHz
  assert.equal(rateIn(aac), 44100);
  aac[2] = 0x58; // 24 kHz... the core of a 48 kHz sound
  assert.equal(rateIn(aac), 0);
  assert.equal(rateIn(new Uint8Array(10)), 0);
});

test('an icon and a picture PDF point at exactly where their picture is', async () => {
  const png = new Blob([new Uint8Array(50).fill(7)]);
  const ico = await bytesOf(pngToIco(png, 256, 100));
  assert.deepEqual([...ico.slice(0, 8)], [0, 0, 1, 0, 1, 0, 0, 100]);
  assert.equal(new DataView(ico.buffer).getUint32(18, true), 22);
  assert.equal(ico.length, 72);

  const pdf = await bytesOf(jpegToPdf(new Blob([new Uint8Array(300).fill(200)]), 800, 600));
  const text = textIn(pdf);
  assert.match(text, /MediaBox \[0 0 600 450\]/);
  const table = Number(text.match(/startxref\n(\d+)/)[1]);
  assert.equal(text.slice(table, table + 4), 'xref');
  [...text.slice(table).matchAll(/(\d{10}) 00000 n/g)].forEach(([, at], i) => assert.ok(text.startsWith(`${i + 1} 0 obj`, Number(at))));
});

test('zips and packed streams go both ways', async () => {
  const long = strToU8('castle '.repeat(20_000));
  assert.deepEqual(unzlibSync(deflateSync(long)), long);
  assert.deepEqual(inflateSync(deflateRawSync(long)), long);
  assert.deepEqual(new Uint8Array(nodeInflate(await zlib(long))), long);
  assert.deepEqual(new Uint8Array(nodeInflate(zlibStored(long))), long);
  const packed = zipSync({ mimetype: strToU8('first'), 'a/b.xml': long });
  assert.match(textIn(packed.subarray(30, 43)), /^mimetypefirst/);
  const out = unzipSync(packed, { filter: (f) => f.name === 'a/b.xml' });
  assert.deepEqual(Object.keys(out), ['a/b.xml']);
  assert.deepEqual(out['a/b.xml'], long);
  assert.throws(() => unzipSync(strToU8('not a zip at all, just some words')));
});

test('a text file is read in whatever way it was written', () => {
  assert.equal(textOf(strToU8('caf\u00e9')), 'caf\u00e9');
  assert.equal(textOf(Uint8Array.of(0x63, 0x61, 0x66, 0xe9)), 'caf\u00e9');
  assert.equal(textOf(Uint8Array.of(0xff, 0xfe, 0x68, 0, 0x69, 0)), 'hi');
});

test('words go out to RTF and PDF and come back the same', async () => {
  const source = 'A first line \u2013 caf\u00e9, 5 \u20ac\n\nA second paragraph that is long enough to wrap. '.concat('word '.repeat(60)).trim();
  for (const to of ['rtf', 'pdf']) {
    const made = await convertDocument(new Blob([source]), 'txt', to);
    const back = words(parseDocument(await bytesOf(made), to));
    assert.deepEqual(back, source.split('\n\n').map((p) => `paragraph:${p}`), to);
  }
});

test('a line break in a paragraph is a line in a PDF, not a question mark', async () => {
  const made = await convertDocument(new Blob(['one\ntwo']), 'txt', 'pdf');
  assert.deepEqual(words(parseDocument(await bytesOf(made), 'pdf')), ['paragraph:one two']);
});

test('RTF: a link keeps its words, and old letters come out right', () => {
  const rtf = '{\\rtf1\\ansi\\ansicpg1251 {\\field{\\*\\fldinst HYPERLINK "https://example.com"}{\\fldrslt the link}} \\\'cf\\par}';
  assert.deepEqual(words(parseDocument(strToU8(rtf), 'rtf')), ['paragraph:the link \u041f']);
  assert.deepEqual(words(parseDocument(strToU8(rtf), 'doc')), ['paragraph:the link \u041f'], 'an RTF called .doc');
});

test('a PDF is refused before letters turn into question marks, or pages vanish', async () => {
  await assert.rejects(convertDocument(new Blob(['\u65e5\u672c\u8a9e']), 'txt', 'pdf'), /DOCX or ODT/);
  await convertDocument(new Blob(['done \u2705']), 'txt', 'pdf'); // a symbol is let go
  await assert.rejects(convertDocument(new Blob(['  \n ']), 'txt', 'pdf'), /no words/);
  const bad = '%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n2 0 obj\n<< /Type /Pages /Count 1 /Kids [3 0 R] >>\nendobj\n3 0 obj\n<< /Type /Page /Parent 2 0 R /Contents 4 0 R >>\nendobj\n4 0 obj\n<< /Length 3 /Filter /LZWDecode >>\nstream\nabc\nendstream\nendobj\ntrailer << /Root 1 0 R >>\n';
  assert.throws(() => parseDocument(strToU8(bad), 'pdf'), /cannot read/);
});
