// Gives the Android app a watcher for its box: Castle says on the phone, even when the app is
// closed, when the box shuts down, stops answering, or comes back.
//
// The Android project (src-tauri/gen/android) is generated in CI and not committed, so this
// runs after android-shell.mjs (it adds a line beside the ones that script adds) and before
// the build (.github/workflows/android.yml). Running it twice changes nothing.
//
// What it adds:
//   1. CastleWatch.kt beside MainActivity.kt: a foreground service that keeps one connection
//      open to the box's alert stream (GET /api/v1/alerts, castled/src/global.rs) with the
//      device's own session. Its notification stays while it runs ("nothing Castle runs is
//      silent"), quiet and at the bottom, with a Stop button. Alerts are separate, loud
//      notifications:
//        - the box says it is shutting down: at once;
//        - Castle says it is restarting: only if it is not back within a minute;
//        - the box stops answering without having said so (a power cut, the cable, a
//          freeze): after a minute, unless this phone itself is offline;
//        - the box answers again: when it was told about, or when it started again while the
//          phone was not listening (a new boot), with how long it was off and why;
//        - a download the box did finished, or failed (Links and Downloads).
//      Android may ask once whether Castle may post notifications (Android 13 and later).
//   2. window.CastleWatch for the page (app/src/lib/alerts.svelte.js): start(box, session),
//      stop(byPerson), isOff(), running(). Stopped by the person (the notification's Stop, or
//      the switch in Security > Global log), it stays off until they turn it on again.
//      Signing out stops it and forgets the session.
//   3. A receiver that starts it again after the phone restarts or the app is updated.
//   4. The manifest's permissions, the service and the receiver.
//   5. window.CastleFind.find() (app/src/lib/tailnet.js): finds the person's Castle boxes on
//      their tailnet by name, with nothing typed. Tailscale's DNS answers a bare name
//      ("castle", "castle-2", ...) with the box's tailnet address; a reverse lookup of that
//      address gives its full name (castle.<tailnet>.ts.net), which its HTTPS certificate
//      matches; /api/v1/hello there must say it is Castle. The answer comes back through
//      window.__castleFound([{ url, name }]).

