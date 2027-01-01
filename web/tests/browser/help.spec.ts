// The explanation behind "?", and that it says what the page really has.
import type { Page } from '@playwright/test';
import { KEYS } from '../../src/keys.ts';
import { attic, desk, fleet, laptop, list, studio } from './answers.ts';
import { expect, test } from './fake.ts';
import { cardOf, LINE, misplaced, note, part, resize, show, small, TAB, total, WIDTHS } from './look.ts';

const three = () => fleet(
  list(studio(), ['python3', 6.1, 2.2], ['node', 2.2, 1.4]), list(desk(), ['model-server', 62.4, 5.2]), laptop());
const button = (page: Page) => page.locator('.keys').getByRole('button', { name: 'Explain: keys, signs and words' });
const isOpen = (page: Page) => expect(note(page)).toHaveAccessibleName('Keys, signs and words');
const group = (page: Page, name: string | RegExp) => note(page).getByRole('group', { name });
/** A finger has no keys, only the buttons. */
const keys = (page: Page) => group(page, /^(Keys|At the bottom)$/);
const isTouch = (page: Page) => page.evaluate(() => matchMedia('(pointer: coarse)').matches);
/** The keys that the explanation shows. */
const explained = (page: Page) => keys(page).locator('dt').evaluateAll((all) =>
  (all as HTMLElement[]).filter((one) => one.offsetParent).map((one) => one.innerText));
/** Everything that a key of the page can change. */
const state = (page: Page) => page.evaluate(() => [
  document.querySelector('.programs')!.textContent, document.querySelector('main')!.className,
  document.querySelector('.cap')!.textContent, String(!!document.querySelector('dialog')),
].join('|'));

test('? opens the explanation and closes it, and the focus stays where it was', async ({ page, hub }) => {
  await show(page, hub, three());
  await page.keyboard.press('?');
  await isOpen(page);
  await expect(note(page)).toBeFocused();
  await page.keyboard.press('?');
  await expect(note(page)).toHaveCount(0);
  await expect(button(page)).toBeFocused();

  const head = cardOf(page, 'Desk').locator('.head');
  await head.focus();
  for (const key of ['?', 'Escape']) {
    await page.keyboard.press('?');
    await isOpen(page);
    await page.keyboard.press(key);
    await expect(note(page)).toHaveCount(0);
    await expect(head).toBeFocused();
  }

  await button(page).click();
  await isOpen(page);
  await note(page).getByRole('button', { name: 'Close' }).click();
  await expect(note(page)).toHaveCount(0);
  await expect(button(page)).toBeFocused();
});

test('? does nothing behind another sheet and takes the place of a small note', async ({ page, hub }) => {
  await resize(page, 1000);
  await show(page, hub, three());
  await cardOf(page, 'Desk').locator('.head').click();
  await expect(note(page)).toHaveAccessibleName(/^Details/);
  await page.keyboard.press('?');
  await expect(note(page)).toHaveAccessibleName(/^Details/);
  await page.keyboard.press('Escape');

  const value = part(page, 'Desk', '.m.cpu');
  await value.click();
  await expect(note(page)).toHaveAccessibleName(/^CPU, Desk/);
  await page.keyboard.press('?');
  if (await isTouch(page)) return;
  await isOpen(page);
  await expect(note(page)).toHaveCount(1);
  expect(await note(page).evaluate((one) => one.matches(':modal'))).toBe(true);
  await page.keyboard.press('Escape');
  await expect(value).toBeFocused();
});

test('a question mark that somebody types opens nothing, and a page without machines has none', async ({ page, hub }) => {
  await show(page, hub, three());
  await page.evaluate(() => document.body.prepend(document.createElement('input')));
  await page.locator('input').focus();
  await page.keyboard.type('?');
  await expect(page.locator('input')).toHaveValue('?');
  await expect(note(page)).toHaveCount(0);
  hub.send(fleet());
  await expect(button(page)).toHaveCount(0);
  await page.locator('input').evaluate((one) => one.blur());
  await page.keyboard.press('?');
  await expect(note(page)).toHaveCount(0);
});

