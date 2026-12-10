// The phone's own media notification, in the Android app. The WebView does not turn the
// browser's Media Session into one, so the player tells the app itself what is playing
// (window.CastleMedia, from app/scripts/android-media.mjs) and the app shows it on the lock
// screen and in the notification shade, with the song's cover. Its buttons, and a headset's
// or a car's, come back through window.__castleMedia(button, value).
//
// Everywhere else (the desktop app, a browser) there is no window.CastleMedia and this does
// nothing: the browser's own Media Session in music.svelte.js is enough there.

const native = () => (typeof window !== 'undefined' ? window.CastleMedia : null);
// The cover is handed over as a small picture: the notification shows no more than this.
const ART_PX = 256;
const ART_QUALITY = 0.8;

/** What the phone is told about the song, with times in whole milliseconds. */
export function nowPlaying(song, { playing, loading, time, duration, rate }) {
  const length = Number.isFinite(duration) && duration > 0 ? duration : 0;
  const at = Math.max(0, Number.isFinite(time) ? time : 0);
  return {
    key: String(song.id ?? ''),
    title: song.title || '',
    artist: song.artist || '',
    album: song.album || '',
    playing: !!playing,
    loading: !!loading,
    position: Math.round((length ? Math.min(at, length) : at) * 1000),
    duration: Math.round(length * 1000),
    rate: rate > 0 ? rate : 1,
  };
}

/** A button pressed on the notification, the lock screen or a headset, done on the player. */
export function press(player, button, value) {
  switch (button) {
    case 'play':
      if (!player.playing) player.toggle();
      break;
    case 'pause':
      if (player.playing) player.toggle();
      break;
    case 'next':
      player.next();
      break;
    case 'previous':
      player.previous();
      break;
    case 'seek':
      if (Number.isFinite(Number(value))) player.seek(Number(value) / 1000);
      break;
    case 'stop':
      player.stop();
      break;
  }
}

/** The cover drawn small, as a JPEG data address; null when it cannot be read. */
function shrink(url) {
  return new Promise((resolve) => {
    const img = new Image();
    img.onload = () => {
      try {
        const scale = Math.min(1, ART_PX / Math.max(img.naturalWidth, img.naturalHeight, 1));
        const canvas = document.createElement('canvas');
        canvas.width = Math.max(1, Math.round(img.naturalWidth * scale));
        canvas.height = Math.max(1, Math.round(img.naturalHeight * scale));
        canvas.getContext('2d').drawImage(img, 0, 0, canvas.width, canvas.height);
        resolve(canvas.toDataURL('image/jpeg', ART_QUALITY));
      } catch {
        resolve(null);
      }
    };
    img.onerror = () => resolve(null);
    img.src = url;
  });
}

/** The player's link to the phone's notification. Every call is safe off the phone. */
export class PhoneMedia {
  constructor(player) {
    this.player = player;
    // The song and cover last handed over, so a cover is drawn and sent once.
    this.sentArt = '';
  }

  /** Tells the phone the song, whether it plays, and where it is. */
  tell() {
    const phone = native();
    const song = this.player.current;
    if (!phone || !song) return;
    window.__castleMedia = (button, value) => press(this.player, button, value);
    const said = nowPlaying(song, this.player);
    try {
      phone.show(JSON.stringify(said));
    } catch {
      /* an older app without the notification: nothing to tell */
      return;
    }
    const cover = this.player.cover;
    const sent = `${said.key}\n${cover || ''}`;
    if (!cover || sent === this.sentArt) return;
    this.sentArt = sent;
    shrink(cover).then((data) => {
      if (!data || this.sentArt !== sent) return;
      try {
        phone.cover(said.key, data);
      } catch {
        /* no cover on the notification, the song still shows */
      }
    });
  }

  /** The music stopped: the notification goes. */
  stop() {
    this.sentArt = '';
    try {
      native()?.stop();
    } catch {
      /* nothing was showing */
    }
  }
}
