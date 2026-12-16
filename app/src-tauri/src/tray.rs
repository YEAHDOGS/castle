//! The tray icon and its popup: how anyone can tell the desktop app is running, and what it
//! is doing, without opening Castle.
//!
//! The icon is there for as long as the app runs. Its tooltip sums up what the signed-in
//! person is moving ("Castle: 2 uploading, 41% · 18.0 MB/s", or "Castle: idle"). A left click
//! opens a small popup above it: a window without a frame that stays on top and goes away
//! when something else is clicked. It is the app's own page with `?tray=1`
//! (app/src/components/TrayPage.svelte): Uploads & Downloads (every upload, download and
//! backup job of the person's own, with how far and how fast), a few settings, and About.
//! A right click gives the menu: Open Castle, Uploads & Downloads, Settings, About, Quit.
//!
//! The popup is made, hidden, when the app starts, and stays made: the page in it is what
//! knows the session for the box (the app keeps it in the page's storage), so it is also
//! what works out the tooltip. It is told when to look again (`castle-tray-tick`): every
//! second while it is shown, every few seconds while it is hidden. That comes from here,
//! not from a timer in the page, because a hidden page's timers are slowed down to once a
//! minute after a while, and the tooltip would fall behind.
//!
//! Something the app has to say (the box stopped, a backup is verified) is shown in the
//! tooltip for a while before the summary takes over again (`say`).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{Emitter, Manager};

pub const POPUP_LABEL: &str = "tray";
/// The popup's size and its distance from the taskbar and the screen's edge, in the screen's
/// own points (scaled for a high-resolution screen).
const POPUP_WIDTH: f64 = 384.0;
const POPUP_HEIGHT: f64 = 560.0;
const POPUP_MARGIN: f64 = 12.0;
/// A click on the icon this soon after the popup hid itself closes it: the popup lost focus
/// to that very click, and opening it again would make the icon impossible to close it with.
const REOPEN_GUARD: Duration = Duration::from_millis(350);
/// How often the popup is told to look again while it is shown, and every how many of those
/// while it is hidden (only the tooltip needs it then).
const TICK: Duration = Duration::from_secs(1);
const TICK_HIDDEN_EVERY: u32 = 5;
const TICK_EVENT: &str = "castle-tray-tick";
/// Tells the popup which part to show (the menu's Uploads & Downloads, Settings, About).
const TAB_EVENT: &str = "castle-tray-tab";
/// Tells the popup the desktop settings changed (from the popup itself or a sign-in start).
const SETTINGS_EVENT: &str = "castle-tray-settings";
const TABS: [&str; 3] = ["transfers", "settings", "about"];
/// Where in the main window the popup may send someone (`castle-open`, app/src/lib/monitor.js).
const OPEN_SECTIONS: [&str; 3] = ["home", "transfers", "settings"];
/// How long the app's own news stays in the tooltip before the summary comes back.
pub const NOTICE_HOLD: Duration = Duration::from_secs(10);
/// The same for a box that stopped: that matters more, so it stays longer.
pub const ALERT_HOLD: Duration = Duration::from_secs(120);
/// Windows cuts a tray tooltip at 127 characters.
const TOOLTIP_MAX: usize = 127;

/// A rectangle on the screens, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
  pub x: f64,
  pub y: f64,
  pub w: f64,
  pub h: f64,
}

#[derive(Default)]
pub struct TrayState {
  /// Where the icon was last seen (a click, or the pointer passing over it), so the menu's
  /// entries open the popup above it too.
  anchor: Mutex<Option<Area>>,
  /// When the popup last hid itself because something else was clicked.
  hidden_at: Mutex<Option<Instant>>,
  /// The app's own news is in the tooltip until then.
  held_until: Mutex<Option<Instant>>,
  /// The summary the popup last worked out, for when the news is over.
  summary: Mutex<String>,
}

