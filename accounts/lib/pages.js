// The pages castle.dogs.red shows: Welcome to Castle (/account), a person's private hub
// (/u/<username>), a castle's own base page (/<castle>), an invite (/<castle>/invite?k=),
// the wait for approval, linking an app (/link), and linking an owner (/claim).
//
// Signing in is Clerk's own component, mounted into the page and themed to it: email or
// username with a password, plus Google, Apple, and Facebook OAuth. Nothing here builds a
// credential form. Every page carries a strict content policy with a nonce for its own
// script; pages without sign-in load nothing from elsewhere.

import { escapeHtml as e, scriptValue } from './util.js';
import { inkOn } from './basepage.js';
import { renderMarkdown } from './markdown.js';

export const APP_DOWNLOAD = 'https://github.com/YEAHDOGS/castle/releases';
export const DEMO = 'https://castle.dogs.red/demo/';
export const LANDING = 'https://castle.dogs.red/';
export const PRIVACY = 'https://castle.dogs.red/privacy.html';
export const NOT_ON = 'Sign-in is not switched on yet.';
const STATUS_POLL_MS = 5000;
/** Looks at the fast pace (two minutes of them), then at the middle pace (to ten minutes). */
const STATUS_POLL_FAST_LOOKS = 24;
const STATUS_POLL_MID_LOOKS = 56;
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
[hidden] { display: none !important; }
.cl-socialButtonsBlockButtonText { display: none !important; }
html, body { margin: 0; min-height: 100%; background: var(--cream); color: var(--ink); font: 17px/1.5 -apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif; -webkit-text-size-adjust: 100%; }
main { min-height: 100vh; min-height: 100dvh; display: flex; flex-direction: column; justify-content: center; padding: max(24px, env(safe-area-inset-top)) 20px max(24px, env(safe-area-inset-bottom)); max-width: 520px; margin: 0 auto; }
.spine { border-left: 1px solid var(--line); padding-left: 20px; animation: rise .5s cubic-bezier(.2,.8,.2,1) both; }
.mark { display: flex; align-items: center; gap: 10px; font-weight: 700; letter-spacing: .3em; font-size: 13px; color: var(--soft); margin: 0 0 28px; }
.mark a { display: inline-flex; align-items: center; gap: 10px; color: inherit; text-decoration: none; }
.mark img { height: 26px; width: auto; display: block; }
.help-line { margin: 28px 0 0; padding-top: 16px; border-top: 1px solid var(--line); font-size: 14px; color: var(--soft); }
.help-line a { color: var(--accent); text-underline-offset: 3px; }
h1 { font-size: clamp(26px, 7vw, 34px); line-height: 1.15; margin: 0 0 12px; letter-spacing: -.01em; overflow-wrap: anywhere; }
h2 { font-size: 13px; letter-spacing: .14em; text-transform: uppercase; color: var(--soft); margin: 36px 0 12px; font-weight: 700; }
h4 { font-size: 14px; letter-spacing: .06em; text-transform: uppercase; color: var(--soft); margin: 0 0 8px; }
p { margin: 0 0 20px; color: var(--soft); }
a { color: inherit; }
.actions { display: grid; gap: 12px; margin: 28px 0 0; }
.btn { display: flex; align-items: center; justify-content: center; gap: 12px; width: 100%; min-height: 54px; padding: 0 18px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); font: inherit; font-weight: 600; text-decoration: none; cursor: pointer; transition: transform .15s cubic-bezier(.3,1.6,.5,1), border-color .15s; -webkit-tap-highlight-color: transparent; }
.btn:hover { border-color: var(--accent); }
.btn:active { transform: scale(.97); }
.btn:focus-visible, .row:focus-visible, .field:focus-visible, .link:focus-visible, .tab:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; }
.btn.primary { background: var(--accent); border-color: var(--accent); color: var(--accent-ink); }
.btn.danger { border-color: #c2413b; color: #c2413b; }
.btn[disabled] { opacity: .55; cursor: default; }
form { margin: 0; }
.link { background: none; border: 0; padding: 0; font: inherit; font-size: 15px; color: var(--soft); text-decoration: underline; text-underline-offset: 3px; cursor: pointer; }
.quiet { display: inline-block; margin-top: 22px; color: var(--soft); font-size: 15px; text-underline-offset: 3px; }
.note { font-size: 14px; color: var(--soft); margin: 18px 0 0; min-height: 1.5em; }
.warn { font-size: 14px; font-weight: 600; color: var(--accent); margin: 10px 0 0; }
.pulse { display: inline-block; width: 10px; height: 10px; border-radius: 50%; background: var(--accent); margin-right: 10px; animation: pulse 1.6s ease-in-out infinite; }
.signin { margin: 8px 0 0; }
.signin .clerk { margin: 0 -4px; }
.tabs { display: flex; flex-wrap: wrap; gap: 8px; margin: 0 0 24px; }
.tab { display: inline-block; padding: 6px 12px; border-radius: 999px; border: 1px solid var(--line); font-size: 14px; font-weight: 600; text-decoration: none; color: var(--soft); background: var(--card); }
.tab.active { border-color: var(--accent); color: var(--accent); }
.rows { display: grid; gap: 10px; margin: 16px 0 0; padding: 0; list-style: none; }
.row { display: flex; align-items: center; justify-content: space-between; gap: 14px; min-height: 64px; padding: 12px 16px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); text-decoration: none; transition: transform .15s cubic-bezier(.3,1.6,.5,1), border-color .15s; }
a.row:hover { border-color: var(--accent); }
a.row:active { transform: scale(.98); }
.row b { display: block; font-weight: 650; overflow-wrap: anywhere; }
.row small { display: block; font-size: 14px; color: var(--soft); }
.row .go { flex: none; font-size: 14px; font-weight: 600; color: var(--accent); white-space: nowrap; }
.row .wait { color: var(--soft); font-weight: 500; }
.badge { display: inline-block; font-size: 12px; font-weight: 600; padding: 2px 8px; border-radius: 999px; background: var(--line); color: var(--ink); margin-left: 6px; vertical-align: middle; }
.field { display: block; width: 100%; min-height: 54px; padding: 0 16px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); font: inherit; }
.inline-form { display: flex; gap: 10px; align-items: center; margin: 14px 0 18px; }
.inline-form .field { min-height: 46px; }
.inline-form .btn { width: auto; min-height: 46px; padding: 0 18px; flex: none; }
.me { display: flex; align-items: center; justify-content: space-between; gap: 14px; flex-wrap: wrap; }
.me p { margin: 0; }
.handle { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 15px; color: var(--soft); }
.privacy-line { margin: 36px 0 0; padding-top: 18px; border-top: 1px solid var(--line); font-size: 14px; color: var(--soft); }
.invite-note { margin: 0 0 18px; padding: 14px 16px; border-left: 3px solid var(--accent); border-radius: 0 12px 12px 0; background: var(--cream); color: var(--ink); font-style: normal; overflow-wrap: anywhere; }
.invite-grants { margin: 0 0 20px; padding: 14px 16px; border-radius: 12px; border: 1px solid var(--line); background: var(--cream); }
.invite-grants ul { margin: 0; padding-left: 20px; color: var(--ink); }
.invite-grants li { margin: 4px 0; overflow-wrap: anywhere; }
.choice { display: grid; gap: 10px; margin: 20px 0 0; }
.pick { display: block; padding: 16px 18px; border-radius: 14px; border: 1px solid var(--line); background: var(--card); color: var(--ink); text-decoration: none; }
a.pick:hover, .pick.open { border-color: var(--accent); }
.pick b { display: block; font-weight: 650; }
.pick small { display: block; font-size: 14px; color: var(--soft); margin-top: 2px; }
.pick.off { opacity: .55; }
.pick .soon { float: right; font-size: 12px; font-weight: 700; letter-spacing: .08em; text-transform: uppercase; color: var(--soft); }
.steps { margin: 14px 0 0; padding-left: 22px; color: var(--ink); }
.steps li { margin: 0 0 10px; }
.steps li::marker { color: var(--accent); font-weight: 700; }
.cmd { display: flex; gap: 8px; align-items: center; margin: 8px 0 0; padding: 10px 12px; border-radius: 12px; border: 1px solid var(--line); background: var(--cream); font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 13px; overflow-x: auto; white-space: nowrap; }
.cmd code { flex: 1; }
.slug { font-family: ui-monospace, SFMono-Regular, Menlo, Consolas, monospace; font-size: 14px; color: var(--soft); margin: 8px 0 0; min-height: 1.4em; }
@keyframes rise { from { opacity: 0; transform: translateY(12px); } to { opacity: 1; transform: none; } }
@keyframes pulse { 0%, 100% { opacity: .25; transform: scale(.8); } 50% { opacity: 1; transform: scale(1); } }
@media (prefers-reduced-motion: reduce) { .spine, .sheet, .pulse { animation: none; } .btn, .row { transition: none; } }
@media (min-width: 900px) and (min-height: 900px) { html, body { font-size: 19px; } main { max-width: 580px; } }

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

