// What a screen reader and a keyboard find, and what somebody sees without colors, without movement or with a large
// text.
import type { Page } from '@playwright/test';
import { alert, desk, type Devices, extremes, fleet, laptop, later, list, nobody, studio } from './answers.ts';
import { expect, type Fake, test } from './fake.ts';
import { cardOf, cards, chip, misplaced, note, resize, seconds, show, showWithClock, style, TAB, total }
  from './look.ts';

const mac = () => list(studio(), ['python3', 6.1, 2.2], ['node', 2.2, 1.4]);
const three = () => alert(fleet(mac(), list(desk(), ['model-server', 62.4, 5.2]), laptop()), 'Studio');
const spoken = (page: Page) => page.getByRole('status');
/** The levels and the texts of all headings that a screen reader finds. */
const headings = async (page: Page) => (await page.locator('body').ariaSnapshot())
  .split('\n').flatMap((line) => /- heading "(.*)" \[level=(\d)\]/.exec(line)?.slice(1, 3).reverse().join(' ') ?? []);

/** Names that lead to nothing, and buttons that say nothing. */
function untrue(): string[] {
  const names = ['aria-controls', 'aria-labelledby', 'aria-describedby', 'for'];
  const ids = [...document.querySelectorAll('[id]')].map(({ id }) => id);
  return [
    ...ids.filter((id, index) => ids.indexOf(id) !== index).map((id) => `two parts with the id ${id}`),
    ...names.flatMap((name) => [...document.querySelectorAll(`[${name}]`)].flatMap((one) =>
      one.getAttribute(name)!.split(' ').filter((id) => !ids.includes(id)).map((id) => `${name} ${id}`))),
    ...[...document.querySelectorAll('[aria-hidden="true"] :is(button, a, [tabindex])')].map((one) => `hidden ${one}`),
  ];
}

test('one heading for the page, and the others in their order', async ({ page, hub }) => {
  const programs = ['2 Programs', '2 model-server', '3 Desk', '3 Desk, power 186 W est.'];
  await show(page, hub, three());
  for (const width of [1360, 951, 390]) {
    await resize(page, width);
    expect(await headings(page), `${width} px`).toEqual(['1 Fleet', '2 Studio', '2 Desk', '2 Laptop', ...programs]);
  }
  // On a phone nobody sees the first one, but it is there.
  expect(await style(page.getByRole('heading', { level: 1 }), 'clip-path')).toBe('inset(50%)');
  await cardOf(page, 'Desk').locator('.head').click();
  const all = (await headings(page)).map((one) => Number(one[0]));
  for (const [index, level] of all.entries()) {
    expect(level, `${all}`).toBeLessThanOrEqual((all[index - 1] ?? 1) + 1);
  }
  await expect(note(page).getByRole('heading').first()).toHaveText('Details');
  await page.keyboard.press('Escape');
  hub.send(nobody());
  await expect(cards(page)).toHaveCount(0);
  expect(await headings(page)).toEqual(['1 Fleet', '2 No machine yet']);
});

