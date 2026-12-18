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
//      Beside it, a second connection to the person's own torrent notices (GET
//      /api/v1/torrents/notices, castled/src/torrents.rs): a progress notification for each
//      torrent while it downloads (with its speed and time left), and a notification when one
//      starts, gets its file list, finishes, is done sharing, stalls, has a problem, is
//      removed, has a tracker removed by the guard, reaches its connection limit (with a
//      "Raise to N" button that raises it on the box from the notification), or when Mullvad
//      goes down or comes back. Only the torrents this person started.
//      Sign-ins (SSH, the box's lock screen, desktop or console, sudo, su, polkit, and refused tries)
//      ring one by one on their own Sign-ins channel. Settings > Notifications (owner only)
//      sends which kinds ring through window.CastleWatch.setNotify.
//      Every other global log entry (commands people ran on the box, files changed,
//      Castle's setup) goes to one Global log notification that lists the newest few and
//      rings at most every 15 seconds; update-window results and network changes get their own.
//      What a hosted app (Money24) does in its own account is sent only to a person who asked
//      for that app in Settings > Notifications: the box leaves it out of their stream
//      (castled/src/notices.rs), so the phone needs no setting of its own.
//      The phone's settings list five kinds, and nothing in them says "torrent": Network (the
//      box going and coming back, and the silent watching line), Downloads (notices and
//      silent progress bars), Updates, Global log, and Sign-ins.
//      Android may ask once whether Castle may post notifications (Android 13 and later).
//   2. window.CastleWatch for the page (app/src/lib/alerts.svelte.js): start(box, session),
//      stop(byPerson), setNotify(json), isOff(), running(). Stopped by the person (the notification's Stop, or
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

  /** Settings > Notifications: which kinds ring, as JSON ({"notify.signins": true, ...}). */
  @JavascriptInterface
  fun setNotify(json: String) {
    try {
      JSONObject(json)
    } catch (e: Exception) {
      return
    }
    CastleWatch.prefs(activity).edit().putString("notify", json).apply()
  }

  /** When the phone last rang with "Automation Stable needs you" (0: not since asked), once:
      the app opens that run's screen when it comes to the front soon after. */
  @JavascriptInterface
  fun takeStableCall(): Long {
    val p = CastleWatch.prefs(activity)
    val at = p.getLong("stableCall", 0)
    if (at > 0) p.edit().remove("stableCall").apply()
    return at
  }

  @JavascriptInterface
  fun isOff(): Boolean = CastleWatch.prefs(activity).getBoolean("off", false)

  @JavascriptInterface
  fun running(): Boolean = CastleWatch.running
}

