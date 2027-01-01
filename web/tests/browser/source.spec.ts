import type { Locator, Page } from '@playwright/test';
import { alert, desk, extremes, flat, fleet, laptop, later, studio, type Device, type Devices } from './answers.ts';
import { expect, test } from './fake.ts';
import { cardOf, cards, chip, isBeside, LINE, misplaced, note, opened, resize, seconds, show, showWithClock, small, style,
  TAB, total, WIDTHS } from './look.ts';

const three = () => fleet(studio(), desk(), laptop());
const close = (page: Page) => note(page).getByRole('button', { name: 'Close' });
/** The values of a card that the agent measures. The keyboard does not stop at them. models.spec.ts has the others. */
const values = (page: Page, name: string) => cardOf(page, name).locator('button[tabindex="-1"]:not(.say, .served)');
const value = (page: Page, name: string, place: string) => cardOf(page, name).locator(`button${place}`);
const head = (page: Page, name: string) => cardOf(page, name).getByRole('heading').getByRole('button');
const list = (page: Page) => opened(page).getByRole('button', { name: /^All \d+ readings with source and age$/ });
const readings = (page: Page) => opened(page).locator('.reading');
/** Nothing is under the title when the list is at its top. */
const placed = async (page: Page) => {
  await note(page).evaluateAll(([one]) => { if (one) one.scrollTop = 0; });
  return page.evaluate(misplaced);
};
const title = (page: Page) => note(page).locator('#note');
const failed = ({ metrics }: Pick<Device, 'metrics'>, name: string, reason: string) => {
  const { unit, source, age_ms } = metrics[name]!;
  metrics[name] = { status: 'unavailable', reason, unit, source, age_ms };
};
const GRAY = 'rgb(168, 162, 158)';
const ORANGE = 'rgb(249, 115, 22)';
/** A PC with a GPU for each of these names. All have watts. */
const many = (...names: string[]) => desk('Desk', (device) => {
  const { metrics } = device.gpus[1]!;
  device.gpus = names.map((value, index) => ({
    key: `0000:0${index + 1}:00.0`, name: { value, source: 'windows_d3dkmt' }, metrics: structuredClone(metrics),
  }));
});
/** A PC with two graphics cards of the same name. */
const twins = (name = 'Desk') => desk(name, ({ gpus }) => {
  const [first, second] = gpus;
  first!.name = { value: 'Example GPU', source: 'windows_d3dkmt' };
  first!.metrics = structuredClone(second!.metrics);
  first!.metrics.vram_total!.value = 4 * 2 ** 30;
  first!.metrics.vram_used!.value = 2 ** 30;
});

