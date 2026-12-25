import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keyOf, step, type Press } from '../../src/keys.ts';

const press = (key: string, change: Partial<Press> = {}): Press =>
  ({ key, metaKey: false, ctrlKey: false, altKey: false, repeat: false, target: null, ...change });
/** Something on the page that is inside of an element which fits to `name`. */
const inside = (name: string) =>
  ({ closest: (names: string) => (names.split(', ').includes(name) ? {} : null) }) as unknown as EventTarget;

test('the keys for the table, the graphs, the columns and the explanation', () => {
  for (const key of ['s', 'm', 'c', 'h', '1', '2', '3', '?']) {
    assert.equal(keyOf(press(key)), key);
    // With Caps Lock.
    assert.equal(keyOf(press(key.toUpperCase())), key);
  }
  for (const key of ['x', '0', '4', '/', 'Enter', 'Tab', 'Home', 'Shift', 'sm', 'constructor', '']) {
    assert.equal(keyOf(press(key)), null, key);
  }
});

test('a copy with Cmd+C is no key of the page', () => {
  for (const held of ['metaKey', 'ctrlKey', 'altKey'] as const) {
    assert.equal(keyOf(press('c', { [held]: true })), null, held);
  }
  // Somebody holds it down. The graphs would flash.
  assert.equal(keyOf(press('c', { repeat: true })), null);
});

test('typing is no key of the page', () => {
  for (const name of ['input', 'textarea', 'select', '[contenteditable]']) {
    assert.equal(keyOf(press('c', { target: inside(name) })), null, name);
  }
  assert.equal(keyOf(press('c', { target: inside('button') })), 'c');
});

test('the arrows, Home and End lead through a list and not out of it', () => {
  const go = (key: string, from: number, change: Partial<Press> = {}) =>
    step(press(key, change), ['ArrowUp', 'ArrowDown'], from, 4);
  assert.deepEqual([go('ArrowDown', 0), go('ArrowDown', 3), go('ArrowUp', 3), go('ArrowUp', 0)], [1, 3, 2, 0]);
  assert.deepEqual([go('Home', 2), go('End', 2)], [0, 3]);
  // Somebody holds the key down.
  assert.equal(go('ArrowDown', 1, { repeat: true }), 2);
  for (const key of ['ArrowLeft', 'Enter', 'Tab', 'a', 'constructor']) {
    assert.equal(go(key, 1), null, key);
  }
  // The browser goes to the end of the page then.
  assert.equal(go('ArrowDown', 1, { metaKey: true }), null);
});
