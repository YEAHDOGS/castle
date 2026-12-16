import { mount } from 'svelte'
import './app.css'
import { applyTheme } from './lib/theme.svelte.js'
import { isMonitorPage } from './lib/monitor.js'
import { keepLinksOutside } from './lib/outside.js'

// This device's theme, before the first paint, so the app never flashes the default colours.
applyTheme()

// In the apps, a link to another site opens in the browser, never in place of Castle.
keepLinksOutside()

// Back (or Forward) can bring the page back whole from the browser's memory, files and all,
// without asking anyone: after Sign out that would show Storage again. A page brought back
// like that starts over instead, so the box and castle.dogs.red decide again who this is.
window.addEventListener('pageshow', (event) => {
  if (event.persisted) location.reload()
})

const target = document.getElementById('app')

// ?widget=1 is the monitor (lib/monitor.js): a small window with the box's numbers and
// nothing else, so the shell and its sections are never loaded for it. ?uploads=1 is the
// desktop app's Uploads & Downloads window (components/UploadsPage.svelte), and ?tray=1 the
// popup above its tray icon (components/TrayPage.svelte), the same way.
const asked = new URLSearchParams(location.search)
const uploadsPage = asked.get('uploads') === '1'
const trayPage = asked.get('tray') === '1'
const app = isMonitorPage()
  ? import('./components/monitor/MonitorPage.svelte').then(({ default: MonitorPage }) => mount(MonitorPage, { target }))
  : trayPage
  ? import('./components/TrayPage.svelte').then(({ default: TrayPage }) => mount(TrayPage, { target }))
  : uploadsPage
  ? import('./components/UploadsPage.svelte').then(({ default: UploadsPage }) => mount(UploadsPage, { target }))
  : Promise.all([import('./App.svelte'), import('./lib/input.svelte.js')]).then(([{ default: App }, { installInput }]) => {
      // The keyboard and controllers, before anything mounts, so the app's own navigation
      // listens on the window after every section's handlers (see lib/input.svelte.js).
      installInput()
      return mount(App, { target })
    })

export default app
