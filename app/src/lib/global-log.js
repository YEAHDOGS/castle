// Local midnight to local midnight also works on 23- and 25-hour days.
export function logFilters(date, text, labels) {
  const q = text.trim().toLowerCase();
  const actions = Object.keys(labels).filter((key) => q && labels[key].toLowerCase().includes(q)).join(',');
  if (!date) return { q, actions };
  const start = new Date(date + 'T00:00:00');
  const since = start.getTime();
  return { q, actions, since, until: start.setDate(start.getDate() + 1) };
}

// The demo and older hosts have no server-side search.
export function localLogPage(entries, { group, q, actions, since, until, offset = 0, limit }) {
  const labels = new Set(actions?.split(','));
  const hits = entries.filter((e) =>
    (!group || e.group === group) && (since == null || e.at >= since) && (until == null || e.at < until) &&
    (!q || labels.has(e.action) || [e.action, e.level, e.detail].some((s) => s?.toLowerCase().includes(q))));
  return { entries: hits.slice(offset, offset + limit), total: hits.length };
}