/** The page's way to find Castle boxes on the person's tailnet: window.CastleFind. */
class CastleFindBridge(private val activity: MainActivity, private val webView: WebView) {
  /** Opens the Tailscale app (to switch it on or sign in), or its store page when it is not installed. True when the app opened. */
  @JavascriptInterface
  fun openTailscale(): Boolean {
    val launch = activity.packageManager.getLaunchIntentForPackage("com.tailscale.ipn")
    val intent = launch ?: Intent(Intent.ACTION_VIEW, android.net.Uri.parse("https://play.google.com/store/apps/details?id=com.tailscale.ipn"))
    intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    activity.runOnUiThread {
      try {
        activity.startActivity(intent)
      } catch (e: Exception) {
        // Nothing can open it: the page says how to get Tailscale.
      }
    }
    return launch != null
  }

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
    // Six kinds of notification, as the phone's settings list them: Sign-ins, Network (the box going
    // away and coming back, and the watcher's own line), Downloads, Updates, the Global log
    // (everything else that happens on the box, as it happens), and Automation Stable (a run that
    // waits for you, such as a site's security check).
    private const val NETWORK = "castle-network"
    private const val DOWNLOADS = "castle-downloads"
    private const val UPDATES = "castle-updates"
    private const val GLOBAL = "castle-global-log"
    private const val SIGNINS = "castle-sign-ins"
    /** Someone at the box itself: USB, the cable, a screen, buttons, the seal (castled touch.rs). */
    private const val TOUCH = "castle-hands-on"
    private const val TOUCH_ID = 7700
    private const val STABLE = "castle-stable"
    private const val STABLE_ID = 7600
    /** The kinds earlier versions made; taken away so only the six above are listed. */
    private val OLD_CHANNELS = listOf("castle-watch", "castle-alerts", "castle-torrents", "castle-torrent-progress")
    private const val GLOBAL_ID = 7500
    private const val UPDATE_ID = 7501
    /** Sign-ins each get their own notification, numbered from here. */
    private const val SIGNIN_ID = 7600
    /** The Global log rings at most this often; entries between rings join the one notification. */
    private const val GLOBAL_RING_MS = 15_000L
    /** How many of the newest entries the Global log notification lists. */
    private const val GLOBAL_LINES = 6
    private const val ONGOING = 7300
    private const val GOING = 7302
    private const val BACK = 7303
    private const val STOP = "castle.watch.STOP"
    private const val RAISE = "castle.torrents.RAISE"
    /** A progress notification with no news for this long is taken away. */
    private const val PROGRESS_STALE_MS = 30_000L
    /** No answer for this long, unannounced: the box stopped answering. */
    private const val SILENT_MS = 15_000L
    /** Castle said it was restarting; only told if it is not back by then. */
    private const val RESTART_MS = 60_000L
    /** The box pings every 10 seconds: a line quiet for this long is dead. */
    private const val READ_TIMEOUT_MS = 25_000
    private val RETRY_MS = longArrayOf(3_000, 5_000, 10_000, 20_000, 30_000)
    /** A self-hosted castle reached through castle.dogs.red holds no line open
     *  (notes/self-host.md): the phone asks again this seldom, and says nothing about it. */
    private const val LIVE_OFF_MS = 30 * 60_000L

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
  @Volatile private var torrentThread: Thread? = null
  @Volatile private var torrentLine: HttpURLConnection? = null
  /** Torrents with a progress notification up: hash -> when it was last told. */
  private val progressShown = HashMap<String, Long>()

