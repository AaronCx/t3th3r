// The list of the color themes: how somebody chooses one, that it stays, and that every word can be read in all of them.
import type { Page } from '@playwright/test';
import { SCHEMES } from '../../src/schemes.ts';
import { alert, desk, fleet, laptop, list, studio } from './answers.ts';
import { expect, test } from './fake.ts';
import { cards, chip, misplaced, note, resize, seconds, show, showWithClock, small, WIDTHS } from './look.ts';

const three = () => alert(fleet(
  list(studio(), ['python3', 6.1, 2.2], ['node', 2.2, 1.4]), list(desk(), ['model-server', 62.4, 5.2]), laptop(),
), 'Studio');
const themes = (page: Page) => note(page).locator('.theme');
const theme = (page: Page, name: string) => note(page).getByRole('button', { name, exact: true });
const back = (page: Page) => note(page).getByRole('button', { name: /^Back to/ });
const button = (page: Page, key: string) => page.locator(`.keys [aria-keyshortcuts="${key}"]`);
/** The longer way to the list. */
async function openFromMenu(page: Page) {
  await page.locator('.mode').click();
  await note(page).getByRole('button', { name: 'Color theme' }).click();
}
/** The theme and the ground of the page. */
const now = (page: Page) => page.evaluate(() => {
  const { documentElement: one } = document;
  return [one.className, getComputedStyle(one).backgroundColor];
});
/** What the browser has kept before the page opens. */
const keep = (page: Page, scheme: string) =>
  page.addInitScript((scheme) => { localStorage.t3th3r ??= JSON.stringify({ scheme }); }, scheme);

const FIRST = ['', 'rgb(12, 14, 18)'];
const SOFT = ['soft', 'rgb(16, 16, 16)'];
const PAPER = ['flexoki-light', 'rgb(242, 240, 229)'];

test('the keys go through the themes, Esc brings the old one back and Enter keeps the new one', async ({ page, hub }) => {
  await show(page, hub, three());
  await page.keyboard.press('t');
  await expect(note(page)).toHaveAccessibleName('Color theme');
  await expect(themes(page)).toHaveText(SCHEMES.map(([, name]) => name));
  await expect(theme(page, 'T3TH3R')).toBeFocused();
  const top = await page.evaluate(() => scrollY);
  await page.keyboard.press('ArrowDown');
  expect(await now(page)).toEqual(SOFT);
  await page.keyboard.press('t');
  await expect(theme(page, 'Dark Modern')).toBeFocused();
  await expect(theme(page, 'Dark Modern')).toHaveAttribute('aria-pressed', 'true');
  await page.keyboard.press('End');
  expect(await now(page)).toEqual(PAPER);
  expect(await page.evaluate(() => scrollY), 'the page stays where it is').toBe(top);
  await page.keyboard.press('t');
  expect(await now(page), 'the first one comes after the last one').toEqual(FIRST);
  await page.keyboard.press('t');
  await page.keyboard.press('Escape');
  await expect(note(page)).toHaveCount(0);
  expect(await now(page)).toEqual(FIRST);

  await page.keyboard.press('t');
  await page.keyboard.press('End');
  await page.keyboard.press('Enter');
  await expect(note(page)).toHaveCount(0);
  await page.reload();
  await expect(cards(page)).toHaveCount(3);
  expect(await now(page)).toEqual(PAPER);
});

test('the menu leads to the list, and closing it keeps the choice', async ({ page, hub }) => {
  await show(page, hub, three());
  const row = note(page).getByRole('button', { name: 'Color theme' });
  await page.locator('.mode').click();
  await expect(row).toContainText('T3TH3R');
  await row.click();
  await expect(themes(page)).toHaveCount(12);
  await expect(back(page)).toHaveCount(0);
  await theme(page, 'Soft').click();
  expect(await now(page)).toEqual(SOFT);
  await back(page).click();
  expect(await now(page)).toEqual(FIRST);
  await expect(theme(page, 'T3TH3R')).toBeFocused();
  await theme(page, 'Soft').click();
  await note(page).getByRole('button', { name: 'Close' }).click();
  await expect(note(page)).toHaveCount(0);
  expect(await now(page)).toEqual(SOFT);
  // The way back is the one to the theme from before this list.
  await page.locator('.mode').click();
  await expect(row).toContainText('Soft');
  await row.click();
  await theme(page, 'Flexoki Light').click();
  await expect(back(page)).toHaveText('Back to Soft');
});

