// Which targets a radar node counts, the same rule as the box (castled/src/presence.rs,
// `counts`): inside its reach (0 is the sensor's whole range) and outside every area it
// leaves out. Millimetres from the sensor: x across, y straight out.

export const MAX_IGNORE = 4;
/** Half the side of the square "Leave out what it sees now" puts around a blip. */
export const LEAVE_OUT_HALF = 400;

export function counts(reach, ignore, t) {
  const near = !reach || Math.hypot(t.x, t.y) <= reach;
  return near && !(ignore || []).some((z) => t.x >= z.x1 && t.x <= z.x2 && t.y >= z.y1 && t.y <= z.y2);
}

/** Splits a reading into what counts and what is left out. */
export function split(reach, ignore, targets) {
  const kept = [];
  const ignored = [];
  for (const t of targets || []) (counts(reach, ignore, t) ? kept : ignored).push(t);
  return { kept, ignored };
}

/**
 * The areas after leaving out what a node sees right now: an 80 cm square around each
 * blip, added to those it has, at most MAX_IGNORE (the oldest go first).
 */
export function leaveOut(ignore, targets) {
  const h = LEAVE_OUT_HALF;
  const added = (targets || []).map((t) => ({ x1: t.x - h, y1: Math.max(0, t.y - h), x2: t.x + h, y2: t.y + h }));
  return [...(ignore || []), ...added].slice(-MAX_IGNORE);
}
