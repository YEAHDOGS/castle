// The files this device writes, read back: the parts that need no page. Pictures and the
// document formats that need a browser's XML reader are tested in a real browser.

import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { deflateRawSync, deflateSync, inflateSync as nodeInflate } from 'node:zlib';
import { wavFile } from './sound.js';
import { rateIn, soundRate } from './sound-rate.js';
import { jpegToPdf, pngToIco } from './picture.js';
import { encoderFor, mp3Bitrate, rateFor } from './encode-rules.js';
import { decodeHeic } from './heic-decode.js';
import { colourSpaceOf, isHeic } from './heic-file.js';
import { withWorker } from './off-page.js';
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

test('an MP3 is written at a rate that MP3 has, an OGG at its own', () => {
  assert.deepEqual([96000, 48000, 47000, 44100, 8000].map((r) => rateFor('mp3', r)), [48000, 48000, 44100, 44100, 8000]);
  assert.equal(rateFor('ogg', 96000), 96000);
  assert.equal(mp3Bitrate(2, 44100), 256);
  assert.equal(mp3Bitrate(1, 22050), 80);
  assert.equal(mp3Bitrate(2, 8000), 64, 'all that such a low rate allows');
});

test('the encoders themselves: a second of sound comes out as a whole MP3 and OGG', async () => {
  const { createEncoder } = await import('wasm-media-encoders/esnext');
  const tone = (rate) => Float32Array.from({ length: rate }, (_, i) => 0.5 * Math.sin((i / rate) * 2 * Math.PI * 440));
  for (const [to, channels, rate] of [['mp3', 2, 44100], ['mp3', 1, 8000], ['mp3', 2, 11025], ['mp3', 1, 22050], ['ogg', 2, 48000], ['ogg', 1, 8000], ['ogg', 2, 96000]]) {
    const { mime, settings } = encoderFor(to, channels, rate);
    const encoder = await createEncoder(mime, await readFile(fileURLToPath(import.meta.resolve(`wasm-media-encoders/wasm/${to}`))));
    encoder.configure(settings);
    const bytes = Buffer.concat([encoder.encode(Array(channels).fill(tone(rate))).slice(), encoder.finalize().slice()]);
    const about = `${to} ${channels} ${rate}`;
    if (to === 'ogg') assert.equal(textIn(bytes.subarray(0, 4)), 'OggS', about);
    else {
      // A steady rate: its length can be told from its size, which is all a player has.
      const seconds = (bytes.length * 8) / (settings.bitrate * 1000);
      assert.ok(seconds > 1 && seconds < 1.3, `${about}: ${seconds} s`);
    }
    assert.equal(rateIn(new Uint8Array(bytes)), rate, about);
  }
});

test('a HEIC photo is known by what is inside, and an iPhone\'s colours by its profile', async () => {
  const file = (brand) => new Blob([Uint8Array.of(0, 0, 0, 24), `ftyp${brand}`, new Uint8Array(12)]);
  assert.equal(await isHeic(file('heic')), true);
  assert.equal(await isHeic(file('mif1')), true);
  assert.equal(await isHeic(file('avif')), false);
  assert.equal(await isHeic(new Blob(['a'])), false);

  const note = (kind, body) => {
    const bytes = new Uint8Array(20 + body.length);
    bytes.set([...strToU8('c..c'), 0, 0, 0, 12 + body.length, ...strToU8(`colr${kind}`), ...body]);
    return bytes;
  };
  const wide = [...'Display P3'].flatMap((c) => [0, c.charCodeAt(0)]);
  assert.equal(colourSpaceOf(note('prof', wide)), 'display-p3');
  assert.equal(colourSpaceOf(note('prof', strToU8('sRGB IEC61966-2.1'))), 'srgb');
  assert.equal(colourSpaceOf(note('nclx', [0, 12, 0, 13, 0, 6, 128])), 'display-p3');
  assert.equal(colourSpaceOf(note('nclx', [0, 1, 0, 13, 0, 6, 128])), 'srgb');
  assert.equal(colourSpaceOf(new Uint8Array(3)), 'srgb');
});

