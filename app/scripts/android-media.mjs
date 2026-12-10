// Gives the Android app the phone's own media notification for Castle's music: the song, its
// artist and album and cover on the lock screen and in the notification shade, with previous,
// play or pause, next and a place to seek. A headset's, a watch's or a car's buttons work
// through the same session. Tapping it opens the app; stopping the music takes it away.
//
// The Android project (src-tauri/gen/android) is generated in CI and not committed, so this
// runs after android-share.mjs (it adds a line after the one that script writes) and before
// the build (.github/workflows/android.yml). Running it twice changes nothing.
//
// Only Android's own media classes (android.media.session.MediaSession and
// Notification.MediaStyle): no media library.
//
// What it adds:
//   1. CastleMedia.kt beside MainActivity.kt:
//        - window.CastleMedia, the page's side (app/src/lib/phone-media.js):
//            show(json)        what is playing: { key, title, artist, album, playing,
//                              loading, position, duration (milliseconds), rate };
//            cover(key, data)  the song's cover as a small data:image address;
//            stop()            the music stopped: the notification goes.
//        - one MediaSession for the app. Its buttons, and the notification's, come back to the
//          page as window.__castleMedia(button, value): play, pause, next, previous,
//          seek (milliseconds) or stop.
//        - a foreground service of the mediaPlayback kind, which shows the notification and
//          keeps the app running while the music plays with the screen off. It stays while the
//          music is paused, so play on a headset still works, and it ends with the music, or
//          when the app is swiped away (the page that plays is gone then).
//   2. CastleMedia.attach(this, webView) in MainActivity.onWebViewCreate.
//   3. The manifest's permissions and the service.