for (const width of [1360, 390]) {
  test.describe(`${width} px`, () => {
    test.beforeEach(({ page }) => resize(page, width));

    test('every value on a card opens a note with its source and its age', async ({ page, hub }) => {
      await show(page, hub, fleet(studio('Studio', ({ metrics }) => {
        metrics.system_fan_speed = { status: 'measured', value: 1_000, unit: 'rpm', source: 'macos_smc', age_ms: 600 };
      }), twins()));
      for (const name of ['Studio', 'Desk']) {
        // No text of the upper part of a card is left out.
        expect(await cardOf(page, name).evaluate((card) => {
          const places = card.querySelectorAll('header, .ms, .foot, .more');
          return [...places].flatMap((place) => {
            const texts = document.createTreeWalker(place, NodeFilter.SHOW_TEXT);
            const found: string[] = [];
            while (texts.nextNode()) {
              const { parentElement, textContent } = texts.currentNode;
              // The hardware belongs to the head, which is a button as a whole.
              if (textContent!.trim() && !parentElement!.closest('button, header p')) found.push(textContent!);
            }
            return found;
          });
        })).toEqual([]);
        const all = values(page, name);
        const number = await all.count();
        expect(number).toBe(name === 'Desk' ? 10 : 9);
        const titles = new Set<string>();
        for (let index = 0; index < number; index += 1) {
          const button = all.nth(index);
          await expect(button).toHaveAttribute('aria-label', /\w/);
          await button.click();
          await expect(button).toHaveAttribute('aria-expanded', 'true');
          await expect(title(page)).toHaveText(new RegExp(`^[A-Z][A-Za-z ]+, ${name}$`));
          titles.add(await title(page).innerText());
          await expect(note(page).locator('.big')).not.toHaveText('—');
          await expect(note(page)).toContainText(/\d\.\d s (ago|old)\b/);
          await expect(note(page).locator('.raw')).toHaveText(/^[a-z][a-z0-9_]+(, [a-z][a-z0-9_]+)*$/);
          expect(await placed(page)).toEqual([]);
          await page.keyboard.press('Escape');
          await expect(note(page)).toHaveCount(0);
          await expect(button).toBeFocused();
        }
        expect(titles.size).toBe(number);
      }
    });

    test('a dash says why, when somebody tried, and what comes next', async ({ page, hub }) => {
      await show(page, hub, fleet(desk('Desk', (device) => {
        failed(device, 'cpu_usage', 'read_failed');
        device.power = null;
        failed(device, 'processor_power', 'no_window');
        failed(device.gpus[1]!, 'temperature', 'read_failed');
      }), laptop()));
      await value(page, 'Desk', '.cpu').click();
      await expect(note(page).locator('.big')).toHaveText('—');
      await expect(note(page).locator('.ok')).toHaveText('The system did not give the CPU usage.');
      await expect(note(page)).toContainText('The agent goes on trying, and the value comes by itself');
      await expect(note(page).locator('.raw')).toHaveText('windows_pdh, read_failed');
      await page.keyboard.press('Escape');
      await value(page, 'Desk', '.heat').click();
      await expect(note(page)).toContainText('Tried 0.8 s ago. The agent tries again each second');
      await page.keyboard.press('Escape');
      await value(page, 'Desk', '.power').click();
      await expect(note(page).locator('.row')).toHaveText(
        [/^Graphics card\s120 W\smeasured,/, /^Processor\s—\sin a moment,/], LINE);
      await page.keyboard.press('Escape');
      await value(page, 'Laptop', '.heat').click();
      await expect(note(page).locator('.ok'))
        .toHaveText('The hub has not heard this machine for more than a minute.');
      await page.keyboard.press('Escape');
      await value(page, 'Laptop', '.foot').click();
      await expect(title(page)).toHaveText('State, Laptop');
      await expect(note(page).locator('.ok')).toHaveText(/^Last seen .+ ago\.$/);
    });

    test('the head of a card opens the details of its machine', async ({ page, hub }) => {
      hub.past = () => flat('0000:01:00.0', 'windows_pdh', 186);
      hub.breaks = () => {
        const from_ms = hub.devices.now_ms - 60_000;
        return [{ kind: 'missing', from_ms, to_ms: from_ms + 9_000, ms: 9_000 }];
      };
      await show(page, hub, fleet(studio(), twins()));
      await expect(page.locator('.cap').last()).toContainText('last 5 minutes');
      // The picture and the line of the hardware belong to it too.
      for (const place of ['.picture', 'h2', 'header p']) {
        await cardOf(page, 'Desk').locator(place).scrollIntoViewIfNeeded();
        const { x, y, width: w, height } = (await cardOf(page, 'Desk').locator(place).boundingBox())!;
        await page.mouse.click(x + Math.min(w / 2, 60), y + height / 2);
        await expect(opened(page).locator('legend')).toHaveText('Desk');
        if (await isBeside(page)) {
          await expect(page.getByRole('group', { name: 'Desk', exact: true }), place).toBeFocused();
          await expect(page.getByRole('group', { name: 'Desk', exact: true })).toBeInViewport();
          await expect(note(page)).toHaveCount(0);
          await expect(head(page, 'Desk')).not.toHaveAttribute('aria-expanded');
          await page.getByRole('button', { name: 'Back to the programs' }).click();
          await expect(opened(page).locator('legend')).toHaveText('Example Browser');
          await page.evaluate(() => { scrollTo(0, 0); });
          continue;
        }
        await expect(note(page), place).toBeFocused();
        await expect(note(page)).toHaveAccessibleName('Details Desk');
        await page.keyboard.press('Escape');
        await expect(head(page, 'Desk'), place).toBeFocused();
      }
      await head(page, 'Desk').click();
      const hasDialog = !(await isBeside(page));
      if (hasDialog) expect(await note(page).evaluate((one) => one.matches(':modal'))).toBe(true);
      const headings = opened(page).getByRole('heading', { level: 3 });
      await expect(headings).toHaveText(
        ['Hardware', 'The whole machine', 'Example GPU (2)', 'Example GPU (1)', 'Model servers', 'Power 186 W est.'],
        LINE);
      await expect(opened(page).locator('.bar')).toHaveCount(6);
      await expect(opened(page).locator('.line')).toHaveText([
        /^Example GPU \(2\)\s120 W\smeasured/, /^Example GPU \(1\)\s120 W\smeasured/, /^Processor\s65\.4 W\sestimate/,
        /^Page file\s0 GB\smeasured/], LINE);
      const sentence = 'Graph of the last 5 minutes: Power between 186 W and 186 W';
      await expect(opened(page).getByRole('img', { name: sentence, exact: true })).toBeVisible();
      await expect(opened(page)).toContainText(/Gap at \d\d:\d\d: no data for 9 s\./);
      await expect(readings(page)).toHaveCount(0);
      await expect(list(page)).toHaveText('All 22 readings with source and age');
      await expect(list(page)).toHaveAttribute('aria-expanded', 'false');
      await list(page).click();
      await expect(readings(page)).toHaveCount(22);
      await expect(list(page)).toHaveAttribute('aria-expanded', 'true');
      await expect(readings(page).first())
        .toHaveText(/^CPU usage\s93\.46%\smeasured,\s+Windows counters\s0\.8 s old$/, LINE);
      expect(await placed(page)).toEqual([]);
      if (hasDialog) {
        await close(page).click();
        await expect(note(page)).toHaveCount(0);
        await expect(head(page, 'Desk')).toBeFocused();
      }
      // The way from an alert still ends at the card.
      hub.send(alert(three(), 'Desk'));
      await total(page, 'alerts').click();
      await note(page).locator('.row').click();
      await expect(note(page)).toHaveCount(0);
      await expect(cardOf(page, 'Desk')).toBeFocused();
    });

    test('a note and the details live on while events come', async ({ page, hub }) => {
      await showWithClock(page, hub, fleet(studio(), desk()));
      const spoken = await page.getByRole('status').textContent();
      let all = hub.devices;
      const next = async (change: (device: Device) => void = () => {}) => {
        all = structuredClone(later(all, 1_000));
        change(all.devices[1]!);
        hub.send(all);
        await seconds(page, 1);
      };
      await value(page, 'Desk', '.power').click();
      const box = await note(page).boundingBox();
      await next(({ power }) => { Object.assign(power!, { value: 290, age_ms: 1_200 }); });
      await expect(note(page).locator('.big')).toHaveText('290 W est.', LINE);
      await expect(note(page).locator('.ok')).toHaveText(/^The oldest part is \d\.\d s old\.$/);
      expect(await note(page).boundingBox()).toEqual(box);
      await expect(note(page)).toBeFocused();
      await page.keyboard.press('Escape');

      await head(page, 'Desk').click();
      await list(page).focus();
      await page.keyboard.press('Enter');
      const place = await isBeside(page) ? page.locator('html') : note(page);
      const bottom = await place.evaluate((one) => { one.scrollTop = one.scrollHeight; return one.scrollTop; });
      expect(bottom).toBeGreaterThan(0);
      for (const usage of [10, 11, 12]) await next(({ metrics }) => { metrics.cpu_usage!.value = usage; });
      await expect(readings(page).first()).toContainText('12%');
      expect(await place.evaluate((one) => one.scrollTop)).toBe(bottom);
      await expect(list(page)).toBeFocused();
      // Nobody reads the age out each second.
      expect(await page.getByRole('status').textContent()).toBe(spoken);
      expect(await opened(page).locator('[aria-live], [role="status"], [role="alert"]').count()).toBe(0);
    });

    test('a machine that somebody takes away does not take the page with it', async ({ page, hub }) => {
      await show(page, hub, fleet(studio(), desk()));
      for (const open of [value(page, 'Desk', '.cpu'), head(page, 'Desk')]) {
        await open.click();
        hub.send(fleet(studio()));
        await expect(cards(page)).toHaveCount(1);
        if (await note(page).count() === 0) {
          expect(await isBeside(page)).toBe(true);
          await expect(opened(page).locator('legend')).toHaveText('Example Browser');
          await expect(page.locator('#details')).toBeFocused();
          continue;
        }
        await expect(note(page)).toContainText('The hub does not have this machine any more.');
        await expect(note(page)).toBeFocused();
        await page.keyboard.press('Escape');
        await expect(note(page)).toHaveCount(0);
        // Its button is gone.
        await expect(chip(page)).toBeFocused();
        hub.send(fleet(studio(), desk()));
        await expect(cards(page)).toHaveCount(2);
      }
    });

    test('another main GPU gives the note its values, or none', async ({ page, hub }) => {
      await show(page, hub, fleet(desk()));
      await value(page, 'Desk', '.gpu').click();
      await expect(note(page).locator('.big')).toHaveText('98%');
      const other = fleet(desk('Desk', (device) => { device.main_gpu = '0000:00:02.0'; }));
      hub.send(other);
      await expect(note(page).locator('.big')).toHaveText('0%');
      await expect(note(page)).toBeFocused();
      await page.keyboard.press('Escape');
      await expect(value(page, 'Desk', '.gpu')).toBeFocused();
      hub.send(fleet(desk()));
      await value(page, 'Desk', '.vram').click();
      // This one has no memory of its own, so the card shows the page file.
      hub.send(other);
      await expect(note(page)).toContainText('The card does not show this any more.');
      await page.keyboard.press('Escape');
      await expect(chip(page)).toBeFocused();
      hub.send(fleet(desk()));
      await head(page, 'Desk').click();
      hub.send(other);
      await expect(opened(page).getByRole('heading', { level: 3 }).nth(2)).toHaveText('GPU');
      await expect(await isBeside(page) ? page.locator('#details') : note(page)).toBeFocused();
    });

    test('parts with the same name do not stop the page', async ({ page, hub }) => {
      await show(page, hub, fleet(many('A', 'B', 'C')));
      await value(page, 'Desk', '.power').click();
      const parts = note(page).locator('.row .name');
      await expect(parts).toHaveText(['A', 'B', 'C', 'Processor']);
      // The names come from the agent and can change while the note is open.
      for (const [names, shown] of [
        [['A', 'A', 'A (1)'], ['A (1)', 'A (2)', 'A (1)', 'Processor']],
        [['Processor', 'B'], ['Processor', 'B', 'Processor']],
      ] as const) {
        hub.send(fleet(many(...names)));
        await expect(parts).toHaveText(shown);
      }
      hub.send(fleet(desk('Desk', ({ metrics }) => { metrics.cpu_usage!.value = 40; })));
      await expect(value(page, 'Desk', '.cpu')).toContainText('40%');
      await page.keyboard.press('Escape');
      // They can also be there from the beginning.
      hub.send(fleet(many('Processor', 'A', 'A', 'A (1)')));
      await value(page, 'Desk', '.power').click();
      await expect(parts).toHaveCount(5);
      await page.keyboard.press('Escape');
      await head(page, 'Desk').click();
      await expect(opened(page).locator('.line')).toHaveCount(6);
      await page.keyboard.press('Escape');
      // The hub takes a GPU without a key.
      hub.send(fleet(desk('Desk', (device) => { device.gpus[1]!.key = device.main_gpu = ''; })));
      await head(page, 'Desk').click();
      await expect(opened(page).getByRole('heading', { level: 3 })).toHaveCount(6);
      await list(page).click();
      await expect(readings(page)).toHaveCount(21);
    });

    test('the details have the graph and the gap of their own machine', async ({ page, hub }) => {
      const watts = { Studio: 18, Desk: 186 };
      hub.past = (id) => flat('0000:01:00.0', 'windows_pdh', watts[id as keyof typeof watts]);
      hub.breaks = (id) => {
        const from_ms = hub.devices.now_ms - 60_000;
        const ms = id === 'Desk' ? 9_000 : 20_000;
        return [{ kind: id === 'Desk' ? 'missing' : 'asleep', from_ms, to_ms: from_ms + ms, ms }];
      };
      await show(page, hub, fleet(studio(), desk()));
      for (const [name, number, gap] of [
        ['Desk', 186, 'no data for 9 s'], ['Studio', 18, 'slept, no data for 20 s'],
      ] as const) {
        await head(page, name).click();
        // The newest reading of the Mac is not from its past.
        await expect(opened(page).getByRole('img', { name: new RegExp(`Power between ${number}(\\.0)? W`) }))
          .toBeVisible();
        await expect(opened(page)).toContainText(new RegExp(`Gap at \\d\\d:\\d\\d: ${gap}\\.`));
        await page.keyboard.press('Escape');
      }
    });

    test('the values of a silent machine are gray, and those of its neighbour not', async ({ page, hub }) => {
      await show(page, hub, fleet(studio(), desk('Desk', (device) => {
        device.state = 'stale';
        device.last_seen_ms = device.last_seen_ms! - 20_000;
      })));
      for (const [name, isGray] of [['Desk', true], ['Studio', false]] as const) {
        const is = isGray ? expect : expect.soft;
        await value(page, name, '.power').click();
        for (const place of ['.big', '.row b']) {
          const color = await style(note(page).locator(place), 'color');
          is(color === GRAY, `${name} ${place}`).toBe(isGray);
        }
        await page.keyboard.press('Escape');
        await head(page, name).click();
        for (const place of ['.gauge .value b', '.line b']) {
          const color = await style(opened(page).locator(place), 'color');
          is(color === GRAY, `${name} ${place}`).toBe(isGray);
        }
        await page.keyboard.press('Escape');
      }
    });

    test('while the hub is silent a note says so', async ({ page, hub }) => {
      await showWithClock(page, hub, three());
      await value(page, 'Desk', '.power').click();
      await expect(note(page)).not.toContainText('silent');
      hub.answers = [null];
      await seconds(page, 37);
      await expect(note(page).locator('.ok')).toHaveText(/^The oldest part is 3\d s old\.$/);
      await expect(note(page)).toContainText(
        'The hub is silent, and this is the last value. After a minute the page shows a dash.');
      await page.keyboard.press('Escape');
      await value(page, 'Studio', '.on').click();
      await expect(note(page)).toContainText('The hub is silent, and this is the last state that it knew.');
      await seconds(page, 30);
      await expect(note(page).locator('.big')).toHaveText('not known');
    });

    test('a high value has the color of an alert in its note, and the other GPU has the colors of the card', async ({ page, hub }) => {
      await show(page, hub, fleet(studio('Studio', ({ metrics }) => {
        metrics.memory_pressure = { ...metrics.memory_pressure!, value: 2, high: true };
      }), twins()));
      const color = (place: string) => style(note(page).locator(place), 'color');
      await value(page, 'Studio', '.ram').click();
      expect([await color('.big span'), await color('.big small'), await color('.row b')]).toEqual([ORANGE, GRAY, ORANGE]);
      await expect(note(page)).toContainText('High because macOS says that the pressure is high.');
      await page.keyboard.press('Escape');
      await value(page, 'Studio', '.gpu').click();
      expect(await color('.big span')).toBe('rgb(245, 245, 244)');
      await page.keyboard.press('Escape');
      const own = [];
      for (const place of ['.gpu', '.vram', '.heat']) {
        own.push(await value(page, 'Desk', place).evaluate((one) => getComputedStyle(one).getPropertyValue('--color')));
      }
      await value(page, 'Desk', '.more').click();
      expect(await note(page).locator('.row').evaluateAll((all) =>
        all.map((one) => getComputedStyle(one).getPropertyValue('--color')))).toEqual(own);
    });

    test('the details say what is wrong, and have no button without readings', async ({ page, hub }) => {
      await show(page, hub, fleet(laptop('Laptop', (device) => {
        Object.assign(device, { problems: ['unsupported_version'], last_seen_ms: null, metrics: {}, gpus: [] });
        device.main_gpu = null;
      })));
      await value(page, 'Laptop', '.cpu').click();
      await expect(note(page).locator('.ok'))
        .toHaveText('Its agent does not fit this hub, so the hub cannot use its readings.');
      await page.keyboard.press('Escape');
      await head(page, 'Laptop').click();
      await expect(opened(page))
        .toContainText('Its agent does not fit this hub. Install the same build on both, the hub first.');
      expect(await style(opened(page).locator('.on'), 'color')).toBe(ORANGE);
      await expect(opened(page).getByRole('button')).toHaveCount(0);
    });

    test('nothing old looks new in the details', async ({ page, hub }) => {
      await showWithClock(page, hub, three());
      await head(page, 'Studio').click();
      await list(page).click();
      const number = await readings(page).count();
      expect(number).toBe(20);
      const color = (place: string) => style(opened(page).locator(place), 'color');
      expect(await color('.value b')).not.toBe(GRAY);
      hub.answers = [null];
      await seconds(page, 7);
      await expect(opened(page)).toContainText('The newest reading came 7.6 s ago.');
      expect([await color('.value b'), await color('.line b')]).toEqual([GRAY, GRAY]);
      await seconds(page, 60);
      await expect(opened(page)).toContainText('not known');
      await expect(readings(page)).toHaveCount(6);
      await expect(opened(page).locator('.value b')).toHaveText(['—', '—', '—']);
      await expect(opened(page)).toContainText('Example Chip');
      await expect(opened(page)).toContainText(/Last seen \d\d:\d\d/);
      await expect(readings(page).filter({ hasText: / s old/ })).toHaveCount(0);
    });

    test('a name that somebody made to break the page stands in the title', async ({ page, hub }) => {
      await show(page, hub, extremes());
      const names = ['<img src=x onerror=alert(1)>', 'edisni eht morf', 'W'.repeat(64)];
      for (const [index, name] of names.entries()) {
        const card = cards(page).nth(index + 1);
        await card.locator('button.cpu').click();
        await expect(title(page)).toHaveText(`CPU, ${name}`);
        // One line, with the space around it. Only a name that is too long for that goes on in the next one.
        const height = async (place: Locator) => (await place.boundingBox())!.height;
        if (name.length < 64) expect(await height(title(page))).toBeLessThan(36);
        expect(await placed(page)).toEqual([]);
        await page.keyboard.press('Escape');
        await card.getByRole('heading').getByRole('button').click();
        await expect(opened(page).locator('legend')).toHaveText(name);
        if (name.length < 64) expect(await height(opened(page).locator('legend'))).toBeLessThan(26);
        expect(await placed(page)).toEqual([]);
        await page.keyboard.press('Escape');
      }
      await expect(page.locator('img')).toHaveCount(0);
    });
  });
}

