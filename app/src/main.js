import { mount } from 'svelte'
import './app.css'
import { applyTheme } from './lib/theme.svelte.js'
import { isMonitorPage } from './lib/monitor.js'

// This device's theme, before the first paint, so the app never flashes the default colours.
applyTheme()

const target = document.getElementById('app')

// ?widget=1 is the monitor (lib/monitor.js): a small window with the box's numbers and
// nothing else, so the shell and its sections are never loaded for it.
const app = isMonitorPage()
  ? import('./components/monitor/MonitorPage.svelte').then(({ default: MonitorPage }) => mount(MonitorPage, { target }))
  : Promise.all([import('./App.svelte'), import('./lib/input.svelte.js')]).then(([{ default: App }, { installInput }]) => {
      // The keyboard and controllers, before anything mounts, so the app's own navigation
      // listens on the window after every section's handlers (see lib/input.svelte.js).
      installInput()
      return mount(App, { target })
    })

export default app
