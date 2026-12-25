// How the tests open the page and what they look at.
import type { Locator, Page } from '@playwright/test';
import type { Devices } from './answers.ts';
import { expect, type Fake } from './fake.ts';

export const WIDTHS =
  [320, 360, 375, 389, 390, 430, 466, 669, 678, 813, 814, 951, 1215, 1216, 1330, 1359, 1360, 1440];
/** Without the other key, WebKit on a Mac goes only to a field for text. */
export const TAB = 'Alt+Tab';
export const LINE = { useInnerText: true, ignoreCase: true };

export const cards = (page: Page) => page.getByRole('article');
export const cardOf = (page: Page, name: string) =>
  cards(page).filter({ has: page.getByRole('heading', { name, exact: true }) });
/** A part of the card with this name. */
export const part = (page: Page, name: string, place: string) => cardOf(page, name).locator(place);
export const chip = (page: Page) => page.locator('.state');
/** One of the numbers of the whole fleet. */
export const total = (page: Page, kind: string) => page.locator(`.st.${kind}`);
export const note = (page: Page) => page.getByRole('dialog');
/** What the head of a card has opened: the details in the dialog, or those beside the programs. */
export const opened = (page: Page) => page.locator('.note .details, body:not(:has(.note)) .low .details');
/** Whether the details of a machine have their place beside the programs. */
export const isBeside = (page: Page) =>
  page.evaluate(() => matchMedia('(min-width: 1216px) and (pointer: fine)').matches);
export const resize = (page: Page, width: number) => page.setViewportSize({ width, height: 860 });

/** Opens the page while its clock stands, so that nothing gets old. */
export async function show(page: Page, hub: Fake, devices: Devices) {
  hub.devices = devices;
  await page.clock.setFixedTime(devices.now_ms);
  await page.goto('/');
  await expect(chip(page)).toContainText('Live');
}

/** Opens the page with a clock that only the test moves. */
export async function showWithClock(page: Page, hub: Fake, devices: Devices) {
  hub.devices = devices;
  await page.clock.install({ time: devices.now_ms - 1_000 });
  await page.clock.pauseAt(devices.now_ms);
  await page.goto('/');
  await expect(chip(page)).toContainText('Live');
}

export const seconds = (page: Page, number: number) => page.clock.runFor(number * 1_000);

export const style = (place: Locator, name: string) =>
  place.first().evaluate((one, name) => getComputedStyle(one).getPropertyValue(name), name);
export const edges = (place: Locator) => place.first().evaluate((one) => {
  const text = document.createRange();
  text.selectNodeContents(one);
  const { left, right } = text.getBoundingClientRect();
  return { left, right };
});

/** Buttons that a tap misses 22 px away from their middle. */
export const small = (all: Element[]): string[] => all.filter((one) => {
  one.scrollIntoView({ block: 'center' });
  const { x, y, width, height } = one.getBoundingClientRect();
  const hits = ([dx, dy]: number[]) =>
    one.contains(document.elementFromPoint(x + width / 2 + dx, y + height / 2 + dy));
  return ![[-21.5, 0], [21.5, 0], [0, -21.5], [0, 21.5]].every(hits);
}).map(({ className, textContent }) => className || textContent);

/** Texts that leave their place or run into another one, and a page that is too wide. */
export function misplaced(): string[] {
  const { scrollWidth, clientWidth } = document.documentElement;
  const found = scrollWidth > clientWidth ? [`the page has ${scrollWidth} px`] : [];
  for (const box of document.querySelectorAll('.card, .top, .sub, .stats, .box, .keys, .note .in, .panel, .tr')) {
    const { left, right, bottom } = box.getBoundingClientRect();
    const { paddingLeft, paddingRight } = getComputedStyle(box);
    const place = { left: left + parseFloat(paddingLeft) - 2, right: right - parseFloat(paddingRight) + 2, bottom };
    const all: { node: Node; text: string; left: number; right: number; top: number; bottom: number }[] = [];
    const nodes = document.createTreeWalker(box, NodeFilter.SHOW_TEXT);
    while (nodes.nextNode()) {
      const node = nodes.currentNode;
      if (getComputedStyle(node.parentElement!).visibility === 'hidden') continue;
      const text = node.textContent!.trim();
      const range = document.createRange();
      range.selectNodeContents(node);
      for (const rect of range.getClientRects()) {
        let { left, right, top, bottom } = rect;
        // The part behind "…" is not there, and neither is a line for which a field has no room.
        for (let one = node.parentElement!; one !== box; one = one.parentElement!) {
          const { overflowX, overflowY } = getComputedStyle(one);
          const clip = one.getBoundingClientRect();
          if (overflowX !== 'visible') [left, right] = [Math.max(left, clip.left), Math.min(right, clip.right)];
          if (overflowY !== 'visible') [top, bottom] = [Math.max(top, clip.top), Math.min(bottom, clip.bottom)];
        }
        [top, bottom] = [top + 1, bottom - 1];
        if (right - left > 1 && bottom - top > 1) all.push({ node, text, left, right, top, bottom });
      }
    }
    for (const [index, one] of all.entries()) {
      if (one.left < place.left || one.right > place.right || one.bottom > place.bottom) {
        found.push(`"${one.text}" leaves its place`);
      }
      for (const other of all.slice(index + 1)) {
        if (one.node !== other.node && one.left < other.right - 1 && other.left < one.right - 1
          && one.top < other.bottom && other.top < one.bottom) found.push(`"${one.text}" runs into "${other.text}"`);
      }
    }
  }
  return found;
}