test('the explanation has every key of the page, and each of them does something', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  await expect(page.locator('.lay button')).toHaveCount(3);
  await page.keyboard.press('?');
  const all = (await explained(page)).join(' ').split(' ');
  // One that is in the page and not in here, or the other way round.
  const isFinger = await isTouch(page);
  const others = isFinger ? [] : ['Tab', 'Enter', 'Arrows', 'Esc'];
  await expect(group(page, isFinger ? 'At the bottom' : 'Keys')).toBeVisible();
  expect(all).toEqual([...KEYS, ...others]);
  await page.keyboard.press('Escape');
  const shortcuts = await page.locator('[aria-keyshortcuts]').evaluateAll((all) =>
    all.flatMap((one) => one.ariaKeyShortcuts!.split(' ')));
  expect(new Set(shortcuts)).toEqual(new Set(KEYS));
  await page.keyboard.press('2');
  // On a phone no key does anything behind the list of the themes.
  for (const key of ['s', 'm', 'c', 'h', '1', '2', '3', 't', 'Escape', '?']) {
    const before = await state(page);
    await page.keyboard.press(key);
    await expect.poll(() => state(page), key).not.toBe(before);
  }
  await page.keyboard.press('Escape');
  // No other key does anything.
  const before = await state(page);
  for (const key of 'abdefgijklnopqruvwxyz04567890-=/.,') await page.keyboard.press(key);
  expect(await state(page)).toBe(before);
});

test('the explanation has only the keys that are there now', async ({ page, hub }) => {
  await resize(page, 390);
  await show(page, hub, three());
  await button(page).click();
  expect((await explained(page)).filter((key) => key.length === 1)).toEqual(['s', 'm', 'c', 'h', 't', '?']);
  await expect(keys(page)).not.toContainText('Columns');
  await show(page, hub, fleet(desk()));
  await button(page).click();
  expect((await explained(page)).filter((key) => key.length === 1)).toEqual(['c', 't', '?']);
  // Without a program and a tab the arrows do nothing.
  await expect(keys(page).getByText('Arrows')).toHaveCount(0);
  await show(page, hub, fleet(list(desk(), ['model-server', 62.4, 5.2], ['node', 5.2, .4])));
  await button(page).click();
  await expect(keys(page).getByText('Arrows')).toHaveCount(1);
});

test('the key for the next button is the one of this browser', async ({ page, hub, browserName }) => {
  await show(page, hub, three());
  await button(page).click();
  const about = await keys(page).locator('dt:has-text("Tab") + dd').textContent();
  expect(about).toBe('Go on to the next button. In Safari: Option+Tab');
  await page.keyboard.press('Escape');
  const head = cardOf(page, 'Studio').locator('.head');
  const isFocused = () => head.evaluate((one) => one === document.activeElement);
  for (let step = 0; step < 40 && !await isFocused(); step += 1) {
    await page.keyboard.press(browserName === 'webkit' ? TAB : 'Tab');
  }
  await expect(head).toBeFocused();
});

test('the explanation has the sign and the word of each state', async ({ page, hub }) => {
  // After a start of the hub it has no reading of this one yet.
  const den = desk('Den', (device) => { device.state = 'stale'; device.metrics = {}; device.gpus = []; });
  const garage = desk('Garage', (device) => { device.state = 'stale'; });
  await show(page, hub, fleet(studio(), garage, laptop(), attic(), den));
  await expect(cardOf(page, 'Den')).toContainText('waiting');
  const shown = await page.locator('.card .on').evaluateAll((all) =>
    all.map((one) => [one.querySelector('svg')!.innerHTML, one.textContent!.trim().split(' ')[0]]));
  await button(page).click();
  const signs = await group(page, 'Signs and colors').locator('dt:has(.sign)').evaluateAll((all) =>
    all.map((one) => [one.querySelector('svg')!.innerHTML, one.textContent!.trim()]));
  for (const one of shown) expect(signs).toContainEqual(one);
});