test('the keyboard stops at the head of a card and not at each value', async ({ page, hub }) => {
  // With a dialog also for a mouse.
  await resize(page, 1000);
  await show(page, hub, fleet(studio(), desk()));
  await total(page, 'alerts').focus();
  await page.keyboard.press(TAB);
  await expect(head(page, 'Studio')).toBeFocused();
  // The frame goes around the whole head.
  const frame = await head(page, 'Studio').evaluate((one) => getComputedStyle(one, '::after').outlineStyle);
  expect(frame).toBe('solid');
  await page.keyboard.press(TAB);
  await expect(head(page, 'Desk')).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(note(page)).toBeFocused();
  await page.keyboard.press(TAB);
  await expect(close(page)).toBeFocused();
  await page.keyboard.press(TAB);
  await expect(list(page)).toBeFocused();
  await page.keyboard.press('Enter');
  await expect(readings(page)).toHaveCount(21);
  await expect(list(page)).toBeFocused();
  // A key of the page changes nothing behind it.
  await page.keyboard.press('c');
  await page.keyboard.press('Escape');
  await expect(head(page, 'Desk')).toBeFocused();
  await expect(cardOf(page, 'Desk').locator('.cap')).toContainText('CPU');
});

test('a new kind of reading is in the list with its own name', async ({ page, hub }) => {
  await show(page, hub, fleet(studio('Studio', ({ metrics }) => {
    metrics['<b>future'] = { status: 'guessed', value: 7, unit: 'parsecs', source: 'future_source', age_ms: 100 };
  })));
  await head(page, 'Studio').click();
  await list(page).click();
  await expect(list(page)).toHaveText('All 21 readings with source and age');
  await expect(readings(page).filter({ hasText: 'future' }))
    .toHaveText(/^<b>future\s7 parsecs\sguessed,\s+future_source\s0\.1 s old$/, LINE);
});