test('a frame shows where the keyboard is, and nothing after a click', async ({ page, hub }) => {
  await show(page, hub, three());
  const frame = (name: string) => theme(page, name).evaluate((one) => one.matches(':focus-visible'));
  for (const open of [() => button(page, 't').click(), () => openFromMenu(page)]) {
    await open();
    await expect(theme(page, 'T3TH3R')).toBeFocused();
    expect(await frame('T3TH3R'), 'opened').toBe(false);
    // WebKit on a Mac gives a button no focus at a click, so the page has to.
    await theme(page, 'Lime').click();
    await expect(theme(page, 'Lime')).toBeFocused();
    expect(await frame('Lime'), 'chosen').toBe(false);
    await page.keyboard.press('ArrowDown');
    await expect(theme(page, 'Light Modern')).toBeFocused();
    expect(await frame('Light Modern'), 'an arrow').toBe(true);
    await back(page).click();
    await expect(theme(page, 'T3TH3R')).toBeFocused();
    expect(await frame('T3TH3R'), 'back').toBe(false);
    await page.keyboard.press('Escape');
    await expect(note(page)).toHaveCount(0);
  }
  await page.keyboard.press('t');
  await expect(theme(page, 'T3TH3R')).toBeFocused();
  expect(await frame('T3TH3R'), 'the key').toBe(true);
});

test('Enter also keeps a theme that somebody has clicked', async ({ page, hub }) => {
  await show(page, hub, three());
  await page.keyboard.press('t');
  await theme(page, 'Soft').click();
  await page.keyboard.press('Enter');
  await expect(note(page)).toHaveCount(0);
  expect(await now(page)).toEqual(SOFT);
});

test('each row of the list has the colors of its own theme', async ({ page, hub }) => {
  await keep(page, 'flexoki-light');
  await show(page, hub, three());
  await page.keyboard.press('t');
  const colors = async (name: string) => (await theme(page, name).evaluate((one) => {
    const { backgroundColor, color } = getComputedStyle(one);
    const inks = Array.from(one.querySelectorAll('.inks b'), (ink) => getComputedStyle(ink).backgroundColor);
    return [backgroundColor, color, ...inks];
  })).map((text) => text.match(/\d+/g)!.map((part) => Number(part).toString(16).padStart(2, '0')).join(''));
  // The ground and the letters. Then CPU, GPU, memory, heat, power and an alert.
  expect(await colors('T3TH3R')).toEqual(
    ['161a22', 'f5f5f4', '70b445', 'c39dee', '408dea', 'd9629a', 'f9d544', 'f97316']);
  expect(await colors('Dracula')).toEqual(
    ['282a36', 'f8f8f2', '50fa7b', 'bd93f9', '8be9fd', 'ffb86c', 'f1fa8c', 'ff6e6e']);
});

test('the way back to the theme with the longest name has room, and no row moves for it', async ({ page, hub }) => {
  await keep(page, 'catppuccin-mocha');
  await show(page, hub, three());
  for (const width of [1360, 390, 360, 320]) {
    await resize(page, width);
    await openFromMenu(page);
    const row = async () => (await themes(page).first().boundingBox())!.y;
    const title = async () => (await note(page).getByRole('heading').boundingBox())!.height;
    const before = [await row(), await title()];
    await theme(page, 'Soft').click();
    await expect(back(page)).toHaveText('Back to Catppuccin Mocha');
    expect(await row(), `${width} px`).toBe(before[0]);
    // The smallest phone breaks the title into two lines. Its head is high enough for them.
    if (width > 320) expect(await title(), `${width} px`).toBe(before[1]);
    await page.keyboard.press('Escape');
  }
});

