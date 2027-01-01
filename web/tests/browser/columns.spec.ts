import type { Page } from '@playwright/test';
import { alert, attic, desk, extremes, fleet, laptop, list, ollama, serve, studio } from './answers.ts';
import { expect, test } from './fake.ts';
import { cardOf, cards, edges, misplaced, note, part, resize, seconds, show, showWithClock, small, style }
  from './look.ts';

const signs = (page: Page) => page.getByRole('group', { name: 'Columns' }).getByRole('button');
const inBar = (page: Page) => page.locator('.keys').getByRole('button', { name: /^Columns/ });
/** In how many columns the cards stand. */
const columns = (page: Page) =>
  cards(page).evaluateAll((all) => new Set(all.map((one) => Math.round(one.getBoundingClientRect().left))).size);
const several = (number: number) => fleet(...Array.from({ length: number }, (_, index) => desk(`${index}`)));
const three = () => fleet(studio(), desk(), laptop());
const kept = (page: Page) => page.evaluate(() => JSON.parse(localStorage.getItem('t3th3r') ?? '{}').columns);
const keep = (page: Page, entry: string) =>
  page.addInitScript((entry) => { localStorage.setItem('t3th3r', entry); }, entry);

for (const machines of [1, 2, 3, 4, 10]) {
  test(`1, 2 and 3 with ${machines} machines, at every width`, async ({ page, hub }) => {
    test.slow();
    await show(page, hub, several(machines));
    for (const width of [1360, 1216, 1215, 951, 814, 813, 669, 466, 390, 320]) {
      await resize(page, width);
      const room = width < 814 ? 1 : width < 1216 ? 2 : 3;
      const most = Math.min(room, machines === 4 ? 2 : machines);
      await expect(signs(page)).toHaveCount(most > 1 ? most : 0);
      await expect(inBar(page)).toHaveText(most > 1 ? [`${['1', '2', '3'].slice(0, most).join(' ')} Columns`] : []);
      for (const key of [2, 1, 3]) {
        const before = await columns(page);
        await page.keyboard.press(`${key}`);
        // A key that is not there changes nothing.
        const expected = most > 1 && key <= most ? key : before;
        await expect.poll(() => columns(page), `${key} at ${width} px`).toBe(expected);
        if (most > 1) {
          const pressed = await signs(page).evaluateAll((all) => all.map((one) => one.ariaPressed));
          expect(pressed, `${key} at ${width} px`).toEqual(pressed.map((_, index) => `${index + 1 === expected}`));
        }
        if (expected !== before) expect(await page.evaluate(misplaced), `${key} at ${width} px`).toEqual([]);
      }
      if (most > 1) await page.keyboard.press(`${most}`);
    }
  });
}

test('the longest values and the explanation fit into every number of columns @edge', async ({ page, hub }) => {
  await show(page, hub, extremes());
  for (const [width, ...keys] of [[1360, 1, 2, 3], [1216, 1, 2, 3], [900, 1, 2], [814, 1, 2], [390], [320]]) {
    await resize(page, width!);
    await expect(inBar(page)).toHaveCount(keys.length > 0 ? 1 : 0);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
    for (const key of keys) {
      await page.keyboard.press(`${key}`);
      await expect.poll(() => columns(page)).toBe(key);
      expect(await page.evaluate(misplaced), `${key} at ${width} px`).toEqual([]);
    }
    await page.keyboard.press('?');
    await expect(note(page)).toBeVisible();
    expect(await page.evaluate(misplaced), `? at ${width} px`).toEqual([]);
    await page.keyboard.press('?');
    await expect(note(page)).toHaveCount(0);
  }
});

test('without a choice as many columns as fit, and a key that is not there keeps nothing', async ({ page, hub }) => {
  await show(page, hub, three());
  for (const [width, expected] of [[1360, 3], [1215, 2], [951, 2], [814, 2], [390, 1]] as const) {
    await resize(page, width);
    await expect(signs(page)).toHaveCount(expected > 1 ? expected : 0);
    const pressed = await signs(page).evaluateAll((all) => all.map((one) => one.ariaPressed));
    expect(pressed, `${width} px`).toEqual(pressed.map((_, index) => `${index + 1 === expected}`));
  }
  // The style hides them at once, and the page hears of the new width a moment later.
  await expect(page.locator('.lay')).toHaveCount(0);
  for (const key of ['1', '2', '3']) await page.keyboard.press(key);
  await resize(page, 951);
  await expect(signs(page)).toHaveCount(2);
  await page.keyboard.press('3');
  hub.send(several(1));
  await expect(cards(page)).toHaveCount(1);
  for (const key of ['1', '2', '3']) await page.keyboard.press(key);
  expect(await page.evaluate(() => localStorage.length)).toBe(0);
});

