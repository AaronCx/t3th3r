import type { Page } from '@playwright/test';
import { desk, fleet } from './answers.ts';
import { type Answer, COOKIE, type Fake, expect, hide, test } from './fake.ts';
import { misplaced, resize, seconds, small, style, TAB, WIDTHS } from './look.ts';

const DEVICES = 'GET /t3th3r/v1/devices';
const STREAM = 'GET /t3th3r/v1/stream';
const PAIR = 'POST /t3th3r/v1/pair/viewer';
const FIELD = [
  'This browser is not paired', 'Open the link of the hub here, or type its code:', '____-____',
  '8 letters. Small letters and no dash are fine too.', 'Pair this browser',
  'On the computer with the hub, run this command. It prints a code and a link. The code works once, within 10 minutes.',
  't3th3r hub pair --viewer',
];
const REFUSED = [
  FIELD[0], 'The hub refused that code. It was wrong, older than 10 minutes or used already.', 'Type another code:',
  '____-____', 'After five wrong codes the hub cancels all open ones. A code for a machine does not work here.',
  ...FIELD.slice(4),
];
/** After an error, or if the browser keeps no cookie. */
const HOW = 'Run this command on the computer with the hub. It prints a link. Open that link in this browser:';
const COMMAND = 't3th3r hub pair --viewer';
const BUTTON = 'Pair this browser';
/** What the button says while the page waits for the hub. */
const ASKING = 'Asking the hub…';
const question = (button: string) => 'Pair this browser with the hub? '
  + 'It can then read the names, the hardware, the newest readings and the last 7 days of all your machines, '
  + 'the names of the programs that use the most there and of the models that are loaded there, '
  + 'and your price of electricity. It cannot change anything. '
  + `${button} The browser keeps a cookie for 400 days. It counts only for this address. `
  + 'To take it away: t3th3r hub revoke NAME.';
const QUESTION = question(BUTTON);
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
  await says(page, ...FIELD);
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
  [403, 401, ...REFUSED],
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
    await says(page, QUESTION);
    expect(hub.asked).toEqual([]);
    const places = await page.evaluate(() => history.length);
    // A second click would be a wrong guess.
    await page.getByRole('button').dblclick();
    await says(page, question(ASKING));
    await expect(page.getByRole('button')).toBeDisabled();
    arrive(await paired);
    if (expected.length > 0) {
      await says(page, ...expected);
      // The button is gone. Without the focus, nobody who cannot see the page would hear the answer.
      await expect(expected[0] === REFUSED[0] ? field(page) : page.getByRole('heading')).toBeFocused();
    } else {
      await showsMachines(page);
    }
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

for (const [paired, start] of [[200, 'This browser did not keep the cookie'], [403, REFUSED[1]]] as const) {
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
  await says(page, ...FIELD);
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
  await says(page, QUESTION);
  expect(hub.asked).toEqual([PAIR]);
});

test('the page asks again for each link in the same tab', async ({ page, hub }) => {
  hub.devices = fleet(desk());
  await page.goto('/');
  await showsMachines(page);
  for (const code of ['BBBBBBBB', 'CCCCCCCC', 'WDJBMJHT']) {
    await page.goto(`/#${code}`);
    await says(page, QUESTION);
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
    await says(page, QUESTION);
    // The page asks for the machines after the answer to a code. Without one it has given up its question.
    const last = hash === '' ? null : status === null
      ? page.waitForEvent('requestfailed')
      : page.waitForResponse('**/devices');
    arrive(status);
    await last;
    // Time for the page to use the answer.
    await page.evaluate(() => new Promise((done) => { setTimeout(done, 100); }));
    await says(page, QUESTION);
    expect(page.url()).toBe(`${hub.address}/#WDJBMJHT`);
  });
}

const field = (page: Page) => page.getByRole('textbox');
const pair = (page: Page) => page.getByRole('button', { name: BUTTON });
const asking = (page: Page) => page.getByRole('button', { name: ASKING });

/** Opens the page of a browser that is not paired. */
async function open(page: Page, hub: Fake) {
  hub.answers = [401];
  await page.goto('/');
  await says(page, ...FIELD);
}

