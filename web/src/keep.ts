// Keeps what somebody sees in its place when the end of the page moves up.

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
