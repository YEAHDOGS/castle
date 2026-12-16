// Which published GitHub release is an update for this app. Android builds are android-N
// releases carrying castle-android-latest.apk; Windows builds are windows-N releases carrying
// castle-windows-latest.exe, whose SHA-256 (GitHub's own digest of the upload) the Windows
// shell checks before it runs the installer.
//
// Every windows-N starts as a GitHub pre-release. A computer that only uses Castle takes every
// one; a computer that hosts a castle (`hosting`) takes only one the owner promoted (a full
// release), and only with its signed SHA256SUMS beside it (src-tauri/src/update.rs checks the
// signature). notes/self-host.md, "Updates".

const REPO = 'https://github.com/YEAHDOGS/castle';

const KINDS = {
  android: { tag: /^android-(\d+)$/, file: 'castle-android-latest.apk', digest: false },
  windows: { tag: /^windows-(\d+)$/, file: 'castle-windows-latest.exe', digest: true, prereleases: true },
};

/**
 * { url, published, page, size, sha256, sums, sig } when this release is a newer build of `kind`,
 * else null. `hosting`: only promoted builds with a signed SHA256SUMS.
 */
export function releasedUpdate(release, installed, kind = 'android', { hosting = false } = {}) {
  const want = KINDS[kind];
  if (!want || !release || release.draft !== false || !release.published_at) return null;
  if (release.prerelease !== false && !(want.prereleases && !hosting && release.prerelease === true)) return null;
  const match = want.tag.exec(release.tag_name);
  if (!match || Number(match[1]) <= installed) return null;
  const page = `${REPO}/releases/tag/${release.tag_name}`;
  if (release.html_url !== page) return null;
  const url = `${REPO}/releases/download/${release.tag_name}/${want.file}`;
  const file = release.assets?.find(a => a.name === want.file && a.state === 'uploaded' && a.size > 0 && a.browser_download_url === url);
  if (!file) return null;
  const sha256 = /^sha256:([0-9a-f]{64})$/.exec(file.digest || '')?.[1] || '';
  if (want.digest && !sha256) return null;
  const beside = (name) => {
    const at = `${REPO}/releases/download/${release.tag_name}/${name}`;
    return release.assets.some(a => a.name === name && a.state === 'uploaded' && a.browser_download_url === at) ? at : '';
  };
  const sums = beside('SHA256SUMS');
  const sig = beside('SHA256SUMS.sig');
  if (hosting && !(sums && sig)) return null;
  return { url, published: Number(match[1]), page, size: file.size, sha256, sums, sig };
}

/** The newest update of `kind` in a list of releases (GitHub's /releases page), or null. */
export function newestUpdate(releases, installed, kind, options) {
  let best = null;
  for (const release of Array.isArray(releases) ? releases : []) {
    const candidate = releasedUpdate(release, installed, kind, options);
    if (candidate && (!best || candidate.published > best.published)) best = candidate;
  }
  return best;
}