test('what the explanation says', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  await page.keyboard.press('?');
  const all = (name: string | RegExp) => group(page, name).locator('dt, dd');
  await expect(all(/^(Keys|At the bottom)$/)).toHaveText([
    's', 'Sort programs by CPU, memory, name',
    'm', 'Programs of all machines, or of one',
    'c', 'Graphs of CPU and GPU, or of watts',
    'h', 'Hide or show the names of programs and models',
    '1 2 3', 'How many columns the cards have',
    't', 'Other colors for this page',
    '?', 'This explanation',
    'Tab', 'Go on to the next button. In Safari: Option+Tab',
    'Enter', 'Open what has the frame',
    'Arrows', 'Go through the programs and the tabs',
    'Esc', 'Close a note',
  ]);
  // The hub calls a machine stale after 5 s and offline after 60 s.
  await expect(all('Signs and colors')).toHaveText([
    'online', 'Sends readings',
    'waiting', 'No reading since the hub started',
    'stale', 'Silent for over 5 s',
    'offline', 'Silent for over a minute',
    'paused', 'Its agent is paused',
    'not known', 'The hub does not answer',
    'alert', 'Something to look at. A frame in this color: an alert',
    '23%pale', 'An old value: its machine, its server or the hub is silent',
    '—dash', 'No value, and never a 0',
    '3+plus', 'At least so many. The rest is not known',
    'est.estimate', 'The real one can differ',
    'bar', 'Full part: this value. Dots: the rest',
    'gap', 'No reading for over 5 s',
  ]);
  await expect(all('Words')).toHaveText([
    'CPU, GPU', 'The processor, and the chip for graphics and AI: how busy they are.',
    'RAM, VRAM', 'The memory of the computer, and the separate memory of a graphics card.',
    'Swap, page file', 'What a Mac or Windows has moved from the RAM to the disk.',
    'Thermal state', 'How hot a Mac is, as macOS says it: normal, warm, hot or very hot.',
    'Memory pressure', 'How short of memory a Mac is, as macOS says it: normal, raised or high.',
    'W, kWh', 'Watts are what is used now, and kWh add up: 100 W for 10 hours are 1 kWh.',
    'Model server', 'A program that runs AI models, such as Ollama or LM Studio. With LM Link, LM Studio also lists '
      + 'models of linked computers.',
    'Loaded, on disk', 'A loaded model is in the memory and can answer at once. On disk are all that are stored, '
      + 'also the loaded ones.',
    'Stream', 'One answer that a model writes right now.',
    'Decode', 'How fast the models write, in tokens a second (tok/s). A token is a piece of a word.',
    'Context', 'The most text that a model can take into account at once, in tokens. 32.8K are about 32,800.',
    'Alert', 'A desktop is silent, a Mac is hot or short of memory, or a model server that you added does not answer. '
      + 'It ends when that is over.',
  ]);
});

test('the explanation fits at every width, and needs no scrolling in a high window', async ({ page, hub }) => {
  await show(page, hub, three());
  await total(page, 'power').scrollIntoViewIfNeeded();
  await page.keyboard.press('?');
  await isOpen(page);
  for (const width of WIDTHS) {
    // With the words about models it scrolls in a lower window. It needs 1,032 px in Chromium if it is 951 px wide, and
    // one more line of 20 px has room, because not every Mac breaks the lines at the same words.
    await page.setViewportSize({ width, height: 1_070 });
    await expect(keys(page).getByText('How many columns the cards have')).toHaveCount(width < 814 ? 0 : 1);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
    // Two frames beside each other only where both have the room for their lines.
    if (width >= 389) {
      const broken = await group(page, 'Signs and colors').locator('dd').evaluateAll((all) =>
        all.filter((one) => one.textContent!.length < 25 && one.getBoundingClientRect().height > 30)
          .map((one) => one.textContent));
      expect(broken, `${width} px`).toEqual([]);
    }
    const hidden = await note(page).evaluate((one) => [one.scrollWidth - one.clientWidth, one.scrollHeight - one.clientHeight]);
    expect(hidden[0], `${width} px`).toBe(0);
    if (width >= 951 && !await isTouch(page)) expect(hidden[1], `${width} px`).toBe(0);
  }
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });
  test('the six buttons fit into the bar of the narrowest phone', async ({ page, hub }) => {
    await show(page, hub, three());
    for (const names of ['Hide', 'Show']) {
      for (const width of WIDTHS.filter((width) => width < 814)) {
        await resize(page, width);
        await expect(page.locator('.keys button'))
          .toHaveText(['s Sort', 'm Machine', 'c Chart', `h ${names}`, 't Theme', '?'], LINE);
        expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
        const all = await page.locator('.keys button').evaluateAll((all) =>
          all.map((one) => one.getBoundingClientRect().toJSON()));
        expect(all[0]!.left).toBeGreaterThanOrEqual(0);
        expect(all.at(-1)!.right).toBeLessThanOrEqual(width);
        for (const [index, { height, width: own, left }] of all.entries()) {
          expect([height, own >= 44], `button ${index} at ${width} px`).toEqual([52, true]);
          if (index > 0) expect(left).toBeGreaterThanOrEqual(all[index - 1]!.right);
        }
      }
      await page.keyboard.press('h');
    }
    await resize(page, 390);
    expect(await page.locator('.keys button:visible').evaluateAll(small)).toEqual([]);
  });
});