test('the parts of the page, and a name for each button', async ({ page, hub }) => {
  await show(page, hub, three());
  for (const role of ['banner', 'main', 'contentinfo'] as const) await expect(page.getByRole(role)).toHaveCount(1);
  await expect(page.getByRole('region', { name: 'All machines together' })).toBeVisible();
  await expect(page.getByRole('region', { name: 'Programs and details' })).toBeVisible();
  for (const name of ['Studio', 'Desk', 'Laptop']) {
    const card = page.getByRole('article', { name, exact: true });
    await expect(card.getByRole('img')).toHaveCount(1);
    await expect(card.getByRole('img')).toHaveAccessibleName(/^Graph[^.:]*: [^.]+$/);
  }
  await expect(chip(page)).toHaveAccessibleName('Connection to the hub: Live');
  const keys = ['t', '?'].map((key) => `.keys [aria-keyshortcuts="${key}"]`);
  for (const open of ['', '.head', '.st.power', '.state', '.mode', ...keys]) {
    if (open) await page.locator(open).first().click();
    expect(await page.evaluate(untrue), open).toEqual([]);
    const tree = await page.locator('body').ariaSnapshot();
    expect(tree.split('\n').filter((line) => /- (button|tab|img|dialog|group|region|row)( \[.*)?:?$/.test(line)), open)
      .toEqual([]);
    if (await note(page).count() > 0) await page.keyboard.press('Escape');
  }
});

test('the Tab key goes through the page from the top to the bottom', async ({ page, hub, browserName }) => {
  await resize(page, 1360);
  await show(page, hub, three());
  const found: string[] = [];
  for (let step = 0; step < 40; step += 1) {
    await page.keyboard.press(browserName === 'webkit' ? TAB : 'Tab');
    const name = await page.evaluate(() => {
      const one = document.activeElement as HTMLElement;
      if (one === document.body) return '';
      const { outlineStyle } = getComputedStyle(one, one.matches('.head') ? '::after' : null);
      return `${one.ariaLabel ?? one.innerText.split('\n')[0]}${outlineStyle === 'solid' ? '' : ' without a frame'}`;
    });
    if (name === '') break;
    found.push(name.toLowerCase().trim());
  }
  expect(found.map((name) => name.replace(/[:,].*/, ''))).toEqual([
    'fleet monitor', 'connection to the hub', expect.stringMatching(/today$/),
    'one column', 'two columns', 'three columns',
    'machines online', 'cpu cores', 'gpu', 'memory', 'power', 'cost', 'energy today', 'active streams', 'alerts',
    'studio', 'desk', 'laptop', 'all 3', expect.stringMatching(/^▶/),
    'sort', 'machine', 'chart', 'hide names', 'columns', 'theme', 'explain',
  ]);
});

/** The next event, one second later. */
async function next(page: Page, hub: Fake, all: Devices) {
  const cores = hub.devices.totals.cpu_cores!.value + 1;
  const event = later(all, 1_000);
  hub.send({ ...event, totals: { ...event.totals, cpu_cores: { ...event.totals.cpu_cores!, value: cores } } });
  await seconds(page, 1);
  await expect(total(page, 'cores')).toContainText(`${cores}`);
}

test('a screen reader hears a new state and an alert, and nothing while only numbers change', async ({ page, hub }) => {
  test.slow();
  await page.addInitScript(() => {
    const said: string[] = [];
    Object.assign(window, { said });
    new MutationObserver((all) => {
      const lively = '[role=status], [role=alert], [aria-live]';
      for (const { target } of all) {
        const place = (target instanceof Element ? target : target.parentElement)?.closest(lively);
        if (place) said.push(place.textContent!.trim());
      }
    }).observe(document, { subtree: true, childList: true, characterData: true });
  });
  const said = () => page.evaluate(() => (window as unknown as { said: string[] }).said.splice(0));
  await showWithClock(page, hub, fleet(mac(), desk(), laptop()));
  await expect(spoken(page)).toHaveText('Live');
  await said();
  for (let event = 1; event <= 100; event += 1) {
    const all = structuredClone(hub.devices);
    for (const { metrics } of all.devices.slice(0, 2)) metrics.cpu_usage!.value = (event * 7) % 100;
    all.devices[0]!.programs!.by_cpu.reverse();
    await next(page, hub, all);
  }
  expect(await said()).toEqual([]);

  const change = async (edit: (all: Devices) => void) => {
    const all = structuredClone(hub.devices);
    edit(all);
    await next(page, hub, all);
  };
  await change((all) => { all.devices[1]!.state = 'stale'; });
  await expect(spoken(page)).toHaveText('Desk: stale.');
  // The seconds of the silence are no news.
  await change((all) => { all.devices[1]!.last_seen_ms! -= 3_000; });
  expect(new Set(await said())).toEqual(new Set(['Desk: stale.']));
  await change((all) => { all.alerts = [{ kind: 'heat', device: 'Studio', since_ms: null }]; });
  await expect(spoken(page)).toHaveText('Alert: Studio is hot.');
  await change((all) => { all.alerts = []; all.devices[1]!.state = 'online'; });
  await expect(spoken(page)).toHaveText('Desk: online. This alert is over: Studio is hot.');
  await said();
  await change(() => {});
  expect(await said()).toEqual([]);
  // While the hub is away nobody knows the states, so nothing is said about them.
  const before = hub.devices;
  hub.leave();
  await seconds(page, 70);
  await expect(spoken(page)).toHaveText(/^Hub unreachable\./);
  expect((await said()).join(' ')).not.toMatch(/Desk|Studio|Laptop/);
  // Right after a try, so that the page does not connect by itself before the click.
  await expect.poll(async () => {
    await seconds(page, 1);
    return page.locator('.told .next').textContent();
  }, { intervals: [20] }).toBe('Next try in 9 s.');
  const after = structuredClone(before);
  after.devices[2]!.state = 'online';
  hub.devices = later(after, 70_000);
  hub.back();
  await page.getByRole('button', { name: 'Try now' }).click();
  await expect(spoken(page)).toHaveText('Live. Laptop: online.');
});

test('what happens behind an open sheet is said after it', async ({ page, hub }) => {
  // The page behind a sheet is not there for a screen reader, and neither is the text that it says.
  const text = () => page.locator('[role=status]').textContent();
  await showWithClock(page, hub, fleet(mac(), desk(), laptop()));
  await expect(spoken(page)).toHaveText('Live');
  await page.keyboard.press('?');
  const all = structuredClone(hub.devices);
  all.devices[1]!.state = 'stale';
  await next(page, hub, all);
  await next(page, hub, alert(all, 'Studio'));
  expect(await text()).toBe('Live');
  await page.keyboard.press('Escape');
  await expect(note(page)).toHaveCount(0);
  await seconds(page, 1);
  await expect(spoken(page)).toHaveText('Desk: stale. Alert: Studio is offline.');
  const before = await text();
  await page.keyboard.press('?');
  hub.leave();
  await seconds(page, 7);
  await expect(chip(page)).toHaveText('Reconnecting');
  expect(await text()).toBe(before);
  await page.keyboard.press('Escape');
  await seconds(page, 1);
  await expect(spoken(page)).toHaveText('Reconnecting');
});

test('nothing on the page moves by itself', async ({ page, hub }) => {
  await page.emulateMedia({ reducedMotion: 'reduce' });
  await show(page, hub, three());
  for (const key of ['c', 's', '1', '?']) {
    await page.keyboard.press(key);
    const moving = await page.evaluate(() => [
      document.getAnimations().length,
      ...[...document.querySelectorAll('*')].filter((one) => {
        const { transitionDuration, animationName, scrollBehavior } = getComputedStyle(one);
        return !/^0s(, 0s)*$/.test(transitionDuration) || animationName !== 'none' || scrollBehavior !== 'auto';
      }),
    ]);
    expect(moving).toEqual([0]);
  }
});

test('without the colors of the page each state can still be seen', async ({ page, hub, browserName }) => {
  test.skip(browserName === 'webkit', 'WebKit has no such mode.');
  await resize(page, 1360);
  await page.emulateMedia({ forcedColors: 'active' });
  await show(page, hub, three());
  const [alerted, calm] = [cardOf(page, 'Studio'), cardOf(page, 'Desk')];
  expect(await style(alerted, 'border-top-width')).not.toBe(await style(calm, 'border-top-width'));
  // The length of a bar is its value, and this one is high.
  const parts = await calm.locator('.bar').first().evaluate((one) =>
    [one, one.firstElementChild!].map((part) => getComputedStyle(part).backgroundColor));
  expect(parts[1]).toBe('rgb(249, 115, 22)');
  // Orange is only a color.
  expect(await style(calm.locator('.high .n'), 'text-decoration-line')).toBe('underline');
  const pressed = page.locator('.lay [aria-pressed="true"]');
  expect(await style(pressed, 'outline-style')).toBe('solid');
  expect(await style(page.locator('.lay [aria-pressed="false"]'), 'outline-style')).toBe('none');
  await expect(page.locator('.tr.sel')).toContainText('▶');
  expect(await page.evaluate(misplaced)).toEqual([]);
});

test('twice as large there is still everything', async ({ page, hub }) => {
  await show(page, hub, extremes());
  // This is what a browser does at 200%: the page has half the width.
  for (const width of [1360, 1440, 1280, 1024, 814]) {
    await resize(page, width / 2);
    expect(await page.evaluate(misplaced), `${width} px at 200%`).toEqual([]);
    await expect(cards(page).first()).toBeVisible();
  }
});
