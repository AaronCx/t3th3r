import type { Page } from '@playwright/test';
import { alert, desk, extremes, fleet, laptop, nobody, studio, sums } from './answers.ts';
import { expect, test } from './fake.ts';
import { cardOf, cards, chip, LINE, misplaced, note, resize, seconds, show, showWithClock, small, style, TAB, total,
  WIDTHS } from './look.ts';

const three = () => fleet(studio(), desk(), laptop());
const views = (page: Page) => page.getByRole('button', { name: 'Fleet Monitor' }).first();
const close = (page: Page) => note(page).getByRole('button', { name: 'Close' });
/** WebKit on a Mac gives a button no focus at a click, so this says where the page has put it. */
const focused = (page: Page) => page.locator(':focus');
const SILENT = 'Laptops make no alert when they are silent, and a pause makes none.';

for (const width of [1360, 390]) {
  test.describe(`${width} px`, () => {
    test.beforeEach(({ page }) => resize(page, width));

    test('the focus goes into the note and back', async ({ page, hub }) => {
      await show(page, hub, alert(three(), 'Studio'));
      const ways: [string, () => Promise<void>][] = [
        ['Escape', () => page.keyboard.press('Escape')],
        ['the button', () => close(page).click()],
        ['a click outside', () => page.mouse.click(5, 300)],
      ];
      for (const button of [total(page, 'alerts'), total(page, 'power'), views(page), chip(page)]) {
        for (const [way, leave] of ways) {
          await button.click();
          await expect(note(page), way).toBeFocused();
          await expect(button).toHaveAttribute('aria-expanded', 'true');
          await leave();
          await expect(note(page), way).toHaveCount(0);
          await expect(button, way).toBeFocused();
          await expect(button).toHaveAttribute('aria-expanded', 'false');
        }
      }
    });

    test('the keyboard opens a note too', async ({ page, hub }) => {
      await show(page, hub, three());
      await total(page, 'power').focus();
      await page.keyboard.press('Enter');
      await expect(note(page)).toBeFocused();
      await page.keyboard.press(TAB);
      await expect(close(page)).toBeFocused();
      await page.keyboard.press('Enter');
      await expect(note(page)).toHaveCount(0);
      await expect(total(page, 'power')).toBeFocused();
    });

    test('a frame shows where the keyboard is, and nothing after a click', async ({ page, hub }) => {
      await show(page, hub, three());
      const frames = () => page.locator(':focus').evaluateAll((all) =>
        all.map((one) => getComputedStyle(one).outlineStyle !== 'none' && one.matches(':focus-visible')));
      for (const button of [total(page, 'power'), views(page), chip(page)]) {
        await button.click();
        await expect(note(page)).toBeFocused();
        expect(await frames()).toEqual([false]);
        await page.keyboard.press(TAB);
        await expect(close(page)).toBeFocused();
        expect(await frames()).toEqual([true]);
        await page.keyboard.press('Escape');
        await expect(button).toBeFocused();
        expect(await frames()).toEqual([true]);
        for (const leave of [() => page.mouse.click(5, 300), () => close(page).click()]) {
          await button.click();
          await expect(note(page)).toBeFocused();
          await leave();
          await expect(button).toBeFocused();
          expect(await frames()).toEqual([false]);
        }
      }
    });

    test('an alert with the number of a second machine stands in one line', async ({ page, hub }) => {
      await show(page, hub, alert(fleet(desk(), desk('Desk (2)')), 'Desk (2)', 'Desk'));
      await total(page, 'alerts').click();
      const lines = note(page).locator('.row');
      await expect(lines.first()).toHaveText(/^Desk \(2\) is offline\ssince/, LINE);
      expect((await lines.first().boundingBox())!.height).toBe((await lines.nth(1).boundingBox())!.height);
      // The number is a part of the name and not of the line below it, also in the note of a total.
      const isLikeTheName = async () => {
        for (const name of ['color', 'font-size', 'line-height']) {
          expect(await style(note(page).locator('.name i'), name), name).toBe(await style(note(page).locator('bdi'), name));
        }
      };
      await isLikeTheName();
      await page.keyboard.press('Escape');
      await total(page, 'power').click();
      await isLikeTheName();
    });

    test('an alert leads to its machine', async ({ page, hub }) => {
      const all = alert(fleet(studio(), desk(), laptop(), studio('Rack 1'), desk('Rack 2')), 'Rack 2', 'Studio');
      all.alerts[1] = { ...all.alerts[1], kind: 'heat', since_ms: null };
      await show(page, hub, all);
      await total(page, 'alerts').click();
      await expect(note(page).getByRole('heading')).toHaveText('2 alerts');
      const lines = note(page).locator('.row');
      await expect(lines).toHaveText(
        [/^Rack 2 is offline\ssince \d\d:\d\d$/, /^Studio is hot\sbeginning not known$/], LINE);
      await expect(note(page)).toContainText(SILENT);
      await lines.first().click();
      await expect(note(page)).toHaveCount(0);
      await expect(cardOf(page, 'Rack 2')).toBeFocused();
      await expect(cardOf(page, 'Rack 2')).toBeInViewport({ ratio: 1 });
      expect(await style(cardOf(page, 'Rack 2'), 'outline-style')).toBe('solid');
    });

    test('a note stays open and right while events come and its machine goes away', async ({ page, hub }) => {
      await show(page, hub, alert(three(), 'Studio', 'Desk'));
      await total(page, 'alerts').click();
      const lines = note(page).locator('.row');
      await expect(lines).toHaveCount(2);
      await lines.nth(1).focus();
      hub.send(alert(fleet(studio(), laptop()), 'Studio'));
      await expect(note(page).getByRole('heading')).toHaveText('1 alert');
      await expect(lines).toHaveText(/^Studio is offline\ssince/, LINE);
      // The line with the focus is gone, but the focus is still in the note.
      await expect(note(page)).toBeFocused();
      await lines.first().focus();
      hub.send(alert(fleet(studio(), laptop(), desk('Rack')), 'Rack', 'Studio'));
      await expect(lines).toHaveCount(2);
      await expect(lines.filter({ hasText: 'Studio' })).toBeFocused();
      hub.send(three());
      await expect(note(page).getByRole('heading')).toHaveText('No alert');
      await expect(lines).toHaveCount(0);
      await page.keyboard.press('Escape');
      await expect(total(page, 'alerts')).toBeFocused();

      await total(page, 'power').click();
      await expect(lines).toHaveCount(3);
      const { power } = three().totals;
      hub.send(sums(fleet(studio()), { power: { ...power!, value: 18.5, status: 'measured', machines: 1 } }));
      await expect(note(page).locator('.big')).toHaveText('18.5 W', LINE);
      await expect(lines).toHaveText(/^Studio\s18\.5 W\swhole machine/, LINE);
      await expect(note(page)).toBeFocused();
    });

    test('an alert of a machine that is not in the list gives the focus back', async ({ page, hub }) => {
      const all = alert(three(), 'Studio');
      all.alerts[0].device = 'Rack';
      await show(page, hub, all);
      await total(page, 'alerts').click();
      await note(page).locator('.row').click();
      await expect(note(page)).toHaveCount(0);
      await expect(total(page, 'alerts')).toBeFocused();
    });

    test('nothing in a note leaves its place, and every note can be closed', async ({ page, hub }) => {
      const all = extremes();
      await show(page, hub, all);
      const kinds = ['machines', 'cores', 'gpu', 'memory', 'power', 'cost', 'energy', 'alerts'];
      for (const button of [...kinds.map((kind) => total(page, kind)), views(page), chip(page)]) {
        await button.click();
        await expect(note(page)).toBeVisible();
        expect(await page.evaluate(misplaced)).toEqual([]);
        // The list can be longer than the window. Then it scrolls inside of the note.
        const { x, y, width: w, height } = (await note(page).boundingBox())!;
        expect(x).toBeGreaterThanOrEqual(0);
        expect(x + w).toBeLessThanOrEqual(width);
        expect(y + height).toBeLessThanOrEqual(860);
        await expect(close(page)).toBeInViewport({ ratio: 1 });
        await page.keyboard.press('Escape');
      }
    });
  });
}

