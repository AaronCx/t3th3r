import type { Page } from '@playwright/test';
import { desk, fleet } from './answers.ts';
import { type Answer, COOKIE, expect, hide, test } from './fake.ts';

const DEVICES = 'GET /t3th3r/v1/devices';
const STREAM = 'GET /t3th3r/v1/stream';
const PAIR = 'POST /t3th3r/v1/pair/viewer';
const HOW = 'Run this command on the computer with the hub. It prints a link. Open that link in this browser:';
const COMMAND = 't3th3r hub pair --viewer';
const BUTTON = 'Pair this browser';
const QUESTION = 'Pair this browser with the hub? '
  + 'It can then read the names, the hardware, the newest readings and the last 7 days of all your machines, '
  + 'the names of the programs that use the most there, and your price of electricity.';
const ANSWERLESS = 'The hub does not answer. Check that it runs and that Tailscale is on. Then reload this page.';

/** The whole text of the page, with the button. */
async function says(page: Page, ...parts: string[]) {
  await expect(page.getByRole('main')).toHaveText(parts.join(' '), { useInnerText: true });
}

/** The page of a paired browser. */
async function showsMachines(page: Page) {
  await expect(page.getByRole('article')).toHaveCount(1);
  await expect(page.locator('.state')).toContainText('Live');
}

/** An answer that waits until the test calls `arrive`. */
function late() {
  let arrive!: (status: number | null) => void;
  return { answer: new Promise<number | null>((done) => { arrive = done; }), arrive };
}

test('without a code the page only looks', async ({ page, hub }) => {
  const { answer, arrive } = late();
  hub.answers = [answer];
  await page.goto('/');
  await says(page, 'Waiting for the first readings of the hub.');
  arrive(401);
  await says(page, `This browser is not paired. ${HOW}`, COMMAND);
  expect(hub.asked).toEqual([DEVICES]);
});

test('a paired browser sees its machines at once', async ({ page, hub }) => {
  hub.devices = fleet(desk());
  await page.goto('/');
  await showsMachines(page);
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM]);
});

// A link alone sends nothing, because every website can open one.
for (const [paired, seen, ...expected] of [
  [200, 200],
  [200, 401, `This browser did not keep the cookie of the hub. Allow cookies for this page first. ${HOW}`, COMMAND],
  [403, 401, `This code is wrong, too old or used already. ${HOW}`, COMMAND],
  // The code was wrong, but this browser was paired already.
  [403, 200],
  [200, 500, 'The hub reported an error (500). Reload this page to try again.'],
  [200, null, ANSWERLESS],
  [500, 401, `The hub reported an error (500) and did not pair this browser. ${HOW}`, COMMAND],
] as [Answer, Answer, ...string[]][]) {
  test(`the page uses a code only after a click: ${paired}, ${seen}`, async ({ page, hub }) => {
    const { answer, arrive } = late();
    hub.answers = [answer, seen];
    hub.devices = fleet(desk());
    await page.goto('/#WDJBMJHT');
    await says(page, QUESTION, BUTTON);
    expect(hub.asked).toEqual([]);
    const places = await page.evaluate(() => history.length);
    // A second click would be a wrong guess.
    await page.getByRole('button').dblclick();
    await says(page, QUESTION);
    arrive(await paired);
    if (expected.length > 0) await says(page, ...expected);
    else await showsMachines(page);
    await expect.poll(() => hub.asked).toEqual([PAIR, DEVICES, ...(expected.length > 0 ? [] : [DEVICES, STREAM])]);
    // The hub refuses another origin. With the mode "same-origin" WebKit sends "null".
    expect(hub.sent).toEqual({ type: 'application/json', origin: hub.address, body: '{"code":"WDJBMJHT"}' });
    // Without the cookie the hub would never know a paired browser again.
    expect(hub.cookie).toBe(paired === 200 ? COOKIE : undefined);
    // The code is no longer in the address, and the Back button does not bring it back.
    expect(page.url()).toBe(`${hub.address}/`);
    expect(await page.evaluate(() => history.length)).toBe(places);
  });
}

for (const [paired, start] of [[200, 'This browser did not keep the cookie'], [403, 'This code is wrong']] as const) {
  test(`the answer to a code stays when somebody looks at another page: ${paired}`, async ({ page, hub }) => {
    hub.answers = [paired, 401];
    await page.goto('/#WDJBMJHT');
    await page.getByRole('button').click();
    await expect(page.getByRole('main')).toContainText(start);
    await hide(page, true);
    await expect(page.getByRole('main')).toContainText(start);
    await hide(page, false);
    // Time for the page to ask something.
    await page.evaluate(() => new Promise((done) => { setTimeout(done, 100); }));
    await expect(page.getByRole('main')).toContainText(start);
    expect(hub.asked).toEqual([PAIR, DEVICES]);
  });
}

test('a browser that has paired sees no question any more, also while the hub is slow', async ({ page, hub }) => {
  const { answer, arrive } = late();
  hub.answers = [401, 200, 200, answer];
  await page.goto('/');
  await says(page, `This browser is not paired. ${HOW}`, COMMAND);
  await page.goto('/#WDJBMJHT');
  await page.getByRole('button').click();
  await expect.poll(() => hub.asked).toHaveLength(4);
  await says(page, 'Waiting for the first readings of the hub.');
  arrive(200);
  await expect(page.locator('.state')).toContainText('Live');
});

test('a page that pairs while nobody sees it opens no stream', async ({ page, hub }) => {
  const { answer, arrive } = late();
  hub.answers = [answer];
  await page.goto('/#WDJBMJHT');
  await page.getByRole('button').click();
  await hide(page, true);
  arrive(200);
  await says(page, 'Waiting for the first readings of the hub.');
  await page.evaluate(() => new Promise((done) => { setTimeout(done, 100); }));
  expect(hub.asked).toEqual([PAIR, DEVICES]);
  await hide(page, false);
  await expect.poll(() => hub.streams).toBe(1);
});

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
  hub.devices = fleet(desk());
  await page.goto('/');
  await showsMachines(page);
  for (const code of ['BBBBBBBB', 'CCCCCCCC', 'WDJBMJHT']) {
    await page.goto(`/#${code}`);
    await says(page, QUESTION, BUTTON);
  }
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM]);
  await expect.poll(() => hub.streams).toBe(0);
  await page.getByRole('button').click();
  await showsMachines(page);
  await expect.poll(() => hub.asked).toEqual([DEVICES, STREAM, PAIR, DEVICES, DEVICES, STREAM]);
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
    // The page asks for the machines after the answer to a code. Without one it has given up its question.
    const last = hash === '' ? null : status === null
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
