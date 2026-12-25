// Keeps what somebody sees in its place when the page above or below it changes.

/** So long the table needs for its new height after another width. */
const SETTLE_MS = 300;

/** The browser scrolls up if the page gets too short for the place where somebody has scrolled to, and then a row runs
 * away from the mouse. So `part`, the last one of the page, keeps the height that this place needs. The empty space
 * below its content goes away when somebody scrolls up. */
export function keepPlace(part: HTMLElement) {
  const page = document.documentElement;
  let width = innerWidth;
  let resized = -Infinity;
  const drop = () => { part.style.minHeight = ''; };

  const onscroll = () => {
    if (performance.now() - resized < SETTLE_MS) return;
    // Safari scrolls over the end for a moment.
    const below = Math.max(0, page.scrollHeight - page.clientHeight - scrollY);
    part.style.minHeight = `${Math.max(0, part.offsetHeight - below)}px`;
  };
  // On a phone the height also changes with the bars of the browser, while somebody scrolls.
  const onresize = () => {
    if (innerWidth === width) return;
    width = innerWidth;
    resized = performance.now();
    drop();
  };
  // A `ResizeObserver` would complain, because the table changes its own height in one.
  const watcher = new MutationObserver(() => {
    const ends = [...part.children].map((one) => one.getBoundingClientRect().bottom);
    // Almost nothing would be left on the screen.
    if (Math.max(...ends) < innerHeight / 4) drop();
  });
  watcher.observe(part, { attributes: true, childList: true, subtree: true });
  addEventListener('scroll', onscroll, { passive: true });
  addEventListener('resize', onresize);
  return () => {
    watcher.disconnect();
    removeEventListener('scroll', onscroll);
    removeEventListener('resize', onresize);
  };
}

/** What has stayed in its place, how far from the upper edge, and where the page was then. */
let held: { part: Element; top: number; at: number } | null = null;

/** Before the cards get other columns. The answer brings the part that somebody looks at back to its place. */
export function keepSight(): () => void {
  const parts = [...document.querySelectorAll('.card, .low, .keys')];
  const height = (part: Element) => {
    const { top, bottom } = part.getBoundingClientRect();
    return Math.min(bottom, innerHeight) - Math.max(top, 0);
  };
  const seen = parts.filter((part) => height(part) > 0);
  const find = (rule: string) => seen.find((part) => part.matches(rule));
  const used = find(':focus-within, .keys:hover');
  // Without a movement since the last time it is the same part, so that the way back ends where it began.
  if (held?.at !== scrollY || !held.part.isConnected || (used && used !== held.part)) {
    const largest = [...seen].sort((a, b) => height(b) - height(a))[0];
    // At the top of the page somebody sees the head too, and that stays.
    const part = used ?? (scrollY > 0 ? find(':hover') ?? largest : null);
    held = part ? { part, top: part.getBoundingClientRect().top, at: scrollY } : null;
  }
  return () => {
    if (!held) return;
    scrollBy(0, held.part.getBoundingClientRect().top - held.top);
    held.at = scrollY;
  };
}
