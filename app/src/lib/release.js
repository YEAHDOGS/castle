export function releasedUpdate(release, installed) {
  if (!release || release.draft !== false || release.prerelease !== false || !release.published_at) return null;
  const match = /^android-(\d+)$/.exec(release.tag_name);
  if (!match || Number(match[1]) <= installed) return null;
  const page = `https://github.com/YEAHDOGS/castle/releases/tag/${release.tag_name}`;
  if (release.html_url !== page) return null;
  const url = `https://github.com/YEAHDOGS/castle/releases/download/${release.tag_name}/castle-android-latest.apk`;
  const file = release.assets?.find(a => a.name === 'castle-android-latest.apk' && a.state === 'uploaded' && a.size > 0 && a.browser_download_url === url);
  return file ? { url, published: Number(match[1]), page } : null;
}
