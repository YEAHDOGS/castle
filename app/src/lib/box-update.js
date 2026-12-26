// What Settings > Box says about the box's own updates (castled/src/release.rs, GET /updates),
// and when an update that was asked for there ("Update now") is over.

const HOW = {
  window: 'A promoted build installs in the 06:20 window, or now.',
  nightly: 'A promoted build installs overnight.',
  service: 'The Windows service installs a promoted build by itself.',
  hand: 'This box takes new builds by hand.',
};
const SIGNER = 'Castle releases';
const NO_NEWS = 'Nothing newer was promoted when the box last looked';
const RESULT_TONES = { ok: 'text-live', offline: 'text-text-dim', failed: 'text-red-400', 'rolled-back': 'text-chiral' };

/**
 * The lines of the panel, from what the box said.
 * @returns {{ current: string, ready: string, how: string, last: string, lastTone: string, canAsk: boolean }}
 */
export function updateWords(status) {
  const last = status?.last;
  const said = status?.ready ? `${status.ready.tag} is ready, signed by ${status.ready.signer || SIGNER}` : status?.problem || NO_NEWS;
  return {
    current: status?.current || 'A build made by hand',
    // One sentence, with no full stop of its own: the panel ends it.
    ready: said.endsWith('.') ? said.slice(0, -1) : said,
    how: HOW[status?.installs] || HOW.hand,
    last: last ? `${last.at} · ${last.text}` : '',
    lastTone: RESULT_TONES[last?.result] || 'text-text-dim',
    canAsk: status?.installs === 'window',
  };
}

/**
 * Whether an update asked for when the box said `before` is over, going by what it says now:
 * the update window wrote a new result. `after` is null while the box restarts.
 */
export function settled(before, after) {
  if (!after) return false;
  return (after.last?.at || '') !== (before?.last?.at || '') || (after.last?.text || '') !== (before?.last?.text || '') || after.current !== before?.current;
}
