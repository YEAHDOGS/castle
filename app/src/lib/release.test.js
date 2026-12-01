import { test } from 'node:test';
import assert from 'node:assert/strict';
import { releasedUpdate } from './release.js';
const url = 'https://github.com/YEAHDOGS/castle/releases/download/android-42/castle-android-latest.apk';
const release = { tag_name: 'android-42', html_url: 'https://github.com/YEAHDOGS/castle/releases/tag/android-42', draft: false, prerelease: false, published_at: '2026-11-30T00:00:00Z', assets: [{ name: 'castle-android-latest.apk', state: 'uploaded', size: 100, browser_download_url: url }] };
test('only newer public releases with the exact uploaded APK qualify', () => {
  assert.equal(releasedUpdate(release, 41).url, url);
  for (const invalid of [{ draft: true }, { prerelease: true }, { published_at: null }, { assets: [] }, { tag_name: 'latest' }, { html_url: 'https://example.com' }, { assets: [{ ...release.assets[0], browser_download_url: 'https://example.com/app.apk' }] }]) {
    assert.equal(releasedUpdate({ ...release, ...invalid }, 41), null);
  }
  assert.equal(releasedUpdate(release, 42), null);
  assert.equal(releasedUpdate(release, 43), null);
});