/** 70 by 50 dots, red above blue, made for this test. */
const SMALL_HEIC = [
  'AAAAHGZ0eXBoZWljAAAAAG1pZjFoZWljbWlhZgAAAX1tZXRhAAAAAAAAACFoZGxyAAAAAAAAAABwaWN0AAAAAAAAAAAAAAAAAAAAACJpbG9jAAAAAERAAAEAAQAAAAABoQABAAAAAAAAASYAAAAjaWluZgAAAAAA',
  'AQAAABVpbmZlAgAAAAABAABodmMxAAAAAA5waXRtAAAAAAABAAAA/WlwcnAAAADdaXBjbwAAAHZodmNDAQNwAAAAkAAAAAAAHvAA/P34+AAADwNgAAEAGEABDAH//wNwAAADAJAAAAMAAAMAHroCQGEAAQAqQgEB',
  'A3AAAAMAkAAAAwAAAwAeoCSBB15bq5Ka5uAhoMCAAAAMgAAAAwCEYgABAAZEAcFzwYkAAAATY29scm5jbHgAAQANAAaAAAAAFGlzcGUAAAAAAAAARgAAAEAAAAAoY2xhcAAAAEYAAAABAAAAMgAAAAEAAAAAAAAA',
  'Av////IAAAACAAAAEHBpeGkAAAAAAwgICAAAABhpcG1hAAAAAAAAAAEAAQWBAgMFhAAAAS5tZGF0AAABIigBrwY0Jida97bfzOB///lab6H964qJ0VvxpYhnRiTmzobtThH5xAeW593+aDf1erVsJua+14MBs6fh',
  'fbXzG8JHRUe5SXRoERhHWVHoYjjMykkQU3GUiHYiODm5PST2l3ZJiIkaz285JwacjZy79zLqViBnh1IhYHkfpZXYPRJE6qudwZuUtBFxYzjdijQdksv963IG6wj6L6kCnqwKKuXFbmsFpC8g8ScV3dKYBbdVLe6h',
  'C1qvIaMMEuRmGEnUt7pGNw/DDfV825gU9UymFOrM8RZW6F3XW3yKUE2/zWW3DGa8rV/OVXo00X18IgGEkh6Dk82Tc6EZnVBTAFj4zoPPAubYb87CXJK6G1h3FpKvFdaGHsZNQU04S+Bk0lA6nw+Y',
].join('');

test('a HEIC photo is read whole, and one that is cut short is refused', async () => {
  const wasm = await readFile(fileURLToPath(import.meta.resolve('libheif-js/libheif-wasm/libheif.wasm')));
  const file = new Uint8Array(Buffer.from(SMALL_HEIC, 'base64'));
  assert.equal(await isHeic(new Blob([file])), true);
  const { width, height, data } = await decodeHeic(wasm, file);
  assert.deepEqual([width, height, data.length], [70, 50, 70 * 50 * 4]);
  const dot = (x, y) => [...data.subarray((y * width + x) * 4, (y * width + x) * 4 + 4)].map((v) => Math.round(v / 255));
  assert.deepEqual([dot(69, 2), dot(0, 47)], [[1, 0, 0, 1], [0, 0, 1, 1]]);
  await assert.rejects(decodeHeic(wasm, file.slice(0, file.length - 60)), /damaged/);
  await assert.rejects(decodeHeic(wasm, file.slice(0, 40)), /damaged/);
});

test('a codec off the page is ended whatever happens, and at once when it is stopped', async () => {
  const worker = (onAsk) => ({
    ended: 0,
    postMessage(message) {
      queueMicrotask(() => onAsk(this, message));
    },
    terminate() {
      this.ended++;
    },
  });
  const fine = worker((w, message) => w.onmessage({ data: { twice: message.n * 2 } }));
  assert.equal(await withWorker(fine, undefined, async (ask) => (await ask({ n: 2 })).twice + (await ask({ n: 3 })).twice), 10);
  assert.equal(fine.ended, 1);

  const refuses = worker((w) => w.onmessage({ data: { error: 'no such sound' } }));
  await assert.rejects(withWorker(refuses, undefined, (ask) => ask({})), /no such sound/);
  const dead = worker((w) => w.onerror({}));
  await assert.rejects(withWorker(dead, undefined, (ask) => ask({})), /did not start/);
  const stopper = new AbortController();
  const slow = worker(() => stopper.abort());
  await assert.rejects(withWorker(slow, stopper.signal, (ask) => ask({})), (err) => err.stopped === true);
  assert.deepEqual([refuses.ended, dead.ended, slow.ended], [1, 1, 1]);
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