/* Private account hub (/u/<username>): wide, straightforward layout with full room for Clerk UserProfile. */
body.hub main { justify-content: flex-start; max-width: 1080px; width: 100%; padding: max(36px, env(safe-area-inset-top)) clamp(20px, 4vw, 48px) max(48px, env(safe-area-inset-bottom)); }
body.hub .spine { border-left: 0; padding-left: 0; }
body.hub .inline-form { max-width: 520px; }
body.hub .actions { max-width: 440px; }
body.hub #clerk-box { width: 100%; overflow-x: auto; }
body.hub .cl-rootBox, body.hub .cl-cardBox { width: 100% !important; max-width: 100% !important; }
`;

/**
 * Content policy. Without sign-in: nothing from anywhere else. With it: what Clerk's own
 * component needs and no more: its scripts and calls on the instance's Frontend API host,
 * pictures from img.clerk.com, its bot check (Cloudflare Turnstile, a script and a frame),
 * the styles it writes at run time, and its timer worker (made from a blob).
 */
/** The device's own scripts (scripts/build-site.mjs puts them in /static/). */
export const DEVICE_SCRIPT = '/static/door-entry.js';
const DEVICE_KEY_SCRIPT = '/static/device-key.js';
const DEVICE_NEXT_SCRIPT = '/static/door-next.js';

export function policy(nonce, clerkHost = '', deviceOrigin = '') {
  const clerk = clerkHost ? ` https://${clerkHost}` : '';
  const turnstile = clerkHost ? ' https://challenges.cloudflare.com' : '';
  // The entry script and the two modules it imports, by their full addresses: nothing else
  // on castle.dogs.red, and never a file a box handed out.
  const device = deviceOrigin ? ` ${deviceOrigin}${DEVICE_SCRIPT} ${deviceOrigin}${DEVICE_KEY_SCRIPT} ${deviceOrigin}${DEVICE_NEXT_SCRIPT}` : '';
  return [
    "default-src 'none'",
    `script-src 'nonce-${nonce}'${clerk}${turnstile}${device}`,
    `connect-src 'self'${clerk}`,
    `img-src 'self' data:${clerkHost ? ' https://img.clerk.com' : ''}`,
    "style-src 'unsafe-inline'",
    `frame-src${turnstile || " 'none'"}`,
    ...(clerkHost ? ["worker-src 'self' blob:"] : deviceOrigin ? ["worker-src 'self'"] : []),
    "form-action 'self'",
    "base-uri 'none'",
    "frame-ancestors 'none'",
  ].join('; ');
}

