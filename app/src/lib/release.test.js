import { test } from 'node:test';
import assert from 'node:assert/strict';
import { releasedUpdate, newestUpdate, entryScriptSrc } from './release.js';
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

const digest = 'sha256:' + 'ab'.repeat(32);
function windows(n, extra = {}) {
  const exe = `https://github.com/YEAHDOGS/castle/releases/download/windows-${n}/castle-windows-latest.exe`;
  return { tag_name: `windows-${n}`, html_url: `https://github.com/YEAHDOGS/castle/releases/tag/windows-${n}`, draft: false, prerelease: false, published_at: '2026-12-01T00:00:00Z', assets: [{ name: 'castle-windows-latest.exe', state: 'uploaded', size: 5000, browser_download_url: exe, digest, ...extra }] };
}

test('a Windows build needs its own tag, file and GitHub digest', () => {
  const found = releasedUpdate(windows(7), 6, 'windows');
  assert.equal(found.url, 'https://github.com/YEAHDOGS/castle/releases/download/windows-7/castle-windows-latest.exe');
  assert.equal(found.published, 7);
  assert.equal(found.size, 5000);
  assert.equal(found.sha256, 'ab'.repeat(32));
  assert.equal(releasedUpdate(windows(7, { digest: undefined }), 6, 'windows'), null, 'no digest, no install');
  assert.equal(releasedUpdate(windows(7, { digest: 'md5:00' }), 6, 'windows'), null);
  assert.equal(releasedUpdate(windows(7), 7, 'windows'), null);
  assert.equal(releasedUpdate(windows(7), 6), null, 'an Android app never takes a Windows build');
  assert.equal(releasedUpdate(release, 41, 'windows'), null, 'a Windows app never takes an APK');
  assert.equal(releasedUpdate(windows(7), 6, 'mac'), null);
});

test('the newest build of the right kind wins from a list of releases', () => {
  const list = [release, windows(9, { state: 'starter' }), windows(8), windows(5)];
  assert.equal(newestUpdate(list, 4, 'windows').published, 8);
  assert.equal(newestUpdate(list, 8, 'windows'), null);
  assert.equal(newestUpdate(list, 41, 'android').published, 42);
  assert.equal(newestUpdate(null, 0, 'windows'), null);
});

test('a computer that hosts a castle takes only promoted builds with a signed SHA256SUMS', () => {
  const at = (n, name) => `https://github.com/YEAHDOGS/castle/releases/download/windows-${n}/${name}`;
  const signed = (n, prerelease) => {
    const r = windows(n);
    r.prerelease = prerelease;
    r.assets.push(...['SHA256SUMS', 'SHA256SUMS.sig'].map(name => ({ name, state: 'uploaded', size: 100, browser_download_url: at(n, name) })));
    return r;
  };
  const list = [signed(12, true), signed(11, false), windows(13), { ...windows(14), prerelease: true }];
  assert.equal(newestUpdate(list, 4, 'windows').published, 14, 'a computer that only uses Castle takes every build');
  const hosted = newestUpdate(list, 4, 'windows', { hosting: true });
  assert.equal(hosted.published, 11, 'pre-releases and unsigned builds are skipped');
  assert.equal(hosted.sums, at(11, 'SHA256SUMS'));
  assert.equal(hosted.sig, at(11, 'SHA256SUMS.sig'));
  assert.equal(releasedUpdate({ ...release, prerelease: true }, 41), null, 'Android takes only full releases');
  assert.equal(releasedUpdate({ ...windows(15), prerelease: undefined }, 4, 'windows'), null, 'no answer is not a pre-release');
});

test('box releases and entryScriptSrc work for web and desktop update checks', () => {
  const boxRel = (n, extra = {}) => ({
    tag_name: `box-${n}`,
    html_url: `https://github.com/YEAHDOGS/castle/releases/tag/box-${n}`,
    draft: false,
    prerelease: true,
    published_at: '2026-12-16T00:00:00Z',
    assets: [{
      name: 'web.tgz',
      state: 'uploaded',
      size: 1024,
      browser_download_url: `https://github.com/YEAHDOGS/castle/releases/download/box-${n}/web.tgz`,
    }],
    ...extra,
  });
  const list = [boxRel(71), boxRel(73, { draft: true }), boxRel(72)];
  assert.equal(newestUpdate(list, 71, 'box').published, 72);
  assert.equal(newestUpdate(list, 72, 'box'), null);
  assert.equal(newestUpdate(list, 0, 'box').published, 72);

  assert.equal(entryScriptSrc('<!doctype html><script type="module" crossorigin src="./assets/index-ABC123.js"></script>'), './assets/index-ABC123.js');
  assert.equal(entryScriptSrc("<script defer type='module' src='/demo/assets/main.js'></script>"), '/demo/assets/main.js');
  assert.equal(entryScriptSrc('<script src="./other.js"></script>'), '');
  assert.equal(entryScriptSrc(''), '');
});