test('two columns that somebody chose on an open phone become one on the closed one', async ({ page, hub }) => {
  await keep(page, '{"columns":2}');
  await show(page, hub, three());
  for (const [width, expected] of [[951, 2], [466, 1], [669, 1], [1360, 2], [390, 1], [951, 2]] as const) {
    await resize(page, width);
    await expect(inBar(page)).toHaveCount(expected - 1);
    expect(await columns(page), `${width} px`).toBe(expected);
    expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
  }
  expect(await kept(page)).toBe(2);
});

test('a choice comes back after a reload, and a broken one counts as none', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  await signs(page).nth(1).click();
  expect(await kept(page)).toBe(2);
  await page.reload();
  await expect(signs(page).nth(1)).toHaveAttribute('aria-pressed', 'true');
  expect(await columns(page)).toBe(2);
  for (const entry of ['{"columns":7}', '{"columns":0}', '{"columns":"1"}', '{"columns":null}', '{', '[]']) {
    await page.evaluate((entry) => localStorage.setItem('t3th3r', entry), entry);
    await page.reload();
    await expect(cards(page)).toHaveCount(3);
    expect(await columns(page), entry).toBe(3);
  }
});

test('three columns are kept for later while there are only four machines', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, several(5));
  await page.keyboard.press('3');
  hub.send(several(4));
  await expect(cards(page)).toHaveCount(4);
  expect(await columns(page)).toBe(2);
  hub.send(several(5));
  await expect(cards(page)).toHaveCount(5);
  expect(await columns(page)).toBe(3);
});

test('all open pages of a browser have the same columns', async ({ page, hub, context }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  const other = await context.newPage();
  await other.setViewportSize({ width: 1360, height: 860 });
  await show(other, hub, three());
  await page.keyboard.press('1');
  await expect.poll(() => columns(other)).toBe(1);
  await signs(other).nth(1).click();
  await expect.poll(() => columns(page)).toBe(2);
  await expect(signs(page).nth(1)).toHaveAttribute('aria-pressed', 'true');
});

test('the signs and the bar say what they do', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  const names = ['One column', 'Two columns', 'Three columns'];
  for (const [index, name] of names.entries()) {
    await expect(signs(page).nth(index)).toHaveAccessibleName(name);
    await expect(signs(page).nth(index)).toHaveAttribute('aria-keyshortcuts', `${index + 1}`);
  }
  // At the right edge of the page, as far from each other as in the accepted picture.
  const places = await signs(page).locator('svg').evaluateAll((all) =>
    all.map((one) => [one.getBoundingClientRect().left, one.getBoundingClientRect().right]));
  expect(places[2]![1]).toBeCloseTo(1336, 0);
  expect(await style(signs(page).nth(2), 'color')).toBe('rgb(59, 130, 246)');
  expect(await style(signs(page).first(), 'color')).toBe('rgb(168, 162, 158)');
  expect(places[0]![0]).toBeGreaterThan((await edges(page.locator('.spend'))).right + 12);
  // The one in the bar goes through them.
  await expect(inBar(page)).toHaveAccessibleName('Columns: show 1');
  for (const expected of [1, 2, 3]) {
    await inBar(page).click();
    await expect.poll(() => columns(page)).toBe(expected);
  }
  await expect(inBar(page)).toHaveAttribute('aria-keyshortcuts', '1 2 3');
});

test('a card as wide as a large screen has a higher graph, and all cards are equally high', async ({ page, hub }) => {
  await show(page, hub, fleet(serve(studio(), ollama(['example-chat:8b'])), serve(desk(), ollama()), laptop()));
  for (const [width, height] of [[1360, 116], [900, 116], [814, 58]] as const) {
    await resize(page, width);
    await expect(signs(page)).toHaveCount(width < 1216 ? 2 : 3);
    await page.keyboard.press('1');
    await expect.poll(() => columns(page)).toBe(1);
    expect((await cardOf(page, 'Studio').locator('.chart').boundingBox())!.height, `${width} px`).toBe(height);
    const heights = await cards(page).evaluateAll((all) => all.map((one) => one.getBoundingClientRect().height));
    // Only Desk has a line for a second graphics card. One model needs no more room than none.
    expect(heights[1], `${width} px`).toBe(heights[0]! + 30);
    expect(heights[2], `${width} px`).toBe(heights[0]);
  }
});

