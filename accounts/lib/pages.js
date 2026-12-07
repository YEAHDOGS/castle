// The pages c.dogs.red shows on the way into a castle: the invite, the sign-in buttons, the
// wait for the owner's approval. Mobile first (a phone in Safari is the main visitor), plain
// HTML with one small script for the wait, styled like castle.dogs.red.

import { escapeHtml as e } from './util.js';
import { PROVIDER_LABELS } from './providers.js';

export const APP_DOWNLOAD = 'https://github.com/YEAHDOGS/castle/releases';
const TURNSTILE_SCRIPT = 'https://challenges.cloudflare.com/turnstile/v0/api.js';
const STATUS_POLL_MS = 5000;

/** The marks beside each provider's button: simple glyphs, no outside images. */
const PROVIDER_MARKS = {
  google: '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="#4285F4" d="M23.5 12.3c0-.8-.1-1.6-.2-2.3H12v4.4h6.5a5.6 5.6 0 0 1-2.4 3.6v3h3.9c2.2-2.1 3.5-5.1 3.5-8.7z"/><path fill="#34A853" d="M12 24c3.2 0 6-1.1 8-2.9l-3.9-3c-1.1.7-2.5 1.2-4.1 1.2-3.1 0-5.8-2.1-6.7-5H1.3v3.1A12 12 0 0 0 12 24z"/><path fill="#FBBC05" d="M5.3 14.3a7.2 7.2 0 0 1 0-4.6V6.6H1.3a12 12 0 0 0 0 10.8z"/><path fill="#EA4335" d="M12 4.8c1.8 0 3.3.6 4.6 1.8l3.4-3.4A12 12 0 0 0 1.3 6.6l4 3.1c.9-2.9 3.6-4.9 6.7-4.9z"/></svg>',
  apple: '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" d="M16.4 12.7c0-2.6 2.1-3.8 2.2-3.9a4.8 4.8 0 0 0-3.8-2c-1.6-.2-3.1.9-3.9.9s-2-.9-3.4-.9a5 5 0 0 0-4.2 2.6c-1.8 3.1-.5 7.7 1.3 10.2.9 1.2 1.9 2.6 3.2 2.6s1.8-.8 3.3-.8 2 .8 3.4.8 2.2-1.3 3.1-2.5a11 11 0 0 0 1.4-2.9 4.5 4.5 0 0 1-2.6-4.1zM13.9 5c.7-.9 1.2-2 1-3.2-1 0-2.2.7-3 1.5-.6.7-1.2 1.9-1 3.1 1.1.1 2.3-.6 3-1.4z"/></svg>',
  facebook: '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="#1877F2" d="M24 12a12 12 0 1 0-13.9 11.9v-8.4h-3V12h3V9.4c0-3 1.8-4.7 4.5-4.7 1.3 0 2.7.2 2.7.2v3h-1.5c-1.5 0-2 .9-2 1.9V12h3.4l-.5 3.5h-2.9v8.4A12 12 0 0 0 24 12z"/></svg>',
};

