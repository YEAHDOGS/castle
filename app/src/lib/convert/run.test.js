// The order a conversion goes in, against a box that writes down what it is asked: the
// original is never touched before the new file is there, and a failure leaves it alone.

import test from 'node:test';
import assert from 'node:assert/strict';
import { convertFile, folderOf } from './run.js';

const HERE = { to: 'jpg', where: 'here', backup: false };
const node = { id: 'user/Pictures/a.png', name: 'a.png' };
const look = { size: 5, modified: 99 };
const make = async () => new Blob(['new picture'], { type: 'image/jpeg' });

function box(over = {}) {
  const asked = [];
  const note = (name, answer) => async (...args) => {
    asked.push([name, ...args]);
    return answer;
  };
  return {
    asked,
    names: () => asked.map(([name]) => name),
    fileBytes: note('read', new Blob(['12345'])),
    upload: note('upload', [{ name: 'a (2).jpg' }]),
    convertReplace: note('replace', { name: 'a.jpg' }),
    convertStart: note('start', { id: 'job1' }),
    jobStop: note('stop', undefined),
    ...over,
  };
}
const says = (words, extra = {}) => async () => {
  throw Object.assign(new Error(words), extra);
};

test('a copy is read, made and sent beside the original, which is not touched', async () => {
  const adapter = box();
  const made = await convertFile({ adapter, node, look, offer: HERE, replace: false, make });
  assert.deepEqual(adapter.names(), ['read', 'upload']);
  const [, files, folder] = adapter.asked[1];
  assert.equal(files[0].name, 'a.jpg');
  assert.equal(folder, 'user/Pictures');
  assert.equal(made.name, 'a (2).jpg', 'the name the box gave it');
});

test('replace comes last, and names the file that arrived and its size', async () => {
  const adapter = box();
  const made = await convertFile({ adapter, node, look, offer: HERE, replace: true, make });
  assert.deepEqual(adapter.names(), ['read', 'upload', 'replace']);
  assert.deepEqual(adapter.asked[2].slice(1), [node.id, { made: 'a (2).jpg', size: 11, modified: 99 }]);
  assert.equal(made.name, 'a.jpg');
});

test('whatever fails before the new file is there, the original is never asked about', async () => {
  const cases = [
    { fileBytes: says('gone') },
    { fileBytes: async () => new Blob(['123']) }, // it arrived short
    { upload: says('full') },
    { upload: async () => [] },
  ];
  for (const over of cases) {
    const adapter = box(over);
    await assert.rejects(convertFile({ adapter, node, look, offer: HERE, replace: true, make }));
    assert.ok(!adapter.names().includes('replace'), Object.keys(over)[0]);
  }
  for (const bad of [says('cannot'), async () => new Blob([]), async () => null]) {
    const adapter = box();
    await assert.rejects(convertFile({ adapter, node, look, offer: HERE, replace: true, make: bad }));
    assert.deepEqual(adapter.names(), ['read']);
  }
});

test('what this device cannot make, the castle is asked for, the same way', async () => {
  const adapter = box();
  const made = await convertFile({ adapter, node, look, offer: { ...HERE, backup: true }, replace: true, make: says('no encoder') });
  assert.deepEqual(adapter.names(), ['read', 'start']);
  assert.deepEqual(adapter.asked[1][2], { to: 'jpg', lines: 0, replace: true, modified: 99 });
  assert.equal(made.job.id, 'job1');
});

test('a box that does not answer is not asked again', async () => {
  const adapter = box({ fileBytes: says('no answer', { unreachable: true }) });
  await assert.rejects(convertFile({ adapter, node, look, offer: { ...HERE, backup: true }, replace: false, make }), /no answer/);
  assert.deepEqual(adapter.names(), []);
});

test('a format the castle makes is not read here at all', async () => {
  const adapter = box();
  await convertFile({ adapter, node, look, offer: { to: 'mp4', where: 'castle' }, lines: 720, replace: false, make });
  assert.deepEqual(adapter.asked, [['start', node.id, { to: 'mp4', lines: 720, replace: false, modified: 99 }]]);
});

test('stopped while it is made: nothing is sent, and the castle is not asked instead', async () => {
  const adapter = box();
  const stopper = new AbortController();
  const slow = async () => {
    stopper.abort();
    return make();
  };
  await assert.rejects(convertFile({ adapter, node, look, offer: { ...HERE, backup: true }, replace: true, make: slow, signal: stopper.signal }), (err) => err.stopped === true);
  assert.deepEqual(adapter.names(), ['read']);
});

test('a replace the box refuses is said in its words; one with no answer says to look', async () => {
  const refuses = box({ convertReplace: says('a.jpg is ready, but the original changed', { status: 409 }) });
  await assert.rejects(convertFile({ adapter: refuses, node, look, offer: HERE, replace: true, make }), /original changed/);
  const silent = box({ convertReplace: says('no answer', { unreachable: true }) });
  await assert.rejects(convertFile({ adapter: silent, node, look, offer: HERE, replace: true, make }), /Look in the folder/);
});

test('the folder of a file, on every side', () => {
  assert.equal(folderOf({ id: 'a.png' }), 'root');
  assert.equal(folderOf({ id: 'core:Music/mine/a.mp3' }), 'core:Music/mine');
  assert.equal(folderOf({ id: 'host:C:\\Things\\a.png' }), 'host:C:\\Things');
  assert.equal(folderOf({ id: 'host:/home/a.png' }), 'host:/home');
});

test('stopped while castle start is in flight cancels the returned job and never completes Replace', async () => {
  const stopper = new AbortController();
  let seenSignal = null;
  const adapter = box({
    convertStart: async (id, payload, opts) => {
      adapter.asked.push(['start', id, payload, opts]);
      seenSignal = opts?.signal ?? null;
      // Simulate the user pressing Stop before the start response returns.
      stopper.abort();
      return { id: 'job-replace-42' };
    },
  });
  await assert.rejects(
    convertFile({ adapter, node, look, offer: { to: 'mp4', where: 'castle' }, lines: 720, replace: true, make, signal: stopper.signal }),
    (err) => err.stopped === true,
  );
  assert.equal(seenSignal, stopper.signal, 'signal is passed through to convertStart');
  assert.deepEqual(adapter.names(), ['start', 'stop']);
  assert.equal(adapter.asked[1][1], 'job-replace-42', 'returned job is immediately cancelled');
  assert.ok(!adapter.names().includes('replace'));
});

test('already stopped before castle start never calls the server', async () => {
  const stopper = new AbortController();
  stopper.abort();
  const adapter = box();
  await assert.rejects(
    convertFile({ adapter, node, look, offer: { to: 'mp4', where: 'castle' }, replace: true, make, signal: stopper.signal }),
    (err) => err.stopped === true,
  );
  assert.deepEqual(adapter.names(), []);
});
