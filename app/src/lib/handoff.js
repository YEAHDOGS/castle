// Handing a file to another app on the device, to open as it is.
//
// The built-in player (the browser's) has decoders for some formats and not others: on a
// phone, usually H.264 and AAC, and not HEVC, AC-3 or DTS, whatever the file is called. The
// box does not convert a file while it plays. A player app such as VLC has its own decoders
// and streams the same play link from the box untouched, seeking included.

const isAndroid = () => typeof navigator !== 'undefined' && /Android/i.test(navigator.userAgent);

/** "video/webm" -> "video/*": every player app for that kind of file is offered. */
const anyOf = (mime) => `${String(mime || '').split('/')[0] || 'video'}/*`;

/**
 * Opens a play link in another app. In the Android app the phone asks which; in a phone's
 * browser the same question is asked through an intent address; anywhere else the link
 * opens in a new tab.
 */
export function openElsewhere(url, mime) {
  if (!url) return;
  const type = anyOf(mime);
  if (window.CastleShell?.openAs) {
    window.CastleShell.openAs(url, type);
    return;
  }
  if (isAndroid() && url.startsWith('https://') && !window.__TAURI_INTERNALS__) {
    const at = new URL(url);
    location.href = `intent://${at.host}${at.pathname}${at.search}#Intent;scheme=https;action=android.intent.action.VIEW;type=${type};end`;
    return;
  }
  window.open(url, '_blank', 'noopener');
}

/** "HEVC · DTS · 1080P": what is inside a file, for the line that says why it will not play. */
export function formatLine(link) {
  if (!link) return '';
  return [link.video, link.audio, link.height ? `${link.height}p` : ''].filter(Boolean).join(' · ').toUpperCase();
}