test('the views that are not there yet are visible and disabled', async ({ page, hub }) => {
  await show(page, hub, three());
  await views(page).click();
  const soon = 'Not there yet: needs your model servers';
  await expect(note(page).locator('.row')).toHaveText([
    'Fleet Monitor All machines, now', 'Color theme T3TH3R', `Models ${soon}`, `Benchmark ${soon}`, `Race ${soon}`,
  ], LINE);
  const names = ['Models', 'Benchmark', 'Race'];
  for (const name of names) await expect(note(page).getByRole('button', { name })).toBeDisabled();
  // Each view has the color of its dot in the button.
  const colors = (place: string) =>
    page.locator(place).evaluateAll((all) => all.map((one) => getComputedStyle(one).color));
  expect(await colors('.note .dot:not(.hues)')).toEqual(await colors('.mode i'));
  await note(page).getByRole('button', { name: 'Fleet Monitor' }).click();
  await expect(note(page)).toHaveCount(0);
  await expect(views(page)).toBeFocused();
});

test('behind each total are all machines, also the missing ones', async ({ page, hub }) => {
  await show(page, hub, three());
  const lines = note(page).locator('.row');
  // On a phone it stands only here.
  for (const [kind, below] of [['power', 'PCs: CPU and GPU only'], ['memory', 'RAM and VRAM']]) {
    await total(page, kind).click();
    await expect(note(page).locator('.ok')).toHaveText(below);
    await page.keyboard.press('Escape');
  }
  await total(page, 'machines').click();
  await expect(lines).toHaveText([/^Studio\sonline\s*$/, /^Desk\sonline\s*$/, /^Laptop\soffline\slast seen/], LINE);
  // Without a second line there is no room for one.
  const [studio, desk, laptop] = await lines.evaluateAll((all) => all.map((one) => one.clientHeight));
  expect([studio, desk]).toEqual([laptop - 18, laptop - 18]);
  await page.keyboard.press('Escape');
  await total(page, 'cost').click();
  await expect(note(page).locator('.big')).toHaveText('4.1 cents an hour est.', LINE);
  await expect(lines).toHaveText([
    /^Studio\s0\.37 ¢\/h est\.\s18\.5 W, whole machine, <?\d s old$/i,
    /^Desk\s3\.7 ¢\/h est\.\s186 W est\., CPU and GPU, <?\d s old$/i,
    /^Laptop\s—\soffline$/i,
  ], LINE);
  await expect(note(page)).toContainText('At least this much.');
  await expect(note(page)).toContainText('20 cents per kWh since 2026-01-01.');
  await page.keyboard.press('Escape');
  // The amount in the head is the one of the energy.
  await page.locator('.spend').click();
  await expect(note(page).getByRole('heading')).toHaveText('Energy today');
  await expect(lines.nth(1)).toHaveText(
    /^Desk\s0\.5 kWh est\.\s9 cents est\., CPU and GPU, 2 h 29 min measured,\s?31 s old$/i, LINE);
  hub.send({ ...three(), price: null });
  await expect(note(page).locator('.cmd')).toHaveText('t3th3r hub price 0.20');
  await expect(note(page)).not.toContainText(/cent|\$/);
  await expect(lines).toHaveCount(3);
});