import { readFileSync, writeFileSync, readdirSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const MAIN = path.join(path.dirname(fileURLToPath(import.meta.url)), '..', 'src-tauri', 'gen', 'android', 'app', 'src', 'main');
const AFTER = 'webView.addJavascriptInterface(CastleShare(this), "CastleShare")';
const ATTACH = 'webView.addJavascriptInterface(CastleWatchBridge(this), "CastleWatch")';
const ATTACH_FIND = 'webView.addJavascriptInterface(CastleFindBridge(this, webView), "CastleFind")';
const SERVICE = 'CastleWatch';
const RECEIVER = 'CastleWatchStart';
const PERMISSIONS = [
  'android.permission.FOREGROUND_SERVICE',
  'android.permission.FOREGROUND_SERVICE_SPECIAL_USE',
  'android.permission.POST_NOTIFICATIONS',
  'android.permission.RECEIVE_BOOT_COMPLETED',
  'android.permission.ACCESS_NETWORK_STATE',
];
const PURPOSE = 'Watches the owner’s own Castle box and says on the phone when it shuts down, stops answering, or comes back.';

const kotlin = (pkg) => `${pkg}

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import android.os.Build
import android.os.IBinder
import android.webkit.JavascriptInterface
import android.webkit.WebView
import java.net.Inet4Address
import java.net.InetAddress
import org.json.JSONArray
import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import java.net.HttpURLConnection
import java.net.URL
import java.text.DateFormat
import java.util.Date

// Castle's watcher for its box. Written by app/scripts/android-watch.mjs; read that file first.

/** The page's switch for the watcher: window.CastleWatch. */
class CastleWatchBridge(private val activity: MainActivity) {
  @JavascriptInterface
  fun start(box: String, session: String) {
    if (!CastleWatch.allowed(box) || session.isBlank()) return
    CastleWatch.prefs(activity).edit().putString("box", box.trimEnd('/')).putString("session", session).putBoolean("off", false).apply()
    if (Build.VERSION.SDK_INT >= 33 && activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
      activity.runOnUiThread { activity.requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 7301) }
    }
    CastleWatch.launch(activity)
  }

  /** byPerson: they turned it off, and it stays off. Otherwise (signed out) the session is forgotten. */
  @JavascriptInterface
  fun stop(byPerson: Boolean) {
    val edit = CastleWatch.prefs(activity).edit()
    if (byPerson) edit.putBoolean("off", true) else edit.remove("session")
    edit.apply()
    activity.stopService(Intent(activity, CastleWatch::class.java))
  }

  @JavascriptInterface
  fun isOff(): Boolean = CastleWatch.prefs(activity).getBoolean("off", false)

  @JavascriptInterface
  fun running(): Boolean = CastleWatch.running
}

/** The page's way to find Castle boxes on the person's tailnet: window.CastleFind. */
class CastleFindBridge(private val activity: MainActivity, private val webView: WebView) {
  @JavascriptInterface
  fun find() {
    Thread {
      val found = JSONArray()
      val seen = HashSet<String>()
      for (name in listOf("castle", "castle-2", "castle-3", "castle-4", "castle-5")) {
        val addresses = try { InetAddress.getAllByName(name) } catch (e: Exception) { continue }
        for (address in addresses) {
          if (address !is Inet4Address) continue
          val b = address.address
          // Tailscale's addresses only: 100.64.0.0/10.
          if ((b[0].toInt() and 0xff) != 100 || (b[1].toInt() and 0xc0) != 64) continue
          val full = try { address.canonicalHostName.trimEnd('.') } catch (e: Exception) { continue }
          if (!full.endsWith(".ts.net") || !seen.add(full)) continue
          val url = "https://$full"
          try {
            val c = URL("$url/api/v1/hello").openConnection() as HttpURLConnection
            c.connectTimeout = 5_000
            c.readTimeout = 5_000
            val said = JSONObject(c.inputStream.bufferedReader().use { it.readText() })
            if (said.optString("name") == "castle") found.put(JSONObject().put("url", url).put("name", name))
          } catch (e: Exception) {
            // Not answering, or not Castle: not listed.
          }
        }
      }
      val js = "window.__castleFound && window.__castleFound(" + found.toString() + ")"
      activity.runOnUiThread { webView.evaluateJavascript(js, null) }
    }.start()
  }
}

/** Starts the watcher again after the phone restarts or Castle is updated. */
class ${RECEIVER} : BroadcastReceiver() {
  override fun onReceive(context: Context, intent: Intent) {
    if (intent.action == Intent.ACTION_BOOT_COMPLETED || intent.action == Intent.ACTION_MY_PACKAGE_REPLACED) {
      try {
        CastleWatch.launch(context)
      } catch (e: Exception) {
        // Android would not start it now; it starts the next time Castle is opened.
      }
    }
  }
}

class ${SERVICE} : Service() {
  companion object {
    @Volatile var running = false
    private const val QUIET = "castle-watch"
    private const val LOUD = "castle-alerts"
    private const val ONGOING = 7300
    private const val GOING = 7302
    private const val BACK = 7303
    private const val STOP = "castle.watch.STOP"
    /** No answer for this long, unannounced: the box stopped answering. */
    private const val SILENT_MS = 60_000L
    /** Castle said it was restarting; only told if it is not back by then. */
    private const val RESTART_MS = 60_000L
    /** The box pings every 20 seconds: a line quiet for this long is dead. */
    private const val READ_TIMEOUT_MS = 50_000
    private val RETRY_MS = longArrayOf(3_000, 5_000, 10_000, 20_000, 30_000)

    fun prefs(context: Context): SharedPreferences = context.getSharedPreferences("castle-watch", Context.MODE_PRIVATE)

    /** The box's address: the tailnet's https, or this phone itself (a box reached through adb). */
    fun allowed(box: String) = box.startsWith("https://") || box.startsWith("http://127.0.0.1:") || box.startsWith("http://localhost:")

    fun launch(context: Context) {
      val p = prefs(context)
      if (p.getBoolean("off", false) || p.getString("session", null).isNullOrBlank()) return
      val intent = Intent(context, ${SERVICE}::class.java)
      if (Build.VERSION.SDK_INT >= 26) context.startForegroundService(intent) else context.startService(intent)
    }
  }

  @Volatile private var ending = false
  @Volatile private var thread: Thread? = null
  @Volatile private var line: HttpURLConnection? = null

  // What the watcher knows, kept on its own thread.
  private var downSince = 0L
  private var shutdownSaid = false
  private var restartSaidAt = 0L
  private var silenceTold = false
  private var bootedAt = 0L

  override fun onBind(intent: Intent?): IBinder? = null

  override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
    channels()
    val note = ongoing("Watching your Castle box", "Connecting")
    if (Build.VERSION.SDK_INT >= 34) startForeground(ONGOING, note, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE) else startForeground(ONGOING, note)
    if (intent?.action == STOP) {
      prefs(this).edit().putBoolean("off", true).apply()
      stopSelf()
      return START_NOT_STICKY
    }
    running = true
    if (thread?.isAlive != true) {
      ending = false
      thread = Thread { watch() }.also { it.isDaemon = true; it.start() }
    }
    return START_STICKY
  }

  override fun onDestroy() {
    ending = true
    running = false
    thread?.interrupt()
    Thread { line?.disconnect() }.start()
    super.onDestroy()
  }

  private fun watch() {
    var attempt = 0
    while (!ending) {
      val p = prefs(this)
      val box = p.getString("box", null)
      val session = p.getString("session", null)
      if (box == null || session.isNullOrBlank() || !allowed(box) || p.getBoolean("off", false)) {
        stopSelf()
        return
      }
      val opened = System.currentTimeMillis()
      try {
        val c = URL("$box/api/v1/alerts").openConnection() as HttpURLConnection
        line = c
        c.connectTimeout = 15_000
        c.readTimeout = READ_TIMEOUT_MS
        c.setRequestProperty("Authorization", "Bearer $session")
        c.setRequestProperty("Accept", "text/event-stream")
        val code = c.responseCode
        if (code == 401 || code == 403) {
          alert(GOING, "Castle alerts stopped", if (code == 401) "This phone is signed out of the box. Open Castle and sign in to watch it again." else "Only an admin can watch the box.")
          p.edit().remove("session").apply()
          stopSelf()
          return
        }
        if (code != 200) throw java.io.IOException("the box answered $code")
        val reader = BufferedReader(InputStreamReader(c.inputStream, Charsets.UTF_8))
        var event = ""
        var data = ""
        while (!ending) {
          val text = reader.readLine() ?: break
          when {
            text.startsWith("event: ") -> event = text.substring(7)
            text.startsWith("data: ") -> data = text.substring(6)
            text.isEmpty() -> {
              heard(event, data)
              event = ""
              data = ""
            }
          }
        }
      } catch (e: Exception) {
        // The line dropped or never opened; what that means is decided below.
      } finally {
        line?.disconnect()
        line = null
      }
      if (ending) return
      lost()
      attempt = if (System.currentTimeMillis() - opened > 60_000) 0 else attempt + 1
      try {
        Thread.sleep(RETRY_MS[minOf(attempt, RETRY_MS.size - 1)])
      } catch (e: InterruptedException) {
        return
      }
    }
  }

  /** The box did not answer, or the line it was on went quiet. */
  private fun lost() {
    val now = System.currentTimeMillis()
    if (downSince == 0L) downSince = now
    if (!phoneOnline()) {
      update("This phone is offline", "Castle is watched again when it is back on a network")
      return
    }
    if (restartSaidAt > 0 && now - restartSaidAt > RESTART_MS && !silenceTold) {
      silenceTold = true
      alert(GOING, "Castle did not come back", "It said it was restarting at \${clock(restartSaidAt)} and has not answered since.")
    } else if (!shutdownSaid && restartSaidAt == 0L && !silenceTold && now - downSince > SILENT_MS) {
      silenceTold = true
      alert(GOING, "Castle stopped answering", "Since \${clock(downSince)}. The box may have lost power or its cable, or this phone cannot reach it (is Tailscale on?).")
    }
    update("Castle is not answering", "Since \${clock(downSince)}")
  }

  private fun heard(event: String, data: String) {
    val json = try { JSONObject(data) } catch (e: Exception) { JSONObject() }
    when (event) {
      "hello" -> {
        val p = prefs(this)
        val boot = json.optString("boot")
        val lastBoot = p.getString("boot", "") ?: ""
        if (boot.isNotEmpty() && lastBoot.isNotEmpty() && boot != lastBoot) {
          alert(BACK, "Castle is back", backText(json.optJSONArray("recent") ?: JSONArray()))
        } else if (downSince > 0 && (shutdownSaid || silenceTold)) {
          alert(BACK, "Castle answers again", "The box stayed on; it could not be reached from \${clock(downSince)}.")
        }
        if (boot.isNotEmpty()) p.edit().putString("boot", boot).apply()
        bootedAt = json.optLong("bootedAt")
        downSince = 0
        shutdownSaid = false
        restartSaidAt = 0
        silenceTold = false
        update("Watching your Castle box", if (bootedAt > 0) "Box up since \${clock(bootedAt)}" else "Connected")
      }
      "entry" -> {
        when (json.optString("action")) {
          "box.shutdown" -> {
            shutdownSaid = true
            alert(GOING, "Castle is shutting down", json.optString("detail", "The box is going off."))
          }
          "castle.stopping" -> {
            restartSaidAt = System.currentTimeMillis()
          }
          // Downloads the box did for you: one notification each, kept apart by the entry's number.
          "download.finished" -> alert(7400 + (json.optInt("seq") % 500), "Download finished", json.optString("detail"))
          "download.failed" -> alert(7400 + (json.optInt("seq") % 500), "Download failed", json.optString("detail"))
        }
      }
    }
  }

  /** "The box started at 23:38. It lost power at 23:21 and was off 17 minutes." */
  private fun backText(recent: JSONArray): String {
    var started: JSONObject? = null
    var ended: JSONObject? = null
    for (i in 0 until recent.length()) {
      val e = recent.optJSONObject(i) ?: continue
      val action = e.optString("action")
      if (started == null && action == "box.started") started = e
      if (ended == null && (action == "box.power-lost" || action == "box.shutdown")) ended = e
    }
    if (started == null) return "The box started again."
    val at = started.optLong("at")
    val said = StringBuilder("The box started at \${clock(at)}.")
    if (ended != null && ended.optLong("at") < at) {
      val off = span(at - ended.optLong("at"))
      val how = if (ended.optString("action") == "box.power-lost") "It lost power" else "It shut down"
      said.append(" $how at \${clock(ended.optLong("at"))} and was off $off.")
    }
    return said.toString()
  }

  private fun span(ms: Long): String {
    val minutes = ms / 60_000
    if (minutes < 1) return "under a minute"
    if (minutes < 60) return if (minutes == 1L) "1 minute" else "$minutes minutes"
    val hours = minutes / 60
    return "$hours h \${minutes % 60} min"
  }

  private fun clock(ms: Long): String = DateFormat.getTimeInstance(DateFormat.SHORT).format(Date(ms))

  private fun phoneOnline(): Boolean {
    val cm = getSystemService(Context.CONNECTIVITY_SERVICE) as? ConnectivityManager ?: return true
    if (Build.VERSION.SDK_INT < 23) return true
    val caps = cm.getNetworkCapabilities(cm.activeNetwork ?: return false) ?: return false
    return caps.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET)
  }

  private fun channels() {
    if (Build.VERSION.SDK_INT < 26) return
    val nm = getSystemService(NotificationManager::class.java)
    nm.createNotificationChannel(NotificationChannel(QUIET, "Castle watching your box", NotificationManager.IMPORTANCE_MIN).apply {
      description = "Shown while Castle watches your box. Castle runs nothing you cannot see."
      setShowBadge(false)
    })
    nm.createNotificationChannel(NotificationChannel(LOUD, "Castle box alerts", NotificationManager.IMPORTANCE_HIGH).apply {
      description = "The box shut down, stopped answering, or came back."
    })
  }

  private fun opener(): PendingIntent? {
    val open = packageManager.getLaunchIntentForPackage(packageName) ?: return null
    return PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
  }

  @Suppress("DEPRECATION")
  private fun builder(channel: String): Notification.Builder = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, channel) else Notification.Builder(this)

  private fun ongoing(title: String, text: String): Notification {
    val stop = PendingIntent.getService(this, 1, Intent(this, ${SERVICE}::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    return builder(QUIET)
      .setSmallIcon(android.R.drawable.ic_popup_sync)
      .setContentTitle(title)
      .setContentText(text)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setContentIntent(opener())
      .addAction(Notification.Action.Builder(null, "Stop watching", stop).build())
      .build()
  }

  private fun update(title: String, text: String) {
    if (!ending) getSystemService(NotificationManager::class.java).notify(ONGOING, ongoing(title, text))
  }

  private fun alert(id: Int, title: String, text: String) {
    val note = builder(LOUD)
      .setSmallIcon(android.R.drawable.stat_sys_warning)
      .setContentTitle(title)
      .setContentText(text)
      .setStyle(Notification.BigTextStyle().bigText(text))
      .setAutoCancel(true)
      .setContentIntent(opener())
      .build()
    getSystemService(NotificationManager::class.java).notify(id, note)
  }
}
`;

function fail(message) {
  console.error(`android-watch: ${message}`);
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
  console.log('android-watch: already attached');
} else {
  const at = code.indexOf(AFTER);
  if (at < 0) fail(`run android-share.mjs first: ${activity} has no onWebViewCreate from it`);
  const end = at + AFTER.length;
  code = `${code.slice(0, end)}\n    ${ATTACH}\n    ${ATTACH_FIND}${code.slice(end)}`;
  writeFileSync(activity, code);
  console.log('android-watch: window.CastleWatch attached');
}
const pkg = code.match(/^package .*$/m);
if (!pkg) fail(`no package line in ${activity}`);
writeFileSync(path.join(path.dirname(activity), `${SERVICE}.kt`), kotlin(pkg[0]));
console.log(`android-watch: ${SERVICE}.kt written`);

const manifestFile = path.join(MAIN, 'AndroidManifest.xml');
const manifest = readFileSync(manifestFile, 'utf8');
if (manifest.includes(`.${SERVICE}"`)) {
  console.log('android-watch: manifest already there');
} else {
  const app = manifest.indexOf('<application');
  const appEnd = manifest.indexOf('</application>');
  if (app < 0 || appEnd < 0) fail(`no <application> in ${manifestFile}`);
  const permissions = PERMISSIONS.filter((name) => !manifest.includes(`"${name}"`)).map((name) => `<uses-permission android:name="${name}" />\n    `).join('');
  const parts = [
    `    <service android:name=".${SERVICE}" android:exported="false" android:foregroundServiceType="specialUse">`,
    `      <property android:name="android.app.PROPERTY_SPECIAL_USE_FGS_SUBTYPE" android:value="${PURPOSE}" />`,
    '    </service>',
    `    <receiver android:name=".${RECEIVER}" android:exported="false">`,
    '      <intent-filter>',
    '        <action android:name="android.intent.action.BOOT_COMPLETED" />',
    '        <action android:name="android.intent.action.MY_PACKAGE_REPLACED" />',
    '      </intent-filter>',
    '    </receiver>',
    '    ',
  ];
  writeFileSync(manifestFile, manifest.slice(0, app) + permissions + manifest.slice(app, appEnd) + parts.join('\n') + manifest.slice(appEnd));
  console.log('android-watch: manifest permissions, service and receiver added');
}
