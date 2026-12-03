// Finding the person's Castle boxes on their Tailscale network, with nothing typed.
//
// On Android the phone itself looks (app/scripts/android-watch.mjs, window.CastleFind):
// Tailscale's DNS answers the names "castle", "castle-2", ... and a reverse lookup gives each
// box's full tailnet name, which its certificate matches. Elsewhere there is nothing to ask,
// and this answers null (the Connect screen then shows only the usual ways in).

const WAIT_MS = 15_000;

/** Resolves to [{ url, name }] found on the tailnet, or null where the device cannot look. */
export function findOnTailnet() {
  const finder = typeof window !== 'undefined' ? window.CastleFind : null;
  if (!finder?.find) return Promise.resolve(null);
  return new Promise((resolve) => {
    const done = (list) => {
      clearTimeout(timer);
      window.__castleFound = null;
      resolve(Array.isArray(list) ? list : []);
    };
    const timer = setTimeout(() => done([]), WAIT_MS);
    window.__castleFound = done;
    try {
      finder.find();
    } catch {
      done([]);
    }
  });
}