function look({ theme = 'auto', accent = '' } = {}) {
  const forced = theme === 'light' || theme === 'dark' ? ` data-theme="${theme}"` : '';
  const colour = /^#[0-9a-f]{6}$/.test(accent) ? `<style>:root { --castle-accent: ${accent}; --castle-accent-ink: ${inkOn(accent)}; }</style>` : '';
  return { forced, colour };
}

/**
 * `device`: the page's origin, on a page where this device signs in at a castle's door (or
 * shows itself with a join request): it loads door-entry.js, and may start the castle's
 * signing worker.
 */
export function page({ title, body, status = 200, script = '', clerk = null, ui = false, style = {}, castle = false, wide = false, device = '' }) {
  const nonce = crypto.randomUUID().replace(/-/g, '');
  const { forced, colour } = look(style);
  const from = clerk ? `https://${clerk.host}/` : '';
  const scripts = clerk
    ? `${ui ? `<script nonce="${nonce}" defer crossorigin="anonymous" src="${from}${CLERK_UI}"></script>\n` : ''}<script nonce="${nonce}" defer crossorigin="anonymous" data-clerk-publishable-key="${e(clerk.publishableKey)}" src="${from}${CLERK_JS}"></script>`
    : '';
  const bodyClass = castle ? ' class="castle"' : wide ? ' class="hub"' : '';
  const html = `<!doctype html>
<html lang="en"${forced}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1, viewport-fit=cover">
<meta name="robots" content="noindex, nofollow">
<meta name="referrer" content="same-origin">
<title>${e(title)}</title>
<link rel="icon" href="/favicon.svg">
<style>${STYLE}</style>${colour}
${scripts}
</head>
<body${bodyClass}>
${castle ? body : `<main><div class="spine">\n<p class="mark"><a href="/"><img src="/logo-castle.svg" alt="" height="26"><span>CASTLE</span></a></p>\n${body}\n</div></main>`}
<script nonce="${nonce}">addEventListener('pageshow', function (e) { if (e.persisted) location.reload(); });</script>
${script ? `<script nonce="${nonce}">${script}</script>` : ''}
${device ? `<script type="module" nonce="${nonce}" src="${DEVICE_SCRIPT}"></script>` : ''}
</body>
</html>`;
  return new Response(html, {
    status,
    headers: {
      'Content-Type': 'text/html; charset=utf-8',
      'Cache-Control': 'no-store',
      'Content-Security-Policy': policy(nonce, clerk ? clerk.host : '', device),
      'X-Robots-Tag': 'noindex, nofollow',
      'Referrer-Policy': 'same-origin',
      'X-Content-Type-Options': 'nosniff',
    },
  });
}

export function messagePage(heading, text, status = 400, { back = '', backText = 'Back' } = {}) {
  const help = status >= 400 ? '<p class="help-line">Having problems? Email Brando: <a href="mailto:brando@dogs.red">brando@dogs.red</a></p>' : '';
  return page({ title: heading, status, body: `<h1>${e(heading)}</h1><p>${e(text)}</p>${back ? `<a class="quiet" href="${e(back)}">${e(backText)}</a>` : ''}${help}` });
}

/** Plain, uniform 404 for /u/<username> (never leaks whether a handle exists). */
export function notFoundPage() {
  return messagePage('Not found', 'There is nothing at this address.', 404);
}

// ---- Signing in: Clerk's component, mounted and themed ----

export function doneUrl(ctx) {
  const q = new URLSearchParams();
  if (ctx.castle) q.set('castle', ctx.castle);
  if (ctx.invite) q.set('k', ctx.invite);
  if (ctx.device) q.set('d', ctx.device);
  if (ctx.pair) q.set('p', ctx.pair);
  if (ctx.claim) q.set('claim', ctx.claim);
  if (ctx.to) q.set('to', ctx.to);
  if (ctx.account) q.set('account', '1');
  if (ctx.confirm) q.set('confirm', '1');
  const text = q.toString();
  return `/sso-callback${text ? `?${text}` : ''}`;
}

const LAYOUT = { socialButtonsPlacement: 'top', socialButtonsVariant: 'iconButton', privacyPageUrl: PRIVACY, unsafe_disableDevelopmentModeWarnings: true };
const FONT = '-apple-system, BlinkMacSystemFont, "Segoe UI", Roboto, Helvetica, Arial, sans-serif';
const ELEMENTS = { rootBox: { width: '100%' }, cardBox: { width: '100%', maxWidth: '100%', boxShadow: 'none', border: '0' }, card: { boxShadow: 'none', background: 'transparent' } };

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

const APPEARANCE_JS = `function appearance(look) {
    var forced = document.documentElement.getAttribute('data-theme');
    var dark = forced ? forced === 'dark' : !!(window.matchMedia && matchMedia('(prefers-color-scheme: dark)').matches);
    return { layout: look.layout, options: look.layout, elements: look.elements, variables: dark ? look.dark : look.light };
  }`;