for (const way of ['a click', 'Enter', 'the keyboard alone']) {
  test(`somebody can type the code instead of the link: ${way}`, async ({ page, hub }) => {
    const said: string[] = [];
    page.on('console', (message) => { said.push(message.text()); });
    hub.devices = fleet(desk());
    await open(page, hub);
    const places = await page.evaluate(() => history.length);
    if (way === 'the keyboard alone') await page.keyboard.press(TAB);
    else await field(page).click();
    await expect(field(page)).toBeFocused();
    await expect(pair(page)).toBeDisabled();
    // Each step as it stands in the field, with what is still missing.
    const steps = ['W___-____', 'WD__-____', 'WDJ_-____', 'WDJB-____', 'WDJB-____', 'WDJB-M___', 'WDJB-MJ__', 'WDJB-MJH_'];
    for (const [index, letter] of [...'wdjb mjh'].entries()) {
      await page.keyboard.type(letter);
      const typed = await field(page).inputValue();
      expect(typed + await page.locator('.rest').innerText()).toBe(steps[index]);
      await expect(pair(page)).toBeDisabled();
      // Without all letters nothing happens.
      await page.keyboard.press('Enter');
    }
    await page.keyboard.type('t');
    await expect(field(page)).toHaveValue('WDJB-MJHT');
    await expect(pair(page)).toBeEnabled();
    // The page never sends a code by itself.
    expect(hub.asked).toEqual([DEVICES]);

    const { answer, arrive } = late();
    hub.answers = [answer];
    if (way === 'a click') await pair(page).dblclick();
    if (way === 'Enter') {
      await page.keyboard.press('Enter');
      await page.keyboard.press('Enter');
    }
    if (way === 'the keyboard alone') {
      await page.keyboard.press(TAB);
      await expect(pair(page)).toBeFocused();
      await page.keyboard.press('Enter');
      await page.keyboard.press('Enter');
    }
    await expect.poll(() => hub.asked).toEqual([DEVICES, PAIR]);
    await expect(asking(page)).toBeDisabled();
    // What somebody types now would be lost.
    await expect(field(page)).not.toBeEditable();
    arrive(200);
    await showsMachines(page);
    await expect.poll(() => hub.asked).toEqual([DEVICES, PAIR, DEVICES, DEVICES, STREAM]);
    expect(hub.sent).toEqual({ type: 'application/json', origin: hub.address, body: '{"code":"WDJBMJHT"}' });
    expect(hub.cookie).toBe(COOKIE);

    // The code is as secret as one in a link.
    expect(page.url()).toBe(`${hub.address}/`);
    expect(await page.evaluate(() => history.length)).toBe(places);
    const kept = await page.evaluate(() =>
      JSON.stringify([{ ...localStorage }, { ...sessionStorage }, history.state, document.title]));
    expect(`${kept} ${said.join(' ')}`).not.toMatch(/WDJB|MJHT/i);
  });
}

test('a refused code goes away, and the next one needs all letters and a click again', async ({ page, hub }) => {
  hub.devices = fleet(desk());
  await open(page, hub);
  await field(page).fill('BBBB-BBBB');
  hub.answers = [403, 401];
  await pair(page).click();
  await says(page, ...REFUSED);
  await expect(page.getByRole('alert')).toHaveText(REFUSED[1]);
  await expect(field(page)).toHaveValue('');
  await expect(field(page)).toBeFocused();
  await expect(pair(page)).toBeDisabled();
  await page.keyboard.press('Enter');
  expect(hub.asked).toEqual([DEVICES, PAIR, DEVICES]);
  // The page takes the focus only after something that somebody did in it.
  await page.keyboard.type('WDJBMJHT');
  hub.answers = [200];
  await page.keyboard.press('Enter');
  await showsMachines(page);
  expect(hub.sent!.body).toBe('{"code":"WDJBMJHT"}');
});

