// The longest and strangest names of machines, graphics cards and programs. What is cut on the page is whole in what a
// tap on it opens.
import type { Page } from '@playwright/test';
import { alert, desk, type Device, fleet, laptop, list, studio } from './answers.ts';
import { expect, test } from './fake.ts';
import { cardOf, misplaced, note, opened, resize, show, total } from './look.ts';

const WIDE = 'W'.repeat(64);
const HEBREW = 'מחשב בחדר הקטן שבקצה המסדרון הארוך של הבית';
const ARABIC = 'حاسوب محمول في الغرفة الصغيرة في نهاية الممر الطويل';
const CARD = 'Example Graphics Card with a very long name and 24 GB, second edition';
const PROGRAM = 'P'.repeat(80);

const cards = ({ gpus }: Device) => {
  gpus[0]!.name = { value: CARD, source: 'windows_d3dkmt' };
  gpus[1]!.name = { value: 'G'.repeat(64), source: 'windows_d3dkmt' };
};
const strange = () => {
  const all = fleet(list(desk(WIDE, cards), [PROGRAM, 40, 3], ['python3', 9, 1]),
    list(studio(`${WIDE} (2)`), [HEBREW, 5, 1]), desk('W', cards), studio(HEBREW), laptop(ARABIC), laptop('W (2)'));
  return alert(all, WIDE, 'W', HEBREW, ARABIC);
};
/** Texts of which a part cannot be seen. */
const cut = (page: Page, place: string) => page.locator(place).evaluateAll((all) =>
  all.flatMap((one) => [one, ...one.querySelectorAll('*')]).filter((one) => {
    const { overflowX, overflowY } = getComputedStyle(one);
    return (overflowX !== 'visible' && one.scrollWidth > one.clientWidth + 1 && one.clientWidth > 0)
      || (overflowY === 'hidden' && one.scrollHeight > one.clientHeight + 1 && one.clientHeight > 0);
  }).map((one) => `${one.tagName} ${one.className}: ${one.textContent!.trim().slice(0, 30)}`));

for (const width of [1360, 951, 390, 320]) {
  test(`${width} px: what a tap opens has each name as a whole`, async ({ page, hub }) => {
    await resize(page, width);
    await show(page, hub, strange());
    expect(await page.evaluate(misplaced)).toEqual([]);
    const open = async (place: string, ...names: string[]) => {
      await page.locator(place).first().click();
      const box = await note(page).count() > 0 ? '.note' : '.low .details';
      for (const name of names) await expect(page.locator(box), place).toContainText(name);
      expect(await cut(page, box), place).toEqual([]);
      expect(await page.evaluate(misplaced), place).toEqual([]);
      if (box === '.note') await page.keyboard.press('Escape');
    };
    await open('.card .cpu', WIDE);
    await open('.card .more', WIDE, CARD);
    await open('.st.alerts', WIDE, HEBREW, ARABIC);
    await open('.st.gpu', WIDE, HEBREW, ARABIC);
    await open('.card .head', WIDE, CARD);
    await open('.tr[aria-selected]', PROGRAM, WIDE);
  });
}

test('names that are equal or turn the line around stay apart', async ({ page, hub }) => {
  await show(page, hub, strange());
  for (const name of ['W', 'W (2)', HEBREW, ARABIC, `${WIDE} (2)`]) {
    await expect(cardOf(page, name)).toHaveCount(1);
  }
  // The number behind a name is never cut, also in the table and the tabs.
  const numbers = page.locator('.card h2 i, .tr .where i, .tabs i').filter({ hasText: '2' });
  for (const width of [1360, 951, 390]) {
    await resize(page, width);
    expect(await numbers.evaluateAll((all) => all.map((one) => {
      const line = one.closest('h2, .where, button')!.getBoundingClientRect();
      const { left, right } = one.getBoundingClientRect();
      return left >= line.left && right <= line.right + 0.5;
    })), `${width} px`).toEqual([true, true, true, true]);
  }
  // A name from the right loses its end and not its beginning.
  const name = page.locator('.what bdi').filter({ hasText: HEBREW });
  expect(await name.evaluate((one) => [getComputedStyle(one).direction, one.scrollWidth > one.clientWidth]))
    .toEqual(['rtl', true]);
  await cardOf(page, 'W (2)').locator('.head').click();
  await expect(opened(page).locator('legend')).toHaveText('W (2)');
  await expect(total(page, 'alerts')).toContainText('4');
});