const rows = (name: string) => Array.from({ length: 5 }, (_, index) => [`${name} ${index}`, 9 - index, 1]) as
  [string, number, number][];
const long = () => fleet(...['A', 'B', 'C', 'D', 'E'].map((name) => list(desk(name), ...rows(name))));

test('the place where somebody reads stays when the columns change', async ({ page, hub }) => {
  test.slow();
  await resize(page, 1360);
  await show(page, hub, long());
  await expect(page.locator('.tr').first()).toBeVisible();
  const topOf = (place: string) =>
    page.locator(place).evaluate((one) => one.getBoundingClientRect().top);
  /** Scrolls until this stands 200 px below the upper edge. */
  const go = (place: string) =>
    page.locator(place).evaluate((one) => scrollBy(0, one.getBoundingClientRect().top - 200));
  const away = () => page.mouse.move(5, 5);
  await away();
  // At the top of the page nothing scrolls.
  await page.keyboard.press('1');
  expect(await page.evaluate(() => scrollY)).toBe(0);
  for (const place of ['.programs', '#machine-E', '#machine-C']) {
    await page.keyboard.press('1');
    await expect.poll(() => columns(page)).toBe(1);
    await go(place);
    await page.waitForTimeout(50);
    const before = await topOf(place);
    for (const key of ['3', '1', '2', '1']) {
      await page.keyboard.press(key);
      await expect.poll(() => columns(page)).toBe(Number(key));
      // Above everything else there is nothing to scroll to.
      const top = await page.evaluate(() => scrollY);
      const now = await topOf(place);
      if (top > 0) expect(Math.abs(now - before), `${place} after ${key}`).toBeLessThan(1);
      else expect(now, `${place} after ${key}`).toBeGreaterThan(before);
      await expect(page.locator(place)).toBeInViewport();
    }
  }
  // The bar stays below the mouse.
  await page.keyboard.press('3');
  await inBar(page).scrollIntoViewIfNeeded();
  for (const expected of [1, 2, 3]) {
    const before = await topOf('.keys');
    await inBar(page).click();
    await expect.poll(() => columns(page)).toBe(expected);
    expect(Math.abs(await topOf('.keys') - before)).toBeLessThan(1);
  }
});

test('the card with the focus stays in sight', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, alert(three(), 'Studio'));
  const head = cardOf(page, 'Laptop').locator('.head');
  await head.focus();
  for (const key of ['1', '3', '2']) {
    await page.keyboard.press(key);
    await expect.poll(() => columns(page)).toBe(Number(key));
    await expect(head).toBeFocused();
    await expect(head).toBeInViewport({ ratio: 1 });
  }
});

test('the card under the mouse stays there, also beside a larger one', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, long());
  await page.keyboard.press('1');
  await expect.poll(() => columns(page)).toBe(1);
  const card = page.locator('#machine-C');
  await card.evaluate((one) => scrollBy(0, one.getBoundingClientRect().top - 600));
  await page.mouse.move(300, 750);
  const top = () => card.evaluate((one) => one.getBoundingClientRect().top);
  for (const key of ['2', '1']) {
    await page.keyboard.press(key);
    await expect.poll(() => columns(page)).toBe(Number(key));
    expect(await top(), key).toBeCloseTo(600, 0);
  }
});