/// Where the popup goes (its top-left corner), `w` by `h`, beside the tray icon: above a
/// taskbar at the bottom, below one at the top, beside one on the left or right, never
/// outside the work area (the screen less the taskbar). Without an icon to go by, the
/// bottom-right corner.
pub fn popup_spot(work: Area, icon: Option<Area>, w: f64, h: f64, margin: f64) -> (f64, f64) {
  let (left, top) = (work.x + margin, work.y + margin);
  let (right, bottom) = (work.x + work.w - w - margin, work.y + work.h - h - margin);
  let clamp = |v: f64, lo: f64, hi: f64| if hi < lo { lo } else { v.clamp(lo, hi) };
  let Some(icon) = icon else { return (right.max(left), bottom.max(top)) };
  let (cx, cy) = (icon.x + icon.w / 2.0, icon.y + icon.h / 2.0);
  if cy >= work.y + work.h {
    (clamp(cx - w / 2.0, left, right), bottom.max(top))
  } else if cy < work.y {
    (clamp(cx - w / 2.0, left, right), top)
  } else if cx < work.x {
    (left, clamp(cy - h / 2.0, top, bottom))
  } else if cx >= work.x + work.w {
    (right.max(left), clamp(cy - h / 2.0, top, bottom))
  } else {
    // The icon is inside the work area: in the overflow flyout, or on a taskbar that hides
    // itself. The popup sits at the bottom of the screen, as near the icon as it fits.
    (clamp(cx - w / 2.0, left, right), bottom.max(top))
  }
}

/// A tooltip as Windows can show it.
fn tooltip_fit(text: &str) -> String {
  if text.chars().count() <= TOOLTIP_MAX {
    return text.to_string();
  }
  let mut cut: String = text.chars().take(TOOLTIP_MAX - 1).collect();
  cut.push('…');
  cut
}

/// The app's own news in the tooltip, for `hold`; the summary comes back after.
pub fn say(app: &tauri::AppHandle, text: &str, hold: Duration) {
  #[cfg(desktop)]
  {
    if let Ok(mut until) = app.state::<TrayState>().held_until.lock() {
      *until = Some(Instant::now() + hold);
    }
    if let Some(tray) = app.tray_by_id(crate::TRAY_ID) {
      let _ = tray.set_tooltip(Some(tooltip_fit(text)));
    }
  }
  #[cfg(not(desktop))]
  let _ = (app, text, hold);
}

/// The popup's summary for the tooltip. Shown unless the app's own news is still up.
#[tauri::command]
pub fn tray_tooltip(app: tauri::AppHandle, text: String) {
  #[cfg(desktop)]
  {
    let state = app.state::<TrayState>();
    let text = tooltip_fit(text.trim());
    if text.is_empty() {
      return;
    }
    if let Ok(mut summary) = state.summary.lock() {
      *summary = text.clone();
    }
    let held = state.held_until.lock().ok().and_then(|u| *u).is_some_and(|until| Instant::now() < until);
    if !held {
      if let Some(tray) = app.tray_by_id(crate::TRAY_ID) {
        let _ = tray.set_tooltip(Some(text));
      }
    }
  }
  #[cfg(not(desktop))]
  let _ = (app, text);
}

/// What the popup's Settings and About show.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayFacts {
  version: String,
  start_at_sign_in: bool,
  keep_running: bool,
  monitor_open: bool,
  /// The box elsewhere this computer reaches through the tunnel (box.json), if it does.
  tunnel: Option<String>,
  /// The port of the box on this computer (or of the tunnel's door).
  port: u16,
}

fn facts(app: &tauri::AppHandle) -> TrayFacts {
  let config = crate::read_config(app).ok().map(|(_, c)| c);
  let tunnel = config.as_ref().and_then(|c| c.tunnel.as_ref());
  TrayFacts {
    version: app.package_info().version.to_string(),
    start_at_sign_in: crate::server::sign_in_entry(crate::server::SIGN_IN_NAME).is_some(),
    keep_running: crate::keep_running(app),
    monitor_open: app.get_webview_window(crate::MONITOR_LABEL).is_some(),
    tunnel: tunnel.map(|t| t.box_url.clone()),
    port: match (tunnel, config.as_ref()) {
      (Some(t), _) => t.port.unwrap_or(crate::TUNNEL_PORT),
      (None, Some(c)) => c.port.unwrap_or(crate::DEFAULT_PORT),
      (None, None) => crate::DEFAULT_PORT,
    },
  }
}

#[tauri::command]
pub fn tray_facts(app: tauri::AppHandle) -> TrayFacts {
  facts(&app)
}

