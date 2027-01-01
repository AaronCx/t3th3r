// What a note says about a number of the whole fleet or about the connection.

import { clock } from './age.ts';
import type { components } from './api.d.ts';
import { inWords } from './cost.ts';
import type { Name } from './names.ts';
import { DASH, count } from './numbers.ts';
import { rows, totals, type Behind, type Row, type Sum } from './totals.ts';
import { CLOSED, WAITING, type CHIPS } from './words.ts';

type Devices = components['schemas']['Devices'];

export interface About {
  title: string;
  /** The machine, if this is about one. */
  name: Name | null;
  sum: Sum;
  /** The number has the color of an alert. */
  isHigh: boolean;
  /** `kind` is the one of the color, if not all rows have the same. `isOld`: only this row, so a part of the sum. */
  rows: (Row & { kind?: string; isHigh?: boolean; isOld?: boolean })[];
  texts: string[];
  /** Empty if there is nothing to type. */
  command: string;
  /** The words of the agent for the source and the reason. */
  code: string;
  /** The machine is silent, so this is an old value. */
  isDimmed: boolean;
}

const TITLES: Record<Behind, string> = {
  machines: 'Machines online',
  cores: 'CPU cores',
  gpu: 'GPU',
  memory: 'Memory',
  power: 'Power',
  cost: 'Cost',
  energy: 'Energy today',
  streams: 'Active streams',
};
const LEAST = 'At least this much. The loss in power supplies, monitors, parts of a PC that nobody measures, '
  + 'and fixed fees are not in it.';
const MONTH = 'For the month: only if they draw this much for 30 days. It is no forecast.';
export const STREAMS = 'A stream is one answer that a model writes right now. T3TH3R does not ask for them yet.';
/** Also if the hub could not read the price that it has. */
const SET = 'If you have not set a price yet, do it on the computer with the hub, in dollars for a kilowatt-hour:';

export function about(kind: Behind, all: Devices, now: number, isKnown: boolean): About {
  const sum = totals(all, now, isKnown)[kind];
  const one = {
    title: TITLES[kind], name: null, sum, isHigh: false, texts: [], command: '', code: '', isDimmed: false,
  };
  const { price } = all;
  if (kind !== 'cost' && kind !== 'energy') {
    return { ...one, rows: rows(kind, all, now, isKnown), texts: kind === 'streams' ? [STREAMS] : [] };
  }
  if (!price) {
    const list = kind === 'cost' ? [] : rows(kind, all, now, isKnown);
    return { ...one, rows: list, texts: [SET], command: 't3th3r hub price 0.20' };
  }
  const since = `${price.cents_per_kwh} cent${price.cents_per_kwh === 1 ? '' : 's'} per kWh since ${price.from}.`;
  const least = one.sum.value === DASH ? [] : kind === 'cost' ? [LEAST, MONTH] : [LEAST];
  return {
    ...one, sum: { ...one.sum, unit: inWords(one.sum.unit) }, rows: rows(kind, all, now, isKnown),
    texts: [...least, since],
  };
}

export const alertsTitle = (number: number, isKnown: boolean): string =>
  !isKnown ? 'Alerts' : number === 0 ? 'No alert' : count(number, 'alert');

/** `heard` is the time of the last news by the clock of the hub. */
export function connection(word: keyof typeof CHIPS, heard: number | null, now: number): string {
  if (word === 'closed') {
    return CLOSED;
  }
  if (heard === null) {
    return WAITING;
  }
  return word === 'live'
    ? `The hub sends new readings each second. Its clock shows ${clock(now, now)}.`
    : `No news from the hub since ${clock(heard, now)}. The page connects again by itself.`;
}
