// node --test src/lib/phone-media.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { nowPlaying, press, PhoneMedia } from './phone-media.js';

test('the phone hears the song with times in milliseconds', () => {
  const said = nowPlaying(
    { id: 42, title: 'Song', artist: 'Band', album: 'Record' },
    { playing: true, loading: false, time: 61.2345, duration: 200.5, rate: 2 },
  );
  assert.deepEqual(said, {
    key: '42',
    title: 'Song',
    artist: 'Band',
    album: 'Record',
    playing: true,
    loading: false,
    position: 61235,
    duration: 200500,
    rate: 2,
  });
});

test('an unknown length is 0, and the place never runs past the end', () => {
  const unknown = nowPlaying({ id: 'a' }, { playing: false, time: 5, duration: NaN, rate: 1 });
  assert.equal(unknown.duration, 0);
  assert.equal(unknown.position, 5000);
  assert.equal(unknown.title, '');
  const over = nowPlaying({ id: 'a' }, { playing: true, time: 12, duration: 10, rate: 0 });
  assert.equal(over.position, 10000);
  assert.equal(over.rate, 1);
});

function player(playing) {
  const did = [];
  return {
    did,
    playing,
    toggle: () => did.push('toggle'),
    next: () => did.push('next'),
    previous: () => did.push('previous'),
    seek: (s) => did.push(`seek ${s}`),
    stop: () => did.push('stop'),
  };
}

test('play and pause only change what needs changing', () => {
  const paused = player(false);
  press(paused, 'pause');
  press(paused, 'play');
  assert.deepEqual(paused.did, ['toggle']);
  const playing = player(true);
  press(playing, 'play');
  press(playing, 'pause');
  assert.deepEqual(playing.did, ['toggle']);
});

test('the other buttons reach the player, and unknown ones do nothing', () => {
  const p = player(true);
  press(p, 'next');
  press(p, 'previous');
  press(p, 'seek', 90500);
  press(p, 'seek', 'nowhere');
  press(p, 'eject');
  press(p, 'stop');
  assert.deepEqual(p.did, ['next', 'previous', 'seek 90.5', 'stop']);
});

test('off the phone it tells nobody and breaks nothing', () => {
  const phone = new PhoneMedia({ current: { id: 1 }, playing: true, time: 0, duration: 0, rate: 1 });
  phone.tell();
  phone.stop();
});

test('in the app it shows the song, answers buttons, and takes the notification away', () => {
  const told = [];
  globalThis.window = { CastleMedia: { show: (json) => told.push(JSON.parse(json)), cover: () => told.push('cover'), stop: () => told.push('stop') } };
  try {
    const p = { ...player(false), current: { id: 7, title: 'Song' }, cover: null, time: 1, duration: 3, rate: 1 };
    const phone = new PhoneMedia(p);
    phone.tell();
    assert.equal(told[0].title, 'Song');
    assert.equal(told[0].playing, false);
    window.__castleMedia('play', 0);
    assert.deepEqual(p.did, ['toggle']);
    phone.stop();
    assert.equal(told.at(-1), 'stop');
  } finally {
    delete globalThis.window;
  }
});