/// The popup's switches: `sign-in` (start at sign-in), `keep` (keep running when the window
/// closes) and `monitor` (the monitor window). Each does what the app already does for it
/// elsewhere; answers the settings as they are now.
#[tauri::command(async)]
pub fn tray_set(app: tauri::AppHandle, setting: String, on: bool) -> Result<TrayFacts, String> {
  #[cfg(desktop)]
  match setting.as_str() {
    "sign-in" => crate::set_start_at_sign_in(&app, on),
    "keep" => crate::set_keep_running(&app, on),
    "monitor" => {
      if app.get_webview_window(crate::MONITOR_LABEL).is_some() != on {
        crate::monitor_flip(&app)?;
      }
    }
    _ => return Err("There is no such setting here.".into()),
  }
  #[cfg(not(desktop))]
  let _ = (&setting, on);
  Ok(facts(&app))
}

/// Brings the main window forward at `section` (home, transfers or settings) and puts the
/// popup away. The window is told with the `castle-open` event, as the monitor tells it.
#[tauri::command(async)]
pub fn tray_open(app: tauri::AppHandle, section: Option<String>) -> Result<(), String> {
  let section = section.filter(|s| OPEN_SECTIONS.contains(&s.as_str()));
  #[cfg(desktop)]
  {
    hide(&app);
    crate::show_window(&app);
  }
  app.emit_to("main", "castle-open", serde_json::json!({ "view": null, "section": section })).map_err(|e| e.to_string())
}

/// The popup's Escape key.
#[tauri::command]
pub fn tray_hide(app: tauri::AppHandle) {
  #[cfg(desktop)]
  hide(&app);
  #[cfg(not(desktop))]
  let _ = app;
}

/// Tells the popup the settings changed, so its switches show where they really are.
pub fn settings_changed(app: &tauri::AppHandle) {
  let _ = app.emit_to(POPUP_LABEL, SETTINGS_EVENT, ());
}

#[cfg(desktop)]
fn popup(app: &tauri::AppHandle) -> tauri::Result<tauri::WebviewWindow> {
  use tauri::{WebviewUrl, WebviewWindowBuilder};
  if let Some(window) = app.get_webview_window(POPUP_LABEL) {
    return Ok(window);
  }
  WebviewWindowBuilder::new(app, POPUP_LABEL, WebviewUrl::App("index.html?tray=1".into()))
    .title("Castle")
    .inner_size(POPUP_WIDTH, POPUP_HEIGHT)
    .decorations(false)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .shadow(true)
    .focused(false)
    .visible(false)
    .build()
}

/// Makes the popup, hidden, when the app starts (see the top of this file).
#[cfg(desktop)]
pub fn prepare(app: &tauri::AppHandle) {
  let _ = popup(app);
  let handle = app.clone();
  std::thread::spawn(move || keep_ticking(handle));
}

/// The app's news has been up long enough: the popup's last summary goes back in the tooltip.
/// (The popup only says its summary again when it changes, so it is put back from here.)
#[cfg(desktop)]
fn news_over(app: &tauri::AppHandle) {
  let state = app.state::<TrayState>();
  {
    let Ok(mut until) = state.held_until.lock() else { return };
    if !until.is_some_and(|at| Instant::now() >= at) {
      return;
    }
    *until = None;
  } // let go before the tooltip changes: that waits for the main thread, which may want this lock
  let summary = state.summary.lock().map(|s| s.clone()).unwrap_or_default();
  if let Some(tray) = app.tray_by_id(crate::TRAY_ID) {
    let _ = tray.set_tooltip(Some(if summary.is_empty() { "Castle".to_string() } else { summary }));
  }
}

#[cfg(desktop)]
fn keep_ticking(app: tauri::AppHandle) {
  let mut n: u32 = 0;
  loop {
    std::thread::sleep(TICK);
    n = n.wrapping_add(1);
    news_over(&app);
    let Some(window) = app.get_webview_window(POPUP_LABEL) else { continue };
    let shown = window.is_visible().unwrap_or(false);
    if shown || n % TICK_HIDDEN_EVERY == 0 {
      let _ = app.emit_to(POPUP_LABEL, TICK_EVENT, shown);
    }
  }
}

