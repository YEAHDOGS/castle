// What a file may become, where it is made, and what is said about it first.

import test from 'node:test';
import assert from 'node:assert/strict';
import { FORMATS, convertible, endingOf, kindOf, nameAs, notes, offers, sizes, whyNothing } from './rules.js';

const MB = 1024 * 1024;
const PICTURES = ['jpg', 'png', 'webp', 'gif', 'bmp', 'tiff'];
const SOUNDS = ['mp3', 'm4a', 'wav', 'flac', 'ogg', 'opus', 'amr'];
const VIDEOS = ['mp4', 'mov', 'mkv', 'webm'];
const where = (list, to) => list.find((o) => o.to === to)?.where;
const names = (list) => list.map((o) => o.to);

test('a name keeps everything but its ending', () => {
  assert.equal(nameAs('day.one.MOV', 'mp4'), 'day.one.mp4');
  assert.equal(nameAs('notes', 'pdf'), 'notes.pdf');
  assert.equal(nameAs('.hidden', 'txt'), '.hidden.txt');
  assert.equal(endingOf('.hidden'), '');
  assert.equal(kindOf('A.JPG'), 'picture');
  assert.equal(kindOf('a.exe'), null);
});

test('only files it knows show Convert: no folder, nothing in Trash, no program text', () => {
  assert.equal(convertible({ kind: 'file', name: 'a.png', size: 1 }), true);
  assert.equal(convertible({ kind: 'folder', name: 'a.png' }), false);
  assert.equal(convertible({ kind: 'file', name: 'a.png', trashed: true }), false);
  assert.equal(convertible({ kind: 'file', name: 'a.zip' }), false);
  assert.equal(convertible({ kind: 'file', name: 'main.ts', size: 4000 }), false);
  assert.equal(convertible({ kind: 'file', name: 'recording.ts', size: 90 * MB }), true);
  assert.equal(convertible(null), false);
});

test('a small picture is made here, and by the castle where a browser cannot', () => {
  const list = offers('a.png', { castle: PICTURES, kind: 'picture', size: 2 * MB });
  assert.equal(where(list, 'jpg'), 'here');
  assert.equal(where(list, 'pdf'), 'here');
  assert.equal(where(list, 'tiff'), 'castle');
  assert.equal(where(list, 'png'), undefined, 'not its own format');
  assert.equal(list.find((o) => o.to === 'jpg').backup, true);
  assert.equal(list.find((o) => o.to === 'pdf').backup, false);
});

test('a large file goes to the castle, and stays here only when the castle cannot', () => {
  const list = offers('a.png', { castle: PICTURES, kind: 'picture', size: 60 * MB });
  assert.equal(where(list, 'jpg'), 'castle');
  assert.equal(where(list, 'pdf'), 'here');
  const huge = offers('a.png', { castle: PICTURES, kind: 'picture', size: 400 * MB });
  assert.equal(where(huge, 'pdf'), undefined, 'never past what a device holds');
});

test('MP3 and OGG are made here, and by the castle when the sound is long or this device fails', () => {
  const look = { castle: SOUNDS, kind: 'sound', size: 4 * MB, seconds: 180 };
  for (const to of ['mp3', 'ogg']) {
    const pick = (over) => offers('a.wav', { ...look, ...over }).find((o) => o.to === to);
    assert.deepEqual(pick({}), { to, where: 'here', backup: true });
    assert.deepEqual(pick({ castle: [] }), { to, where: 'here', backup: false }, 'no ffmpeg on the castle');
    assert.deepEqual(pick({ size: 30 * MB }), { to, where: 'castle', backup: false });
    assert.deepEqual(pick({ seconds: 7200 }), { to, where: 'castle', backup: false });
    assert.equal(pick({ castle: [], size: 30 * MB }).where, 'here', 'large, but nobody else can');
    assert.equal(pick({ castle: [], size: 90 * MB }), undefined, 'never past what a device holds');
  }
  assert.equal(where(offers('a.mp3', look), 'mp3'), undefined);
  assert.equal(where(offers('a.oga', look), 'ogg'), undefined);
  assert.equal(where(offers('a.aiff', look), 'mp3'), 'castle', 'no browser reads AIFF');
});

test('sound: long or fine ones go to the castle', () => {
  const look = { castle: SOUNDS, kind: 'sound', size: 4 * MB, seconds: 180 };
  assert.equal(where(offers('a.mp3', look), 'wav'), 'here');
  assert.equal(where(offers('a.mp3', look), 'm4a'), 'castle');
  assert.equal(where(offers('a.mp3', { ...look, seconds: 7200 }), 'wav'), 'castle');
  assert.equal(where(offers('a.flac', look), 'wav'), 'castle', 'all of its bits are kept');
  assert.deepEqual(names(offers('a.wma', { kind: 'sound', castle: [], size: MB })), [], 'no browser reads WMA');
});

