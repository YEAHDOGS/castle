import test from 'node:test';
import assert from 'node:assert/strict';
import { STEPS, stepFor, forSave, same, problem, logLine, runLabel, MAX_TASKS } from './phone-tasks.js';

test('a ready-made step is a copy with a name and a line', () => {
  const step = stepFor('wake');
  assert.deepEqual(step, { name: 'Wake the screen', command: 'input keyevent KEYCODE_WAKEUP' });
  step.name = 'changed';
  assert.equal(stepFor('wake').name, 'Wake the screen');
  assert.deepEqual(stepFor('nope'), { name: '', command: '' });
  for (const s of STEPS) assert.equal(problem([stepFor(s.id)]), '', s.id);
});

test('saving trims and drops rows with no line, as the box does', () => {
  assert.deepEqual(forSave([{ name: ' a ', command: ' sleep 1 ' }, { name: 'empty', command: '  ' }, null]), [{ name: 'a', command: 'sleep 1' }]);
});

test('same ignores blank rows and spaces, not the restart choice', () => {
  const saved = { tasks: [{ name: 'a', command: 'sleep 1' }], restart: false };
  assert.ok(same(saved, { tasks: [{ name: 'a ', command: 'sleep 1' }, { name: '', command: '' }], restart: false }));
  assert.ok(!same(saved, { tasks: saved.tasks, restart: true }));
  assert.ok(!same(saved, { tasks: [{ name: 'a', command: 'sleep 2' }], restart: false }));
  assert.ok(!same(saved, { tasks: [], restart: false }));
});

test('problem says what the box would refuse', () => {
  assert.equal(problem([]), '');
  assert.match(problem(Array.from({ length: MAX_TASKS + 1 }, () => ({ name: '', command: 'sleep 1' }))), /40 tasks/);
  assert.match(problem([{ name: 'x'.repeat(81), command: 'sleep 1' }]), /name/);
  assert.match(problem([{ name: '', command: 'x'.repeat(2001) }]), /line/);
  assert.match(problem([{ name: '', command: 'sleep 1\tsleep 2' }]), /one line/);
  // A row with no line is dropped before the box sees it, whatever its name.
  assert.equal(problem([{ name: 'x'.repeat(200), command: '' }]), '');
});

test('log lines the script wrote are told apart from what a task printed', () => {
  assert.deepEqual(logLine('[castle] 12:01:02 Open the app'), { castle: true, time: '12:01:02', text: 'Open the app' });
  assert.deepEqual(logLine('[castle] tasks done'), { castle: true, time: '', text: 'tasks done' });
  assert.deepEqual(logLine('Events injected: 1'), { castle: false, time: '', text: 'Events injected: 1' });
  assert.deepEqual(logLine(undefined), { castle: false, time: '', text: '' });
});

test('run label', () => {
  assert.equal(runLabel(true), 'RUNNING');
  assert.equal(runLabel(false), 'STOPPED');
  assert.equal(runLabel(null), 'NOT ASKED');
});
