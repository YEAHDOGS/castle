// A box that runs as the Windows service (a hosted Windows castle) runs no scripts or
// emulators and reaches no phones yet: Phoenix, the Automation Stable, docked phones and the
// Arcade answer with this line (castled/src/service_paths.rs), and the app shows it in place
// of their buttons.

export const NOT_HOSTED = 'Not on a hosted Windows castle yet.';

/** Whether a box call's error (or its words) is that answer. */
export const notHosted = (err) => (typeof err === 'string' ? err : err?.message) === NOT_HOSTED;
