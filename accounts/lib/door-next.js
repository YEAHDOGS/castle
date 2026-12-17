// Where the entry page (door-entry.js) goes once this device is in: `next` comes from the
// page's own address, so anyone's link can set it. Only this castle's own page, or an app's
// front page: an app's inner pages (/apps/money24/export?all=1) are opened from inside, never
// by a link that signs the person in on the way.

const APP_NAME = /^[A-Za-z0-9._-]+$/;

/** The address to open after signing in at /<castle>/enter, or null when `next` is not one. */
export function entryNext(castle, next, origin) {
  let url;
  try {
    url = new URL(next || `/${castle}/`, origin);
  } catch {
    return null;
  }
  if (url.origin !== origin) return null;
  const path = url.pathname;
  if (path === `/${castle}` || path === `/${castle}/`) return `${origin}/${castle}/${url.search}${url.hash}`;
  const apps = `/${castle}/apps/`;
  if (!path.startsWith(apps)) return null;
  const app = path.slice(apps.length).replace(/\/$/, '');
  return APP_NAME.test(app) && app !== '.' && app !== '..' ? `${origin}${apps}${app}/` : null;
}

/**
 * Coordinates registering a joining device on the approval waiting page (door-entry.js).
 * Surfaces an explicit failure state + Retry action instead of silently leaving the phone
 * waiting forever, requests a fresh join ticket on retry / reconnect, and stays silent for
 * older boxes that predate device approval (`error.old` + 403/404/405).
 */
export function createJoinRegistrar({
  castle,
  base,
  initialTicket = '',
  canKeepKey,
  proveDevice,
  post,
  fetchJoinTicket,
  say,
  setRetry = () => {},
  setWarn = () => {},
  onReload = () => {},
}) {
  let currentTicket = initialTicket || '';
  let done = false;
  let failed = false;
  let busy = false;

  async function run(fresh = false) {
    if (done || busy) return false;
    if (!canKeepKey()) {
      failed = true;
      setWarn(true);
      setRetry(false, false);
      say('This browser cannot keep a key for this device. Use the Castle app, or another browser.');
      return false;
    }
    busy = true;
    setWarn(false);
    setRetry(false, true);
    say('Registering this device\u2026');
    try {
      if (fresh || !currentTicket) {
        const reply = await fetchJoinTicket(castle);
        if (reply?.status && reply.status !== 'pending') {
          done = true;
          failed = false;
          setRetry(false, false);
          onReload();
          return true;
        }
        if (!reply?.ticket) throw Object.assign(new Error('ticket unavailable'), { status: reply?.httpStatus || 0 });
        currentTicket = reply.ticket;
      }
      const useTicket = currentTicket;
      // Join tickets are single-use and short-lived (60s): any retry must fetch a fresh one.
      currentTicket = '';
      const shown = await proveDevice(base, { mode: 'join', t: useTicket }, post);
      done = true;
      failed = false;
      setWarn(false);
      setRetry(false, false);
      say(shown?.pending && shown.code ? `This device \u00b7 code ${shown.code}` : '');
      return true;
    } catch (error) {
      // Backward compatibility: boxes from before device approval reject the join endpoint
      // without the Devices header; they let the owner approve the request without a device.
      if (error?.old && (error.status === 403 || error.status === 404 || error.status === 405)) {
        done = true;
        failed = false;
        setWarn(false);
        setRetry(false, false);
        say('');
        return true;
      }
      failed = true;
      setWarn(true);
      setRetry(true, false);
      say(
        error?.status === 429
          ? 'Too many tries registering this device. Wait a minute, then try again.'
          : 'Could not register this device with the castle. The owner cannot approve your request until this device checks in. Check your connection and try again.',
      );
      return false;
    } finally {
      busy = false;
    }
  }

  return {
    start: () => run(false),
    retry: () => run(true),
    onOnline: () => (!done && !busy ? run(true) : Promise.resolve(false)),
    onVisible: () => (!done && failed && !busy ? run(true) : Promise.resolve(false)),
    get state() {
      return { done, failed, busy };
    },
  };
}
