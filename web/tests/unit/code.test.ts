import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { dashed, isCode, LETTERS, typed, wrongIn } from '../../src/code.ts';

test('the page knows the letters of the hub', () => {
  const hub = readFileSync(new URL('../../../crates/hub/src/pairing.rs', import.meta.url), 'utf8');
  assert.equal(LETTERS, /LETTERS: &\[u8; 20\] = b"([A-Z]{20})"/.exec(hub)![1]);
});

test('small letters, spaces and other signs are fine', () => {
  for (const text of ['WDJB-MJHT', 'wdjbmjht', ' wdjb mjht ', 'WDJB\u2014MJHT', 'w.d.j.b_m/j|h t\n', 'WDJB--MJHT']) {
    assert.equal(typed(text), 'WDJBMJHT', text);
    assert.equal(isCode(typed(text)), true, text);
    assert.equal(wrongIn(typed(text)), undefined, text);
  }
});

test('only eight letters of a code are one', () => {
  for (const text of ['', '-', 'WDJB', 'WDJB-MJH']) {
    assert.equal(isCode(typed(text)), false, text);
    assert.equal(wrongIn(typed(text)), undefined, text);
  }
});

test('the field takes no more than eight letters', () => {
  assert.equal(typed('WDJB-MJHTX'), 'WDJBMJHT');
  assert.equal(typed('wdjb1mjht'), 'WDJB1MJH');
  // As it stands in the terminal.
  assert.equal(typed('WDJB-MJHT (for one browser, valid for 10 minutes)'), 'WDJBMJHT');
});

test('somebody can paste the link or the whole answer of the command', () => {
  const lines = ['Code: WDJB-MJHT (for one browser, valid for 10 minutes)',
    'On this computer:   http://127.0.0.1:7433/#WDJBMJHT', 'On another device:  http://100.64.0.1:7433/#WDJBMJHT'];
  for (const text of [...lines, lines.join(' '), 'http://100.64.0.1:7433/#WDJBMJHT', '#wdjb-mjht', 'code:WDJBMJHT']) {
    assert.equal(typed(text), 'WDJBMJHT', text);
  }
  // On some keyboards this sign is beside Enter. It takes no letter away.
  for (const [text, code] of [['WDJB#', 'WDJB'], ['WDJB#MJHT', 'WDJBMJHT'], ['#', ''], ['code', 'CODE']]) {
    assert.equal(typed(text), code, text);
  }
});

test('a letter that no code has stays, and the page names the first one', () => {
  // The last ones have a capital form that is two letters of a code, or one of them.
  for (const letter of ['A', 'e', 'Y', '1', '0', '\u00C4', '\u0416', '\uFB06', '\u00DF', '\u017F', '\uFF37']) {
    const text = typed(`wdj${letter}-mjht`);
    assert.equal(wrongIn(text), letter.replace('e', 'E'), letter);
    assert.equal(isCode(text), false, letter);
    assert.equal([...text].length, 8, letter);
  }
  assert.equal(wrongIn(typed('wd0a')), '0');
});

test('the dash comes by itself, and goes when nothing is behind it', () => {
  const steps = ['', 'W', 'WD', 'WDJ', 'WDJB', 'WDJB-M', 'WDJB-MJ', 'WDJB-MJH', 'WDJB-MJHT'];
  for (const step of steps) {
    assert.equal(dashed(typed(step)), step);
  }
  assert.equal(dashed(typed('WDJB-')), 'WDJB');
  assert.equal(dashed(typed('WDJBMJHT')), 'WDJB-MJHT');
});
