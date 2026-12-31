import assert from 'node:assert/strict';
import { test } from 'node:test';
import { LETTERS } from '../../src/code.ts';
import * as words from '../../src/words.ts';

const { CHIPS, alertWords, breakWord, heatWord, pressureWord, problemWord, reasonWord, readingWord } = words;
const { from, scopeWord, sourceWord } = words;
const { ANSWERLESS, answered, nextTry, noSuchLetter, QUESTION, unanswered } = words;

test('the four thermal states and the three levels of memory pressure', () => {
  assert.deepEqual([0, 1, 2, 3].map(heatWord), ['normal', 'warm', 'hot', 'very hot']);
  assert.deepEqual([0, 1, 2].map(pressureWord), ['', 'pressure raised', 'pressure high']);
});

test('each reason without a value', () => {
  const reasons = {
    no_window: 'in a moment', not_present: 'none here', no_driver: 'no driver', access_denied: 'not allowed',
    incomplete: 'incomplete', out_of_range: 'wrong value', read_failed: 'read failed',
    system_default: 'not set, so macOS decides',
  };
  for (const [word, text] of Object.entries(reasons)) {
    assert.equal(reasonWord(word), text);
  }
  assert.equal(reasonWord(undefined), 'not measured');
});

test('each break, scope and problem', () => {
  const breaks = ['restarted', 'stopped', 'paused', 'asleep', 'missing', 'no_data'].map(breakWord);
  assert.deepEqual(breaks, ['restarted', 'agent stopped', 'paused', 'slept', 'no data', 'nothing newer yet']);
  const scopes = ['machine', 'chip', 'processor_and_gpus', 'processor', 'gpus'];
  assert.deepEqual(scopes.map((scope) => scopeWord(scope, 1)), [
    'whole machine', 'chip only', 'CPU and GPU', 'CPU only', 'GPU only',
  ]);
  assert.deepEqual(scopes.map((scope) => scopeWord(scope, 2)), [
    'whole machine', 'chip only', 'CPU and GPUs', 'CPU only', 'GPUs only',
  ]);
  assert.match(problemWord('unsupported_version'), /^Its agent does not fit this hub\./);
  assert.match(problemWord('wrong_clock'), /The readings are right\.$/);
});

test('where a reading comes from', () => {
  const sources = {
    macos_ioreport: 'Apple chip counters', macos_smc: 'Mac hardware controller', mach_cpu: 'macOS',
    macos_sysctl: 'macOS', windows_nvml: 'NVIDIA driver', windows_d3dkmt: 'Windows graphics driver',
    windows_pdh: 'Windows counters', windows_memory: 'Windows',
  };
  for (const [word, text] of Object.entries(sources)) {
    assert.equal(sourceWord(word), text);
  }
  assert.deepEqual(['macos_sysctl', 'windows_registry', 'windows_d3dkmt', 'future_source'].map(from),
    ['from macOS', 'from Windows', 'from the Windows graphics driver', 'from future_source']);
});

test('a word of a newer hub is shown as it came', () => {
  // The last ones are parts of every object in JavaScript.
  for (const word of ['future_word', 'constructor', 'toString', '__proto__']) {
    assert.equal(reasonWord(word), word);
    assert.equal(breakWord(word), word);
    assert.equal(scopeWord(word, 1), word);
    assert.equal(sourceWord(word), word);
    assert.equal(problemWord(word), word);
    assert.equal(readingWord(word, 'macos'), word);
    assert.deepEqual(alertWords(word), [`${word}: `, '']);
  }
  assert.equal(heatWord(4), 'level 4');
  assert.equal(pressureWord(3), 'pressure level 3');
});

test('the name stands between the words of an alert', () => {
  const text = (kind: string): string => alertWords(kind).join('NAME');
  assert.equal(text('offline'), 'NAME is offline');
  assert.equal(text('heat'), 'NAME is hot');
  assert.equal(text('memory_pressure'), 'Memory tight on NAME');
  assert.equal(text('stale'), 'NAME does not answer');
  assert.equal(text('server_down'), 'Models down on NAME');
});

test('the chip of the connection', () => {
  assert.deepEqual(CHIPS, {
    connecting: 'Connecting', live: 'Live', reconnecting: 'Reconnecting', unreachable: 'Hub unreachable',
    closed: 'Open elsewhere',
  });
});

test('what the page says while the hub does not answer', () => {
  assert.equal(unanswered('14:12', null), 'No answer from the hub since 14:12.');
  // The page came, and nothing after it.
  assert.equal(unanswered(null, null), 'No answer from the hub yet.');
  // It answers, but not with readings.
  assert.equal(unanswered('14:12', 500), 'The hub reports an error (500).');
  assert.deepEqual([10, 1, null].map(nextTry), ['Next try in 10 s.', 'Next try in 1 s.', 'Trying now.']);
});

const HOW = 'Run this command on the computer with the hub. It prints a link. Open that link in this browser:';
const COMMAND = 't3th3r hub pair --viewer';

function says({ title, warning, texts = [], field, hint, how, command }: words.Said, ...expected: string[]) {
  assert.deepEqual([title, warning, ...texts, field, hint, how, command].filter((part) => part !== undefined), expected);
}

const WHERE = 'On the computer with the hub, run this command. It prints a code and a link. The code works once, '
  + 'within 10 minutes.';

test('what the pairing page says before an answer and without one', () => {
  says(QUESTION, 'Pair this browser with the hub?',
    'It can then read the names, the hardware, the newest readings and the last 7 days of all your machines, '
    + 'the names of the programs that use the most there and of the models that are loaded there, '
    + 'and your price of electricity.',
    'It cannot change anything.',
    'The browser keeps a cookie for 400 days. It counts only for this address. '
    + 'To take it away: t3th3r hub revoke NAME.');
  says(ANSWERLESS, 'The hub does not answer.',
    'Check that it runs and that Tailscale is on. Then reload this page.');
});

test('the page says which sign is wrong, and which ones no code has', () => {
  assert.equal(noSuchLetter('0'), 'No code has \u201C0\u201D: no digits, no A, E, I, O, U, Y.');
  // This says all of them.
  assert.equal([...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'].filter((letter) => !LETTERS.includes(letter)).join(', '),
    'A, E, I, O, U, Y');
});

test('what the pairing page says about each answer', () => {
  // The answer to the code, or null without one, and then the answer to the question for the machines.
  for (const [code, seen, ...expected] of [
    [null, 401, 'This browser is not paired', 'Open the link of the hub here, or type its code:',
      '8 letters. Small letters and no dash are fine too.', WHERE, COMMAND],
    [null, 500, 'The hub reported an error (500).', 'Reload this page to try again.'],
    [200, 401, 'This browser did not keep the cookie of the hub.', `Allow cookies for this page first. ${HOW}`, COMMAND],
    [403, 401, 'This browser is not paired',
      'The hub refused that code. It was wrong, older than 10 minutes or used already.', 'Type another code:',
      'After five wrong codes the hub cancels all open ones. A code for a machine does not work here.', WHERE, COMMAND],
    [403, 500, 'The hub reported an error (500).', 'Reload this page to try again.'],
    [500, 401, 'The hub reported an error (500) and did not pair this browser.', HOW, COMMAND],
  ] as [number | null, number, ...string[]][]) {
    says(answered(code, seen), ...expected);
  }
});