function signInScript(cfg) {
  return `(function () {
  var cfg = ${scriptValue(cfg)};
  var box = document.getElementById('clerk-box'), said = document.getElementById('said');
  ${APPEARANCE_JS}
  var look = appearance(cfg.look);
  function say(text) { said.textContent = text || ''; }
  // An emailed invitation lands here with Clerk's ticket: a new person gets the sign-up form
  // (their address already filled in and checked), someone with an account the sign-in form.
  var ticket = new URLSearchParams(location.search);
  var newcomer = ticket.has('__clerk_ticket') && ticket.get('__clerk_status') === 'sign_up';
  // "New here? ...": not for someone who came by that very email.
  var hint = document.getElementById('new-here');
  if (hint && ticket.has('__clerk_ticket')) hint.hidden = true;
  function mount() {
    say('');
    if (newcomer) return Clerk.mountSignUp(box, { routing: 'hash', forceRedirectUrl: cfg.done, fallbackRedirectUrl: cfg.done, signInForceRedirectUrl: cfg.done, signInFallbackRedirectUrl: cfg.done, signInUrl: cfg.here, appearance: look });
    Clerk.mountSignIn(box, { routing: 'hash', withSignUp: true, forceRedirectUrl: cfg.done, signUpForceRedirectUrl: cfg.done, fallbackRedirectUrl: cfg.done, signUpFallbackRedirectUrl: cfg.done, appearance: look });
  }
  function shortcut() {
    say('Opening ' + cfg.providerName + '\\u2026');
    Clerk.client.signIn.authenticateWithRedirect({ strategy: 'oauth_' + cfg.provider, redirectUrl: location.origin + cfg.here + '#/sso-callback', redirectUrlComplete: location.origin + cfg.done }).catch(mount);
  }
  function showSignedInChoice() {
    say('');
    box.textContent = '';
    var u = Clerk.user || {};
    var label = u.fullName || u.username || (u.primaryEmailAddress && u.primaryEmailAddress.emailAddress) || 'another account';
    var h = document.createElement('h3');
    h.textContent = 'Already signed in as ' + label;
    var p = document.createElement('p');
    p.textContent = 'This browser already has a Castle account signed in. Sign out first to create a new account from your email, or continue to review this invite as ' + label + '.';
    var actions = document.createElement('div');
    actions.className = 'actions';
    var freshBtn = document.createElement('button');
    freshBtn.type = 'button';
    freshBtn.className = 'btn primary';
    freshBtn.textContent = 'Sign out and create new account';
    freshBtn.addEventListener('click', function () {
      freshBtn.disabled = true;
      keepBtn.disabled = true;
      say('One moment\\u2026');
      Clerk.signOut(function () {}).then(mount, mount);
    });
    var keepBtn = document.createElement('button');
    keepBtn.type = 'button';
    keepBtn.className = 'btn';
    keepBtn.textContent = 'Continue as ' + label;
    keepBtn.addEventListener('click', function () {
      freshBtn.disabled = true;
      keepBtn.disabled = true;
      location.assign(cfg.confirmDone);
    });
    actions.appendChild(freshBtn);
    actions.appendChild(keepBtn);
    box.appendChild(h);
    box.appendChild(p);
    box.appendChild(actions);
  }
  function start() {
    var midway = location.hash.indexOf('#/') === 0;
    if (Clerk.session && !midway) {
      if (cfg.again) {
        say('One moment\\u2026');
        Clerk.signOut(function () {}).then(mount, mount);
        return;
      }
      if (cfg.confirmDone) {
        if (newcomer) { showSignedInChoice(); return; }
        location.assign(cfg.confirmDone);
        return;
      }
      location.assign(cfg.done);
      return;
    }
    if (cfg.provider && !midway) return shortcut();
    mount();
  }
  window.addEventListener('load', function () {
    if (!window.Clerk) return say('Sign-in could not load. Check the connection, then open this page again.');
    Clerk.load({ ui: { ClerkUI: window.__internal_ClerkUICtor }, appearance: look, localization: cfg.words, telemetry: false, signInUrl: cfg.here, signUpUrl: cfg.here, afterSignOutUrl: cfg.here })
      .then(start)
      .catch(function () { say('Sign-in could not start. Open this page again in a moment.'); });
  });
})();`;
}

export function signInBlock({ clerk, ctx, here, title, subtitle = '', provider = '', accent = '' }) {
  if (!clerk) return { html: `<p>${NOT_ON}</p>`, script: '', clerk: null, ui: false };
  const start = { title, titleCombined: title, subtitle, subtitleCombined: subtitle };
  const cfg = {
    done: doneUrl(ctx),
    confirmDone: ctx?.castle && ctx?.invite ? doneUrl({ ...ctx, confirm: true }) : '',
    here,
    again: Boolean(ctx?.account),
    provider: PROVIDER_NAMES[provider] ? provider : '',
    providerName: PROVIDER_NAMES[provider] || '',
    look: clerkLook(accent),
    words: { signIn: { start }, signUp: { start: { ...start, title: 'Create your Castle account', titleCombined: 'Create your Castle account' } } },
  };
  const html = `<div class="signin">
<div id="clerk-box" class="clerk"></div>
<p class="note" id="said" aria-live="polite">Loading sign-in…</p>
<noscript><p>Signing in needs JavaScript switched on in this browser.</p></noscript>
</div>`;
  return { html, script: signInScript(cfg), clerk, ui: true };
}

