// The Castle account this device is signed in with: the app token c.dogs.red handed it
// (lib/signin.js), kept in the app's own storage and never shown. Nothing else is kept: no
// email, no phone number, no password. Only the name c.dogs.red shows for the person.

import { createCloud } from './cloud.js';

const ACCOUNT_KEY = 'castle-account-v1';

export const tokens = {
  /** @returns {{ token: string, person: { id: string, name: string } | null } | null} */
  read() {
    try {
      const kept = JSON.parse(localStorage.getItem(ACCOUNT_KEY));
      return kept?.token ? { token: String(kept.token), person: kept.person || null } : null;
    } catch {
      return null;
    }
  },
  write(value) {
    try {
      localStorage.setItem(ACCOUNT_KEY, JSON.stringify({ token: value.token, person: value.person ? { id: value.person.id, name: value.person.name } : null }));
    } catch {
      /* storage blocked: signed in for this visit only */
    }
  },
  clear() {
    try {
      localStorage.removeItem(ACCOUNT_KEY);
    } catch {
      /* nothing to forget */
    }
  },
};

/**
 * Signs the account out on this device: the token is forgotten here first, then ended at
 * c.dogs.red. Resolves to whether c.dogs.red heard it.
 */
export async function endAccount(cloud = createCloud()) {
  const kept = tokens.read();
  tokens.clear();
  if (!kept) return true;
  try {
    await cloud.signOut(kept.token);
    return true;
  } catch (err) {
    return err?.kind === 'signed-out';
  }
}
