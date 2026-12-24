import type { Page } from '@playwright/test';
import { type Answer, COOKIE, expect, test } from './fake.ts';

const DEVICES = 'GET /t3th3r/v1/devices';
const PAIR = 'POST /t3th3r/v1/pair/viewer';
const HOW = 'Run this command on the computer with the hub. It prints a link. Open that link in this browser:';
const COMMAND = 't3th3r hub pair --viewer';
const BUTTON = 'Pair this browser';
const QUESTION = 'Pair this browser with the hub? '
  + 'It can then read the names, the hardware, the newest readings and the last 7 days of all your machines, '
  + 'and your price of electricity.';
const PAIRED = 'This browser is paired. The dashboard comes next.';
const ANSWERLESS = 'The hub does not answer. Check that it runs and that Tailscale is on. Then reload this page.';

/** The whole text of the page, with the button. */
async function says(page: Page, ...parts: string[]) {
  await expect(page.getByRole('main')).toHaveText(parts.join(' '), { useInnerText: true });
}

/** An answer that waits until the test calls `arrive`. */
function late() {
  let arrive!: (status: number | null) => void;
  return { answer: new Promise<number | null>((done) => { arrive = done; }), arrive };
}

for (const [status, ...expected] of [
  [200, PAIRED],
  [401, `This browser is not paired. ${HOW}`, COMMAND],
  [500, 'The hub reported an error (500). Reload this page to try again.'],
  [null, ANSWERLESS],
] as [Answer, ...string[]][]) {
  test(`without a code the page only looks: ${status}`, async ({ page, hub }) => {
    hub.answers = [status];
    await page.goto('/');
    await says(page, ...expected);
    expect(hub.asked).toEqual([DEVICES]);
  });
}

test('the page says that the hub runs until it has an answer', async ({ page, hub }) => {
  const { answer, arrive } = late();
  hub.answers = [answer];
  await page.goto('/');
  await says(page, 'The hub is running.');
  arrive(200);
  await says(page, PAIRED);
});

// A link alone sends nothing, because every website can open one.
for (const [paired, seen, ...expected] of [
  [200, 200, PAIRED],
  [200, 401, `This browser did not keep the cookie of the hub. Allow cookies for this page first. ${HOW}`, COMMAND],
  [403, 401, `This code is wrong, too old or used already. ${HOW}`, COMMAND],
  [403, 200, PAIRED],
  [500, 401, `The hub reported an error (500) and did not pair this browser. ${HOW}`, COMMAND],
] as [Answer, Answer, ...string[]][]) {
  test(`the page uses a code only after a click: ${paired}, ${seen}`, async ({ page, hub }) => {
    const { answer, arrive } = late();
    hub.answers = [answer, seen];
    await page.goto('/#WDJBMJHT');
    await says(page, QUESTION, BUTTON);
    expect(hub.asked).toEqual([]);
    const places = await page.evaluate(() => history.length);
    // A second click would be a wrong guess.
    await page.getByRole('button').dblclick();
    await says(page, QUESTION);
    arrive(await paired);
    await says(page, ...expected);
    expect(hub.asked).toEqual([PAIR, DEVICES]);
    // The hub refuses another origin. With the mode "same-origin" WebKit sends "null".
    expect(hub.sent).toEqual({ type: 'application/json', origin: hub.address, body: '{"code":"WDJBMJHT"}' });
    // Without the cookie the hub would never know a paired browser again.
    expect(hub.cookie).toBe(paired === 200 ? COOKIE : undefined);
    // The code is no longer in the address, and the Back button does not bring it back.
    expect(page.url()).toBe(`${hub.address}/`);
    expect(await page.evaluate(() => history.length)).toBe(places);
  });
}

test('without an answer the code stays, so that a reload can use it', async ({ page, hub }) => {
  hub.answers = [null];
  await page.goto('/#WDJBMJHT');
  await page.getByRole('button').click();
  await says(page, ANSWERLESS);
  expect(page.url()).toBe(`${hub.address}/#WDJBMJHT`);
  await page.reload();
  await says(page, QUESTION, BUTTON);
  expect(hub.asked).toEqual([PAIR]);
});

