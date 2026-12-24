import assert from 'node:assert/strict';
import { test } from 'node:test';
import { fullName, nameOf, visible } from '../../src/names.ts';

test('the number of the hub stands alone, so that nothing can cut it off', () => {
  assert.deepEqual(nameOf('Desk'), { text: 'Desk', number: '' });
  assert.deepEqual(nameOf('Desk (2)'), { text: 'Desk', number: ' (2)' });
  assert.deepEqual(nameOf('Desk (2) (13)'), { text: 'Desk (2)', number: ' (13)' });
  assert.deepEqual(nameOf('Desk(2)'), { text: 'Desk(2)', number: '' });
  assert.deepEqual(nameOf('(2)'), { text: '(2)', number: '' });
  assert.equal(fullName('Desk (2)'), 'Desk (2)');
});

test('a name cannot turn the line around', () => {
  for (const mark of '\u061c\u200e\u200f\u202a\u202b\u202c\u202d\u202e\u2066\u2067\u2068\u2069') {
    assert.deepEqual(nameOf(`${mark}Desk${mark} (2)${mark}`), { text: 'Desk', number: ' (2)' });
  }
  // The letters themselves stay.
  assert.equal(fullName('מחשב העבודה'), 'מחשב העבודה');
});

test('invisible letters go, also behind a ligature', () => {
  for (const letter of '\u00ad\u034f\u115f\u200b\u200d\u2060\u3164\ufe0f\ufeff\u{e0041}') {
    assert.equal(visible(`O\ufb01${letter}ce`), 'O\ufb01ce');
    assert.equal(visible(`fi${letter}${letter}`), 'fi');
    assert.equal(fullName(`Desk (${letter}2)`), 'Desk (2)');
  }
});

test('a name that nobody can see is unnamed', () => {
  for (const raw of ['', '   ', '\u3000\u00a0', '\u200b\u3164', ' \u202e ']) {
    assert.deepEqual(nameOf(raw), { text: 'unnamed', number: '' });
  }
  assert.equal(fullName('\u200b (2)'), 'unnamed (2)');
});

test('a name has one line', () => {
  assert.equal(fullName(' Desk\u2028in  the\u2029hall '), 'Desk in the hall');
});

test('a long name is whole, because only the style cuts it', () => {
  const long = `${'W'.repeat(60)} (2)`;
  assert.deepEqual(nameOf(long), { text: 'W'.repeat(60), number: ' (2)' });
  assert.equal(fullName('🖥'.repeat(64)), '🖥'.repeat(64));
});
