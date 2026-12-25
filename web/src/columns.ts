// How many columns the cards have.

/** Never more than the window has `room` for. Four machines look better in two rows of two. */
export const mostColumns = (machines: number, room: number): number => Math.min(machines === 4 ? 2 : machines, room);

/** The same widths as in the style of the page. */
export const roomNow = (): number =>
  1 + [814, 1216].filter((width) => matchMedia(`(min-width: ${width}px)`).matches).length;