test('the title covers what goes under it', async ({ page, hub }) => {
  await page.setViewportSize({ width: 390, height: 700 });
  await show(page, hub, three());
  await head(page, 'Desk').click();
  await list(page).click();
  await expect(readings(page)).toHaveCount(21);
  const isCovered = await note(page).evaluate((one) => {
    const [title, arrow] = ['header', '[aria-expanded] svg'].map((path) => one.querySelector(path)!);
    const middle = (element: Element): [number, number] => {
      const { left, top, width, height } = element.getBoundingClientRect();
      return [left + width / 2, top + height / 2];
    };
    one.scrollTop += middle(arrow!)[1] - middle(title!)[1];
    return title!.contains(document.elementFromPoint(...middle(arrow!)));
  });
  expect(isCovered).toBe(true);
});

test('the longest values stay in their places in the details and in the notes', async ({ page, hub }) => {
  test.slow();
  const all = extremes();
  // A graph with a scale and an old end, and one without a line.
  hub.past = (device) => (device === all.devices[1]!.id ? [] : [{
    metric: 'power', gpu: null, sources: ['windows_nvml', 'windows_pdh'], unit: 'watts', status: 'estimated',
    pieces: [Array.from({ length: 60 }, (_, index) => [index, 4_250])],
  }]);
  await show(page, hub, all);
  for (const index of [0, 1, 3, 5]) {
    await resize(page, 1000);
    await cards(page).nth(index).getByRole('heading').getByRole('button').click();
    await list(page).click();
    for (const width of WIDTHS) {
      await resize(page, width);
      // A sheet, or a box in the middle.
      const isSheet = width < 814 || test.info().project.use.hasTouch;
      await expect(note(page)).toHaveCSS('width', `${isSheet ? Math.min(width, 640) : 760}px`);
      expect(await placed(page), `${index}, ${width} px`).toEqual([]);
      const { x, y, width: w, height } = (await note(page).boundingBox())!;
      expect(x, `${width} px`).toBeGreaterThanOrEqual(0);
      expect(x + w, `${width} px`).toBeLessThanOrEqual(width);
      expect(y + height, `${width} px`).toBeLessThanOrEqual(860);
      expect(await note(page).evaluate((one) => one.scrollWidth - one.clientWidth), `${width} px`).toBe(0);
      await expect(close(page)).toBeInViewport({ ratio: 1 });
      // The value must not take the room of its bar.
      const bars = await note(page).locator('.gauge .bar').evaluateAll((all) => all.map((one) => one.clientWidth));
      expect(Math.min(...bars), `the shortest bar at ${width} px`).toBeGreaterThan(90);
      // In one line on the phones that most people have.
      const labels = await note(page).locator('.fact > :first-child').evaluateAll((all) =>
        all.map((one) => one.clientHeight));
      expect(Math.max(...labels), `the labels of the hardware at ${width} px`).toBeLessThan(30);
      const lines = await list(page).evaluate((one) => {
        const text = document.createRange();
        text.selectNodeContents(one.firstChild!);
        return text.getClientRects().length;
      });
      if (width >= 390) expect(lines, `the lines of the button at ${width} px`).toBe(1);
      const tops = await note(page).locator('.panel :is(h3, .gauge, .line, .chart, .all, .reading)')
        .evaluateAll((all) => all.map((one) => one.getBoundingClientRect().top));
      expect([...tops].sort((a, b) => a - b), `the order at ${width} px`).toEqual(tops);
    }
    await page.keyboard.press('Escape');
  }
  for (const width of WIDTHS) {
    await resize(page, width);
    for (const place of ['.power', '.ram', '.heat', '.more', '.on']) {
      await cards(page).first().locator(`button${place}`).click();
      expect(await placed(page), `${place}, ${width} px`).toEqual([]);
      await page.keyboard.press('Escape');
    }
  }
});