/// Puts the popup above the tray icon, sized for the screen it is on.
#[cfg(desktop)]
fn place(app: &tauri::AppHandle, window: &tauri::WebviewWindow) -> tauri::Result<()> {
  use tauri::{PhysicalPosition, PhysicalSize};
  let anchor = app.state::<TrayState>().anchor.lock().ok().and_then(|a| *a);
  let screen = match anchor {
    Some(a) => app.monitor_from_point(a.x + a.w / 2.0, a.y + a.h / 2.0)?,
    None => None,
  };
  let Some(screen) = screen.or(app.primary_monitor()?) else { return Ok(()) };
  let scale = screen.scale_factor();
  let area = screen.work_area();
  let work = Area { x: area.position.x as f64, y: area.position.y as f64, w: area.size.width as f64, h: area.size.height as f64 };
  let margin = POPUP_MARGIN * scale;
  let w = (POPUP_WIDTH * scale).min(work.w - 2.0 * margin).max(1.0);
  let h = (POPUP_HEIGHT * scale).min(work.h - 2.0 * margin).max(1.0);
  let (x, y) = popup_spot(work, anchor, w, h, margin);
  // Moved first, then sized: moving onto a screen with another scale makes Windows resize it.
  window.set_position(PhysicalPosition::new(x.round() as i32, y.round() as i32))?;
  window.set_size(PhysicalSize::new(w.round() as u32, h.round() as u32))?;
  Ok(())
}

/// Shows the popup above the icon, at `tab` (or where it was).
#[cfg(desktop)]
pub fn show(app: &tauri::AppHandle, tab: Option<&str>) {
  let Ok(window) = popup(app) else { return };
  let _ = place(app, &window);
  if let Some(tab) = tab.filter(|t| TABS.contains(t)) {
    let _ = app.emit_to(POPUP_LABEL, TAB_EVENT, tab);
  }
  let _ = window.show();
  let _ = window.set_focus();
  // It looks again at once rather than at the next tick.
  let _ = app.emit_to(POPUP_LABEL, TICK_EVENT, true);
}

#[cfg(desktop)]
pub fn hide(app: &tauri::AppHandle) {
  if let Some(window) = app.get_webview_window(POPUP_LABEL) {
    let _ = window.hide();
  }
}

/// A left click on the icon: the popup opens, or closes if it is open.
#[cfg(desktop)]
fn flip(app: &tauri::AppHandle) {
  let shown = app.get_webview_window(POPUP_LABEL).and_then(|w| w.is_visible().ok()).unwrap_or(false);
  if shown {
    hide(app);
    return;
  }
  let just_hidden = app.state::<TrayState>().hidden_at.lock().ok().and_then(|h| *h).is_some_and(|at| at.elapsed() < REOPEN_GUARD);
  if !just_hidden {
    show(app, None);
  }
}

/// The popup lost focus (something else was clicked): it goes away, as a tray popup does.
#[cfg(desktop)]
pub fn on_popup_event(window: &tauri::Window, event: &tauri::WindowEvent) {
  use tauri::WindowEvent;
  match event {
    WindowEvent::Focused(false) => {
      if let Ok(mut at) = window.app_handle().state::<TrayState>().hidden_at.lock() {
        *at = Some(Instant::now());
      }
      let _ = window.hide();
    }
    // Alt+F4 hides it too: it is made once and kept (see the top of this file).
    WindowEvent::CloseRequested { api, .. } => {
      api.prevent_close();
      let _ = window.hide();
    }
    _ => {}
  }
}

#[cfg(desktop)]
fn remember(app: &tauri::AppHandle, rect: &tauri::Rect) {
  let at = rect.position.to_physical::<f64>(1.0);
  let size = rect.size.to_physical::<f64>(1.0);
  if let Ok(mut anchor) = app.state::<TrayState>().anchor.lock() {
    *anchor = Some(Area { x: at.x, y: at.y, w: size.width, h: size.height });
  }
}

