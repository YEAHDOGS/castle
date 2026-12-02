// Drive health in words, for wherever a disk shows its power-on hours (ComputerView).
// Was part of the spec card, which is gone (the box's numbers live in Home > Specs).

const HOURS_PER_YEAR = 8766;
/** From here up a disk's hours are worth showing off. */
export const VETERAN_HOURS = 40_000;

/** "67,012 HRS" */
export const fmtHours = (hours) => `${Math.round(hours).toLocaleString('en-US')} HRS`;

/** "7.6 years" of being switched on. */
export const fmtYearsOn = (hours) => {
  const years = hours / HOURS_PER_YEAR;
  return years < 1 ? `${Math.max(1, Math.round(hours / 24))} days` : `${years.toFixed(1)} years`;
};

/**
 * What to say about a disk's health, or null when there is nothing to say.
 * @returns {{ tone: 'bad' | 'warn' | 'quiet', title: string, text: string } | null}
 */
export function healthWords(health) {
  if (!health) return null;
  if (health.state === 'failing') {
    return {
      tone: 'bad',
      title: 'THIS DISK SAYS IT IS FAILING',
      text: 'Its own check failed. Copy what matters to another drive today, not this weekend. Your drives are janky; your data does not have to be.',
    };
  }
  if (health.state === 'worn') {
    const why =
      health.wearPercent >= 100
        ? `It has used ${health.wearPercent}% of its rated life.`
        : `${health.badSectors.toLocaleString('en-US')} bad ${health.badSectors === 1 ? 'sector' : 'sectors'}.`;
    return { tone: 'warn', title: 'WORN', text: `${why} It still works. It is also not getting better. Keep a second copy of anything you would miss.` };
  }
  if (health.state === 'unknown' && health.note) return { tone: 'quiet', title: 'HEALTH UNKNOWN', text: health.note };
  return null;
}

// ---------------------------------------------------------------- the numbers