test('the bars of the details have the colors of the card', async ({ page, hub }) => {
  await show(page, hub, fleet(studio('Studio', ({ metrics }) => { metrics.memory_used!.high = true; }), laptop()));
  for (const name of ['Studio', 'Laptop']) {
    const colors = (place: Locator) => place.evaluateAll((all) =>
      all.map((one) => getComputedStyle(one).getPropertyValue('--color')));
    const card = await colors(cardOf(page, name).locator('button:is(.cpu, .ram, .gpu)'));
    await head(page, name).click();
    const [cpu, gpu, ram] = card;
    expect(await colors(opened(page).locator('.gauge:not(.room *)'))).toEqual([cpu, ram, gpu]);
    expect(ram).toBe(name === 'Studio' ? '#F97316' : '#A8A29E');
    await expect(opened(page).locator('.gauge.ram .value b'))
      .toHaveCSS('color', name === 'Studio' ? 'rgb(249, 115, 22)' : 'rgb(245, 245, 244)');
    await page.keyboard.press('Escape');
  }
});

test('a note keeps its size while its age goes on', async ({ page, hub }) => {
  const aged = (ms: number): Devices => {
    const all = fleet(studio(), desk(), desk('Rack'));
    for (const { metrics, gpus, power } of all.devices) {
      for (const some of [metrics, ...gpus.map((gpu) => gpu.metrics)]) {
        for (const metric of Object.values(some)) if (metric.age_ms !== undefined) metric.age_ms = ms;
      }
      if (power) power.age_ms = ms;
    }
    for (const device of all.devices) device.last_seen_ms = all.now_ms - ms;
    all.devices[2]!.state = 'stale';
    return all;
  };
  await show(page, hub, aged(600));
  for (const width of [320, 375, 390, 440, 466, 1360]) {
    await resize(page, width);
    const PLACES =
      [['Desk', '.power'], ['Desk', '.heat'], ['Studio', '.ram'], ['Studio', 'h2 >'], ['Rack', 'h2 >']] as const;
    for (const [name, place] of PLACES) {
      hub.send(aged(600));
      await (place === 'h2 >' ? head(page, name) : value(page, name, place)).click();
      // Beside the programs it stays open for the next machine.
      if (place === 'h2 >' && await readings(page).count() === 0) await list(page).click();
      const box = place === 'h2 >' ? opened(page) : note(page);
      const places = () => box.evaluate((one) => [...one.querySelectorAll('p, li, i, code')].map((part) => {
        const { top, height } = part.getBoundingClientRect();
        return `${top} ${height}`;
      }));
      const before = await places();
      for (const [ms, text] of [[9_900, '9.9 s'], [10_000, '10 s'], [59_000, '59 s']] as const) {
        hub.send(aged(ms));
        await expect(box).toContainText(text);
        expect(await places(), `${name} ${place} ${width} px ${text}`).toEqual(before);
      }
      await page.keyboard.press('Escape');
    }
  }
});