test('video is always the castle, and what is inside counts over the name', () => {
  const look = { castle: [...VIDEOS, 'gif', ...SOUNDS], kind: 'video', size: MB, lines: 1080, codec: 'hevc' };
  assert.ok(offers('a.mov', look).every((o) => o.where === 'castle'));
  assert.ok(offers('a.mp4', { castle: [], kind: null, size: MB }).length === 0);
  const call = offers('call.3gp', { castle: SOUNDS, kind: 'sound', size: MB, seconds: 60 });
  assert.equal(where(call, 'mp4'), undefined);
  assert.equal(where(call, 'wav'), 'here');
});

test('a private space has only what this device makes', () => {
  const list = offers('a.png', { castle: [], private: true, size: MB });
  assert.deepEqual(names(list), ['jpg', 'webp', 'ico', 'pdf']);
  assert.deepEqual(names(offers('a.wav', { castle: [], private: true, size: MB })), ['mp3', 'ogg', 'amr']);
  assert.deepEqual(names(offers('a.mov', { castle: [], private: true, size: MB })), []);
});

test('an iPhone photo is made into the usual pictures on any device, in a private space too', () => {
  for (const name of ['a.heic', 'A.HEIF']) {
    for (const look of [{ castle: [], kind: null, size: 3 * MB }, { castle: [], private: true, size: 3 * MB }]) {
      const list = offers(name, look);
      assert.deepEqual(names(list), ['jpg', 'png', 'webp', 'ico', 'pdf'], name);
      assert.ok(list.every((o) => o.where === 'here' && !o.backup));
    }
  }
});

test('nothing to offer is explained', () => {
  assert.match(whyNothing({ add: false }), /this folder/);
  assert.match(whyNothing({ private: true }), /private space/);
  assert.match(whyNothing({ ffmpeg: false }), /ffmpeg/);
  assert.match(whyNothing({ old: true }), /too old/);
  assert.match(whyNothing({ ffmpeg: true }), /damaged/);
});

test('every document format but its own', () => {
  assert.deepEqual(names(offers('a.htm', { size: 1000 })), ['pdf', 'docx', 'odt', 'rtf', 'md', 'txt']);
  assert.deepEqual(names(offers('a.markdown', { size: 1000 })), ['pdf', 'docx', 'odt', 'rtf', 'html', 'txt']);
});

test('a video is made at its own size or smaller, never larger', () => {
  const look = { castle: VIDEOS, kind: 'video', lines: 1080, codec: 'h264' };
  assert.deepEqual(sizes('a.mov', 'mp4', look), [0, 720, 480]);
  assert.deepEqual(sizes('a.mp4', 'mp4', look), [720, 480], 'the same again is no conversion');
  assert.deepEqual(sizes('a.mp4', 'mp4', { ...look, codec: 'hevc' }), [0, 720, 480]);
  assert.deepEqual(sizes('a.mov', 'mp3', look), []);
  assert.equal(where(offers('a.mp4', { ...look, lines: 480 }), 'mp4'), undefined);
  assert.equal(where(offers('a.mp4', look), 'mp4'), 'castle');
});

test('what is lost is said, and only what is true', () => {
  assert.deepEqual(notes('a.png', 'jpg', { kind: 'picture' }), ['See-through parts turn white.']);
  assert.deepEqual(notes('a.png', 'webp', { kind: 'picture' }), []);
  assert.ok(notes('a.jpg', 'png').some((n) => /taken/.test(n)));
  assert.ok(notes('a.gif', 'png').some((n) => /first picture/.test(n)));
  assert.deepEqual(notes('a.gif', 'mp4'), []);
  assert.ok(notes('a.mp3', 'wav').some((n) => /not sound better/.test(n)));
  assert.deepEqual(notes('a.wav', 'flac'), []);
  assert.ok(notes('a.flac', 'mp3', { kind: 'sound' }, 'here').some((n) => /title, artist or cover/.test(n)));
  assert.deepEqual(notes('a.flac', 'mp3', { kind: 'sound' }, 'castle'), [], 'the castle copies them across');
  assert.deepEqual(notes('a.wav', 'mp3', { kind: 'sound' }, 'here'), []);
  assert.ok(notes('a.mov', 'mp3', { kind: 'video' }).some((n) => /Only the sound/.test(n)));
  assert.ok(notes('a.mkv', 'mp4', { kind: 'video', drawnSubtitles: true }).some((n) => /subtitles/.test(n)));
  assert.deepEqual(notes('a.mkv', 'mp4', { kind: 'video' }), []);
  assert.ok(notes('a.docx', 'pdf').length === 1);
});

test('every format that can be offered has its words', () => {
  for (const to of [...PICTURES, ...SOUNDS, ...VIDEOS, 'avif', 'ico', 'pdf', 'docx', 'odt', 'rtf', 'html', 'md', 'txt']) {
    assert.ok(FORMATS[to]?.label && FORMATS[to].hint && FORMATS[to].group, to);
  }
});