test('another page of this browser gets the colors at once', async ({ page, hub, context }) => {
  await show(page, hub, three());
  const other = await context.newPage();
  await other.goto('/');
  await expect(cards(other)).toHaveCount(3);
  await page.keyboard.press('t');
  await page.keyboard.press('End');
  await expect.poll(() => now(other)).toEqual(PAPER);
  await page.keyboard.press('Escape');
  await expect.poll(() => now(other)).toEqual(FIRST);
});

test('on a computer the list stands at the lower right, and the page goes on behind it', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  if (await page.evaluate(() => matchMedia('(pointer: coarse)').matches)) return;
  await page.keyboard.press('t');
  const place = (await note(page).boundingBox())!;
  expect([1360 - place.x - place.width, 860 - place.y - place.height]).toEqual([12, 12]);
  await page.evaluate(() => scrollTo(0, 60));
  expect(await note(page).boundingBox()).toEqual(place);
  await page.keyboard.press('c');
  await expect(page.locator('.cap').first()).toContainText('Power');
  await expect(note(page)).toBeVisible();
  await page.keyboard.press('Escape');

  // From the menu it opens in the place of the menu.
  await page.locator('.mode').click();
  const { x, y } = (await note(page).boundingBox())!;
  await note(page).getByRole('button', { name: 'Color theme' }).click();
  await expect(themes(page)).toHaveCount(12);
  expect(await note(page).boundingBox()).toMatchObject({ x, y });
  await page.keyboard.press('Escape');

  // Here the keys are visible only at the end of the page, and the list has no room above them.
  await page.setViewportSize({ width: 1360, height: 500 });
  await button(page, 't').click();
  expect((await note(page).boundingBox())!.y, 'a low window').toBe(12);
});

test('the focus goes back to the button of the key, at every width', async ({ page, hub }) => {
  await show(page, hub, three());
  for (const width of [1360, 900, 390]) {
    await resize(page, width);
    for (const key of ['?', 't']) {
      await page.evaluate(() => (document.activeElement as HTMLElement).blur());
      await page.keyboard.press(key);
      await expect(note(page)).toBeVisible();
      await page.keyboard.press('Escape');
      await expect(button(page, key), `${key} at ${width} px`).toBeFocused();
    }
  }
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });
  test('all themes and the way back are in sight, and large enough for a finger', async ({ page, hub }) => {
    await show(page, hub, three());
    for (const [width, height] of [[951, 669], [951, 560], [390, 844], [390, 664], [320, 568], [844, 390]] as const) {
      await page.setViewportSize({ width, height });
      // A desktop browser shows the box then.
      if (width > 813 && !await page.evaluate(() => matchMedia('(pointer: coarse)').matches)) continue;
      const size = `${width}x${height}`;
      await openFromMenu(page);
      await theme(page, 'Dracula').click();
      const all = note(page).locator('.theme, .undo, .cross, .finger');
      await expect(all, size).toHaveCount(15);
      const hidden = await all.evaluateAll((all) => all.filter((one) => {
        const { top, bottom, left, right } = one.getBoundingClientRect();
        return top < 0 || bottom > innerHeight || left < 0 || right > innerWidth;
      }).map((one) => one.textContent));
      expect(hidden, size).toEqual([]);
      expect(await note(page).evaluate((one) => one.scrollHeight - one.clientHeight), size).toBe(0);
      expect(await page.evaluate(misplaced), size).toEqual([]);
      expect(await note(page).locator('button').evaluateAll(small), size).toEqual([]);
      await back(page).click();
      await note(page).getByRole('button', { name: 'Close' }).click();
    }
  });

  test('the first card shows the colors above the list, and then the page is where it was', async ({ page, hub }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await show(page, hub, three());
    for (const place of ['.mode', '.keys [aria-keyshortcuts="t"]']) {
      await page.locator(place).scrollIntoViewIfNeeded();
      const top = await page.evaluate(() => scrollY);
      await page.locator(place).click();
      if (place === '.mode') await note(page).getByRole('button', { name: 'Color theme' }).click();
      await expect(themes(page).first()).toBeVisible();
      expect((await cards(page).first().boundingBox())!.y, place).toBeCloseTo(10, 0);
      const veil = await note(page).evaluate((one) => getComputedStyle(one, '::backdrop').backgroundColor);
      expect(veil, place).toBe('rgba(0, 0, 0, 0)');
      await note(page).getByRole('button', { name: 'Close' }).click();
      await expect(note(page)).toHaveCount(0);
      expect(await page.evaluate(() => scrollY), place).toBe(top);
    }
  });

  test('the first card stays above the list when somebody turns or unfolds the phone', async ({ page, hub }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await show(page, hub, three());
    await openFromMenu(page);
    for (const [width, height] of [[844, 390], [951, 669], [390, 844]] as const) {
      await page.setViewportSize({ width, height });
      await expect.poll(async () => Math.round((await cards(page).first().boundingBox())!.y), `${width} px`).toBe(10);
    }
  });
});