const STYLE = `
:root { color-scheme: light dark; --ink: #141413; --soft: #5f5e56; --cream: #faf9f5; --card: #ffffff; --line: #e8e6dc; --accent: #c4613f; --accent-ink: #ffffff; }
@media (prefers-color-scheme: dark) { :root { --ink: #f2f0e8; --soft: #b5b2a6; --cream: #121211; --card: #1c1c1a; --line: #2e2d29; --accent: #e08664; --accent-ink: #141413; } }
* { box-sizing: border-box; }
html, body { margin: 0; min-height: 100%; background: var(--cream); color: var(--ink); font: 17px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif; -webkit-text-size-adjust: 100%; }
main { min-height: 100vh; min-height: 100dvh; display: flex; flex-direction: column; justify-content: center; padding: max(24px, env(safe-area-inset-top)) 20px max(24px, env(safe-area-inset-bottom)); max-width: 440px; margin: 0 auto; }
.spine { border-left: 1px solid var(--line); padding-left: 20px; animation: rise .5s cubic-bezier(.2,.8,.2,1) both; }
.mark { font-weight: 700; letter-spacing: .3em; font-size: 13px; color: var(--soft); margin: 0 0 28px; }
h1 { font-size: clamp(26px, 7vw, 34px); line-height: 1.15; margin: 0 0 12px; letter-spacing: -.01em; }
p { margin: 0 0 20px; color: var(--soft); }
.actions { display: grid; gap: 12px; margin: 28px 0 0; }
.btn { display: flex; align-items: center; justify-content: center; gap: 12px; width: 100%; min-height: 54px; padding: 0 18px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); font: inherit; font-weight: 600; text-decoration: none; cursor: pointer; transition: transform .15s cubic-bezier(.3,1.6,.5,1), border-color .15s; -webkit-tap-highlight-color: transparent; }
.btn:hover { border-color: var(--accent); }
.btn:active { transform: scale(.97); }
.btn:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; }
.btn.primary { background: var(--accent); border-color: var(--accent); color: var(--accent-ink); }
.btn svg { width: 22px; height: 22px; flex: none; }
form { margin: 0; }
.quiet { display: inline-block; margin-top: 22px; color: var(--soft); font-size: 15px; }
.note { font-size: 14px; color: var(--soft); margin-top: 28px; }
.pulse { display: inline-block; width: 10px; height: 10px; border-radius: 50%; background: var(--accent); margin-right: 10px; animation: pulse 1.6s ease-in-out infinite; }
.cf-turnstile { margin-top: 16px; min-height: 0; }
@keyframes rise { from { opacity: 0; transform: translateY(12px); } to { opacity: 1; transform: none; } }
@keyframes pulse { 0%, 100% { opacity: .25; transform: scale(.8); } 50% { opacity: 1; transform: scale(1); } }
@media (prefers-reduced-motion: reduce) { .spine, .pulse { animation: none; } .btn { transition: none; } }
@media (min-width: 900px) and (min-height: 900px) { html, body { font-size: 19px; } main { max-width: 520px; } }
`;

