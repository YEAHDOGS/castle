// The pages c.dogs.red shows: Welcome to Castle, your castles and account, a castle's own
// base page, an invite, the wait for approval, linking an app, linking an owner. Mobile first
// (a phone in Safari is the main visitor), plain HTML, styled like castle.dogs.red.
//
// Signing in is Clerk's own component, mounted into the page and themed to it: email or username
// with a password, Google, Apple, Facebook, codes, password reset and account linking are all
// Clerk's flows. Nothing here builds a credential form. Every page carries a strict content
// policy with a nonce for its own script; pages without sign-in load nothing from elsewhere.

import { escapeHtml as e, scriptValue } from './util.js';
import { inkOn } from './basepage.js';
import { renderMarkdown } from './markdown.js';

export const APP_DOWNLOAD = 'https://github.com/YEAHDOGS/castle/releases';
export const DEMO = 'https://castle.dogs.red/demo/';
export const LANDING = 'https://castle.dogs.red/';
export const PRIVACY = 'https://castle.dogs.red/privacy.html';
export const NOT_ON = 'Sign-in is not switched on yet.';
const STATUS_POLL_MS = 5000;
const CLERK_JS = 'npm/@clerk/clerk-js@6/dist/clerk.browser.js';
const CLERK_UI = 'npm/@clerk/ui@1/dist/ui.browser.js';
export const PROVIDER_NAMES = { google: 'Google', apple: 'Apple', facebook: 'Facebook' };