/// The tray icon and its menu.
#[cfg(desktop)]
pub fn build(app: &tauri::App) -> tauri::Result<()> {
  use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
  use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

  let open = MenuItem::with_id(app, "open", "Open Castle", true, None::<&str>)?;
  let uploads = MenuItem::with_id(app, "uploads", "Uploads & Downloads", true, None::<&str>)?;
  let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
  let about = MenuItem::with_id(app, "about", "About", true, None::<&str>)?;
  let quit_label = if crate::host_service::installed() { "Quit Castle (the castle keeps running)" } else { "Quit Castle (stops the box)" };
  let quit = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
  let menu = Menu::with_items(app, &[&open, &uploads, &settings, &about, &PredefinedMenuItem::separator(app)?, &quit])?;
  let mut builder = TrayIconBuilder::with_id(crate::TRAY_ID)
    .tooltip("Castle")
    .menu(&menu)
    .show_menu_on_left_click(false)
    .on_menu_event(|app, event| match event.id.as_ref() {
      "open" => crate::show_window(app),
      "uploads" => show(app, Some("transfers")),
      "settings" => show(app, Some("settings")),
      "about" => show(app, Some("about")),
      "quit" => {
        crate::monitor_close(app, true); // it opens again next time
        app.exit(0)
      }
      _ => {}
    })
    .on_tray_icon_event(|tray, event| match event {
      TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } => {
        remember(tray.app_handle(), &rect);
        flip(tray.app_handle());
      }
      TrayIconEvent::Enter { rect, .. } | TrayIconEvent::Move { rect, .. } => remember(tray.app_handle(), &rect),
      _ => {}
    });
  if let Some(icon) = app.default_window_icon() {
    builder = builder.icon(icon.clone());
  }
  builder.build(app)?;
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  // A 1920 x 1080 screen with a 48 px taskbar along the bottom.
  const WORK: Area = Area { x: 0.0, y: 0.0, w: 1920.0, h: 1032.0 };

  #[test]
  fn the_popup_sits_above_a_taskbar_at_the_bottom_by_its_icon() {
    let icon = Area { x: 1700.0, y: 1040.0, w: 24.0, h: 24.0 };
    assert_eq!(popup_spot(WORK, Some(icon), 384.0, 560.0, 12.0), (1520.0, 460.0));
    // An icon near the corner: the popup stays on the screen.
    let corner = Area { x: 1890.0, y: 1040.0, w: 24.0, h: 24.0 };
    assert_eq!(popup_spot(WORK, Some(corner), 384.0, 560.0, 12.0), (1524.0, 460.0));
  }

  #[test]
  fn the_popup_follows_a_taskbar_on_any_side() {
    let top = Area { x: 0.0, y: 48.0, w: 1920.0, h: 1032.0 };
    assert_eq!(popup_spot(top, Some(Area { x: 1700.0, y: 12.0, w: 24.0, h: 24.0 }), 384.0, 560.0, 12.0), (1520.0, 60.0));
    let left = Area { x: 60.0, y: 0.0, w: 1860.0, h: 1080.0 };
    assert_eq!(popup_spot(left, Some(Area { x: 18.0, y: 1000.0, w: 24.0, h: 24.0 }), 384.0, 560.0, 12.0), (72.0, 508.0));
    let right = Area { x: 0.0, y: 0.0, w: 1860.0, h: 1080.0 };
    assert_eq!(popup_spot(right, Some(Area { x: 1878.0, y: 300.0, w: 24.0, h: 24.0 }), 384.0, 560.0, 12.0), (1464.0, 32.0));
  }

  #[test]
  fn without_an_icon_the_popup_takes_the_bottom_right_corner() {
    assert_eq!(popup_spot(WORK, None, 384.0, 560.0, 12.0), (1524.0, 460.0));
    // A second screen to the left of the first, at twice the scale.
    let second = Area { x: -3840.0, y: 0.0, w: 3840.0, h: 2064.0 };
    assert_eq!(popup_spot(second, None, 768.0, 1120.0, 24.0), (-792.0, 920.0));
  }

  #[test]
  fn a_screen_too_small_for_the_popup_keeps_its_top_left_corner_on_it() {
    let tiny = Area { x: 0.0, y: 0.0, w: 300.0, h: 400.0 };
    let (x, y) = popup_spot(tiny, Some(Area { x: 280.0, y: 410.0, w: 16.0, h: 16.0 }), 384.0, 560.0, 12.0);
    assert_eq!((x, y), (12.0, 12.0));
  }

  #[test]
  fn a_tooltip_is_cut_to_what_windows_shows() {
    assert_eq!(tooltip_fit("Castle: idle"), "Castle: idle");
    let long = "x".repeat(300);
    assert_eq!(tooltip_fit(&long).chars().count(), TOOLTIP_MAX);
    assert!(tooltip_fit(&long).ends_with('…'));
  }
}