test('a letter that no code has is named before anybody sends it, and nothing moves', async ({ page, hub }) => {
  await open(page, hub);
  const named = (sign: string) => `No code has “${sign}”: no digits, no A, E, I, O, U, Y.`;
  const place = async () => (await pair(page).boundingBox())!.y;
  const look = async (hint: string) => {
    const before = await place();
    for (const [text, wrong, sign] of [['wdja', 'WDJA', 'A'], ['WDJB-MJH0', 'WDJB-MJH0', '0'], ['wo0', 'WO0', 'O']]) {
      await field(page).fill(text);
      await expect(field(page)).toHaveValue(wrong);
      await expect(page.getByText(named(sign))).toBeVisible();
      await expect(page.getByText(hint)).toBeHidden();
      await expect(field(page)).toHaveAttribute('aria-invalid', 'true');
      await expect(field(page)).toHaveAccessibleDescription(named(sign));
      await expect(pair(page)).toBeDisabled();
      await field(page).press('Enter');
      expect(await place()).toBe(before);
    }
    await field(page).fill('WDJB');
    await expect(page.getByText('No code has')).toHaveCount(0);
    await expect(field(page)).toHaveAccessibleDescription(hint);
    await expect(field(page)).toHaveAttribute('aria-invalid', 'false');
    expect(await place()).toBe(before);
  };
  for (const width of WIDTHS) {
    await resize(page, width);
    await look(FIELD[3]);
  }
  expect(hub.asked).toEqual([DEVICES]);
  hub.answers = [403, 401];
  await field(page).fill('BBBBBBBB');
  await field(page).press('Enter');
  await says(page, ...REFUSED);
  // Another hint, with more lines.
  for (const width of WIDTHS) {
    await resize(page, width);
    await look(REFUSED[4]);
  }
  expect(hub.asked).toEqual([DEVICES, PAIR, DEVICES]);
});

test('a letter goes in and out where the cursor is', async ({ page, hub }) => {
  await open(page, hub);
  await field(page).fill('wdjmjht');
  await expect(field(page)).toHaveValue('WDJM-JHT');
  const cursor = (to?: number) => field(page).evaluate((one: HTMLInputElement, to) => {
    if (to !== undefined) one.setSelectionRange(to, to);
    return one.selectionStart;
  }, to);
  await cursor(3);
  await page.keyboard.type('b');
  await expect(field(page)).toHaveValue('WDJB-MJHT');
  expect(await cursor()).toBe(4);
  await page.keyboard.press('Backspace');
  await expect(field(page)).toHaveValue('WDJM-JHT');
  expect(await cursor()).toBe(3);
  // Over the dash.
  await cursor(5);
  await page.keyboard.press('Backspace');
  await page.keyboard.press('Backspace');
  await expect(field(page)).toHaveValue('WDJJ-HT');
  await cursor(7);
  await page.keyboard.type(' x-z ');
  await expect(field(page)).toHaveValue('WDJJ-HTXZ');
});

test('somebody can paste the link into the field, and the page still waits for a click', async ({ page, hub }) => {
  await open(page, hub);
  for (const text of ['http://100.64.0.1:7433/#WDJBMJHT', 'Code: WDJB-MJHT (for one browser, valid for 10 minutes)']) {
    await field(page).fill(text);
    await expect(field(page)).toHaveValue('WDJB-MJHT');
    await expect(pair(page)).toBeEnabled();
  }
  // There is no place for a ninth letter.
  await page.keyboard.type('x');
  await expect(field(page)).toHaveValue('WDJB-MJHT');
  await expect(pair(page)).toBeEnabled();
  expect(hub.asked).toEqual([DEVICES]);
});

for (const way of ['the word ends', 'a click']) {
  // Many keyboards of phones keep all letters open until the word ends.
  test(`a keyboard that composes a word fills the code too: ${way}`, async ({ page, hub, browserName }) => {
    test.skip(browserName !== 'chromium', 'Only Chromium can play such a keyboard.');
    hub.devices = fleet(desk());
    await open(page, hub);
    await field(page).click();
    const keyboard = await page.context().newCDPSession(page);
    const compose = (text: string) => keyboard.send('Input.imeSetComposition',
      { text, selectionStart: text.length, selectionEnd: text.length });
    for (const text of ['w', 'wd', 'wdj', 'wdj0']) await compose(text);
    await expect(page.getByText('No code has “0”')).toBeVisible();
    for (const text of ['wdj', 'wdjb', 'wdjbm']) await compose(text);
    await expect(page.locator('.rest')).toHaveText('___');
    for (const text of ['wdjbmj', 'wdjbmjh']) await compose(text);
    await expect(pair(page)).toBeDisabled();
    await compose('wdjbmjht');
    // If the page wrote into the field now, the keyboard would add its word once more.
    await expect(field(page)).toHaveValue('wdjbmjht');
    await expect(page.locator('.rest')).toHaveText('');
    await expect(pair(page)).toBeEnabled();
    if (way === 'a click') {
      await pair(page).click();
    } else {
      await keyboard.send('Input.insertText', { text: 'wdjbmjht' });
      await expect(field(page)).toHaveValue('WDJB-MJHT');
      await page.keyboard.press('Enter');
    }
    await showsMachines(page);
    expect(hub.asked.filter((one) => one === PAIR)).toHaveLength(1);
    expect(hub.sent!.body).toBe('{"code":"WDJBMJHT"}');
  });
}