const DARK = '--ink: #f2f0e8; --soft: #b5b2a6; --cream: #121211; --card: #1c1c1a; --line: #2e2d29; --accent: var(--castle-accent, #e08664); --accent-ink: var(--castle-accent-ink, #141413);';
const STYLE = `
:root { color-scheme: light dark; --ink: #141413; --soft: #5f5e56; --cream: #faf9f5; --card: #ffffff; --line: #e8e6dc; --accent: var(--castle-accent, #c4613f); --accent-ink: var(--castle-accent-ink, #ffffff);
  --clerk-color-primary: var(--accent); --clerk-color-primary-foreground: var(--accent-ink); --clerk-color-background: var(--card); --clerk-color-foreground: var(--ink); --clerk-color-muted-foreground: var(--soft); --clerk-color-input: var(--card); --clerk-color-input-foreground: var(--ink); --clerk-color-neutral: var(--ink); --clerk-border-radius: 12px; --clerk-font-family: inherit; --clerk-font-family-buttons: inherit; }
@media (prefers-color-scheme: dark) { :root:not([data-theme="light"]) { ${DARK} } }
:root[data-theme="dark"] { color-scheme: dark; ${DARK} }
:root[data-theme="light"] { color-scheme: light; }
* { box-sizing: border-box; }
html, body { margin: 0; min-height: 100%; background: var(--cream); color: var(--ink); font: 17px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif; -webkit-text-size-adjust: 100%; }
main { min-height: 100vh; min-height: 100dvh; display: flex; flex-direction: column; justify-content: center; padding: max(24px, env(safe-area-inset-top)) 20px max(24px, env(safe-area-inset-bottom)); max-width: 460px; margin: 0 auto; }
.spine { border-left: 1px solid var(--line); padding-left: 20px; animation: rise .5s cubic-bezier(.2,.8,.2,1) both; }
.mark { font-weight: 700; letter-spacing: .3em; font-size: 13px; color: var(--soft); margin: 0 0 28px; }
.mark a { color: inherit; text-decoration: none; }
h1 { font-size: clamp(26px, 7vw, 34px); line-height: 1.15; margin: 0 0 12px; letter-spacing: -.01em; overflow-wrap: anywhere; }
h2 { font-size: 13px; letter-spacing: .14em; text-transform: uppercase; color: var(--soft); margin: 36px 0 12px; font-weight: 700; }
p { margin: 0 0 20px; color: var(--soft); }
a { color: inherit; }
.actions { display: grid; gap: 12px; margin: 28px 0 0; }
.btn { display: flex; align-items: center; justify-content: center; gap: 12px; width: 100%; min-height: 54px; padding: 0 18px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); font: inherit; font-weight: 600; text-decoration: none; cursor: pointer; transition: transform .15s cubic-bezier(.3,1.6,.5,1), border-color .15s; -webkit-tap-highlight-color: transparent; }
.btn:hover { border-color: var(--accent); }
.btn:active { transform: scale(.97); }
.btn:focus-visible, .row:focus-visible, .field:focus-visible, .link:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; }
.btn.primary { background: var(--accent); border-color: var(--accent); color: var(--accent-ink); }
.btn[disabled] { opacity: .55; cursor: default; }
form { margin: 0; }
.link { background: none; border: 0; padding: 0; font: inherit; font-size: 15px; color: var(--soft); text-decoration: underline; text-underline-offset: 3px; cursor: pointer; }
.quiet { display: inline-block; margin-top: 22px; color: var(--soft); font-size: 15px; text-underline-offset: 3px; }
.note { font-size: 14px; color: var(--soft); margin: 18px 0 0; min-height: 1.5em; }
.pulse { display: inline-block; width: 10px; height: 10px; border-radius: 50%; background: var(--accent); margin-right: 10px; animation: pulse 1.6s ease-in-out infinite; }
.signin { margin: 8px 0 0; }
.signin .clerk { margin: 0 -4px; }
.rows { display: grid; gap: 10px; margin: 20px 0 0; padding: 0; list-style: none; }
.row { display: flex; align-items: center; justify-content: space-between; gap: 14px; min-height: 64px; padding: 12px 16px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); text-decoration: none; transition: transform .15s cubic-bezier(.3,1.6,.5,1), border-color .15s; }
a.row:hover { border-color: var(--accent); }
a.row:active { transform: scale(.98); }
.row b { display: block; font-weight: 650; overflow-wrap: anywhere; }
.row small { display: block; font-size: 14px; color: var(--soft); }
.row .go { flex: none; font-size: 14px; font-weight: 600; color: var(--accent); white-space: nowrap; }
.row .wait { color: var(--soft); font-weight: 500; }
.field { display: block; width: 100%; min-height: 54px; padding: 0 16px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); font: inherit; }
.me { display: flex; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap; }
.me p { margin: 0; }
@keyframes rise { from { opacity: 0; transform: translateY(12px); } to { opacity: 1; transform: none; } }
@keyframes pulse { 0%, 100% { opacity: .25; transform: scale(.8); } 50% { opacity: 1; transform: scale(1); } }
@media (prefers-reduced-motion: reduce) { .spine, .sheet, .pulse { animation: none; } .btn, .row { transition: none; } }
@media (min-width: 900px) and (min-height: 900px) { html, body { font-size: 19px; } main { max-width: 540px; } }

/* A castle's own page: its picture, its name, its words. */
body.castle main { justify-content: flex-start; max-width: 620px; padding-top: 0; }
.cover { position: relative; height: min(44vh, 380px); margin: 0 -20px; overflow: hidden; background: var(--line); }
.cover img { display: block; width: 100%; height: 100%; object-fit: cover; }
.cover::after { content: ""; position: absolute; inset: auto 0 0 0; height: 55%; background: linear-gradient(to bottom, transparent, var(--cream)); }
.sheet { position: relative; padding-top: max(36px, env(safe-area-inset-top)); animation: rise .5s cubic-bezier(.2,.8,.2,1) both; }
.cover + .sheet { margin-top: -72px; padding-top: 0; }
.sheet h1 { font-size: clamp(34px, 10vw, 52px); line-height: 1.04; letter-spacing: -.025em; margin: 0 0 14px; }
.tagline { font-size: clamp(18px, 4.8vw, 22px); line-height: 1.35; color: var(--soft); margin: 0 0 8px; overflow-wrap: anywhere; }
.panel { margin: 28px 0 0; padding: 20px; border-radius: 20px; border: 1px solid var(--line); background: var(--card); }
.panel > :last-child { margin-bottom: 0; }
.panel h3 { font-size: 19px; line-height: 1.25; margin: 0 0 8px; }
.panel .actions { margin-top: 18px; }
.panel .signin { margin: -6px -8px; }
.prose { margin: 40px 0 0; overflow-wrap: anywhere; }
.prose p, .prose li { color: var(--ink); }
.prose p { margin: 0 0 18px; }
.prose h2 { font-size: 26px; line-height: 1.2; letter-spacing: -.015em; text-transform: none; color: var(--ink); margin: 40px 0 12px; }
.prose h3 { font-size: 21px; line-height: 1.25; margin: 32px 0 10px; }
.prose h4 { font-size: 17px; margin: 26px 0 8px; }
.prose > :first-child { margin-top: 0; }
.prose ul, .prose ol { margin: 0 0 18px; padding-left: 24px; }
.prose li { margin: 0 0 6px; }
.prose li::marker { color: var(--accent); }
.prose a { text-decoration: underline; text-decoration-color: var(--accent); text-decoration-thickness: 2px; text-underline-offset: 3px; }
.foot { margin: 48px 0 0; padding: 20px 0 8px; border-top: 1px solid var(--line); font-size: 14px; color: var(--soft); display: flex; gap: 8px 18px; flex-wrap: wrap; justify-content: space-between; }
.foot form { display: inline; }
`;

