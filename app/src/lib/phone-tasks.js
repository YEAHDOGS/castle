// Tasks on a docked phone (castled/src/docked/tasks.rs): the pure rules the Tasks panel uses.
// No icons and no Svelte, so Node can test them.

/** The box's own limits (tasks.rs MAX_TASKS, MAX_NAME, MAX_COMMAND). */
export const MAX_TASKS = 40;
export const MAX_NAME = 80;
export const MAX_COMMAND = 2000;

/** Ready-made lines for the phone's own shell. `hint` says what to change in the line. */
export const STEPS = [
  { id: 'wake', label: 'Wake the screen', name: 'Wake the screen', command: 'input keyevent KEYCODE_WAKEUP' },
  { id: 'open', label: 'Open an app', name: 'Open the app', command: 'monkey -p com.android.settings -c android.intent.category.LAUNCHER 1', hint: 'Put the app\'s package name in place of com.android.settings' },
  { id: 'tap', label: 'Tap', name: 'Tap', command: 'input tap 540 1200', hint: 'Where to tap, in the phone\'s pixels: Screen > Words shows where things are' },
  { id: 'swipe', label: 'Swipe up', name: 'Swipe up', command: 'input swipe 540 1800 540 600 300' },
  { id: 'type', label: 'Type', name: 'Type', command: 'input text hello', hint: 'Spaces are typed as %s' },
  { id: 'wait', label: 'Wait', name: 'Wait 5 seconds', command: 'sleep 5' },
  { id: 'home', label: 'Go home', name: 'Go home', command: 'input keyevent KEYCODE_HOME' },
];

/** A copy of a step to add to the list. */
export function stepFor(id) {
  const step = STEPS.find((s) => s.id === id);
  return step ? { name: step.name, command: step.command } : { name: '', command: '' };
}

/** The list as the box keeps it: trimmed, rows with no line dropped. */
export function forSave(tasks) {
  return (tasks || [])
    .map((t) => ({ name: String(t?.name ?? '').trim(), command: String(t?.command ?? '').trim() }))
    .filter((t) => t.command);
}

/** Whether two lists (and their restart choice) are the same once saved. */
export function same(a, b) {
  const x = forSave(a?.tasks);
  const y = forSave(b?.tasks);
  return Boolean(a?.restart) === Boolean(b?.restart) && x.length === y.length && x.every((t, i) => t.name === y[i].name && t.command === y[i].command);
}

/** What the box would refuse about a list, in words, or '' when it is fine. */
export function problem(tasks) {
  const list = forSave(tasks);
  if (list.length > MAX_TASKS) return `A phone can have ${MAX_TASKS} tasks at most`;
  for (const t of list) {
    if ([...t.name].length > MAX_NAME) return `A task's name can be ${MAX_NAME} letters at most`;
    if ([...t.command].length > MAX_COMMAND) return `A task's line can be ${MAX_COMMAND} letters at most`;
    // Control characters (a pasted line break, a tab) would end the line on the phone.
    if (/[\u0000-\u001f\u007f-\u009f]/.test(t.name + t.command)) return 'Each task is one line';
  }
  return '';
}

/**
 * One line of the phone's log. The script marks its own lines "[castle] 12:01:02 <task name>"
 * (and "[castle] tasks done", "[castle] stopped from Castle"); anything else is what a task printed.
 * @returns {{ castle: boolean, time: string, text: string }}
 */
export function logLine(line) {
  const text = String(line ?? '');
  const marked = /^\[castle\] (?:([0-9]{2}:[0-9]{2}:[0-9]{2}) )?(.*)$/.exec(text);
  if (!marked) return { castle: false, time: '', text };
  return { castle: true, time: marked[1] || '', text: marked[2] };
}

/** "RUNNING", "STOPPED" or "NOT ASKED" (the phone was not docked or did not answer). */
export function runLabel(running) {
  return running === true ? 'RUNNING' : running === false ? 'STOPPED' : 'NOT ASKED';
}
