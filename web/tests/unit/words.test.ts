import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ANSWERLESS, answered, QUESTION, type Said, STARTED } from '../../src/words.ts';

const HOW = 'Run this command on the computer with the hub. It prints a link. Open that link in this browser:';
const COMMAND = 't3th3r hub pair --viewer';
const PAIRED = 'This browser is paired. The dashboard comes next.';

function says({ title, text, command }: Said, ...expected: string[]) {
  assert.deepEqual([[title, text].join(' ').trim(), ...(command ? [command] : [])], expected);
}

test('what the page says before an answer and without one', () => {
  says(STARTED, 'The hub is running.');
  says(QUESTION, 'Pair this browser with the hub? '
    + 'It can then read the names, the hardware, the newest readings and the last 7 days of all your machines, '
    + 'and your price of electricity.');
  says(ANSWERLESS,
    'The hub does not answer. Check that it runs and that Tailscale is on. Then reload this page.');
});

test('what the page says about each answer', () => {
  // The answer to the code, or null without one, and then the answer to the question for the machines.
  for (const [code, seen, ...expected] of [
    [null, 200, PAIRED],
    [null, 401, `This browser is not paired. ${HOW}`, COMMAND],
    [null, 500, 'The hub reported an error (500). Reload this page to try again.'],
    [200, 200, PAIRED],
    [200, 401, `This browser did not keep the cookie of the hub. Allow cookies for this page first. ${HOW}`, COMMAND],
    // The code was wrong, but this browser was paired already.
    [403, 200, PAIRED],
    [403, 401, `This code is wrong, too old or used already. ${HOW}`, COMMAND],
    [403, 500, 'The hub reported an error (500). Reload this page to try again.'],
    [500, 401, `The hub reported an error (500) and did not pair this browser. ${HOW}`, COMMAND],
  ] as [number | null, number, ...string[]][]) {
    says(answered(code, seen), ...expected);
  }
});
