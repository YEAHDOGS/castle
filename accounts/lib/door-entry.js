// Served by Pages, including for an uplink box. Never execute HTML from a box.
// build-site includes the same device-key.js module used by the installed app.
const panel = document.getElementById('device-entry');
const base = location.origin + '/' + panel.dataset.castle;
const join = panel.dataset.join;
const query = new URL(location.href).searchParams;
const fields = join ? { mode: 'join', join } : { mode: 'browser', t: query.get('t'), next: query.get('next') || '' };
if (!join) history.replaceState(null, '', location.pathname);

async function post(path, data) {
  const reply = await fetch(base + '/api/v1' + path, {
    method: 'POST', credentials: 'same-origin', cache: 'no-store',
    headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(data),
  });
  if (!reply.ok) throw new Error('Device check failed');
  return reply.json();
}

async function openDevice() {
  const result = await proveDevice(base, fields, post);
  if (result.pending) {
    panel.textContent = 'Compare this code · ' + result.code;
    return;
  }
  if (join) return;
  await rememberDevice(base, result);
  const next = new URL(result.next, location.origin);
  if (next.origin !== location.origin || !(next.href === base + '/' || next.href.startsWith(base + '/apps/'))) throw new Error('Wrong castle');
  // Only VPC boxes offer apps. The worker signs browser navigations and
  // resource requests, which cannot supply headers themselves.
  if (panel.dataset.apps && navigator.serviceWorker) {
    await navigator.serviceWorker.register(base + '/device-worker.js', { scope: base + '/', type: 'module' });
    await navigator.serviceWorker.ready;
  }
  location.replace(next.href);
}
openDevice().catch(() => { panel.textContent = 'Device check failed. Open the castle again.'; });