test.describe('with a mouse', () => {
  test.use({ hasTouch: false, isMobile: false, viewport: { width: 1360, height: 860 } });

  test('a mouse that waits on a value shows its note, and on the head nothing', async ({ page, hub }) => {
    await showWithClock(page, hub, fleet(studio(), desk()));
    await value(page, 'Desk', '.vram').hover();
    await page.clock.runFor(350);
    await expect(title(page)).toHaveText('VRAM, Desk');
    await expect(page.locator(':focus')).toHaveCount(0);
    const place = (await note(page).boundingBox())!;
    const own = (await value(page, 'Desk', '.vram').boundingBox())!;
    expect(place.y).toBeGreaterThan(own.y + own.height - 1);
    await page.mouse.move(5, 5);
    await page.clock.runFor(350);
    await expect(note(page)).toHaveCount(0);
    await head(page, 'Desk').hover();
    await page.clock.runFor(1_000);
    await expect(note(page)).toHaveCount(0);
  });

  test('a value at the lower edge has its note above it', async ({ page, hub }) => {
    await page.setViewportSize({ width: 1360, height: 640 });
    // Three in the first row.
    await show(page, hub, fleet(studio('One'), studio('Two'), studio('Three'), desk()));
    for (const place of ['.power', '.foot >']) {
      const button = cardOf(page, 'Desk').locator(place === '.power' ? 'button.power' : '.foot button').last();
      // The bar at the bottom would lie on it.
      await button.evaluate((one) => scrollTo(0, scrollY + one.getBoundingClientRect().bottom - innerHeight + 50));
      await button.click();
      const box = (await note(page).boundingBox())!;
      const own = (await button.boundingBox())!;
      expect(box.y).toBeGreaterThanOrEqual(0);
      expect(box.y + box.height).toBeLessThanOrEqual(own.y);
      await expect(close(page)).toBeInViewport({ ratio: 1 });
      await page.keyboard.press('Escape');
    }
  });

  test('a note is there whole and covers neither its value nor the bar at the bottom', async ({ page, hub }) => {
    // 120 notes.
    test.slow();
    // Three beside each other, so that the last one has no room on its right.
    await show(page, hub, { ...fleet(studio(), twins(), twins('Rack')),
      price: { cents_per_kwh: 20, from: '2026-01-01' } });
    for (const [width, height] of [[1360, 860], [1440, 780], [1000, 700]] as const) {
      await page.setViewportSize({ width, height });
      for (const name of ['Studio', 'Desk', 'Rack']) {
        for (const button of await cardOf(page, name).locator('button[tabindex="-1"]').all()) {
          await button.click();
          const own = await button.evaluate((one) => one.getBoundingClientRect().toJSON());
          const place = await note(page).evaluate((one, own) => {
            const { left, right, top, bottom } = one.getBoundingClientRect();
            const keys = document.querySelector('.keys')!.getBoundingClientRect().top;
            return {
              isIn: left > 0 && top > 0 && right < innerWidth && bottom < Math.min(innerHeight, keys),
              isBeside: left >= own.right || right <= own.left || top >= own.bottom || bottom <= own.top,
              hidden: one.scrollHeight - one.clientHeight,
            };
          }, own);
          expect(place, `${await title(page).innerText()} ${width} px`).toEqual({ isIn: true, isBeside: true, hidden: 0 });
          await page.keyboard.press('Escape');
        }
      }
    }
  });

  test('a note that grows stays in the window', async ({ page, hub }) => {
    await page.setViewportSize({ width: 1360, height: 620 });
    const without = desk('Desk', (device) => {
      device.power = null;
      delete device.metrics.processor_power;
      for (const { metrics } of device.gpus) delete metrics.board_power;
    });
    await show(page, hub, fleet(studio(), without));
    await value(page, 'Desk', '.power').click();
    const before = (await note(page).boundingBox())!;
    hub.send(fleet(studio(), desk()));
    await expect(note(page).locator('.row')).toHaveCount(2);
    await expect.poll(async () => {
      const { y, height } = (await note(page).boundingBox())!;
      return height > before.height && y > 0 && y + height < 620;
    }).toBe(true);
    // Somebody can have scrolled before. The note is 6 px under or above its value then too.
    await page.keyboard.press('Escape');
    const button = value(page, 'Desk', '.cpu');
    await button.click();
    const far = async () => {
      const [one, own] = [(await note(page).boundingBox())!, (await button.boundingBox())!];
      return Math.round(Math.max(one.y - own.y - own.height, own.y - one.y - one.height));
    };
    expect(await far()).toBe(6);
    await page.evaluate(() => scrollTo(0, 100));
    expect(await far()).toBe(6);
    hub.send(fleet(studio(), desk('Desk', ({ metrics }) => { metrics.cpu_usage!.high = false; })));
    await expect(note(page)).not.toContainText('High ');
    await expect.poll(far).toBe(6);
    const { y, height } = (await note(page).boundingBox())!;
    expect([y > 0, y + height < 620]).toEqual([true, true]);
  });

  test('another value takes over, and the details close with a click beside them', async ({ page, hub }) => {
    await resize(page, 1000);
    await show(page, hub, fleet(studio(), desk()));
    await value(page, 'Desk', '.cpu').click();
    await value(page, 'Studio', '.cpu').click();
    await expect(title(page)).toHaveText('CPU, Studio');
    await expect(value(page, 'Desk', '.cpu')).toHaveAttribute('aria-expanded', 'false');
    await head(page, 'Studio').click();
    await expect(note(page)).toHaveCount(1);
    await expect(note(page).locator('legend')).toHaveText('Studio');
    await page.mouse.click(5, 400);
    await expect(note(page)).toHaveCount(0);
    await expect(head(page, 'Studio')).toBeFocused();
  });
});