test('the row of the keys has room for all of them, also without the hub', async ({ page, hub }) => {
  // Four machines have a key for the columns too.
  await showWithClock(page, hub, fleet(...three().devices, desk('Attic')));
  const fits = async (name: string) => {
    for (const width of [...WIDTHS, 911, 1024]) {
      await resize(page, width);
      const all = await page.locator('.keys > :visible').evaluateAll((all) =>
        all.map((one) => one.getBoundingClientRect()).flatMap(({ left, right }) => [left, right]));
      expect(all, `${name}, ${width} px`).toEqual([...all].sort((a, b) => a - b));
      expect(all.at(-1), `${name}, ${width} px`).toBeLessThanOrEqual(width);
      const out = await page.locator('.keys').evaluate((one) => one.scrollWidth - one.clientWidth);
      expect(out, `${name}, ${width} px`).toBe(0);
    }
  };
  await fits('live');
  await page.keyboard.press('h');
  hub.answers = [null];
  hub.drop();
  await seconds(page, 70);
  await expect(chip(page)).toContainText('unreachable');
  await fits('silent');
});

test('an unknown theme is the first one', async ({ page, hub }) => {
  await keep(page, 'future');
  await show(page, hub, three());
  expect(await now(page)).toEqual(FIRST);
  // Also in the moment before the page has read it.
  const ground = await page.evaluate(() => {
    document.documentElement.className = 'future';
    return getComputedStyle(document.querySelector('.keys')!).backgroundColor;
  });
  expect(ground).toBe('rgb(34, 42, 53)');
});

test('the first moment has the kept colors too, before the script of the page is there', async ({ page, hub }) => {
  hub.devices = three();
  await keep(page, 'flexoki-light');
  let go = () => {};
  const late = new Promise<void>((done) => { go = done; });
  await page.route('**/page.js*', async (route) => {
    await late;
    await route.continue();
  });
  await page.goto('/', { waitUntil: 'commit' });
  await expect.poll(() => now(page)).toEqual(PAPER);
  await expect(page.locator('.keys')).toHaveCount(0);
  go();
  await expect(page.locator('.keys')).toHaveCount(1);
  expect(await now(page)).toEqual(PAPER);
});

test('the colors of the system come before all themes', async ({ page, hub, browserName }) => {
  test.skip(browserName === 'webkit', 'WebKit has no such mode.');
  await page.emulateMedia({ forcedColors: 'active' });
  await keep(page, 'flexoki-light');
  await show(page, hub, three());
  expect((await now(page))[0]).toBe('');
  await expect(button(page, '?')).toHaveCount(1);
  await expect(button(page, 't')).toHaveCount(0);
  await page.keyboard.press('t');
  await expect(note(page)).toHaveCount(0);
  await page.locator('.mode').click();
  await expect(note(page)).toHaveAccessibleName('Views');
  await expect(note(page).locator('.row')).toHaveCount(4);
  // It comes back with the colors of the page.
  await page.keyboard.press('Escape');
  await page.keyboard.press('c');
  expect(await page.evaluate(() => JSON.parse(localStorage.t3th3r))).toMatchObject({ scheme: 'flexoki-light', chart: 'power' });
  await page.emulateMedia({ forcedColors: 'none' });
  await expect.poll(() => now(page)).toEqual(PAPER);
  // Somebody can also turn them on while the list is open.
  await page.keyboard.press('t');
  await expect(themes(page)).toHaveCount(12);
  await page.emulateMedia({ forcedColors: 'active' });
  await expect(note(page)).toHaveCount(0);
  await expect(button(page, 't')).toHaveCount(0);
  expect((await now(page))[0]).toBe('');
});