test('the page asks again for each link in the same tab', async ({ page, hub }) => {
  hub.answers = [200, 200, 200];
  await page.goto('/');
  await says(page, PAIRED);
  for (const code of ['BBBBBBBB', 'CCCCCCCC', 'WDJBMJHT']) {
    await page.goto(`/#${code}`);
    await says(page, QUESTION, BUTTON);
  }
  expect(hub.asked).toEqual([DEVICES]);
  await page.getByRole('button').click();
  await says(page, PAIRED);
  expect(hub.asked).toEqual([DEVICES, PAIR, DEVICES]);
  expect(hub.sent!.body).toBe('{"code":"WDJBMJHT"}');
});

for (const [hash, status] of [['', 401], ['', null], ['#BBBBBBBB', 403], ['#BBBBBBBB', null]] as const) {
  test(`a late answer for the last link changes nothing: ${hash} ${status}`, async ({ page, hub }) => {
    const { answer, arrive } = late();
    hub.answers = [answer, 401];
    await page.goto(`/${hash}`);
    if (hash) await page.getByRole('button').click();
    await expect.poll(() => hub.asked).toHaveLength(1);
    await page.goto('/#WDJBMJHT');
    await says(page, QUESTION, BUTTON);
    // The page asks for the machines after the answer to a code.
    const last = status === null
      ? page.waitForEvent('requestfailed')
      : page.waitForResponse('**/devices');
    arrive(status);
    await last;
    // Time for the page to use the answer.
    await page.evaluate(() => new Promise((done) => { setTimeout(done, 100); }));
    await says(page, QUESTION, BUTTON);
    expect(page.url()).toBe(`${hub.address}/#WDJBMJHT`);
  });
}

test('no link can put the focus on the button', async ({ page, hub }) => {
  // With an ID it could, and the space bar would then be a click.
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION, BUTTON);
  await expect(page.locator('[id]')).toHaveCount(0);
  await page.keyboard.press('Space');
  await page.keyboard.press('Enter');
  await says(page, QUESTION, BUTTON);
  expect(hub.asked).toEqual([]);
});

test('the policy lets nobody turn text into HTML', async ({ page, faults }) => {
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION, BUTTON);
  const error = await page.evaluate(() => {
    try {
      document.querySelector('main')!.innerHTML = '<b>x</b>';
      return 'nothing';
    } catch (error) {
      return (error as Error).name;
    }
  });
  expect(error).toBe('TypeError');
  await expect.poll(() => faults.join()).toContain('blocked by require-trusted-types-for');
  faults.length = 0;
});

test('the page has its icon', async ({ page, hub }) => {
  hub.answers = [200];
  await page.goto('/');
  const icon = await page.request.get((await page.locator('link[rel=icon]').getAttribute('href'))!);
  expect([icon.status(), icon.headers()['content-type']]).toEqual([200, 'image/png']);
});

test('the page fits on a narrow phone, and a finger meets the button', async ({ page, hub }) => {
  hub.answers = [401];
  await page.setViewportSize({ width: 320, height: 600 });
  const width = () => page.evaluate(() => document.documentElement.scrollWidth);
  await page.goto('/');
  await says(page, `This browser is not paired. ${HOW}`, COMMAND);
  expect(await width()).toBe(320);
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION, BUTTON);
  expect(await width()).toBe(320);
  expect((await page.getByRole('button').boundingBox())!.height).toBeGreaterThanOrEqual(44);
});

test.describe('without JavaScript', () => {
  test.use({ javaScriptEnabled: false });
  test('the page says what it needs', async ({ page }) => {
    await page.goto('/');
    const body = page.locator('body');
    await expect(body).toHaveText('The hub is running. This page needs JavaScript.', { useInnerText: true });
  });
});