test('a note has the color of its values only while they are new and there', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await total(page, 'power').click();
  const color = (place: string) => style(note(page).locator(place), 'color');
  const [white, yellow, gray] = ['rgb(245, 245, 244)', 'rgb(249, 213, 68)', 'rgb(168, 162, 158)'];
  expect([await color('.big'), await color('.row b')]).toEqual([white, yellow]);
  // The laptop is off.
  expect(await color('.row:last-child b')).toBe(white);
  hub.answers = [null];
  await seconds(page, 5);
  await expect(note(page).locator('.big')).toContainText('204');
  expect([await color('.big'), await color('.row b')]).toEqual([gray, gray]);
});

test('a line about a machine breaks at a comma', async ({ page, hub }) => {
  await resize(page, 390);
  await show(page, hub, three());
  await total(page, 'energy').click();
  // The one that is too long for a line of a phone.
  const parts = note(page).locator('.row').nth(1).locator('i span');
  await expect(parts).toHaveText(['9 cents est.,', 'CPU and GPU,', '2 h 29 min measured,', '31 s old']);
  const heights = await parts.evaluateAll((all) => all.map((one) => one.getClientRects().length));
  expect(heights).toEqual([1, 1, 1, 1]);
});

test('a sheet keeps its height when an age gets longer', async ({ page, hub }) => {
  await show(page, hub, three());
  const aged = (ms: number) => {
    const all = three();
    for (const { energy_today: energy } of all.devices) if (energy) energy.age_ms = ms;
    return all;
  };
  for (const width of [320, 375, 390, 402, 440, 600]) {
    await resize(page, width);
    hub.send(aged(59_000));
    await total(page, 'energy').click();
    const age = note(page).locator('.row').nth(1).locator('i');
    await expect(age).toContainText(', 59 s old');
    const { height } = (await note(page).boundingBox())!;
    hub.send(aged(60_000));
    await expect(age).toContainText(', 1 min old');
    expect((await note(page).boundingBox())!.height, `${width} px`).toBe(height);
    await page.keyboard.press('Escape');
  }
});

