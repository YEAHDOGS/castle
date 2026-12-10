// Invites: limits, validation, state and URL checks for castle.dogs.red/<castle>/invite?k=<key>.
//
// The URL carries only `k` (32 random bytes, base64url). Permissions, expiry, use limits,
// one-person binding and the note to the invitee are kept on the box and cloud against the
// invite id, never in the link itself, so editing a link can never widen what it gives.

import { cleanGrants } from './grants.js';

export const INVITE_LABEL_MAX = 60;
export const INVITE_NOTE_MAX = 280;
export const INVITE_USES_MIN = 1;
export const INVITE_USES_MAX = 50;
export const INVITE_MAX_DAYS = 90;
export const INVITE_MAX_SECONDS = INVITE_MAX_DAYS * 24 * 60 * 60;

/** Expiry presets offered in the New invite and Edit invite forms (seconds). */
export const INVITE_EXPIRY_PRESETS = Object.freeze([
  { id: '1h', label: '1 hour', seconds: 60 * 60 },
  { id: '24h', label: '24 hours', seconds: 24 * 60 * 60 },
  { id: '7d', label: '7 days', seconds: 7 * 24 * 60 * 60 },
  { id: '30d', label: '30 days', seconds: 30 * 24 * 60 * 60 },
]);

export const DEFAULT_INVITE_EXPIRY_ID = '7d';

const stripControls = (raw, keepNewlines = false) =>
  String(raw ?? '')
    .replace(/\r\n?/g, '\n')
    .replace(keepNewlines ? /[\u0000-\u0008\u000b\u000c\u000e-\u001f\u007f]/g : /[\u0000-\u001f\u007f]/g, '');

/** Normalizes an invite label (owner-only, up to 60 chars, single line). */
export const cleanInviteLabel = (raw) => stripControls(raw, false).trim().slice(0, INVITE_LABEL_MAX);

/** Normalizes the plain-text note shown to the invitee (up to 280 chars). */
export const cleanInviteNote = (raw) => stripControls(raw, true).trim().slice(0, INVITE_NOTE_MAX);

/** Bounds maxUses to an integer in 1..=50, defaulting to 1. */
export function cleanMaxUses(raw) {
  const n = Math.trunc(Number(raw));
  if (!Number.isFinite(n) || n < INVITE_USES_MIN) return INVITE_USES_MIN;
  if (n > INVITE_USES_MAX) return INVITE_USES_MAX;
  return n;
}

/**
 * Formats a Unix timestamp (seconds) for an `<input type="datetime-local">` in local time
 * (`YYYY-MM-DDTHH:MM`), or '' when invalid.
 */
