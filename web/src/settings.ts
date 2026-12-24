// What this browser keeps. The hub stores nothing for it, because a paired browser can only read.

import type { Chart } from './lines.ts';

export interface Settings {
  /** What the graphs show. */
  chart: Chart;
}

const NAME = 't3th3r';

/** Safari throws already at `localStorage` when somebody has blocked all cookies. So `store` is a function. */
export function load(store: () => Storage): Settings {
  let kept: Partial<Settings> | null = null;
  try {
    kept = JSON.parse(store().getItem(NAME) ?? 'null');
  } catch {
    // Nobody can read it, so there is none.
  }
  return { chart: kept?.chart === 'power' ? 'power' : 'usage' };
}

export function save(store: () => Storage, settings: Settings) {
  try {
    store().setItem(NAME, JSON.stringify(settings));
  } catch {
    // Then the choice counts only until the page closes.
  }
}