test('text of a note can be selected', async ({ page, hub }) => {
  await show(page, hub, { ...three(), price: null });
  await total(page, 'cost').click();
  const { x, y, height } = (await note(page).locator('.cmd').boundingBox())!;
  await page.mouse.move(x + 14, y + height / 2);
  await page.mouse.down();
  await page.mouse.move(5, 800, { steps: 4 });
  await page.mouse.up();
  await expect(note(page)).toBeVisible();
});

test('a phone that turns keeps its sheet, and the page behind it stands', async ({ page, hub }) => {
  await resize(page, 390);
  await show(page, hub, three());
  await total(page, 'power').click();
  await page.setViewportSize({ width: 844, height: 390 });
  await expect(note(page)).toBeInViewport();
  const { y, height } = (await note(page).boundingBox())!;
  expect(y + height).toBe(390);
  expect(await style(page.locator('html'), 'overflow-y')).toBe('hidden');
  await page.keyboard.press('Escape');
  await expect(total(page, 'power')).toBeFocused();
});

test('a note does not come back when the browser is paired again', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await total(page, 'power').click();
  hub.answers = [401];
  hub.drop();
  await expect.poll(() => hub.streams).toBe(0);
  await seconds(page, 1);
  await expect(page.getByText('This browser is not paired')).toBeVisible();
  await page.evaluate(() => { location.hash = 'WDJBMJHT'; });
  await page.getByRole('button', { name: 'Pair this browser' }).click();
  await expect(cards(page)).toHaveCount(3);
  await expect(note(page)).toHaveCount(0);
});

test('the note of the connection has the time and says what happens', async ({ page, hub }) => {
  await showWithClock(page, hub, three());
  await chip(page).click();
  await expect(note(page).getByRole('heading')).toHaveText('Live');
  await expect(note(page)).toContainText(/Its clock shows \d\d:\d\d\./);
  hub.answers = [null];
  await seconds(page, 5);
  await expect(note(page).getByRole('heading')).toHaveText('Reconnecting');
  await expect(note(page)).toContainText(/^.*No news from the hub since \d\d:\d\d\./s);
});

