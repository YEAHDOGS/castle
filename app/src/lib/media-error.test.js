// node --test src/lib/media-error.test.js
import test from 'node:test';
import assert from 'node:assert/strict';
import { explain } from './media-error.js';

test('every failed picture gets a number and what to do', () => {
  const cases = [
    [{ status: 0 }, 'CASTLE-P100'],
    [{ status: 401 }, 'CASTLE-P401'],
    [{ status: 403 }, 'CASTLE-P403'],
    [{ status: 404 }, 'CASTLE-P404'],
    [{ status: 503 }, 'CASTLE-P500'],
    [{ status: 200, type: 'text/html', name: 'a.jpg' }, 'CASTLE-P406'],
    [{ status: 206, type: 'image/heic', name: 'IMG_1.HEIC' }, 'CASTLE-P415'],
    [{ status: 206, type: 'image/jpeg', name: '20250409_095443.jpg' }, 'CASTLE-P415'],
    [{ status: 418 }, 'CASTLE-P000'],
  ];
  for (const [input, code] of cases) {
    const said = explain(input);
    assert.equal(said.code, code, JSON.stringify(input));
    assert.ok(said.title && said.help.length > 20);
  }
  assert.match(explain({ status: 206, name: 'IMG_1.HEIC' }).title, /HEIC/);
});