/**
 * Content policy. Without sign-in: nothing from anywhere else. With it: what Clerk's own
 * component needs and no more: its scripts and calls on the instance's Frontend API host,
 * pictures from img.clerk.com, its bot check (Cloudflare Turnstile, a script and a frame),
 * the styles it writes at run time, and its timer worker (made from a blob).
 */
export function policy(nonce, clerkHost = '') {
  const clerk = clerkHost ? ` https://${clerkHost}` : '';
  const turnstile = clerkHost ? ' https://challenges.cloudflare.com' : '';
  return [
    "default-src 'none'",
    `script-src 'nonce-${nonce}'${clerk}${turnstile}`,
    `connect-src 'self'${clerk}`,
    `img-src 'self' data:${clerkHost ? ' https://img.clerk.com' : ''}`,
    "style-src 'unsafe-inline'",
    `frame-src${turnstile || " 'none'"}`,
    ...(clerkHost ? ["worker-src 'self' blob:"] : []),
    "form-action 'self'",
    "base-uri 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

/** The look a castle chose for its page: a forced theme and its accent colour, or nothing. */
function look({ theme = 'auto', accent = '' } = {}) {
  const forced = theme === 'light' || theme === 'dark' ? ` data-theme="${theme}"` : '';
  const colour = /^#[0-9a-f]{6}$/.test(accent) ? `<style>:root { --castle-accent: ${accent}; --castle-accent-ink: ${inkOn(accent)}; }</style>` : '';
  return { forced, colour };
}

/**
 * A whole page. `script` runs with the page's nonce. `clerk` (from clerkConfig) loads Clerk's
 * browser script, and its component bundle too when `ui` is set.
 */
export function page({ title, body, status = 200, script = '', clerk = null, ui = false, style = {}, castle = false }) {
  const nonce = crypto.randomUUID().replace(/-/g, '');
  const { forced, colour } = look(style);
  const from = clerk ? `https://${clerk.host}/` : '';
  const scripts = clerk
    ? `${ui ? `<script nonce="${nonce}" defer crossorigin="anonymous" src="${from}${CLERK_UI}"></script>\n` : ''}<script nonce="${nonce}" defer crossorigin="anonymous" data-clerk-publishable-key="${e(clerk.publishableKey)}" src="${from}${CLERK_JS}"></script>`
    : '';
  const html = `<!doctype html>
<html lang="en"${forced}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="robots" content="noindex, nofollow">
<meta name="referrer" content="no-referrer">
<title>${e(title)}</title>
<link rel="icon" href="/favicon.svg">
<style>${STYLE}</style>${colour}
${scripts}
</head>
<body${castle ? ' class="castle"' : ''}>
${castle ? body : `<main><div class="spine">\n<p class="mark"><a href="/">CASTLE</a></p>\n${body}\n</div></main>`}
${script ? `<script nonce="${nonce}">${script}</script>` : ''}
</body>
</html>`;
  return new Response(html, {
    status,
    headers: {
      'Content-Type': 'text/html; charset=utf-8',
      'Cache-Control': 'no-store',
      'Content-Security-Policy': policy(nonce, clerk ? clerk.host : ''),
      'X-Robots-Tag': 'noindex, nofollow',
      'Referrer-Policy': 'no-referrer',
      'X-Content-Type-Options': 'nosniff',
    },
  });
}

export function messagePage(heading, text, status = 400, { back = '', backText = 'Back' } = {}) {
  return page({ title: heading, status, body: `<h1>${e(heading)}</h1><p>${e(text)}</p>${back ? `<a class="quiet" href="${e(back)}">${e(backText)}</a>` : ''}` });
}

// ---- Signing in: Clerk's component, mounted and themed ----

/** Where a finished sign-in goes: the page that trades Clerk's session for Castle's own. */
export function doneUrl(ctx) {
  const q = new URLSearchParams();
  if (ctx.castle) q.set('castle', ctx.castle);
  if (ctx.invite) q.set('k', ctx.invite);
  if (ctx.device) q.set('d', ctx.device);
  if (ctx.claim) q.set('claim', ctx.claim);
  if (ctx.to) q.set('to', ctx.to);
  if (ctx.account) q.set('account', '1');
  const text = q.toString();
  return `/sso-callback${text ? `?${text}` : ''}`;
}

/** How Clerk's component is asked to lay out: ours, with the social buttons first. */
const LAYOUT = { socialButtonsPlacement: 'top', socialButtonsVariant: 'blockButton', privacyPageUrl: PRIVACY, unsafe_disableDevelopmentModeWarnings: true };
const FONT = '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif';
const ELEMENTS = { rootBox: { width: '100%' }, cardBox: { width: '100%', maxWidth: '100%', boxShadow: 'none', border: '0' }, card: { boxShadow: 'none', background: 'transparent' } };

/**
 * Castle's colours for Clerk, light and dark (the page picks one as it loads). Both the
 * current and the earlier names of each colour are given; Clerk reads the ones it knows.
 */
export function clerkLook(accent = '') {
  const own = /^#[0-9a-f]{6}$/.test(accent) ? accent : '';
  const scheme = (primary, ink, fg, muted, bg, input) => ({
    colorPrimary: primary,
    colorPrimaryForeground: ink,
    colorTextOnPrimaryBackground: ink,
    colorForeground: fg,
    colorText: fg,
    colorMutedForeground: muted,
    colorTextSecondary: muted,
    colorBackground: bg,
    colorInput: input,
    colorInputBackground: input,
    colorInputForeground: fg,
    colorInputText: fg,
    colorNeutral: fg,
    borderRadius: '12px',
    fontFamily: FONT,
    fontFamilyButtons: FONT,
    fontSize: '16px',
  });
  return {
    layout: LAYOUT,
    elements: ELEMENTS,
    light: scheme(own || '#c4613f', own ? inkOn(own) : '#ffffff', '#141413', '#5f5e56', '#faf9f5', '#ffffff'),
    dark: scheme(own || '#e08664', own ? inkOn(own) : '#141413', '#f2f0e8', '#b5b2a6', '#121211', '#1c1c1a'),
  };
}

/** The browser half of clerkLook: the appearance for this page's light or dark. */
const APPEARANCE_JS = `function appearance(look) {
    var forced = document.documentElement.getAttribute('data-theme');
    var dark = forced ? forced === 'dark' : !!(window.matchMedia && matchMedia('(prefers-color-scheme: dark)').matches);
    return { layout: look.layout, options: look.layout, elements: look.elements, variables: dark ? look.dark : look.light };
  }`;

function signInScript(cfg) {
  return `(function () {
  var cfg = ${scriptValue(cfg)};
  var box = document.getElementById('clerk-box'), said = document.getElementById('said'), already = document.getElementById('already');
  ${APPEARANCE_JS}
  var look = appearance(cfg.look);
  function say(text) { said.textContent = text || ''; }
  function mount() {
    already.hidden = true; say('');
    Clerk.mountSignIn(box, { routing: 'hash', withSignUp: true, forceRedirectUrl: cfg.done, signUpForceRedirectUrl: cfg.done, fallbackRedirectUrl: cfg.done, signUpFallbackRedirectUrl: cfg.done, appearance: look });
  }
  // The apps' shortcut: start one provider at once. It comes back to this page, where
  // Clerk's component finishes it (and asks for anything the account still needs).
  function shortcut() {
    say('Opening ' + cfg.providerName + '\\u2026');
    Clerk.client.signIn.authenticateWithRedirect({ strategy: 'oauth_' + cfg.provider, redirectUrl: location.origin + cfg.here + '#/sso-callback', redirectUrlComplete: location.origin + cfg.done }).catch(mount);
  }
  function start() {
    var midway = location.hash.indexOf('#/') === 0;
    if (Clerk.session && !midway) {
      // Clerk still knows this browser. Nobody is signed back in without a tap.
      var name = Clerk.user && Clerk.user.firstName;
      document.getElementById('go').textContent = name ? 'Continue as ' + name : 'Continue';
      already.hidden = false; say('');
      return;
    }
    if (cfg.provider && !midway) return shortcut();
    mount();
  }
  document.getElementById('go').addEventListener('click', function () { location.assign(cfg.done); });
  document.getElementById('other').addEventListener('click', function () {
    already.hidden = true; say('One moment\\u2026');
    Clerk.signOut(function () {}).then(mount, mount);
  });
  window.addEventListener('load', function () {
    if (!window.Clerk) return say('Sign-in could not load. Check the connection, then open this page again.');
    Clerk.load({ ui: { ClerkUI: window.__internal_ClerkUICtor }, appearance: look, localization: cfg.words, telemetry: false, signInUrl: cfg.here, signUpUrl: cfg.here, afterSignOutUrl: cfg.here })
      .then(start)
      .catch(function () { say('Sign-in could not start. Open this page again in a moment.'); });
  });
})();`;
}

/**
 * The sign-in part of a page: where Clerk's component mounts, and the script that mounts it.
 * @param {object} o
 * @param {object|null} o.clerk from clerkConfig; null: sign-in is not switched on
 * @param {object} o.ctx where this sign-in is headed: { castle, invite, device, claim, to, account }
 * @param {string} o.here this page's own path and query (without any provider shortcut)
 * @param {string} o.title the component's heading
 * @param {string} [o.subtitle]
 * @param {string} [o.provider] google, apple or facebook: start it at once
 * @param {string} [o.accent] the castle's own colour for the buttons
 * @returns {{html: string, script: string, clerk: object|null, ui: boolean}}
 */
export function signInBlock({ clerk, ctx, here, title, subtitle = '', provider = '', accent = '' }) {
  if (!clerk) return { html: `<p>${NOT_ON}</p>`, script: '', clerk: null, ui: false };
  const start = { title, titleCombined: title, subtitle, subtitleCombined: subtitle };
  const cfg = {
    done: doneUrl(ctx),
    here,
    provider: PROVIDER_NAMES[provider] ? provider : '',
    providerName: PROVIDER_NAMES[provider] || '',
    look: clerkLook(accent),
    words: { signIn: { start }, signUp: { start: { ...start, title: 'Create your Castle account', titleCombined: 'Create your Castle account' } } },
  };
  const html = `<div class="signin">
<div id="already" class="actions" hidden><button class="btn primary" id="go" type="button">Continue</button><button class="btn" id="other" type="button">Use another account</button></div>
<div id="clerk-box" class="clerk"></div>
<p class="note" id="said" aria-live="polite">Loading sign-in…</p>
<noscript><p>Signing in needs JavaScript switched on in this browser.</p></noscript>
</div>`;
  return { html, script: signInScript(cfg), clerk, ui: true };
}

/** c.dogs.red, signed out: Welcome to Castle. */
export function welcomePage({ clerk, ctx = {}, here = '/', provider = '', title = 'Welcome to Castle', subtitle = '' }) {
  const signIn = signInBlock({ clerk, ctx, here, title, subtitle, provider });
  return page({
    title: 'Welcome to Castle',
    clerk: signIn.clerk,
    ui: signIn.ui,
    script: signIn.script,
    body: `${clerk ? '' : '<h1>Welcome to Castle</h1>'}${signIn.html}
<a class="quiet" href="${DEMO}">or launch demo</a>`,
  });
}

/** /sso-callback: Clerk has signed someone in; trade that for Castle's own session and go on. */
export function finishPage({ clerk, ctx, back }) {
  if (!clerk) return messagePage('Welcome to Castle', NOT_ON, 503, { back: '/' });
  const cfg = { ctx, back };
  return page({
    title: 'Signing you in',
    clerk,
    body: `<h1>Signing you in</h1>
<p><span class="pulse" id="pulse" aria-hidden="true"></span><span id="said" aria-live="polite">One moment…</span></p>
<a class="quiet" id="retry" href="${e(back)}" hidden>Try again</a>`,
    script: `(function () {
  var cfg = ${scriptValue(cfg)};
  var said = document.getElementById('said');
  function fail(text) { document.getElementById('pulse').hidden = true; said.textContent = text; document.getElementById('retry').hidden = false; }
  window.addEventListener('load', function () {
    if (!window.Clerk) return fail('Sign-in could not load. Check the connection and try again.');
    Clerk.load({ telemetry: false, signInUrl: cfg.back, afterSignOutUrl: cfg.back }).then(function () {
      if (!Clerk.session) { location.replace(cfg.back); return; }
      return Clerk.session.getToken().then(function (token) {
        return fetch('/api/door/session', { method: 'POST', credentials: 'same-origin', cache: 'no-store', headers: { 'Content-Type': 'application/json', Authorization: 'Bearer ' + token }, body: JSON.stringify(cfg.ctx) });
      }).then(function (res) {
        return res.json().then(function (body) {
          if (res.ok && body.next) location.replace(body.next);
          else fail(body.error || 'Castle could not finish signing you in. Try again.');
        });
      });
    }).catch(function () { fail('Castle could not finish signing you in. Try again.'); });
  });
})();`,
  });
}

/** "What should we call you?": asked once, of someone whose account came with no name. */
export function namePage({ then = '/', name = '', wrong = false }) {
  return page({
    title: 'What should we call you?',
    status: wrong ? 400 : 200,
    body: `<h1>What should we call you?</h1>
<p>${wrong ? 'That did not read as a name. Use the name your family knows you by.' : "The name a castle's owner sees when you ask to join. Castle keeps nothing else about you."}</p>
<form method="post" action="/api/door/name" class="actions">
<input type="hidden" name="then" value="${e(then)}">
<input class="field" type="text" name="name" value="${e(name)}" maxlength="60" required autocomplete="name" autocapitalize="words" autofocus aria-label="Your name" placeholder="Your name">
<button class="btn primary" type="submit">Continue</button>
</form>`,
  });
}

// ---- Signed in at c.dogs.red: your castles, your account ----

const DAY_FORMAT = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' });
const day = (seconds) => DAY_FORMAT.format(new Date(seconds * 1000));
const WAYS = { google: 'Google', apple: 'Apple', facebook: 'Facebook', microsoft: 'Microsoft', password: 'a password' };

function castleRow(castle) {
  const owner = castle.role === 'owner' ? 'Owner · ' : '';
  if (castle.status === 'approved') {
    return `<li><a class="row" href="/${e(castle.name)}"><span><b>${e(castle.title)}</b><small>${owner}c.dogs.red/${e(castle.name)}</small></span><span class="go">Open →</span></a></li>`;
  }
  const words = castle.status === 'pending' ? 'Waiting for approval' : 'Not let in';
  return `<li><a class="row" href="/${e(castle.name)}"><span><b>${e(castle.title)}</b><small>${owner}c.dogs.red/${e(castle.name)}</small></span><span class="go wait">${words}</span></a></li>`;
}

/** c.dogs.red, signed in: your castles, then your account and the apps signed in to it. */
export function homePage({ person, castles, tokens, clerk }) {
  const list = castles.length
    ? `<ul class="rows">${castles.map(castleRow).join('')}</ul>`
    : `<p>You are not in a castle yet. Ask a castle's owner for an invite link, and open it in this browser.</p>`;
  const ways = String(person.providers || '').split(',').map((way) => WAYS[way]).filter(Boolean);
  const apps = tokens.length
    ? `<ul class="rows">${tokens
        .map(
          (token) => `<li><div class="row"><span><b>${e(token.name)}</b><small>Connected ${e(day(token.created))} · last used ${e(day(token.used))}</small></span>
<form method="post" action="/api/door/tokens/revoke"><input type="hidden" name="id" value="${e(token.id)}"><button class="link" type="submit">Disconnect</button></form></div></li>`,
        )
        .join('')}</ul>`
    : '<p>No app is signed in to your account.</p>';
  const security = clerk
    ? `<h2>How you sign in</h2>
<p>Add a second way in, so your account never depends on one: a password, or another of Google, Apple and Facebook.</p>
<div id="clerk-box" class="clerk"></div>
<p class="note" id="said" aria-live="polite">Loading…</p>
<a class="btn" id="again" href="/?again" hidden>Sign in again to change how you sign in</a>`
    : '';
  return page({
    title: 'Your castles',
    clerk,
    ui: !!clerk,
    body: `<h1>Your castles</h1>
${list}
<h2>Account</h2>
<div class="me"><p>Signed in as <b>${e(person.name || 'you')}</b>${ways.length ? ` with ${e(ways.join(', '))}` : ''} · <a href="/?name">Change name</a></p>
<form method="post" action="/api/door/signout" id="signout"><button class="link" type="submit">Sign out</button></form></div>
<h2>Connected apps</h2>
${apps}
${security}`,
    script: clerk
      ? `(function () {
  var cfg = ${scriptValue({ look: clerkLook() })};
  ${APPEARANCE_JS}
  var look = appearance(cfg.look);
  var said = document.getElementById('said'), out = document.getElementById('signout'), going = false;
  // Signing out ends Clerk's session in this browser too, then Castle's own.
  out.addEventListener('submit', function (event) {
    if (going || !window.Clerk || !Clerk.loaded || !Clerk.session) return;
    event.preventDefault();
    var go = function () { if (!going) { going = true; out.submit(); } };
    setTimeout(go, 4000);
    Clerk.signOut(function () {}).then(go, go);
  });
  window.addEventListener('load', function () {
    if (!window.Clerk) { said.textContent = 'This part could not load. Check the connection, then open this page again.'; return; }
    Clerk.load({ ui: { ClerkUI: window.__internal_ClerkUICtor }, appearance: look, telemetry: false, signInUrl: '/?again', afterSignOutUrl: '/' }).then(function () {
      said.textContent = '';
      if (!Clerk.session) { document.getElementById('again').hidden = false; return; }
      Clerk.mountUserProfile(document.getElementById('clerk-box'), { routing: 'hash', appearance: look });
    }).catch(function () { said.textContent = 'This part could not load. Open this page again in a moment.'; });
  });
})();`
      : '',
  });
}

// ---- A castle's own page ----

const poll = (castle, title) => `(function () {
  var said = document.getElementById('said');
  function look() {
    fetch(${scriptValue(`/api/door/status?castle=${encodeURIComponent(castle)}`)}, { credentials: 'same-origin', cache: 'no-store' }).then(function (r) { return r.json(); }).then(function (s) {
      if (s.status === 'approved') { said.textContent = 'Approved. Opening ' + ${scriptValue(title)} + '\\u2026'; location.reload(); return; }
      if (s.status !== 'pending') { location.reload(); return; }
      setTimeout(look, ${STATUS_POLL_MS});
    }).catch(function () { setTimeout(look, ${STATUS_POLL_MS * 2}); });
  }
  setTimeout(look, ${STATUS_POLL_MS});
  document.addEventListener('visibilitychange', function () { if (!document.hidden) look(); });
})();`;

/**
 * c.dogs.red/<castle> for someone who is not let in (yet): the Owner's own page, with the
 * right thing to do next.
 * @param {object} o
 * @param {{name: string, title: string}} o.castle
 * @param {object} o.page from readPage
 * @param {'signin'|'pending'|'denied'|'none'|'invite'|'join'|'ended'} o.state
 * @param {{name: string}|null} o.person the signed-in person
 * @param {string} [o.role] 'owner' while an owner link waits
 * @param {object|null} o.signIn from signInBlock, for the states that sign in
 * @param {string} [o.invite] the invite key, for 'join'
 * @param {boolean} [o.forceSignIn] show sign-in even when the page hides it (an app's address)
 */
export function castlePage({ castle, page: doc, state, person = null, role = 'member', signIn = null, invite = '', forceSignIn = false }) {
  const published = doc.published === true;
  const title = (published && doc.title) || castle.title || castle.name;
  const invited = state === 'invite' || state === 'join' || state === 'ended';
  const heading = invited && state !== 'ended' ? `You've been invited to ${title} on Castle` : title;
  const tagline = invited
    ? (published && doc.tagline) || "Castle keeps a family's photos, videos and files at home, on its own box."
    : published
      ? doc.tagline
      : 'A private castle';
  const cover = published && doc.cover ? `<div class="cover"><img src="/api/door/cover?castle=${e(encodeURIComponent(castle.name))}&amp;v=${Number(doc.updated) || 0}" alt=""></div>` : '';
  const who = e(person?.name || 'you');
  let panel = '';
  let script = '';
  if (state === 'signin' || state === 'invite') {
    if (signIn && (state === 'invite' || forceSignIn || !published || doc.showSignIn !== false)) {
      panel = signIn.html;
      script = signIn.script;
    }
  } else if (state === 'join') {
    panel = `<h3>Join as ${who}</h3><p>${e(title)}'s owner is asked to let you in. You get in as soon as they say yes.</p>
<form method="post" action="/api/door/join" class="actions"><input type="hidden" name="castle" value="${e(castle.name)}"><input type="hidden" name="k" value="${e(invite)}"><button class="btn primary" type="submit">Ask to join</button></form>`;
  } else if (state === 'ended') {
    panel = '<h3>This invite has ended</h3><p>It expired, was used up or was taken back. Ask for a new one.</p>';
  } else if (state === 'pending') {
    panel =
      role === 'owner'
        ? `<h3><span class="pulse" aria-hidden="true"></span>Waiting for ${e(title)} to confirm</h3><p>Open the Castle app at home and approve this link. This page opens the castle as soon as that is done.</p>`
        : `<h3><span class="pulse" aria-hidden="true"></span>Waiting for approval</h3><p>${e(title)}'s owner has been asked to let you in. Keep this page open: it opens the castle as soon as they say yes.</p>
<div class="actions"><a class="btn" href="${APP_DOWNLOAD}" rel="noopener">Download the Castle app</a></div>`;
    panel += '<p class="note" id="said" aria-live="polite"></p>';
    script = poll(castle.name, title);
  } else if (state === 'denied') {
    panel = `<h3>${e(title)} did not let you in</h3><p>Its owner said no to this request. If that is a mistake, ask them for a new invite.</p>`;
  } else if (state === 'none') {
    const ask =
      published && doc.showAskToJoin === true
        ? `<form method="post" action="/api/door/ask" class="actions"><input type="hidden" name="castle" value="${e(castle.name)}"><button class="btn primary" type="submit">Ask to join</button></form>`
        : '';
    panel = `<h3>You are not in ${e(title)} yet</h3><p>You are signed in as ${who}, but ${e(title)} has not invited you. ${ask ? 'You can ask its owner to let you in.' : 'Ask its owner for an invite link.'}</p>${ask}`;
  }
  const body = published && !invited && doc.body ? `<div class="prose">${renderMarkdown(doc.body)}</div>` : '';
  const account = person
    ? `<span>Signed in as ${who} · <a href="/?account">Your castles</a></span><form method="post" action="/api/door/signout"><button class="link" type="submit">Sign out</button></form>`
    : `<span>Kept at home on <a href="${LANDING}">Castle</a></span>`;
  return page({
    title: heading,
    castle: true,
    style: published ? { theme: doc.theme, accent: doc.accent } : {},
    clerk: script && signIn && script === signIn.script ? signIn.clerk : null,
    ui: true,
    script,
    status: state === 'ended' ? 410 : state === 'none' || state === 'denied' ? 403 : 200,
    body: `<main>${cover}<div class="sheet">
<p class="mark"><a href="/">CASTLE</a></p>
<h1>${e(heading)}</h1>
${tagline ? `<p class="tagline">${e(tagline)}</p>` : ''}
${panel ? `<section class="panel">${panel}</section>` : ''}
${body}
<footer class="foot">${account}</footer>
</div></main>`,
  });
}

// ---- An app or a TV asks to sign in (/link) ----

const postJson = `function post(path, body) {
  return fetch(path, { method: 'POST', credentials: 'same-origin', cache: 'no-store', headers: { 'Content-Type': 'application/json' }, body: JSON.stringify(body) })
    .then(function (res) { return res.json().then(function (said) { return { ok: res.ok, said: said }; }); });
}`;

/** Signed in, a device is waiting: say yes or no to it. */
export function approvePage({ person, device }) {
  return page({
    title: `Sign in to Castle on ${device.name}?`,
    body: `<h1>Sign in to Castle on ${e(device.name)}?</h1>
<p id="about">It will be signed in as <b>${e(person.name || 'you')}</b>. Say yes only if you started this yourself, just now, on that device.</p>
<div class="actions" id="choice"><button class="btn primary" id="yes" type="button">Approve</button><button class="btn" id="no" type="button">Cancel</button></div>
<p class="note" id="said" aria-live="polite"></p>
<a class="quiet" href="/?account">Your castles</a>`,
    script: `(function () {
  var code = ${scriptValue(device.code)}, name = ${scriptValue(device.name)};
  var said = document.getElementById('said'), choice = document.getElementById('choice');
  ${postJson}
  function done(heading, text) { document.querySelector('h1').textContent = heading; document.getElementById('about').textContent = text; choice.hidden = true; said.textContent = ''; }
  function ask(path, heading, text) {
    choice.querySelectorAll('button').forEach(function (b) { b.disabled = true; });
    post(path, { user_code: code }).then(function (r) {
      if (r.ok) return done(heading, text);
      choice.querySelectorAll('button').forEach(function (b) { b.disabled = false; });
      said.textContent = r.said.error || 'That did not work. Try again.';
    }).catch(function () { choice.querySelectorAll('button').forEach(function (b) { b.disabled = false; }); said.textContent = 'That did not work. Check the connection and try again.'; });
  }
  document.getElementById('yes').addEventListener('click', function () { ask('/api/door/device/approve', 'Signed in', 'Go back to ' + name + '. You can close this page.'); });
  document.getElementById('no').addEventListener('click', function () { ask('/api/door/device/cancel', 'Cancelled', 'Nothing was signed in. You can close this page.'); });
})();`,
  });
}

// ---- The Owner links a castle to their account (/claim) ----

export function claimPage({ person, castle, code }) {
  const title = castle.title || castle.name;
  return page({
    title: `Link ${title} to your account`,
    body: `<h1>Link ${e(title)} to your Castle account?</h1>
<p id="about">You, <b>${e(person.name || 'you')}</b>, become its Owner at c.dogs.red/${e(castle.name)}. ${e(title)} then asks an admin at home to confirm it in the Castle app: nothing is linked until they do.</p>
<div class="actions" id="choice"><button class="btn primary" id="yes" type="button">Link this castle</button><a class="btn" href="/?account">Cancel</a></div>
<p class="note" id="said" aria-live="polite"></p>`,
    script: `(function () {
  var code = ${scriptValue(code)};
  var said = document.getElementById('said'), yes = document.getElementById('yes');
  ${postJson}
  yes.addEventListener('click', function () {
    yes.disabled = true;
    post('/api/door/claim', { code: code }).then(function (r) {
      if (r.ok && r.said.castle) { location.assign('/' + encodeURIComponent(r.said.castle)); return; }
      yes.disabled = false; said.textContent = r.said.error || 'That did not work. Try again.';
    }).catch(function () { yes.disabled = false; said.textContent = 'That did not work. Check the connection and try again.'; });
  });
})();`,
  });
}
