// The page castle.dogs.red shows at /<castle>/enter, and the device line on a join request
// that waits: a browser signs in at a castle's door with this device's own key
// (app/src/lib/device-key.js, castled/src/door/devices.rs).
//
// castle.dogs.red serves this script itself, from /static/ (scripts/build-site.mjs), for
// every castle: a box, self-hosted or not, never sends a page that runs here. The ticket in
// the address only says who signed in at castle.dogs.red. The castle's box gives a session
// when this device is one it was told to allow; a new device waits, and is told who allows it.

import { proveDevice, rememberDevice, knownSession, canKeepKey, DEVICES_HEADER, LEGACY } from './device-key.js';
import { createJoinRegistrar, entryNext } from './door-next.js';

const panel = document.getElementById('device-entry');
const again = document.getElementById('device-again');
const castle = panel.dataset.castle;
const base = `${location.origin}/${castle}`;
const query = new URL(location.href).searchParams;
const join = panel.dataset.join === '1';
const ticket = panel.dataset.t || query.get('t') || '';
const fields = join ? { mode: 'join', t: ticket } : { mode: 'browser', t: ticket, next: query.get('next') || '' };
// The ticket is good once, for a minute: it does not stay in the address bar or the history.
if (!join && query.has('t')) history.replaceState(null, '', location.pathname);

const say = (text) => {
  panel.textContent = text;
};

function stop(text) {
  say(text);
  if (again) again.hidden = false;
}

async function post(path, data) {
  const reply = await fetch(`${base}/api/v1${path}`, {
    method: 'POST',
    credentials: 'same-origin',
    cache: 'no-store',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(data),
  });
  // A box that approves devices says so on every answer; one not updated yet does not.
  if (!reply.ok && reply.status !== 202) throw Object.assign(new Error('refused'), { status: reply.status, old: !reply.headers.get(DEVICES_HEADER) });
  return reply.json();
}

/** Opening an app page twice in a row with nothing between means its calls are not being signed. */
function looping(next) {
  try {
    const last = JSON.parse(sessionStorage.getItem('castle-entry') || 'null');
    sessionStorage.setItem('castle-entry', JSON.stringify({ next, at: Date.now() }));
    return !!last && last.next === next && Date.now() - last.at < 15_000;
  } catch {
    return false;
  }
}

/**
 * A member who was signed in on this browser before devices were approved keeps it, once:
 * the session they still have takes this device's key (devices.rs "migrate"). Tried only
 * when the browser carries a door cookie and this device never signed in the new way.
 */
async function keptFromBefore() {
  if (panel.dataset.migrate !== '1' || (await knownSession(base))) return null;
  try {
    const kept = await proveDevice(base, { mode: 'migrate' }, post);
    return kept.sessionId ? kept : null;
  } catch {
    return null;
  }
}

async function fetchJoinTicket(castleName) {
  const reply = await fetch('/api/door/join-ticket', {
    method: 'POST',
    credentials: 'same-origin',
    cache: 'no-store',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ castle: castleName }),
  });
  let body = {};
  try {
    body = await reply.json();
  } catch {
    /* ignore */
  }
  if (!reply.ok) throw Object.assign(new Error(body?.error || 'ticket refused'), { status: reply.status });
  return { ...body, httpStatus: reply.status };
}

async function open() {
  if (join) {
    // Nothing opens yet: the owner sees this device, with this code, beside the request.
    // Surface registration failures with a Retry button and auto-retry when back online.
    const registrar = createJoinRegistrar({
      castle,
      base,
      initialTicket: ticket,
      canKeepKey,
      proveDevice,
      post,
      fetchJoinTicket,
      say,
      setWarn: (on) => panel.classList.toggle('warn', !!on),
      setRetry: (visible, disabled = false) => {
        if (!again) return;
        again.hidden = !visible;
        again.disabled = !!disabled;
      },
      onReload: () => location.reload(),
    });
    if (again) again.addEventListener('click', () => registrar.retry());
    window.addEventListener('online', () => registrar.onOnline());
    document.addEventListener('visibilitychange', () => {
      if (!document.hidden) registrar.onVisible();
    });
    await registrar.start();
    return;
  }
  if (!ticket) return stop('This link has ended.');
  if (!canKeepKey()) return stop('This browser cannot keep a key for this device. Use the Castle app, or another browser.');
  let result = await keptFromBefore();
  if (result) result.next = fields.next;
  else {
    try {
      result = await proveDevice(base, fields, post);
    } catch (error) {
      // This castle's box is from before device approval: it signs a browser in with the
      // ticket alone, at its own /enter. The ticket was not used up by asking.
      if (!error?.old || (error.status !== 403 && error.status !== 404 && error.status !== 405)) throw error;
      await rememberDevice(base, { sessionId: LEGACY });
      const onward = fields.next ? `&next=${encodeURIComponent(fields.next)}` : '';
      return location.replace(`${base}/enter?t=${encodeURIComponent(ticket)}${onward}&legacy=1`);
    }
  }
  if (result.pending) {
    const who = panel.dataset.role === 'owner' ? 'Open Castle on the castle computer, or over Tailscale, and allow it.' : 'Ask the owner to allow it.';
    return stop(`New device · code ${result.code}. ${who}`);
  }
  await rememberDevice(base, result);
  // Only this castle's page, or an app's front page: `next` is anyone's to put in a link.
  const href = entryNext(castle, result.next, location.origin);
  if (!href) return stop('That address is not in this castle.');
  const next = new URL(href);
  const app = next.pathname.startsWith(`/${castle}/apps/`);
  // An app's own pages cannot sign their calls, so a worker of castle.dogs.red's signs them
  // (device-worker.js). Only on castles whose pages may run here at all.
  if (panel.dataset.worker === '1' && navigator.serviceWorker) {
    try {
      await navigator.serviceWorker.register(`${base}/device-worker.js`, { scope: `${base}/` });
      await Promise.race([navigator.serviceWorker.ready, new Promise((_, late) => setTimeout(() => late(new Error('slow')), 8000))]);
    } catch {
      if (app) return stop('This browser cannot open apps here. Use the Castle app.');
    }
  } else if (app) {
    return stop('This browser cannot open apps here. Use the Castle app.');
  }
  if (app && looping(next.href)) return stop('This browser cannot open apps here. Use the Castle app.');
  location.replace(next.href);
}

open().catch((error) => {
  stop(error?.status === 429 ? 'Too many tries. Wait a minute.' : 'This device could not sign in. Try again.');
});