/** castle.dogs.red/account (signed out): Welcome to Castle. */
export function welcomePage({ clerk, ctx = {}, here = '/account', provider = '', title = 'Welcome to Castle', subtitle = '' }) {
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
  if (!clerk) return messagePage('Welcome to Castle', NOT_ON, 503, { back: '/account' });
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

/** "What should we call you?": asked once, or when editing the shown name. */
export function namePage({ then = '/account', name = '', wrong = false }) {
  return page({
    title: 'What should we call you?',
    status: wrong ? 400 : 200,
    body: `<h1>What should we call you?</h1>
<p>${wrong ? 'That did not read as a name. Use a name the Castle owner will recognize.' : "The name a castle's owner sees when you ask to join. Castle keeps nothing else about you."}</p>
<form method="post" action="/api/door/name" class="actions">
<input type="hidden" name="then" value="${e(then)}">
<input class="field" type="text" name="name" value="${e(name)}" maxlength="60" required autocomplete="name" autocapitalize="words" autofocus aria-label="Your name" placeholder="Your name">
<button class="btn primary" type="submit">Continue</button>
</form>`,
  });
}

// ---- Private user hub: castle.dogs.red/u/<username> ----

const DAY_FORMAT = new Intl.DateTimeFormat('en-GB', { day: 'numeric', month: 'short', year: 'numeric', timeZone: 'UTC' });
const day = (seconds) => (seconds ? DAY_FORMAT.format(new Date(seconds * 1000)) : 'recently');
const WAYS = { google: 'Google', apple: 'Apple', facebook: 'Facebook', microsoft: 'Microsoft', password: 'password' };

function castleRow(castle) {
  const roleLabel = castle.role === 'owner' ? 'Owner · ' : 'Member · ';
  if (castle.status === 'approved') {
    return `<li><a class="row" href="/${e(castle.name)}"><span><b>${e(castle.title)}</b><small>${roleLabel}castle.dogs.red/${e(castle.name)}</small></span><span class="go">Open →</span></a></li>`;
  }
  const words = castle.status === 'pending' ? 'Waiting for approval' : 'Not let in';
  return `<li><a class="row" href="/${e(castle.name)}"><span><b>${e(castle.title)}</b><small>${roleLabel}castle.dogs.red/${e(castle.name)}</small></span><span class="go wait">${words}</span></a></li>`;
}

/**
 * Private user hub at castle.dogs.red/u/<username> (plus /castles, /devices, /security).
 * Everything server-rendered and escaped.
 */
export function hubPage({ person, castles, sessions = [], tokens = [], currentSessionId = '', clerk = null, section = '' }) {
  const basePath = person.handle ? `/u/${person.handle}` : '/account';
  const showAll = !section;
  const approved = castles.filter((c) => c.status === 'approved');
  const pendingOrOther = castles.filter((c) => c.status !== 'approved');
  const ways = String(person.providers || '').split(',').map((way) => WAYS[way]).filter(Boolean);

  const nav = person.handle
    ? `<nav class="tabs" aria-label="Account sections">
<a class="tab${section === '' ? ' active' : ''}" href="${e(basePath)}">Overview</a>
<a class="tab${section === 'castles' ? ' active' : ''}" href="${e(basePath)}/castles">Castles</a>
<a class="tab${section === 'devices' ? ' active' : ''}" href="${e(basePath)}/devices">Devices &amp; sessions</a>
<a class="tab${section === 'security' ? ' active' : ''}" href="${e(basePath)}/security">Security</a>
</nav>`
    : '';

  const profileSection = `<div class="me">
<div>
<h1>${e(person.name || person.handle || 'Your account')}</h1>
${person.handle ? `<p class="handle">@${e(person.handle)} · castle.dogs.red/u/${e(person.handle)}</p>` : ''}
${ways.length ? `<p>Sign-in methods: ${e(ways.join(', '))}</p>` : ''}
</div>
<form method="post" action="/api/door/signout" id="signout"><button class="link" type="submit">Sign out</button></form>
</div>
<form method="post" action="/api/door/name" class="inline-form">
<input type="hidden" name="then" value="${e(section ? `${basePath}/${section}` : basePath)}">
<input class="field" type="text" name="name" value="${e(person.name || '')}" maxlength="60" required aria-label="Shown name" placeholder="What should we call you?">
<button class="btn" type="submit">Save name</button>
</form>`;

  const castlesSection = `<section id="castles">
<h2>Your castles</h2>
${approved.length ? `<ul class="rows">${approved.map(castleRow).join('')}<li><a class="row" href="/new"><span><b>New castle</b></span><span class="go">+</span></a></li></ul>` : '<p>No castles yet.</p><div class="actions"><a class="btn primary" href="/new">Create one</a></div><p class="note">Or open an invite link from a castle’s owner.</p>'}
${pendingOrOther.length ? `<h2>Pending invites &amp; requests</h2><ul class="rows">${pendingOrOther.map(castleRow).join('')}</ul>` : ''}
</section>`;

  const sessionRows = sessions.length
    ? `<ul class="rows">${sessions
        .map((s) => {
          const isHere = s.id === currentSessionId;
          const place = s.ipHint ? ` · ${e(s.ipHint)}` : '';
          return `<li><div class="row"><span><b>${e(s.label || 'Browser')}${isHere ? '<span class="badge">This browser</span>' : ''}</b><small>Signed in ${e(day(s.created))} · active ${e(day(s.lastSeen))}${place}</small></span>
<form method="post" action="/api/door/sessions/revoke"><input type="hidden" name="id" value="${e(s.id)}"><input type="hidden" name="then" value="${e(`${basePath}/devices`)}"><button class="link" type="submit">End</button></form></div></li>`;
        })
        .join('')}</ul>`
    : '<p>No active browser sessions.</p>';

  const tokenRows = tokens.length
    ? `<ul class="rows">${tokens
        .map(
          (token) => `<li><div class="row"><span><b>${e(token.name)}</b><small>Connected ${e(day(token.created))} · last used ${e(day(token.lastSeen))}</small></span>
<form method="post" action="/api/door/tokens/revoke"><input type="hidden" name="id" value="${e(token.id)}"><input type="hidden" name="then" value="${e(`${basePath}/devices`)}"><button class="link" type="submit">End</button></form></div></li>`,
        )
        .join('')}</ul>`
    : '<p>No connected Castle apps or devices.</p>';

  const devicesSection = `<section id="devices">
<h2>Browser sessions</h2>
${sessionRows}
<h2>Connected apps &amp; devices</h2>
${tokenRows}
<div class="actions"><form method="post" action="/api/door/sessions/revoke-all"><button class="btn danger" type="submit">End all sessions and disconnect all apps</button></form></div>
</section>`;

  const mountSecurity = !!clerk && (showAll || section === 'security');
  const securitySection = mountSecurity
    ? `<section id="security">
<h2>How you sign in</h2>
<p>Manage your email, username, password, and linked Google, Apple, or Facebook accounts so no single provider can lock you out.</p>
<div id="clerk-box" class="clerk"></div>
<p class="note" id="said" aria-live="polite">Loading…</p>
<a class="btn" id="again" href="/account?again" hidden>Sign in again to change how you sign in</a>
</section>`
    : '';

  const body = `${nav}
${showAll ? profileSection : `<h1>${e(person.name || person.handle || 'Your account')}</h1>`}
${showAll || section === 'castles' ? castlesSection : ''}
${showAll || section === 'devices' ? devicesSection : ''}
${securitySection}
<p class="privacy-line">Castle keeps only your chosen name, handle, and castle memberships — never your email address or password.</p>`;

  const script = clerk
    ? `(function () {
  var cfg = ${scriptValue({
    look: clerkLook(),
    mountProfile: mountSecurity,
    handle: person.handle || '',
    providers: person.providers || '',
    section: section || '',
  })};
  ${APPEARANCE_JS}
  var look = appearance(cfg.look);
  var said = document.getElementById('said'), out = document.getElementById('signout'), going = false, syncing = false;
  function syncFromClerk() {
    if (syncing) return;
    syncing = true;
    fetch('/api/door/sync', { method: 'POST', credentials: 'same-origin' })
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (data) {
        syncing = false;
        if (!data || !data.person) return;
        var nextHandle = data.person.handle || '';
        if (nextHandle && nextHandle !== cfg.handle) {
          location.replace('/u/' + nextHandle + (cfg.section ? '/' + cfg.section : '') + location.hash);
          return;
        }
        if (data.changed) location.reload();
      })
      .catch(function () { syncing = false; });
  }
  function checkClerkUser(user) {
    if (!user) return;
    var u = (user.username || '').toLowerCase();
    if (u && u !== cfg.handle) { syncFromClerk(); return; }
    var ways = [];
    if (Array.isArray(user.externalAccounts)) {
      user.externalAccounts.forEach(function (a) {
        var p = String((a && (a.provider || a.strategy)) || '').replace(/^oauth_/, '');
        if (p && ways.indexOf(p) < 0) ways.push(p);
      });
    }
    if (user.passwordEnabled && ways.indexOf('password') < 0) ways.push('password');
    ways.sort();
    var currentWays = (cfg.providers || '').split(',').filter(Boolean).sort();
    if (ways.join(',') !== currentWays.join(',')) syncFromClerk();
  }
  if (out) {
    out.addEventListener('submit', function (event) {
      if (going || !window.Clerk || !Clerk.loaded || !Clerk.session) return;
      event.preventDefault();
      var go = function () { if (!going) { going = true; out.submit(); } };
      setTimeout(go, 4000);
      Clerk.signOut(function () {}).then(go, go);
    });
  }
  window.addEventListener('load', function () {
    if (!window.Clerk) { if (said) said.textContent = 'This part could not load. Check the connection, then open this page again.'; return; }
    Clerk.load({ ui: { ClerkUI: window.__internal_ClerkUICtor }, appearance: look, telemetry: false, signInUrl: '/account?again', afterSignOutUrl: '/account' }).then(function () {
      if (Clerk.user) checkClerkUser(Clerk.user);
      if (typeof Clerk.addListener === 'function') {
        Clerk.addListener(function (res) { if (res && res.user) checkClerkUser(res.user); });
      }
      if (!cfg.mountProfile) return;
      if (said) said.textContent = '';
      if (!Clerk.session) { var a = document.getElementById('again'); if (a) a.hidden = false; return; }
      Clerk.mountUserProfile(document.getElementById('clerk-box'), { routing: 'hash', appearance: look });
    }).catch(function () { if (said) said.textContent = 'This part could not load. Open this page again in a moment.'; });
  });
})();`
    : '';

  return page({
    title: person.handle ? `${person.name || person.handle} (@${person.handle})` : 'Your Castle account',
    clerk,
    ui: mountSecurity,
    body,
    script,
    wide: true,
  });
}

// Keep homePage exported as an alias for compatibility with any caller.
export const homePage = hubPage;

// ---- A castle's own page ----

// One look at a time. Every 5 seconds for the first two minutes, then every 15, then once a
// minute: a page left open overnight must not use up the site's free calls. A hidden page
// does not look at all; it looks the moment it is shown again.
const poll = (castle, title) => `(function () {
  var said = document.getElementById('said'), looks = 0, timer = 0;
  function next(slow) {
    looks += 1;
    var wait = looks < ${STATUS_POLL_FAST_LOOKS} ? ${STATUS_POLL_MS} : looks < ${STATUS_POLL_MID_LOOKS} ? ${STATUS_POLL_MS * 3} : ${STATUS_POLL_MS * 12};
    clearTimeout(timer);
    timer = setTimeout(look, slow ? wait * 2 : wait);
  }
  function look() {
    clearTimeout(timer);
    if (document.hidden) return;
    fetch(${scriptValue(`/api/door/status?castle=${encodeURIComponent(castle)}`)}, { credentials: 'same-origin', cache: 'no-store' }).then(function (r) { return r.json(); }).then(function (s) {
      if (s.status === 'approved') { said.textContent = 'Approved. Opening ' + ${scriptValue(title)} + '\\u2026'; location.reload(); return; }
      if (s.status !== 'pending') { location.reload(); return; }
      next(false);
    }).catch(function () { next(true); });
  }
  timer = setTimeout(look, ${STATUS_POLL_MS});
  document.addEventListener('visibilitychange', function () { if (!document.hidden) look(); });
})();`;

function inviteDetailsHtml(inviteInfo) {
  if (!inviteInfo) return '';
  let out = '';
  if (inviteInfo.note) {
    out += `<blockquote class="invite-note">${e(inviteInfo.note)}</blockquote>`;
  }
  if (Array.isArray(inviteInfo.summary) && inviteInfo.summary.length) {
    out += `<div class="invite-grants"><h4>What this invite opens</h4><ul>${inviteInfo.summary.map((item) => `<li>${e(item)}</li>`).join('')}</ul></div>`;
  }
  return out;
}

/**
 * /<castle>/enter: the device signs in at the castle's own door with its key (door-entry.js).
 * Nothing here knows whether it will be let in: the box says, and a new device is told who
 * allows it. `owner` only chooses those words; `worker`: the castle's pages may run here, so
 * its apps can open (their calls are signed by device-worker.js); `migrate`: the browser
 * carries a door cookie, which may be a member's session from before devices were approved.
 */
export function entryPage({ castle, origin, owner = false, worker = false, migrate = false }) {
  const name = e(castle.name);
  return page({
    title: `Opening ${castle.title || castle.name}`,
    device: origin,
    body: `<h1>${e(castle.title || castle.name)}</h1>
<p id="device-entry" data-castle="${name}" data-role="${owner ? 'owner' : 'member'}"${worker ? ' data-worker="1"' : ''}${migrate ? ' data-migrate="1"' : ''} aria-live="polite">Opening</p>
<a class="btn primary" id="device-again" href="/${name}" hidden>Try again</a>
<noscript><p>Turn on JavaScript to open this castle.</p></noscript>`,
  });
}

/**
 * `join`: { ticket, origin } on a join request that waits: the device shows itself to the
 * castle's box, so the owner sees it (and its code) beside the request and lets that very
 * device in (castled/src/door/devices.rs).
 */
export function castlePage({ castle, page: doc, state, person = null, role = 'member', signIn = null, invite = '', inviteInfo = null, forceSignIn = false, join = null }) {
  const published = doc.published === true;
  const title = (published && doc.title) || castle.title || castle.name;
  const invited = state === 'invite' || state === 'join' || state === 'ended';
  const heading = invited && state !== 'ended' ? `You've been invited to ${title} on Castle` : title;
  const tagline = invited
    ? (published && doc.tagline) || "Castle keeps your files, photos and videos on a box you control."
    : published
      ? doc.tagline
      : 'A private castle';
  const cover = published && doc.cover ? `<div class="cover"><img src="/api/door/cover?castle=${e(encodeURIComponent(castle.name))}&amp;v=${Number(doc.updated) || 0}" alt=""></div>` : '';
  const who = e(person?.name || person?.handle || 'you');
  const accountLink = person?.handle ? `/u/${e(person.handle)}` : '/account';
  const details = state === 'invite' || state === 'join' ? inviteDetailsHtml(inviteInfo) : '';

  let panel = '';
  let script = '';
  if (state === 'signin' || state === 'invite') {
    if (signIn && (state === 'invite' || forceSignIn || !published || doc.showSignIn !== false)) {
      // Accounts are made by invitation: the email carries the link that makes one.
      const newHere = state === 'invite' && signIn.clerk ? '<p class="note" id="new-here">New here? Open the link in your invitation email.</p>' : '';
      panel = `${details}${signIn.html}${newHere}`;
      script = signIn.script;
    }
  } else if (state === 'join') {
    const handleTag = person?.handle ? ` <span class="handle">@${e(person.handle)}</span>` : '';
    panel = `${details}<h3>Join as ${who}${handleTag}</h3><p>You are signed in as <b>${who}</b>. ${e(title)}'s owner will be asked to let this account in. This invite is not used until you continue.</p>
<form method="post" action="/api/door/join" class="actions"><input type="hidden" name="castle" value="${e(castle.name)}"><input type="hidden" name="k" value="${e(invite)}"><button class="btn primary" type="submit">Join as ${who}</button></form>`;
  } else if (state === 'ended') {
    if (signIn) {
      // Signed out: whoever this invite let in comes back by the same link (the one in their
      // email is the one they keep), so it signs them in rather than turning them away.
      panel = `<h3>This invite was used</h3><p>Already joined? Sign in.</p>${signIn.html}`;
      script = signIn.script;
    } else {
      panel = '<h3>This invite has ended</h3><p>It expired, was used up or was taken back. Ask for a new one.</p>';
    }
  } else if (state === 'pending') {
    panel =
      role === 'owner'
        ? `<h3><span class="pulse" aria-hidden="true"></span>Waiting for ${e(title)} to confirm</h3><p>Open the Castle app at home and approve this link. This page opens the castle as soon as that is done.</p>`
        : `<h3><span class="pulse" aria-hidden="true"></span>Waiting for approval</h3><p>${e(title)}'s owner has been asked to let you in. Keep this page open: it opens the castle as soon as they say yes.</p>`;
    panel += '<p class="note" id="said" aria-live="polite"></p>';
    if (join?.ticket && role !== 'owner') {
      panel += `<p class="note" id="device-entry" data-castle="${e(castle.name)}" data-join="1" data-t="${e(join.ticket)}" aria-live="polite">Registering this device…</p>`;
      panel += '<button class="btn" id="device-again" type="button" hidden>Retry registering this device</button>';
    }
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
    ? `<span>Signed in as ${who} · <a href="${accountLink}">Your account</a></span><form method="post" action="/api/door/signout"><button class="link" type="submit">Sign out</button></form>`
    : `<span>Kept at home on <a href="${LANDING}">Castle</a></span>`;
  return page({
    title: heading,
    castle: true,
    style: published ? { theme: doc.theme, accent: doc.accent } : {},
    clerk: script && signIn && script === signIn.script ? signIn.clerk : null,
    ui: true,
    script,
    device: state === 'pending' && join?.ticket && role !== 'owner' ? join.origin : '',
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

export function approvePage({ person, device }) {
  const accountLink = person?.handle ? `/u/${e(person.handle)}` : '/account';
  return page({
    title: `Sign in to Castle on ${device.name}?`,
    body: `<h1>Sign in to Castle on ${e(device.name)}?</h1>
<p id="about">It will be signed in as <b>${e(person.name || person.handle || 'you')}</b>. Say yes only if you started this yourself, just now, on that device.</p>
<div class="actions" id="choice"><button class="btn primary" id="yes" type="button">Approve</button><button class="btn" id="no" type="button">Cancel</button></div>
<p class="note" id="said" aria-live="polite"></p>
<a class="quiet" href="${accountLink}">Your account</a>`,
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
  const accountLink = person?.handle ? `/u/${e(person.handle)}` : '/account';
  return page({
    title: `Link ${title} to your account`,
    body: `<h1>Link ${e(title)} to your Castle account?</h1>
<p id="about">You, <b>${e(person.name || person.handle || 'you')}</b>, become its Owner at castle.dogs.red/${e(castle.name)}. ${e(title)} then asks an admin at home to confirm it in the Castle app: nothing is linked until they do.</p>
<div class="actions" id="choice"><button class="btn primary" id="yes" type="button">Link this castle</button><a class="btn" href="${accountLink}">Cancel</a></div>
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

// ---- A new castle (/new) and a box naming itself (/pair) ----

export const INSTALL_COMMAND = 'curl -fsSL https://castle.dogs.red/install.sh | sudo bash';

/** castle.dogs.red/new: the three ways to a castle. In a browser "Use this as a Castle" needs the app. */
export function newCastlePage({ person = null } = {}) {
  const accountLink = person?.handle ? `/u/${e(person.handle)}` : '/account';
  return page({
    title: 'Create a castle',
    body: `<h1>Create a castle</h1>
<div class="choice">
<div class="pick off" aria-disabled="true"><span class="soon">Coming soon</span><b>I bought Castle hardware</b></div>
<details class="pick open" open>
<summary><b>Host my own on another machine</b><small>An old laptop or desktop, on 24/7.</small></summary>
<ol class="steps">
<li>On that machine, <a href="${APP_DOWNLOAD}">get the Castle app</a>.</li>
<li>Sign in. Pick <b>Use this as a Castle</b>.</li>
</ol>
<p class="note">No screen? Linux server:</p>
<div class="cmd"><code id="cmd">${e(INSTALL_COMMAND)}</code><button class="link" type="button" id="copy">Copy</button></div>
<form class="inline-form" action="/pair" method="get"><input class="field" name="code" maxlength="9" autocomplete="off" autocapitalize="characters" spellcheck="false" placeholder="Code it shows" aria-label="Code the machine shows"><button class="btn" type="submit">Next</button></form>
</details>
<div class="pick off" aria-disabled="true"><b>Use this as a Castle</b><small>Needs the Castle app on this machine.</small></div>
</div>
<a class="quiet" href="${accountLink}">Back</a>`,
    script: `(function () {
  var copy = document.getElementById('copy');
  copy.addEventListener('click', function () {
    navigator.clipboard.writeText(document.getElementById('cmd').textContent).then(function () { copy.textContent = 'Copied'; setTimeout(function () { copy.textContent = 'Copy'; }, 1600); });
  });
})();`,
  });
}

/** castle.dogs.red/pair?code=: a box waits to become the signed-in person's castle. One field: its name. */
export function pairPage({ person, waiting }) {
  const accountLink = person?.handle ? `/u/${e(person.handle)}` : '/account';
  return page({
    title: 'Name your castle',
    body: `<h1 id="head">Name your castle</h1>
<p id="about"><b>${e(waiting.host)}</b>${waiting.place ? ` · ${e(waiting.place)}` : ''}</p>
<p class="warn" id="warn">Only continue if you are setting up this machine right now.</p>
<form id="form" class="actions" autocomplete="off">
<input class="field" id="name" maxlength="60" required autofocus placeholder="Home" aria-label="Castle name">
<p class="slug" id="slug" aria-live="polite"></p>
<button class="btn primary" id="yes" type="submit">Create castle</button>
</form>
<p class="note" id="said" aria-live="polite"></p>
<a class="quiet" id="back" href="${accountLink}">Cancel</a>`,
    script: `(function () {
  var code = ${scriptValue(waiting.code)};
  var form = document.getElementById('form'), name = document.getElementById('name'), slug = document.getElementById('slug'), said = document.getElementById('said'), yes = document.getElementById('yes');
  ${postJson}
  function fold(text) {
    return String(text || '').toLowerCase().replace(/[\\s_]+/g, '-').replace(/[^a-z0-9-]+/g, '').replace(/-{2,}/g, '-').replace(/^-+/, '').slice(0, 30).replace(/-+$/, '');
  }
  function show() { var s = fold(name.value); slug.textContent = s ? 'castle.dogs.red/' + s : ''; return s; }
  name.addEventListener('input', show);
  function wait(castle, tries) {
    fetch('/api/door/reach?castle=' + encodeURIComponent(castle), { cache: 'no-store' }).then(function (r) { return r.json(); }).then(function (r) {
      if (r.box) { location.assign('/' + encodeURIComponent(castle)); return; }
      if (tries > 40) { said.textContent = 'Your castle is made. Its machine is not online yet.'; return; }
      setTimeout(function () { wait(castle, tries + 1); }, 3000);
    }).catch(function () { setTimeout(function () { wait(castle, tries + 1); }, 3000); });
  }
  form.addEventListener('submit', function (ev) {
    ev.preventDefault();
    var s = show();
    if (s.length < 4) { said.textContent = 'At least 4 letters or numbers.'; return; }
    yes.disabled = true; said.textContent = '';
    post('/api/door/pair', { code: code, name: s, title: name.value.trim() }).then(function (r) {
      if (r.ok && r.said.castle) {
        document.getElementById('head').textContent = 'Done';
        document.getElementById('about').textContent = 'castle.dogs.red/' + r.said.castle;
        form.hidden = true; document.getElementById('back').hidden = true;
        said.innerHTML = '<span class="pulse" aria-hidden="true"></span>Connecting…';
        wait(r.said.castle, 0);
        return;
      }
      yes.disabled = false; said.textContent = r.said.error || 'That did not work. Try again.';
    }).catch(function () { yes.disabled = false; said.textContent = 'That did not work. Check the connection and try again.'; });
  });
})();`,
  });
}