export function toDateTimeLocal(unixSeconds) {
  const s = Number(unixSeconds);
  if (!Number.isFinite(s) || s <= 0) return '';
  const d = new Date(s * 1000);
  if (Number.isNaN(d.getTime())) return '';
  const pad = (n) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())}T${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

/** Parses an `<input type="datetime-local">` value into Unix seconds, or null. */
export function fromDateTimeLocal(value) {
  if (!value || typeof value !== 'string') return null;
  const ms = new Date(value).getTime();
  if (!Number.isFinite(ms)) return null;
  return Math.floor(ms / 1000);
}

/**
 * Resolves the expiry choice (`presetId` or `customDate` / `expires`) into `{ expires, expiresIn, error }`.
 * Expiry is required and bounded to at most 90 days from `nowMs`.
 */
export function resolveInviteExpiry({ expiryMode = DEFAULT_INVITE_EXPIRY_ID, customDate = '', expires = null, expiresIn = null } = {}, nowMs = Date.now()) {
  const nowSec = Math.floor(nowMs / 1000);
  if (expiryMode === 'custom') {
    const parsed = expires != null ? Math.floor(Number(expires)) : fromDateTimeLocal(customDate);
    if (!Number.isFinite(parsed) || parsed <= nowSec + 59) {
      return { expires: null, expiresIn: null, error: 'Pick a date and time in the future.' };
    }
    const delta = parsed - nowSec;
    if (delta > INVITE_MAX_SECONDS) {
      return { expires: null, expiresIn: null, error: `An invite can last at most ${INVITE_MAX_DAYS} days.` };
    }
    return { expires: parsed, expiresIn: delta, error: '' };
  }
  const preset = INVITE_EXPIRY_PRESETS.find((p) => p.id === expiryMode);
  const seconds = preset ? preset.seconds : Math.floor(Number(expiresIn));
  if (!Number.isFinite(seconds) || seconds <= 0) {
    return { expires: null, expiresIn: null, error: 'Choose when this invite expires.' };
  }
  if (seconds > INVITE_MAX_SECONDS) {
    return { expires: null, expiresIn: null, error: `An invite can last at most ${INVITE_MAX_DAYS} days.` };
  }
  return { expires: nowSec + seconds, expiresIn: seconds, error: '' };
}

/**
 * Builds and validates the body for `POST /api/v1/door/invites`.
 * Returns `{ payload, error }`: when `error` is non-empty, `payload` is null.
 */
export function buildInvitePayload(draft = {}, nowMs = Date.now()) {
  const timing = resolveInviteExpiry(draft, nowMs);
  if (timing.error) return { payload: null, error: timing.error };
  const rawUses = Number(draft.maxUses ?? 1);
  if (!Number.isInteger(rawUses) || rawUses < INVITE_USES_MIN || rawUses > INVITE_USES_MAX) {
    return { payload: null, error: `Max uses must be a whole number from ${INVITE_USES_MIN} to ${INVITE_USES_MAX}.` };
  }
  const label = cleanInviteLabel(draft.label);
  const note = cleanInviteNote(draft.note);
  const onePerson = draft.onePerson !== false;
  const grants = draft.grants ? cleanGrants(draft.grants) : null;
  const email = String(draft.email ?? '').trim();
  if (email && !isInviteEmail(email)) return { payload: null, error: 'That email address does not look right.' };
  const payload = {
    ...(draft.expiryMode === 'custom' ? { expires: timing.expires } : { expiresIn: timing.expiresIn, expires: timing.expires }),
    maxUses: rawUses,
    onePerson,
    ...(label ? { label } : {}),
    ...(note ? { note } : {}),
    ...(grants ? { grants } : {}),
    ...(email ? { email } : {}),
  };
  return { payload, error: '' };
}

/** An address Clerk can send an invitation to: something@somewhere.tld, no spaces, at most 254 characters. */
export const isInviteEmail = (email) => {
  if (email.length > 254 || /\s/.test(email)) return false;
  const at = email.indexOf('@');
  const domain = email.slice(at + 1);
  const dot = domain.lastIndexOf('.');
  return at > 0 && !domain.includes('@') && dot > 0 && dot < domain.length - 1;
};

/**
 * Builds and validates the body for `POST /api/v1/door/invites/edit`.
 * Returns `{ payload, error }`.
 */
export function buildInviteEditPayload(id, draft = {}, nowMs = Date.now()) {
  if (!id || typeof id !== 'string') return { payload: null, error: 'Missing invite id.' };
  const payload = { id };
  if (draft.label !== undefined) payload.label = cleanInviteLabel(draft.label);
  if (draft.note !== undefined) payload.note = cleanInviteNote(draft.note);
  if (draft.onePerson !== undefined) payload.onePerson = !!draft.onePerson;
  if (draft.maxUses !== undefined) {
    const rawUses = Number(draft.maxUses);
    if (!Number.isInteger(rawUses) || rawUses < INVITE_USES_MIN || rawUses > INVITE_USES_MAX) {
      return { payload: null, error: `Max uses must be a whole number from ${INVITE_USES_MIN} to ${INVITE_USES_MAX}.` };
    }
    payload.maxUses = rawUses;
  }
  if (draft.changeExpiry) {
    const timing = resolveInviteExpiry(draft, nowMs);
    if (timing.error) return { payload: null, error: timing.error };
    payload.expires = timing.expires;
  }
  if (draft.grants !== undefined && draft.grants !== null) {
    payload.grants = cleanGrants(draft.grants);
  }
  return { payload, error: '' };
}

const KNOWN_STATES = new Set(['live', 'used up', 'expired', 'revoked']);

/**
 * The state of an invite: `'live'`, `'used up'`, `'expired'` or `'revoked'`.
 * Prefers the server's `state` when recognized, otherwise computes from fields.
 */
export function inviteState(invite, nowMs = Date.now()) {
  if (!invite || typeof invite !== 'object') return 'revoked';
  if (invite.revoked) return 'revoked';
  const raw = typeof invite.state === 'string' ? invite.state.toLowerCase().replace(/_/g, ' ') : '';
  if (raw === 'revoked') return 'revoked';
  if (invite.expires != null && Number(invite.expires) * 1000 <= nowMs) return 'expired';
  if (invite.maxUses != null && Number(invite.uses || 0) >= Number(invite.maxUses)) return 'used up';
  if (KNOWN_STATES.has(raw)) return raw;
  return 'live';
}

/**
 * Collects the names of everyone who used an invite, combining any list the box returned
 * on the invite (`usedBy`, `joined`, `usesList`) with matching requests (`request.invite === invite.id`).
 */
export function inviteJoiners(invite, requests = []) {
  const seen = new Set();
  const out = [];
  const add = (entry) => {
    if (!entry) return;
    if (typeof entry === 'string') {
      const name = entry.trim();
      if (name && !seen.has(name.toLowerCase())) {
        seen.add(name.toLowerCase());
        out.push({ id: name, name, status: '' });
      }
      return;
    }
    if (typeof entry === 'object') {
      const id = String(entry.person || entry.id || entry.handle || entry.name || '').trim();
      const name = String(entry.name || (entry.handle ? `@${entry.handle}` : '') || id || 'Someone').trim();
      const key = (id || name).toLowerCase();
      if (!key || seen.has(key)) return;
      seen.add(key);
      out.push({ id: id || name, name, status: typeof entry.status === 'string' ? entry.status : '' });
    }
  };
  for (const list of [invite?.usedBy, invite?.joined, invite?.members]) {
    if (Array.isArray(list)) list.forEach(add);
  }
  for (const req of Array.isArray(requests) ? requests : []) {
    if (req && invite?.id && req.invite === invite.id) add(req);
  }
  return out;
}

/**
 * The person bound to a one-person invite, if someone has opened it:
 * returns `{ name, handle }` or null.
 */
export function inviteBoundPerson(invite, requests = []) {
  const raw = invite?.boundPerson ?? invite?.bound ?? null;
  if (!raw) {
    if (invite?.boundName) return { name: String(invite.boundName), handle: '' };
    return null;
  }
  if (typeof raw === 'string') {
    const matched = (Array.isArray(requests) ? requests : []).find((r) => r?.person === raw || r?.id === raw);
    if (matched) return { name: matched.name || raw, handle: matched.handle || '' };
    return { name: raw, handle: '' };
  }
  if (typeof raw === 'object') {
    const name = String(raw.name || (raw.handle ? `@${raw.handle}` : '') || raw.id || '').trim();
    if (!name) return null;
    return { name, handle: typeof raw.handle === 'string' ? raw.handle : '' };
  }
  return null;
}

/**
 * Checks that an invite link carries ONLY the `k` query parameter (never permissions or
 * limits in the URL) over https. Strips any extra query parameters defensively.
 */
export function cleanInviteUrl(raw) {
  let parsed;
  try {
    parsed = new URL(String(raw || ''));
  } catch {
    return '';
  }
  if (parsed.protocol !== 'https:' || parsed.username || parsed.password) return '';
  const k = parsed.searchParams.get('k');
  if (!k) return '';
  return `${parsed.origin}${parsed.pathname}?k=${encodeURIComponent(k)}`;
}