  // What the watcher knows, kept on its own thread.
  private var downSince = 0L
  private var shutdownSaid = false
  private var restartSaidAt = 0L
  private var silenceTold = false
  private var bootedAt = 0L
  /** The Global log notification's newest lines, newest first, and when it last rang. */
  private val globalLines = ArrayDeque<String>()
  private var globalRangAt = 0L
  private var signinCount = 0
  private var touchCount = 0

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
    if (intent?.action == RAISE) {
      val which = intent.getStringExtra("which") ?: ""
      val to = intent.getIntExtra("to", 0)
      val id = intent.getIntExtra("id", 0)
      Thread { raise(which, to, id) }.start()
    }
    running = true
    if (thread?.isAlive != true) {
      ending = false
      thread = Thread { watch() }.also { it.isDaemon = true; it.start() }
    }
    if (torrentThread?.isAlive != true) {
      torrentThread = Thread { watchTorrents() }.also { it.isDaemon = true; it.start() }
    }
    return START_STICKY
  }

  override fun onDestroy() {
    ending = true
    running = false
    thread?.interrupt()
    torrentThread?.interrupt()
    Thread { line?.disconnect(); torrentLine?.disconnect() }.start()
    clearProgress()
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
        if (code == 409 && c.getHeaderField("X-Castle-Live") == "off") {
          try {
            Thread.sleep(LIVE_OFF_MS)
          } catch (e: InterruptedException) {
            return
          }
          continue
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
        val action = json.optString("action")
        val detail = json.optString("detail")
        when {
          action == "box.shutdown" -> {
            shutdownSaid = true
            // The seal the box made as it went (castle-seal): kept here, off the box, until it starts.
            sealOf(detail)?.let { prefs(this).edit().putString("seal", it).apply() }
            alert(GOING, "Castle is shutting down", json.optString("detail", "The box is going off."))
          }
          action == "castle.stopping" -> {
            restartSaidAt = System.currentTimeMillis()
          }
          // Downloads the box did for you: one notification each, kept apart by the entry's number.
          action == "download.finished" -> post(DOWNLOADS, 7400 + (json.optInt("seq") % 100), "Download finished", detail, android.R.drawable.stat_sys_download_done)
          action == "download.failed" -> post(DOWNLOADS, 7400 + (json.optInt("seq") % 100), "Download failed", detail, android.R.drawable.stat_sys_warning)
          // The person's own download notices (watchTorrents) already say these.
          action.startsWith("torrent.") -> {}
          // An automation waits for a person (a site's security check): it rings, high, until answered.
          action == "stable.waiting" -> {
            prefs(this).edit().putLong("stableCall", System.currentTimeMillis()).apply()
            post(STABLE, STABLE_ID, "Automation Stable needs you", detail, android.R.drawable.stat_notify_more)
          }
          action.startsWith("update.") -> post(UPDATES, UPDATE_ID, updateTitle(action), detail, android.R.drawable.stat_sys_download_done)
          action.startsWith("network.") -> post(NETWORK, 7310, networkTitle(action), detail, if (action == "network.lost") android.R.drawable.stat_sys_warning else android.R.drawable.stat_notify_sync)
          // Someone got in (SSH, the box's lock screen, desktop or console, sudo, su, polkit), or was
          // refused: each one rings, never folded into the Global log's every-15-seconds ring.
          // Someone at the box itself: each one rings on its own.
          action.startsWith("touch.") -> touched(action, detail)
          action.startsWith("signin.") && action != "signin.session" -> signIn(action, detail)
          // A sign-in through the public door, or a refused one: rings like the box's own, IP first.
          action == "door.signin" || action == "door.refused" -> signIn(action, detail)
          else -> if (notifyOn("notify.global", true)) globalLog(action, detail)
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

  // ---- Updates, Network and the Global log, from the box's global log (castled/src/global.rs) ----

  private fun post(channel: String, id: Int, title: String, text: String, icon: Int) {
    val note = builder(channel)
      .setSmallIcon(icon)
      .setContentTitle(title)
      .setContentText(text)
      .setStyle(Notification.BigTextStyle().bigText(text))
      .setAutoCancel(true)
      .setContentIntent(opener())
      .build()
    if (!ending) getSystemService(NotificationManager::class.java).notify(id, note)
  }

  private fun updateTitle(action: String): String = when (action) {
    "update.ok" -> "Box updated"
    "update.failed" -> "Update failed"
    "update.rolled-back" -> "Update rolled back"
    "update.offline" -> "Update skipped: no internet"
    "update.restart" -> "Update restarted the box"
    else -> "Update"
  }

  private fun networkTitle(action: String): String = when (action) {
    "network.lost" -> "The box lost its network"
    "network.back" -> "The box is back on the network"
    "network.reconnect" -> "The box is reconnecting"
    "network.bounce" -> "The box reset its network port"
    "network.tailscale" -> "Tailscale on the box"
    else -> "Network"
  }

  /** What a global log entry is, in a few words (the same words as Security > Global log). */
  private fun globalTitle(action: String): String = when (action) {
    "person.ran" -> "Command run on the box"
    "person.wrote" -> "File written on the box"
    "app.wrote" -> "App wrote files"
    "app.ran" -> "App ran a program"
    "files.changed" -> "Files changed, not by Castle"
    "files.by-castle" -> "Files changed by Castle"
    "box.config-changed" -> "Castle's setup changed"
    "box.castle-changed" -> "Castle program changed"
    "box.audit-changed" -> "Change watch changed"
    "box.drive-mount" -> "Drive mounted or unmounted"
    "touch.usb-in" -> "USB plugged into the box"
    "touch.usb-out" -> "USB pulled out of the box"
    "touch.keyboard-in" -> "KEYBOARD plugged into the box"
    "touch.cable-out" -> "Box cable PULLED"
    "touch.cable-in" -> "Box cable back in"
    "touch.cable-blip" -> "Box cable pulled and put back"
    "touch.router-changed" -> "Box is on a DIFFERENT router"
    "touch.screen-in" -> "Screen plugged into the box"
    "touch.screen-out" -> "Screen unplugged from the box"
    "touch.disk-in" -> "Disk added inside the box"
    "touch.disk-out" -> "Disk removed from the box"
    "touch.case-opened" -> "Box case OPENED"
    "touch.clock-changed" -> "Box clock moved"
    "touch.power-key" -> "Button pressed on the box"
    "touch.knock" -> "Knock from the network"
    "touch.while-off" -> "Box CHANGED while off"
    "touch.seal-note" -> "Box changed, no seal"
    "touch.blocked" -> "Blocked by lockdown"
    "touch.lockdown-on" -> "Lockdown on"
    "touch.lockdown-off" -> "Lockdown off"
    "touch.lockdown-failed" -> "Lockdown FAILED"
    "box.started" -> "Box started"
    "box.power-lost" -> "Box went down without shutting down"
    "castle.started" -> "Castle started"
    "signin.ssh" -> "SSH sign-in"
    "signin.sudo" -> "sudo"
    "signin.su" -> "su"
    "signin.console" -> "Console sign-in"
    "signin.desktop" -> "Desktop sign-in"
    "signin.unlock" -> "Box screen unlocked"
    "signin.polkit" -> "Admin password given"
    "signin.vnc" -> "VNC sign-in"
    "signin.other" -> "Password accepted on the box"
    else -> if (action.endsWith(".refused")) globalTitle(action.removeSuffix(".refused")) + " refused" else action
  }

  /** Settings > Notifications, as the page last sent them (setNotify); unset kinds keep their default. */
  private fun notifyOn(key: String, default: Boolean): Boolean = try {
    val saved = JSONObject(prefs(this).getString("notify", null) ?: "{}")
    if (saved.has(key)) saved.optBoolean(key, default) else default
  } catch (e: Exception) {
    default
  }

  private fun signIn(action: String, detail: String) {
    val refused = action.endsWith(".refused")
    val kind = action.removeSuffix(".refused")
    val admin = kind == "signin.sudo" || kind == "signin.su" || kind == "signin.polkit"
    val on = when {
      refused -> notifyOn("notify.refused", true)
      admin -> notifyOn("notify.admin", true)
      else -> notifyOn("notify.signins", true)
    }
    if (!on) return
    signinCount = (signinCount + 1) % 50
    val title = when {
      action == "door.signin" && detail.contains("NEW IP") -> "NEW IP: door sign-in"
      action == "door.signin" -> "Door sign-in"
      action == "door.refused" -> "Door sign-in refused"
      else -> globalTitle(action)
    }
    post(SIGNINS, SIGNIN_ID + signinCount, title, detail.replace(" · NEW IP", ""), if (refused) android.R.drawable.stat_sys_warning else android.R.drawable.ic_lock_idle_lock)
  }

  /** A seal's fingerprint in an entry: "Sealed 0123456789abcdef." or "(seal 0123456789abcdef)". */
  private fun sealOf(detail: String): String? = Regex("[Ss]eal(?:ed)? ([0-9a-f]{16})").find(detail)?.groupValues?.get(1)

  /** Hands on the box. The start's seal line is checked against the seal this phone kept at shutdown. */
  private fun touched(action: String, detail: String) {
    if (action == "touch.seal-ok" || action == "touch.while-off" || action == "touch.seal-note") {
      val p = prefs(this)
      val kept = p.getString("seal", "") ?: ""
      if (kept.isNotEmpty()) {
        val now = sealOf(detail)
        p.edit().remove("seal").apply()
        if (now != kept) {
          touchCount = (touchCount + 1) % 50
          post(TOUCH, TOUCH_ID + touchCount, "Seal swapped while the box was off", "It shut down with seal " + kept + " and started with " + (now ?: "none") + ". Someone changed the box while it was off.", android.R.drawable.stat_sys_warning)
        }
      }
      if (action == "touch.seal-ok") return
    }
    if (!notifyOn("notify.touch", true)) return
    touchCount = (touchCount + 1) % 50
    val quiet = action == "touch.lockdown-on" || action == "touch.lockdown-off"
    post(TOUCH, TOUCH_ID + touchCount, globalTitle(action), detail, if (quiet) android.R.drawable.ic_lock_idle_lock else android.R.drawable.stat_sys_warning)
  }

  /** One notification that keeps the newest few entries; it rings at most every GLOBAL_RING_MS. */
  private fun globalLog(action: String, detail: String) {
    val title = globalTitle(action)
    globalLines.addFirst("$title: $detail")
    while (globalLines.size > GLOBAL_LINES) globalLines.removeLast()
    val now = System.currentTimeMillis()
    val ring = now - globalRangAt >= GLOBAL_RING_MS
    if (ring) globalRangAt = now
    val style = Notification.InboxStyle().setBigContentTitle("Global log")
    for (line in globalLines) style.addLine(line)
    val note = builder(GLOBAL)
      .setSmallIcon(android.R.drawable.ic_menu_info_details)
      .setContentTitle(title)
      .setContentText(detail)
      .setSubText("Global log")
      .setStyle(style)
      .setOnlyAlertOnce(!ring)
      .setAutoCancel(true)
      .setContentIntent(opener())
      .build()
    if (!ending) getSystemService(NotificationManager::class.java).notify(GLOBAL_ID, note)
  }

  // ---- Downloads: the person's own notices (castled/src/torrents.rs) ----

  private fun watchTorrents() {
    var attempt = 0
    while (!ending) {
      val p = prefs(this)
      val box = p.getString("box", null)
      val session = p.getString("session", null)
      if (box == null || session.isNullOrBlank() || !allowed(box)) return
      val opened = System.currentTimeMillis()
      try {
        val c = URL("$box/api/v1/torrents/notices").openConnection() as HttpURLConnection
        torrentLine = c
        c.connectTimeout = 15_000
        c.readTimeout = READ_TIMEOUT_MS
        c.setRequestProperty("Authorization", "Bearer $session")
        c.setRequestProperty("Accept", "text/event-stream")
        val code = c.responseCode
        // A box from before torrents (404), or not this person's to see: nothing to follow.
        if (code == 401 || code == 403 || code == 404) return
        // A self-hosted castle reached through castle.dogs.red: no line may stay open.
        if (code == 409 && c.getHeaderField("X-Castle-Live") == "off") return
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
              try { heardTorrent(event, data) } catch (e: Exception) { /* one odd line is skipped */ }
              event = ""
              data = ""
            }
          }
        }
      } catch (e: Exception) {
        // The line dropped: followed again below.
      } finally {
        torrentLine?.disconnect()
        torrentLine = null
      }
      clearProgress()
      if (ending) return
      attempt = if (System.currentTimeMillis() - opened > 60_000) 0 else attempt + 1
      try {
        Thread.sleep(RETRY_MS[minOf(attempt, RETRY_MS.size - 1)])
      } catch (e: InterruptedException) {
        return
      }
    }
  }

  private fun heardTorrent(event: String, data: String) {
    val json = try { JSONObject(data) } catch (e: Exception) { JSONObject() }
    val p = prefs(this)
    when (event) {
      "hello" -> {
        // What happened while this phone was not listening: the last few, once.
        val seen = p.getLong("torrentSeen", -1L)
        val recent = json.optJSONArray("recent") ?: JSONArray()
        var newest = seen
        var told = 0
        for (i in recent.length() - 1 downTo 0) {
          val n = recent.optJSONObject(i) ?: continue
          val seq = n.optLong("seq")
          if (seq > newest) newest = seq
          if (seen >= 0 && seq > seen && told < 5) {
            torrentNotice(n)
            told++
          }
        }
        p.edit().putLong("torrentSeen", maxOf(newest, 0L)).apply()
      }
      "notice" -> {
        torrentNotice(json)
        p.edit().putLong("torrentSeen", json.optLong("seq")).apply()
      }
      "progress" -> progress(json)
    }
  }

  private fun torrentNotice(n: JSONObject) {
    val kind = n.optString("kind")
    val hash = n.optString("hash")
    if (hash.isNotEmpty() && kind in setOf("finished", "seeded", "removed", "problem")) clearProgress(hash)
    val id = 7600 + ((hash + kind).hashCode() and 0x3ff)
    val title = n.optString("title")
    val text = n.optString("detail")
    val note = builder(DOWNLOADS)
      .setSmallIcon(if (kind == "finished" || kind == "seeded") android.R.drawable.stat_sys_download_done else if (kind in setOf("problem", "tracker", "limit", "stalled")) android.R.drawable.stat_sys_warning else android.R.drawable.stat_sys_download)
      .setContentTitle(title)
      .setContentText(text)
      .setStyle(Notification.BigTextStyle().bigText(text))
      .setAutoCancel(true)
      .setContentIntent(opener())
    val raise = n.optJSONObject("raise")
    if (kind == "limit" && raise != null) {
      val to = raise.optInt("to")
      val intent = Intent(this, ${SERVICE}::class.java).setAction(RAISE).putExtra("which", raise.optString("which")).putExtra("to", to).putExtra("id", id)
      val pending = PendingIntent.getService(this, id, intent, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
      note.addAction(Notification.Action.Builder(null, "Raise to " + String.format("%,d", to), pending).build())
    }
    getSystemService(NotificationManager::class.java).notify(id, note.build())
  }

  private fun progress(n: JSONObject) {
    val hash = n.optString("hash")
    if (hash.isEmpty()) return
    val now = System.currentTimeMillis()
    synchronized(progressShown) {
      // Torrents that went quiet (stopped, finished elsewhere) lose their progress notification.
      for ((h, at) in progressShown.entries.toList()) if (now - at > PROGRESS_STALE_MS) clearProgress(h)
      progressShown[hash] = now
    }
    val done = n.optDouble("progress", 0.0)
    val eta = n.optLong("eta", 8_640_000L)
    val left = when {
      eta <= 0 || eta >= 8_640_000L -> ""
      eta < 60 -> " · " + eta + " s left"
      eta < 3600 -> " · " + (eta / 60) + " min left"
      else -> " · " + (eta / 3600) + " h " + ((eta % 3600) / 60) + " min left"
    }
    val text = String.format("%.1f%%", done * 100) + " · " + speed(n.optLong("dl")) + " down · " + speed(n.optLong("up")) + " up" + left
    val progressNote = builder(DOWNLOADS)
      .setSmallIcon(android.R.drawable.stat_sys_download)
      .setContentTitle(n.optString("name"))
      .setContentText(text)
      .setSubText(n.optString("detail"))
      .setProgress(1000, (done * 1000).toInt().coerceIn(0, 1000), false)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setContentIntent(opener())
    // A progress bar shares the Downloads kind with the notices but never makes a sound.
    silent(progressNote, "castle-progress")
    val note = progressNote.build()
    if (!ending) getSystemService(NotificationManager::class.java).notify(8800 + (hash.hashCode() and 0x3ff), note)
  }

  private fun clearProgress(hash: String? = null) {
    val nm = getSystemService(NotificationManager::class.java)
    synchronized(progressShown) {
      val which = if (hash == null) progressShown.keys.toList() else listOf(hash)
      for (h in which) {
        nm.cancel(8800 + (h.hashCode() and 0x3ff))
        progressShown.remove(h)
      }
    }
  }

  private fun speed(bytes: Long): String = when {
    bytes >= 1024L * 1024 * 1024 -> String.format("%.1f GiB/s", bytes / 1073741824.0)
    bytes >= 1024L * 1024 -> String.format("%.1f MiB/s", bytes / 1048576.0)
    bytes >= 1024L -> String.format("%.0f KiB/s", bytes / 1024.0)
    else -> bytes.toString() + " B/s"
  }

  /** The "Raise to N" button on a connection-limit notification. */
  private fun raise(which: String, to: Int, id: Int) {
    val p = prefs(this)
    val box = p.getString("box", null) ?: return
    val session = p.getString("session", null) ?: return
    if (!allowed(box) || to <= 0 || (which != "perTorrent" && which != "total")) return
    val said = try {
      val c = URL("$box/api/v1/torrents/raise").openConnection() as HttpURLConnection
      c.connectTimeout = 15_000
      c.readTimeout = 30_000
      c.requestMethod = "POST"
      c.doOutput = true
      c.setRequestProperty("Authorization", "Bearer $session")
      c.setRequestProperty("Content-Type", "application/json")
      c.outputStream.use { it.write(JSONObject().put("which", which).put("to", to).toString().toByteArray(Charsets.UTF_8)) }
      if (c.responseCode == 200) "Raised to " + String.format("%,d", to) + (if (which == "total") " connections in all." else " connections per download.") else "The box said no (" + c.responseCode + ")."
    } catch (e: Exception) {
      "The box could not be reached."
    }
    val note = builder(DOWNLOADS)
      .setSmallIcon(android.R.drawable.stat_sys_download)
      .setContentTitle("Connection limit")
      .setContentText(said)
      .setAutoCancel(true)
      .setContentIntent(opener())
      .build()
    getSystemService(NotificationManager::class.java).notify(id, note)
  }

  private fun channels() {
    if (Build.VERSION.SDK_INT < 26) return
    val nm = getSystemService(NotificationManager::class.java)
    for (old in OLD_CHANNELS) {
      try {
        nm.deleteNotificationChannel(old)
      } catch (e: Exception) {
        // Still holding a running notification from before the update: it goes next time.
      }
    }
    nm.createNotificationChannel(NotificationChannel(NETWORK, "Network", NotificationManager.IMPORTANCE_HIGH).apply {
      description = "The box shut down, stopped answering, came back, or lost or got back its network. The quiet line that shows Castle is watching is here too."
    })
    nm.createNotificationChannel(NotificationChannel(DOWNLOADS, "Downloads", NotificationManager.IMPORTANCE_DEFAULT).apply {
      description = "Your downloads on the box: started, how far, finished, stalled, problems, limits reached."
    })
    nm.createNotificationChannel(NotificationChannel(UPDATES, "Updates", NotificationManager.IMPORTANCE_DEFAULT).apply {
      description = "The box's update window: updated, failed, rolled back, restarted."
    })
    nm.createNotificationChannel(NotificationChannel(GLOBAL, "Global log", NotificationManager.IMPORTANCE_DEFAULT).apply {
      description = "Everything else that happens on the box as it happens: commands people run, files changed, Castle's setup."
    })
    nm.createNotificationChannel(NotificationChannel(STABLE, "Automation Stable", NotificationManager.IMPORTANCE_HIGH).apply {
      description = "An automation is waiting for you: a site's security check to answer from the bot's screen, say."
    })
    nm.createNotificationChannel(NotificationChannel(TOUCH, "Hands on the box", NotificationManager.IMPORTANCE_HIGH).apply {
      description = "Someone at the box itself: USB plugged in or pulled, the cable, a screen, its buttons, its clock, a new router, the disk changed while it was off. Each one rings."
    })
    nm.createNotificationChannel(NotificationChannel(SIGNINS, "Sign-ins", NotificationManager.IMPORTANCE_HIGH).apply {
      description = "Someone signed in to the box, any account, admin too: SSH, its lock screen, desktop or console, sudo, su or polkit. Refused tries too. Each one rings."
    })
  }

  private fun opener(): PendingIntent? {
    val open = packageManager.getLaunchIntentForPackage(packageName) ?: return null
    return PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
  }

  /**
   * Keeps one notification from ringing though its kind rings: in a group whose alerts go only
   * to a summary, and no summary is ever posted (Notification.Builder has no setSilent).
   */
  private fun silent(note: Notification.Builder, group: String) {
    if (Build.VERSION.SDK_INT >= 26) note.setGroup(group).setGroupAlertBehavior(Notification.GROUP_ALERT_SUMMARY)
  }

  @Suppress("DEPRECATION")
  private fun builder(channel: String): Notification.Builder = if (Build.VERSION.SDK_INT >= 26) Notification.Builder(this, channel) else Notification.Builder(this)

  private fun ongoing(title: String, text: String): Notification {
    val stop = PendingIntent.getService(this, 1, Intent(this, ${SERVICE}::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    val note = builder(NETWORK)
      .setSmallIcon(android.R.drawable.ic_popup_sync)
      .setContentTitle(title)
      .setContentText(text)
      .setOngoing(true)
      .setOnlyAlertOnce(true)
      .setContentIntent(opener())
      .addAction(Notification.Action.Builder(null, "Stop watching", stop).build())
    // It sits in Network, which rings for the box going away; this line itself never rings.
    silent(note, "castle-watching")
    return note.build()
  }

  private fun update(title: String, text: String) {
    if (!ending) getSystemService(NotificationManager::class.java).notify(ONGOING, ongoing(title, text))
  }

  private fun alert(id: Int, title: String, text: String) {
    val note = builder(NETWORK)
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
  // Android 11 and later show another app to Castle only when the manifest names it.
  const queries = manifest.includes('com.tailscale.ipn') ? '' : '<queries><package android:name="com.tailscale.ipn" /></queries>\n    ';
  const permissions = queries + PERMISSIONS.filter((name) => !manifest.includes(`"${name}"`)).map((name) => `<uses-permission android:name="${name}" />\n    `).join('');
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