test('the keyboard of a phone changes nothing in a code and suggests nothing', async ({ page, hub }) => {
  await open(page, hub);
  const all = { autocomplete: 'off', autocorrect: 'off', autocapitalize: 'off', spellcheck: 'false', enterkeyhint: 'go' };
  for (const [name, value] of Object.entries(all)) await expect(field(page)).toHaveAttribute(name, value);
  // A browser can offer again what stands in a field with a name.
  for (const name of ['name', 'id']) expect(await field(page).getAttribute(name)).toBeNull();
  // Below 16 px an iPhone makes the page larger.
  expect(parseFloat(await style(field(page), 'font-size'))).toBeGreaterThanOrEqual(16);
});

for (const [name, ...before] of [['the code'], ['the machines after it', 200]] as [string, ...number[]][]) {
  test(`without an answer the page says so after 10 s, also for a typed code: ${name}`, async ({ page, hub }) => {
    await page.clock.install();
    await open(page, hub);
    await field(page).fill('WDJBMJHT');
    hub.answers = [...before, new Promise(() => {})];
    await field(page).press('Enter');
    const asked = [DEVICES, PAIR, ...before.map(() => DEVICES)];
    await expect.poll(() => hub.asked).toEqual(asked);
    await seconds(page, 9);
    await expect(asking(page)).toBeDisabled();
    await seconds(page, 1);
    await says(page, ANSWERLESS);
    await expect(page.getByRole('heading')).toBeFocused();
    await seconds(page, 60);
    // Never twice, and it is nowhere any more.
    expect(hub.asked).toEqual(asked);
    expect(page.url()).toBe(`${hub.address}/`);
  });
}

test('a link that somebody opens comes before a typed code', async ({ page, hub }) => {
  await open(page, hub);
  await field(page).fill('BBBBBBBB');
  const { answer, arrive } = late();
  hub.answers = [answer, 401];
  await pair(page).click();
  await expect.poll(() => hub.asked).toEqual([DEVICES, PAIR]);
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION);
  await expect(pair(page)).toBeEnabled();
  const last = page.waitForResponse('**/devices');
  arrive(403);
  await last;
  await page.evaluate(() => new Promise((done) => { setTimeout(done, 100); }));
  await says(page, QUESTION);
  expect(page.url()).toBe(`${hub.address}/#WDJBMJHT`);
});

test('nothing overlaps on the pairing page at any width', async ({ page, hub }) => {
  const fits = async (name: string) => {
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.evaluate(misplaced), `${name}, ${width} px`).toEqual([]);
    }
  };
  await open(page, hub);
  await fits('empty');
  await field(page).fill('WDJBMJH1');
  await fits('wrong letter');
  await field(page).fill('BBBBBBBB');
  hub.answers = [403, 401];
  await pair(page).click();
  await says(page, ...REFUSED);
  await fits('refused');
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION);
  await fits('link');
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });
  test('the field and the button are large enough', async ({ page, hub }) => {
    await open(page, hub);
    await field(page).fill('WDJBMJHT');
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.locator('input, button').evaluateAll(small), `${width} px`).toEqual([]);
    }
  });
});

test('no link can put the focus on the button', async ({ page, hub }) => {
  // With an ID it could, and the space bar would then be a click.
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION);
  await expect(page.locator('[id]')).toHaveCount(0);
  await page.keyboard.press('Space');
  await page.keyboard.press('Enter');
  await says(page, QUESTION);
  expect(hub.asked).toEqual([]);
});

test('the policy lets nobody turn text into HTML', async ({ page, faults }) => {
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION);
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
  await says(page, ...FIELD);
  expect(await width()).toBe(320);
  await page.goto('/#WDJBMJHT');
  await says(page, QUESTION);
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
