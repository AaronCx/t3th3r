// What this browser keeps. The hub stores nothing for it, because a paired browser can only read.

import type { Chart } from './lines.ts';
import type { Sort } from './programs.ts';
import { SCHEMES } from './schemes.ts';

export interface Settings {
  /** How many columns the cards have, if the machines and the window allow it. */
  columns: number;
  /** What the graphs show. */
  chart: Chart;
  /** The order of the programs. */
  sort: Sort;
  /** Whether the names of the programs and models are hidden. */
  hide: boolean;
  /** The color theme. scheme.js reads it too. */
  scheme: string;
}

const NAME = 't3th3r';
/** The version of the page for which this tab has loaded it again, and when. */
const PAGE = 't3th3r-page';
const RELOAD_MS = 60_000;

const CHARTS: Chart[] = ['usage', 'power'];
const SORTS: Sort[] = ['cpu', 'memory', 'name'];
const COLUMNS = [1, 2, 3];
const START: Settings = { columns: 3, chart: 'usage', sort: 'cpu', hide: false, scheme: '' };

/** What the browser has kept, and `now` where it has kept nothing. Safari throws already at `localStorage` when
 * somebody has blocked all cookies. So `store` is a function. */
export function load(store: () => Storage, now = START): Settings {
  let kept: Partial<Settings> | null = null;
  try {
    kept = JSON.parse(store().getItem(NAME) ?? 'null');
  } catch {
    // Nobody can read it, so there is none.
  }
  return {
    columns: COLUMNS.find((one) => one === kept?.columns) ?? now.columns,
    chart: CHARTS.find((one) => one === kept?.chart) ?? now.chart,
    sort: SORTS.find((one) => one === kept?.sort) ?? now.sort,
    hide: typeof kept?.hide === 'boolean' ? kept.hide : now.hide,
    scheme: SCHEMES.find(([id]) => id === kept?.scheme)?.[0] ?? now.scheme,
  };
}

export function save(store: () => Storage, settings: Settings) {
  try {
    // The old one must not come back if the new one does not fit.
    store().removeItem(NAME);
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
