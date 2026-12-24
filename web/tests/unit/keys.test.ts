import assert from 'node:assert/strict';
import { test } from 'node:test';
import { keyOf, type Press } from '../../src/keys.ts';

const press = (key: string, change: Partial<Press> = {}): Press =>
  ({ key, metaKey: false, ctrlKey: false, altKey: false, repeat: false, target: null, ...change });
/** Something on the page that is inside of an element which fits to `name`. */
const inside = (name: string) =>
  ({ closest: (names: string) => (names.split(', ').includes(name) ? {} : null) }) as unknown as EventTarget;

test('the key for the graphs', () => {
  assert.equal(keyOf(press('c')), 'c');
  // With Caps Lock.
  assert.equal(keyOf(press('C')), 'c');
  for (const key of ['x', 'Enter', 'Tab', 'constructor', '']) {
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