/** Content policy for these pages: nothing loads from elsewhere but Turnstile when it is on. */
function policy(nonce, turnstile) {
  const challenge = turnstile ? ' https://challenges.cloudflare.com' : '';
  return [
    "default-src 'none'",
    `script-src 'nonce-${nonce}'${challenge}`,
    `frame-src${challenge || " 'none'"}`,
    `connect-src 'self'`,
    "style-src 'unsafe-inline'",
    "img-src 'self' data:",
    "form-action 'self' https://accounts.google.com https://appleid.apple.com https://www.facebook.com",
    "base-uri 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

/** A whole page. `script` runs with the page's nonce. */
export function page({ title, body, status = 200, script = '', turnstile = false }) {
  const nonce = crypto.randomUUID().replace(/-/g, '');
  const html = `<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="robots" content="noindex, nofollow">
<meta name="referrer" content="no-referrer">
<title>${e(title)}</title>
<style>${STYLE}</style>
${turnstile ? `<script nonce="${nonce}" src="${TURNSTILE_SCRIPT}" async defer></script>` : ''}
</head>
<body>
<main><div class="spine">
<p class="mark">CASTLE</p>
${body}
</div></main>
${script ? `<script nonce="${nonce}">${script}</script>` : ''}
</body>
</html>`;
  return new Response(html, {
    status,
    headers: {
      'Content-Type': 'text/html; charset=utf-8',
      'Cache-Control': 'no-store',
      'Content-Security-Policy': policy(nonce, turnstile),
      'X-Robots-Tag': 'noindex, nofollow',
      'Referrer-Policy': 'no-referrer',
      'X-Content-Type-Options': 'nosniff',
    },
  });
}

/** One form per provider; each posts to its start route with the castle and the invite. */
function providerButtons({ providers, castle, join, turnstileKey }) {
  if (!providers.length) return '<p>Sign-in is not switched on yet. Ask whoever sent the invite to try again soon.</p>';
  const hidden = `<input type="hidden" name="castle" value="${e(castle)}">${join ? `<input type="hidden" name="join" value="${e(join)}">` : ''}`;
  const forms = providers
    .map(
      (p) => `<form method="post" action="/api/door/auth/${p}/start">${hidden}<input type="hidden" name="cf" value=""><button class="btn" type="submit">${PROVIDER_MARKS[p]}<span>${e(PROVIDER_LABELS[p])}</span></button></form>`,
    )
    .join('');
  const widget = turnstileKey ? `<div class="cf-turnstile" data-sitekey="${e(turnstileKey)}" data-size="flexible" data-callback="castleHuman"></div>` : '';
  return `<div class="actions">${forms}</div>${widget}`;
}

/** Copies Turnstile's token into each sign-in form once it has one. */
const TURNSTILE_GLUE = `window.castleHuman = function (token) { document.querySelectorAll('input[name=cf]').forEach(function (i) { i.value = token; }); };`;

/** "You've been invited to <castle> on Castle": two choices, both leading to the buttons. */
export function invitePage({ title, castle, join, step, providers, turnstileKey, signedInAs }) {
  const base = `/${encodeURIComponent(castle)}?join=${encodeURIComponent(join)}`;
  if (!step) {
    const already = signedInAs
      ? `<form method="post" action="/api/door/join"><input type="hidden" name="castle" value="${e(castle)}"><input type="hidden" name="join" value="${e(join)}"><button class="btn primary" type="submit">Join as ${e(signedInAs)}</button></form>`
      : '';
    return page({
      title: `Invitation to ${title}`,
      body: `<h1>You've been invited to ${e(title)} on Castle</h1>
<p>Castle keeps a family's photos, videos and files at home, on its own box.</p>
<div class="actions">${already}
<a class="btn ${signedInAs ? '' : 'primary'}" href="${base}&amp;step=create">Create account</a>
<a class="btn" href="${base}&amp;step=signin">Sign in to Castle</a>
</div>`,
    });
  }
  const heading = step === 'create' ? 'Create your Castle account' : 'Sign in to Castle';
  return page({
    title: heading,
    turnstile: !!turnstileKey,
    script: turnstileKey ? TURNSTILE_GLUE : '',
    body: `<h1>${heading}</h1>
<p>${step === 'create' ? 'No password to remember: use an account you already have.' : 'Use the account you joined with.'} Then ${e(title)} asks its owner to let you in.</p>
${providerButtons({ providers, castle, join, turnstileKey })}
<a class="quiet" href="${base}">Back</a>`,
  });
}

/** A castle's address without an invite, for someone not signed in. */
export function signInPage({ title, castle, providers, turnstileKey }) {
  return page({
    title: `Sign in to ${title}`,
    turnstile: !!turnstileKey,
    script: turnstileKey ? TURNSTILE_GLUE : '',
    body: `<h1>Sign in to ${e(title)}</h1>
<p>Use the account you joined with. New here? Ask the castle's owner for an invite link.</p>
${providerButtons({ providers, castle, join: '', turnstileKey })}`,
  });
}

/** Waiting for the owner: polls until approved, then goes in. */
export function pendingPage({ title, castle }) {
  const statusUrl = `/api/door/status?castle=${encodeURIComponent(castle)}`;
  return page({
    title: `${title}: waiting for approval`,
    body: `<h1>${e(title)} requires admin approval.</h1>
<p><span class="pulse" aria-hidden="true"></span>We'll notify you soon. Keep this page open: it lets you in as soon as you are approved.</p>
<div class="actions"><a class="btn" href="${APP_DOWNLOAD}" rel="noopener">Download the Castle app</a></div>
<p class="note" id="said" aria-live="polite"></p>`,
    script: `(function () {
  var said = document.getElementById('said');
  function look() {
    fetch(${JSON.stringify(statusUrl)}, { credentials: 'same-origin', cache: 'no-store' }).then(function (r) { return r.json(); }).then(function (s) {
      if (s.status === 'approved') { said.textContent = 'Approved. Opening ' + ${JSON.stringify(title)} + '…'; location.reload(); return; }
      if (s.status === 'denied') { location.reload(); return; }
      setTimeout(look, ${STATUS_POLL_MS});
    }).catch(function () { setTimeout(look, ${STATUS_POLL_MS * 2}); });
  }
  setTimeout(look, ${STATUS_POLL_MS});
  document.addEventListener('visibilitychange', function () { if (!document.hidden) look(); });
})();`,
  });
}

export function deniedPage({ title }) {
  return page({ title: `${title}`, body: `<h1>${e(title)} did not let you in.</h1><p>Its owner said no to this request. If that is a mistake, ask them for a new invite.</p>` });
}

export function messagePage(heading, text, status = 400) {
  return page({ title: heading, status, body: `<h1>${e(heading)}</h1><p>${e(text)}</p>` });
}