test.describe('with a mouse', () => {
  test.use({ hasTouch: false, isMobile: false, viewport: { width: 1360, height: 860 } });

  test('a phone gets a sheet from below, and a window gets a box under the value', async ({ page, hub }) => {
    await show(page, hub, three());
    for (const width of WIDTHS) {
      await resize(page, width);
      await total(page, 'cost').click();
      const place = (await note(page).boundingBox())!;
      const value = (await total(page, 'cost').boundingBox())!;
      expect(await note(page).evaluate((one) => one.matches(':modal')), `${width} px`).toBe(width < 814);
      if (width < 814) {
        expect(place.y + place.height, `${width} px`).toBe(860);
        expect(place.x + place.width / 2, `${width} px`).toBeCloseTo(width / 2, 0);
        expect(place.width, `${width} px`).toBeLessThanOrEqual(640);
      } else {
        expect(place.y, `${width} px`).toBeGreaterThan(value.y + value.height - 1);
        expect(place.y, `${width} px`).toBeLessThan(value.y + value.height + 12);
        expect(place.x, `${width} px`).toBeLessThanOrEqual(value.x);
        expect(place.x + place.width, `${width} px`).toBeGreaterThan(value.x + 40);
      }
      await page.keyboard.press('Escape');
    }
  });

  test('a mouse that waits on a value shows its note, and takes no focus', async ({ page, hub }) => {
    await showWithClock(page, hub, three());
    const rest = () => page.mouse.move(5, 500);
    await rest();
    await total(page, 'power').hover();
    await page.clock.runFor(250);
    await expect(note(page)).toHaveCount(0);
    await page.clock.runFor(100);
    await expect(note(page).getByRole('heading')).toHaveText('Power');
    await expect(focused(page)).toHaveCount(0);
    // It stays while the mouse is in it.
    await close(page).hover();
    await page.clock.runFor(1_000);
    await expect(note(page)).toBeVisible();
    await rest();
    await page.clock.runFor(350);
    await expect(note(page)).toHaveCount(0);
    await expect(focused(page)).toHaveCount(0);
    // Somebody types elsewhere, or reads.
    await total(page, 'power').hover();
    await page.clock.runFor(350);
    await page.keyboard.press('Escape');
    await expect(note(page)).toHaveCount(0);
    await expect(focused(page)).toHaveCount(0);
  });

  test('a click holds a note, and another one closes it', async ({ page, hub }) => {
    await showWithClock(page, hub, three());
    const rest = () => page.mouse.move(5, 500);
    // Before the note has opened by itself, and after that.
    for (const waited of [100, 350]) {
      await rest();
      await total(page, 'power').hover();
      await page.clock.runFor(waited);
      await total(page, 'power').click();
      await expect(note(page)).toBeFocused();
      await page.clock.runFor(1_000);
      await rest();
      await page.clock.runFor(1_000);
      await expect(note(page)).toBeVisible();
      // The mouse only passes by.
      await total(page, 'memory').hover();
      await page.clock.runFor(1_000);
      await expect(note(page).getByRole('heading')).toHaveText('Power');
      await total(page, 'power').click();
      await expect(note(page)).toHaveCount(0);
      await expect(total(page, 'power')).toBeFocused();
    }
    // Another value takes over at once.
    await total(page, 'power').click();
    await total(page, 'memory').click();
    await expect(note(page).getByRole('heading')).toHaveText('Memory');
    await expect(note(page)).toBeFocused();
  });

  test('the same button closes a note with the keyboard too', async ({ page, hub }) => {
    await show(page, hub, three());
    const button = total(page, 'power');
    for (const key of ['Enter', 'Space']) {
      await button.focus();
      await page.keyboard.press(key);
      await expect(note(page)).toBeFocused();
      // The way back with Shift and Tab.
      await button.focus();
      await page.keyboard.press(key);
      await expect(note(page)).toHaveCount(0);
      await expect(button).toBeFocused();
      await expect(button).toHaveAttribute('aria-expanded', 'false');
    }
  });

  test('a press in a note holds it, so that its text can be selected', async ({ page, hub }) => {
    await showWithClock(page, hub, { ...three(), price: null });
    // The mouse can go before the button is up, and after that.
    for (const isLate of [false, true]) {
      await total(page, 'cost').hover();
      await page.clock.runFor(350);
      const { x, y, height } = (await note(page).locator('.cmd').boundingBox())!;
      await page.mouse.move(x + 14, y + height / 2);
      await page.mouse.down();
      await page.mouse.move(x + 200, y + height / 2, { steps: 4 });
      if (isLate) await page.mouse.up();
      expect(await page.evaluate(() => String(getSelection()))).toBe('t3th3r hub price 0.20');
      await page.mouse.move(5, 800);
      await page.clock.runFor(1_000);
      if (!isLate) await page.mouse.up();
      await page.clock.runFor(1_000);
      await expect(note(page)).toBeVisible();
      await page.keyboard.press('Escape');
    }
  });

  test('a small window gets no sheet from a mouse that waits, and a box goes with its place', async ({ page, hub }) => {
    await showWithClock(page, hub, three());
    await total(page, 'power').click();
    await resize(page, 1200);
    await expect(note(page)).toHaveCount(0);
    await resize(page, 390);
    await page.mouse.move(5, 500);
    await total(page, 'power').hover();
    await page.clock.runFor(1_000);
    await expect(note(page)).toHaveCount(0);
  });

  test('a focus that goes on from a box closes it and stays where it went', async ({ page, hub }) => {
    await show(page, hub, three());
    await total(page, 'power').click();
    await total(page, 'memory').focus();
    await expect(note(page)).toHaveCount(0);
    await expect(total(page, 'memory')).toBeFocused();
  });
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });

  test('every target has at least 44 px at every width', async ({ page, hub }) => {
    test.slow();
    await show(page, hub, alert(three(), 'Studio'));
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.locator('button:visible').evaluateAll(small), `${width} px`).toEqual([]);
      for (const button of [total(page, 'alerts'), views(page)]) {
        await button.tap();
        expect(await note(page).evaluate((one) => one.matches(':modal')), `${width} px`).toBe(true);
        expect(await note(page).locator('button').evaluateAll(small), `${width} px`).toEqual([]);
        await page.touchscreen.tap(20, 20);
        await expect(note(page)).toHaveCount(0);
      }
    }
  });

  test('without a machine too', async ({ page, hub }) => {
    // There is a price, but nothing has used energy yet.
    await show(page, hub, nobody());
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.locator('button:visible').evaluateAll(small), `${width} px`).toEqual([]);
    }
  });

  test('a tap on the page behind a sheet only closes it', async ({ page, hub }) => {
    await resize(page, 390);
    await show(page, hub, three());
    await total(page, 'machines').tap();
    const { x, y } = (await total(page, 'cores').boundingBox())!;
    await page.touchscreen.tap(x + 10, y + 10);
    await expect(note(page)).toHaveCount(0);
    await expect(cards(page)).toHaveCount(3);
  });
});