/** The words that have less than 4.45 to 1 against what is behind them, in each theme. The limit is 4.5, and a mix can
 * lose a little when a browser rounds it. */
const weak = (page: Page) => page.evaluate((ids) => {
  type Color = [red: number, green: number, blue: number, alpha: number];
  /** `rgb(1, 2, 3)`, `rgba(1, 2, 3, 0.5)` or `color(srgb 0.1 0.2 0.3 / 0.5)`. */
  const read = (text: string) => {
    const [r, g, b, alpha = 1] = text.match(/[\d.e-]+/g)!.map(Number);
    return (text.startsWith('color(') ? [r! * 255, g! * 255, b! * 255, alpha] : [r, g, b, alpha]) as Color;
  };
  const on = ([r, g, b, alpha]: Color, under: Color) =>
    [r, g, b].map((value, index) => value * alpha + under[index]! * (1 - alpha)).concat(1) as Color;
  const light = (color: Color) => {
    const [r, g, b] = color.map((v) => (v / 255 <= .04045 ? v / 255 / 12.92 : ((v / 255 + .055) / 1.055) ** 2.4));
    return .2126 * r! + .7152 * g! + .0722 * b! + .05;
  };
  const root = document.documentElement;
  const before = root.className;
  const words: [text: string, one: HTMLElement][] = [];
  const nodes = document.createTreeWalker(document.querySelector('dialog[open]') ?? document.body, NodeFilter.SHOW_TEXT);
  while (nodes.nextNode()) {
    const [text, one] = [nodes.currentNode.textContent!.trim(), nodes.currentNode.parentElement!];
    if (text && one.getClientRects().length && !one.closest('.unseen, :disabled, .old, noscript')) words.push([text, one]);
  }
  const found: string[] = [];
  for (const id of ids) {
    root.className = id;
    const grounds = new Map<Element | null, Color>([[null, [0, 0, 0, 1]]]);
    const ground = (one: Element | null): Color => {
      if (!grounds.has(one)) grounds.set(one, on(read(getComputedStyle(one!).backgroundColor), ground(one!.parentElement)));
      return grounds.get(one)!;
    };
    for (const [text, one] of words) {
      const under = ground(one);
      const [x, y] = [light(on(read(getComputedStyle(one).color), under)), light(under)].sort((a, b) => b - a);
      if (x! / y! < 4.45) found.push(`${id}: "${text}" ${(x! / y!).toFixed(2)}`);
    }
  }
  root.className = before;
  return [words.length > 0, ...new Set(found)];
}, SCHEMES.map(([id]) => id));

test.describe('in one browser', { tag: '@once' }, () => {
  test('every word is strong enough in each theme, on the page and in what it opens', async ({ page, hub }) => {
    await showWithClock(page, hub, three());
    expect.soft(await weak(page), 'the page').toEqual([true]);
    for (const place of ['.mode', '.state', '.head', '.st.power', '.st.memory', '.st.alerts', '.m.cpu', '.m.heat', '.m.high',
      '.keys [aria-keyshortcuts="?"]', '.keys [aria-keyshortcuts="t"]']) {
      await page.locator(place).first().click();
      expect.soft(await weak(page), place).toEqual([true]);
      await page.keyboard.press('Escape');
    }
    // A phone has other words, and larger ones in its sheets.
    await resize(page, 390);
    expect.soft(await weak(page), 'a phone').toEqual([true]);
    await resize(page, 1360);
    hub.answers = [null];
    hub.drop();
    await seconds(page, 70);
    await expect(chip(page)).toContainText('unreachable');
    expect.soft(await weak(page), 'without the hub').toEqual([true]);
  });

  test('every word on the page for a new browser is strong enough in each theme', async ({ page, hub }) => {
    hub.answers = [401];
    await page.goto('/');
    await expect(page.locator('.pairing')).toBeVisible();
    expect(await weak(page)).toEqual([true]);
  });
});