test('a small note goes when its value moves, and the card stays in sight', async ({ page, hub, context }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  test.skip(await page.evaluate(() => matchMedia('(pointer: coarse)').matches), 'A finger gets a sheet.');
  const value = part(page, 'Laptop', '.m.cpu');
  const open = async () => {
    await value.click();
    await expect(note(page)).toBeVisible();
    // Otherwise it would soon show another one.
    await page.mouse.move(5, 5);
  };
  for (const key of ['1', '3', '2']) {
    await open();
    await page.keyboard.press(key);
    await expect.poll(() => columns(page)).toBe(Number(key));
    await expect(note(page)).toHaveCount(0);
    await expect(value).toBeFocused();
    await expect(cardOf(page, 'Laptop')).toBeInViewport({ ratio: .9 });
  }
  // A click on a sign leaves the page where it is.
  await value.blur();
  await page.evaluate(() => scrollTo(0, 0));
  await page.keyboard.press('3');
  await open();
  await signs(page).first().click();
  await expect.poll(() => columns(page)).toBe(1);
  await expect(note(page)).toHaveCount(0);
  expect(await page.evaluate(() => scrollY)).toBe(0);
  // Another page of this browser changes them too.
  await signs(page).nth(2).click();
  await open();
  const other = await context.newPage();
  await other.setViewportSize({ width: 1360, height: 860 });
  await show(other, hub, three());
  await other.keyboard.press('1');
  await expect.poll(() => columns(page)).toBe(1);
  await expect(note(page)).toHaveCount(0);
});

test('no note opens because a value comes under a mouse that rests', async ({ page, hub }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  test.skip(await page.evaluate(() => matchMedia('(pointer: coarse)').matches), 'A finger gets a sheet.');
  const box = (await part(page, 'Desk', '.m.cpu').boundingBox())!;
  const [x, y] = [box.x + box.width / 2, box.y + box.height / 2];
  await page.mouse.click(x, y);
  await expect(note(page)).toBeVisible();
  await page.keyboard.press('1');
  await expect.poll(() => columns(page)).toBe(1);
  const under = () => page.evaluate(([x, y]) => document.elementFromPoint(x!, y!)?.closest('.m')?.className, [x, y]);
  expect(await under()).toMatch(/\bgpu\b/);
  // Longer than a mouse has to wait for a note.
  await page.waitForTimeout(1_000);
  await expect(note(page)).toHaveCount(0);
  // The smallest movement is enough.
  await page.mouse.move(x + 1, y);
  await expect(note(page)).toContainText('GPU, Desk');
  // After Esc the same value stays quiet until the mouse comes back to it.
  await page.keyboard.press('Escape');
  await page.mouse.move(x + 2, y);
  await page.waitForTimeout(1_000);
  await expect(note(page)).toHaveCount(0);
  await page.mouse.move(5, 5);
  await page.mouse.move(x, y);
  await expect(note(page)).toBeVisible();
});

test('no column key on the page that pairs the browser', async ({ page, hub }) => {
  await resize(page, 1360);
  await showWithClock(page, hub, three());
  await page.keyboard.press('2');
  await expect.poll(() => kept(page)).toBe(2);
  hub.answers = [401];
  hub.drop();
  await expect.poll(() => hub.streams).toBe(0);
  await seconds(page, 1);
  await expect(page.getByText('This browser is not paired')).toBeVisible();
  await page.evaluate(() => (document.activeElement as HTMLElement).blur());
  for (const key of ['1', '3']) await page.keyboard.press(key);
  expect(await kept(page)).toBe(2);
});

test('no column key behind an open sheet, and none without cards', async ({ page, hub }) => {
  await resize(page, 951);
  await show(page, hub, fleet(studio(), attic()));
  await page.keyboard.press('Tab');
  await cardOf(page, 'Studio').locator('.head').click();
  await expect(note(page)).toBeVisible();
  await page.keyboard.press('1');
  expect(await columns(page)).toBe(2);
  await page.keyboard.press('Escape');
  await page.keyboard.press('1');
  await expect.poll(() => columns(page)).toBe(1);
  hub.send(fleet());
  await expect(cards(page)).toHaveCount(0);
  await expect(signs(page)).toHaveCount(0);
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });
  test('each sign is large enough, and the head has room for all', async ({ page, hub }) => {
    await show(page, hub, three());
    for (const width of [814, 951, 1215, 1216, 1360]) {
      await resize(page, width);
      await expect(signs(page)).toHaveCount(width < 1216 ? 2 : 3);
      if (await page.evaluate(() => matchMedia('(pointer: coarse)').matches)) {
        expect(await signs(page).evaluateAll(small), `${width} px`).toEqual([]);
      }
      expect(await page.evaluate(misplaced), `${width} px`).toEqual([]);
      const last = (await signs(page).last().locator('svg').boundingBox())!;
      expect(last.x + last.width).toBeCloseTo(width - 24, 0);
    }
  });
});
