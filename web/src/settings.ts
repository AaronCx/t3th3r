// What this browser keeps. The hub stores nothing for it, because a paired browser can only read.

import type { Chart } from './lines.ts';

export interface Settings {
  /** What the graphs show. */
  chart: Chart;
}

const NAME = 't3th3r';
/** The version of the page for which this tab has loaded it again, and when. */
const PAGE = 't3th3r-page';
const RELOAD_MS = 60_000;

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

const kept = (store: () => Storage): string[] => store().getItem(PAGE)?.split(' ') ?? [];

export function lastPage(store: () => Storage): string | null {
  try {
    return kept(store)[0] ?? null;
  } catch {
    return null;
  }
}

/** Whether the tab may load itself again now, and has kept that it does. Otherwise it could do that for ever: if it
 * keeps nothing, or if the hub names two versions in turn. */
export function keepPage(store: () => Storage, version: string, time: number): boolean {
  try {
    if (Math.abs(time - Number(kept(store)[1])) < RELOAD_MS) return false;
    store().setItem(PAGE, `${version} ${time}`);
    return lastPage(store) === version;
  } catch {
    return false;
  }
}