import { readFileSync, writeFileSync, readdirSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const MAIN = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src-tauri', 'gen', 'android', 'app', 'src', 'main');
const AFTER = 'webView.addJavascriptInterface(CastleShare(this), "CastleShare")';
const ATTACH = 'CastleMedia.attach(this, webView)';
const SERVICE = 'CastleMedia';
const PERMISSIONS = [
  'android.permission.FOREGROUND_SERVICE',
  'android.permission.FOREGROUND_SERVICE_MEDIA_PLAYBACK',
  'android.permission.POST_NOTIFICATIONS',
];

const kotlin = (pkg) => `${pkg}

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.media.MediaMetadata
import android.media.session.MediaSession
import android.media.session.PlaybackState
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import android.webkit.JavascriptInterface
import android.webkit.WebView
import org.json.JSONObject

// Castle's media notification for its music. Written by app/scripts/android-media.mjs; read
// that file first.

/** The page's side: window.CastleMedia. Calls come on the WebView's own thread. */
class CastleMediaBridge(private val context: Context) {
  @JavascriptInterface
  fun show(json: String) {
    val said = try { JSONObject(json) } catch (e: Exception) { return }
    ${SERVICE}.main.post { ${SERVICE}.show(context, said) }
  }

  @JavascriptInterface
  fun cover(key: String, data: String) {
    val art = ${SERVICE}.decode(data) ?: return
    ${SERVICE}.main.post { ${SERVICE}.cover(context, key, art) }
  }

  @JavascriptInterface
  fun stop() {
    ${SERVICE}.main.post { ${SERVICE}.end(context) }
  }
}

/** Shows the notification while the music plays, and keeps the app running for it. */
class ${SERVICE} : Service() {
  companion object {
    private const val CHANNEL = "castle-music"
    private const val NOTE = 7401
    private const val PRESS = "press"
    // A cover larger than this is not a small picture: it is left off.
    private const val MAX_ART_CHARS = 1_000_000

    val main = Handler(Looper.getMainLooper())

    // All of this is touched only on the main thread.
    private var page: WebView? = null
    private var session: MediaSession? = null
    private var service: ${SERVICE}? = null
    private var now: JSONObject? = null
    private var key = ""
    private var art: Bitmap? = null

    fun attach(activity: MainActivity, webView: WebView) {
      page = webView
      webView.addJavascriptInterface(CastleMediaBridge(activity.applicationContext), "CastleMedia")
    }

    fun show(context: Context, said: JSONObject) {
      val app = context.applicationContext
      val s = session ?: open(app)
      val song = said.optString("key")
      if (song != key) {
        key = song
        art = null
      }
      now = said
      s.setMetadata(metadata(said))
      s.setPlaybackState(state(said))
      if (!s.isActive) s.isActive = true
      val running = service
      if (running != null) running.post() else start(app)
    }

    fun cover(context: Context, song: String, picture: Bitmap) {
      if (song != key) return
      art = picture
      val said = now ?: return
      session?.setMetadata(metadata(said))
      service?.post()
    }

    fun end(context: Context) {
      val app = context.applicationContext
      now = null
      key = ""
      art = null
      session?.let {
        it.isActive = false
        it.release()
      }
      session = null
      app.stopService(Intent(app, ${SERVICE}::class.java))
      app.getSystemService(NotificationManager::class.java).cancel(NOTE)
    }

    fun decode(data: String): Bitmap? {
      val comma = data.indexOf(',')
      if (!data.startsWith("data:image/") || comma < 0 || data.length > MAX_ART_CHARS) return null
      return try {
        val bytes = Base64.decode(data.substring(comma + 1), Base64.DEFAULT)
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size)
      } catch (e: Exception) {
        null
      }
    }

    /** A button, from the session or the notification, handed to the page. */
    private fun press(button: String, value: Long) {
      val view = page ?: return
      main.post {
        view.evaluateJavascript("window.__castleMedia && window.__castleMedia(" + JSONObject.quote(button) + ", " + value + ")", null)
      }
    }

    private fun start(app: Context) {
      val intent = Intent(app, ${SERVICE}::class.java)
      try {
        if (Build.VERSION.SDK_INT >= 26) app.startForegroundService(intent) else app.startService(intent)
      } catch (e: Exception) {
        // Android does not let an app in the background start one (Android 12 and later):
        // the music plays on, only without the notification until the app is opened again.
      }
    }

    private fun open(app: Context): MediaSession {
      val s = MediaSession(app, "Castle")
      s.setCallback(object : MediaSession.Callback() {
        override fun onPlay() = press("play", 0)
        override fun onPause() = press("pause", 0)
        override fun onSkipToNext() = press("next", 0)
        override fun onSkipToPrevious() = press("previous", 0)
        override fun onSeekTo(pos: Long) = press("seek", pos)
        override fun onStop() = press("stop", 0)
      })
      opener(app)?.let { s.setSessionActivity(it) }
      session = s
      return s
    }

    private fun metadata(said: JSONObject): MediaMetadata {
      val b = MediaMetadata.Builder()
        .putString(MediaMetadata.METADATA_KEY_TITLE, said.optString("title"))
        .putString(MediaMetadata.METADATA_KEY_ARTIST, said.optString("artist"))
        .putString(MediaMetadata.METADATA_KEY_ALBUM, said.optString("album"))
      val length = said.optLong("duration", 0)
      if (length > 0) b.putLong(MediaMetadata.METADATA_KEY_DURATION, length)
      art?.let { b.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, it) }
      return b.build()
    }

    private fun state(said: JSONObject): PlaybackState {
      val playing = said.optBoolean("playing")
      var actions = PlaybackState.ACTION_PLAY or PlaybackState.ACTION_PAUSE or PlaybackState.ACTION_PLAY_PAUSE or
        PlaybackState.ACTION_SKIP_TO_PREVIOUS or PlaybackState.ACTION_SKIP_TO_NEXT or PlaybackState.ACTION_STOP
      if (said.optLong("duration", 0) > 0) actions = actions or PlaybackState.ACTION_SEEK_TO
      val kind = when {
        playing -> PlaybackState.STATE_PLAYING
        said.optBoolean("loading") -> PlaybackState.STATE_BUFFERING
        else -> PlaybackState.STATE_PAUSED
      }
      val speed = if (playing) said.optDouble("rate", 1.0).toFloat() else 0f
      return PlaybackState.Builder()
        .setActions(actions)
        .setState(kind, said.optLong("position", 0), speed, SystemClock.elapsedRealtime())
        .build()
    }

    private fun opener(context: Context): PendingIntent? {
      val open = context.packageManager.getLaunchIntentForPackage(context.packageName) ?: return null
      return PendingIntent.getActivity(context, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }
  }

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onCreate() {
    super.onCreate()
    service = this
    if (Build.VERSION.SDK_INT >= 26) {
      getSystemService(NotificationManager::class.java).createNotificationChannel(
        NotificationChannel(CHANNEL, "Music playing", NotificationManager.IMPORTANCE_LOW).apply {
          description = "What Castle is playing, with its buttons. Shown while the music plays."
          setShowBadge(false)
        },
      )
    }
  }

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    if (intent?.action == PRESS) press(intent.getStringExtra("button") ?: "", 0)
    // Android wants the notification up at once, even when the music stopped on the way here.
    val note = note()
    try {
      if (Build.VERSION.SDK_INT >= 29) startForeground(NOTE, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK) else startForeground(NOTE, note)
    } catch (e: Exception) {
      stopSelf()
      return START_NOT_STICKY
    }
    if (now == null) stopSelf()
    return START_NOT_STICKY
  }

  // The app was swiped away: the page that plays the music is gone, so the notification goes too.
  override fun onTaskRemoved(rootIntent: Intent?) {
    end(this)
    super.onTaskRemoved(rootIntent)
  }

  override fun onDestroy() {
    if (service === this) service = null
    super.onDestroy()
  }

  fun post() {
    getSystemService(NotificationManager::class.java).notify(NOTE, note())
  }

  @Suppress("DEPRECATION")
  private fun note(): Notification {
    val said = now
    val b = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, CHANNEL) else Notification.Builder(this)
    b.setSmallIcon(android.R.drawable.ic_media_play)
      .setVisibility(Notification.VISIBILITY_PUBLIC)
      .setOnlyAlertOnce(true)
      .setShowWhen(false)
      .setContentIntent(opener(this))
    if (said == null) return b.setContentTitle("Castle music").build()
    val playing = said.optBoolean("playing")
    val about = listOf(said.optString("artist"), said.optString("album")).filter { it.isNotBlank() }.joinToString(" · ")
    b.setContentTitle(said.optString("title").ifBlank { "Castle music" })
      .setContentText(about)
      .setOngoing(playing)
      .addAction(button("previous", android.R.drawable.ic_media_previous, "Previous", 1))
      .addAction(if (playing) button("pause", android.R.drawable.ic_media_pause, "Pause", 2) else button("play", android.R.drawable.ic_media_play, "Play", 3))
      .addAction(button("next", android.R.drawable.ic_media_next, "Next", 4))
    art?.let { b.setLargeIcon(it) }
    val style = Notification.MediaStyle().setShowActionsInCompactView(0, 1, 2)
    session?.let { style.setMediaSession(it.sessionToken) }
    return b.setStyle(style).build()
  }

  // A notification button: it reaches this service, which hands it to the page.
  @Suppress("DEPRECATION")
  private fun button(name: String, icon: Int, label: String, code: Int): Notification.Action {
    val intent = Intent(this, ${SERVICE}::class.java).setAction(PRESS).putExtra("button", name)
    val pending = PendingIntent.getService(this, code, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    return Notification.Action.Builder(icon, label, pending).build()
  }
}
`;

function fail(message) {
  console.error(`android-media: ${message}`);
  process.exit(1);
}

function find(dir, name) {
  for (const entry of readdirSync(dir)) {
    const full = path.join(dir, entry);
    if (statSync(full).isDirectory()) {
      const found = find(full, name);
      if (found) return found;
    } else if (entry === name) {
      return full;
    }
  }
  return null;
}

const activity = find(path.join(MAIN, 'java'), 'MainActivity.kt');
if (!activity) fail('no MainActivity.kt in the Android project');
let code = readFileSync(activity, 'utf8');
if (code.includes(ATTACH)) {
  console.log('android-media: already attached');
} else {
  const at = code.indexOf(AFTER);
  if (at < 0) fail(`run android-share.mjs first: ${activity} has no onWebViewCreate from it`);
  const end = at + AFTER.length;
  code = `${code.slice(0, end)}\n    ${ATTACH}${code.slice(end)}`;
  writeFileSync(activity, code);
  console.log('android-media: window.CastleMedia attached');
}
const pkg = code.match(/^package .*$/m);
if (!pkg) fail(`no package line in ${activity}`);
writeFileSync(path.join(path.dirname(activity), `${SERVICE}.kt`), kotlin(pkg[0]));
console.log(`android-media: ${SERVICE}.kt written`);

const manifestFile = path.join(MAIN, 'AndroidManifest.xml');
const manifest = readFileSync(manifestFile, 'utf8');
if (manifest.includes(`.${SERVICE}"`)) {
  console.log('android-media: manifest already there');
} else {
  const app = manifest.indexOf('<application');
  const appEnd = manifest.indexOf('</application>');
  if (app < 0 || appEnd < 0) fail(`no <application> in ${manifestFile}`);
  const permissions = PERMISSIONS.filter((name) => !manifest.includes(`"${name}"`)).map((name) => `<uses-permission android:name="${name}" />\n    `).join('');
  const service = `    <service android:name=".${SERVICE}" android:exported="false" android:foregroundServiceType="mediaPlayback" />\n    `;
  writeFileSync(manifestFile, manifest.slice(0, app) + permissions + manifest.slice(app, appEnd) + service + manifest.slice(appEnd));
  console.log('android-media: manifest permissions and service added');
}