test.describe('with a finger', () => {
  test.use({ hasTouch: true });

  test('a sheet leaves its value visible, and the page goes back afterwards', async ({ page, hub }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await show(page, hub, fleet(studio(), desk(), laptop()));
    const button = value(page, 'Desk', '.power');
    // At the lower edge.
    await button.evaluate((one) => scrollTo(0, scrollY + one.getBoundingClientRect().bottom - innerHeight + 30));
    const before = await page.evaluate(() => scrollY);
    for (const leave of [() => close(page).tap(), () => page.keyboard.press('Escape')]) {
      await button.tap();
      const own = (await button.boundingBox())!;
      expect(own.y).toBeGreaterThan(0);
      expect(own.y + own.height).toBeLessThanOrEqual((await note(page).boundingBox())!.y);
      await leave();
      await expect(note(page)).toHaveCount(0);
      expect(await page.evaluate(() => scrollY)).toBe(before);
    }
    // One that is visible anyway does not move.
    const state = value(page, 'Desk', '.on');
    await state.evaluate((one) => scrollTo(0, scrollY + one.getBoundingClientRect().top - 100));
    const there = await page.evaluate(() => scrollY);
    await state.tap();
    await expect(note(page)).toHaveCount(1);
    expect(await page.evaluate(() => scrollY)).toBe(there);
    await page.keyboard.press('Escape');
    // Below the last card the page is not long enough by itself, if it cannot read a list and has no table.
    hub.send(fleet(laptop(), studio(), desk('Desk', (device) => {
      device.programs = { status: 'measured' } as Device['programs'];
    })));
    await expect(page.locator('.low')).toHaveCount(0);
    const last = value(page, 'Desk', '.power');
    await page.evaluate(() => scrollTo(0, document.body.scrollHeight));
    const end = await page.evaluate(() => scrollY);
    await last.tap();
    const own = (await last.boundingBox())!;
    expect(own.y + own.height).toBeLessThanOrEqual((await note(page).boundingBox())!.y);
    await close(page).tap();
    await expect(note(page)).toHaveCount(0);
    expect(await page.evaluate(() => scrollY)).toBe(end);
  });

  test('every target of the cards and of the details has at least 44 px', async ({ page, hub }) => {
    test.slow();
    await show(page, hub, extremes());
    for (const width of WIDTHS) {
      await resize(page, width);
      expect(await page.locator('.card button').evaluateAll(small), `${width} px`).toEqual([]);
      await cards(page).first().getByRole('heading').getByRole('button').tap();
      expect(await note(page).locator('button').evaluateAll(small), `${width} px`).toEqual([]);
      await page.keyboard.press('Escape');
    }
  });

  test('each target of a card is where its text is', async ({ page, hub }) => {
    await show(page, hub, fleet(desk()));
    for (const width of [320, 390, 1360]) {
      await resize(page, width);
      // A tap in the middle of a text opens the note of that text and not the one of its neighbour.
      expect(await cardOf(page, 'Desk').evaluate((card) => {
        const texts = document.createTreeWalker(card, NodeFilter.SHOW_TEXT);
        const found: string[] = [];
        let number = 0;
        while (texts.nextNode()) {
          const button = texts.currentNode.parentElement!.closest('button');
          if (!button || !texts.currentNode.textContent!.trim()) continue;
          number += 1;
          const range = document.createRange();
          range.selectNodeContents(texts.currentNode);
          const { x, y, width, height } = range.getBoundingClientRect();
          // The narrowest card leaves out the cents.
          if (width === 0) continue;
          scrollTo(0, scrollY + y - 300);
          const now = range.getBoundingClientRect();
          const hit = document.elementFromPoint(x + width / 2, now.y + height / 2);
          if (!button.contains(hit)) found.push(texts.currentNode.textContent!);
        }
        return number > 20 ? found : [`only ${number} texts`];
      }), `${width} px`).toEqual([]);
    }
  });
});
