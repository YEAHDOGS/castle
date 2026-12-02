// Which published GitHub release is an update for this app. Android builds are android-N
// releases carrying castle-android-latest.apk; Windows builds are windows-N releases carrying
// castle-windows-latest.exe, whose SHA-256 (GitHub's own digest of the upload) the Windows
// shell checks before it runs the installer.

const REPO = 'https://github.com/YEAHDOGS/castle';

const KINDS = {
  android: { tag: /^android-(\d+)$/, file: 'castle-android-latest.apk', digest: false },
  windows: { tag: /^windows-(\d+)$/, file: 'castle-windows-latest.exe', digest: true },
};

/** { url, published, page, size, sha256 } when this release is a newer build of `kind`, else null. */
export function releasedUpdate(release, installed, kind = 'android') {
  const want = KINDS[kind];
  if (!want || !release || release.draft !== false || release.prerelease !== false || !release.published_at) return null;
  const match = want.tag.exec(release.tag_name);
  if (!match || Number(match[1]) <= installed) return null;
  const page = `${REPO}/releases/tag/${release.tag_name}`;
  if (release.html_url !== page) return null;
  const url = `${REPO}/releases/download/${release.tag_name}/${want.file}`;
  const file = release.assets?.find(a => a.name === want.file && a.state === 'uploaded' && a.size > 0 && a.browser_download_url === url);
  if (!file) return null;
  const sha256 = /^sha256:([0-9a-f]{64})$/.exec(file.digest || '')?.[1] || '';
  if (want.digest && !sha256) return null;
  return { url, published: Number(match[1]), page, size: file.size, sha256 };
}

/** The newest update of `kind` in a list of releases (GitHub's /releases page), or null. */
export function newestUpdate(releases, installed, kind) {
  let best = null;
  for (const release of Array.isArray(releases) ? releases : []) {
    const candidate = releasedUpdate(release, installed, kind);
    if (candidate && (!best || candidate.published > best.published)) best = candidate;
  }
  return best;
}
