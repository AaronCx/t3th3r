// How old a reading is. The two clocks of the hub and of this browser do not have to agree. "Own" times are
// `Date.now()`, because `performance.now()` can stand still while the computer sleeps.

import { duration } from './numbers.ts';

/** A clock has gone, or an event has waited, for longer than any connection that is still good. */
export const JUMP_MS = 10_000;
/** A first event that takes longer makes every age larger. */
const SLOW_MS = 3_000;
const OLD_MS = 5_000;
const GONE_MS = 60_000;
const DAY_MS = 24 * 3_600_000;

/** What a connection knows about its newest event. An answer of `/v1/devices` counts as one too. */
export interface Times {
  /** `now_ms` of the event, by the clock of the hub. */
  hub: number;
  /** When it arrived, by the own clock. */
  arrived: number;
  /** The own clock minus the one of the hub at arrival, the lowest since the connection began. */
  lowest: number;
  /** What the event with the lowest number can have needed itself, if the first one was slow. */
  slow: number;
}

/** The next event. `before` is null for the first one of a connection, which began at `asked`. The answer is
 * null if only a new connection helps, because the event has waited too long or a clock was set. */
export function arrive(before: Times | null, hub: number, arrived: number, asked: number): Times | null {
  const delay = arrived - hub;
  if (!before) {
    const slow = arrived - asked;
    return { hub, arrived, lowest: delay, slow: slow > SLOW_MS ? slow : 0 };
  }
  if (Math.abs(delay - before.lowest) > JUMP_MS) {
    return null;
  }
  const lowest = Math.min(delay, before.lowest);
  // The quickest one until now has needed at least the difference, and this one that much less.
  return { hub, arrived, lowest, slow: Math.max(0, before.slow - (before.lowest - lowest)) };
}

/** The clock of the hub right now, as far as the page knows it. A reading is as much older than its `age_ms`
 * as this is later than `now_ms`. */
export function hubNow(times: Times, own: number): number {
  const waited = times.arrived - times.hub - times.lowest;
  return times.hub + waited + times.slow + Math.max(0, own - times.arrived);
}

/** The time since the own clock showed `then`. If somebody has set it back, nobody knows. */
export function since(then: number, own: number): number {
  return own - then < -JUMP_MS ? Infinity : Math.max(0, own - then);
}

/** `old` values are dimmed. If they are `gone`, the page shows none at all. This counts from the arrival, without
 * the up to 10 s that an event can have waited: with them, the cards would flicker on a slow connection. */
export type Freshness = 'new' | 'old' | 'gone';

export function freshness(times: Times | null, own: number): Freshness {
  const silence = times ? since(times.arrived, own) : Infinity;
  if (silence < OLD_MS) {
    return 'new';
  }
  return silence < GONE_MS ? 'old' : 'gone';
}

const WEEKDAYS = ['Sun', 'Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat'];
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

/** A time of the hub in the zone of the browser. Both are by the clock of the hub. */
export function clock(ms: number, now: number): string {
  const [at, today] = [new Date(ms), new Date(now)];
  const day = (date: Date): number => Date.UTC(date.getFullYear(), date.getMonth(), date.getDate()) / DAY_MS;
  const days = Math.abs(day(today) - day(at));
  if (days > 6) {
    const year = at.getFullYear() === today.getFullYear() ? '' : ` ${at.getFullYear()}`;
    return `${at.getDate()} ${MONTHS[at.getMonth()]}${year}`;
  }
  const time = [at.getHours(), at.getMinutes()].map((part) => String(part).padStart(2, '0')).join(':');
  return days === 0 ? time : `${WEEKDAYS[at.getDay()]} ${time}`;
}

/** An age in words, without "ago". */
export function old(ms: number): string {
  if (ms < 1_000) {
    return '<1 s';
  }
  return ms < 60_000 ? `${Math.floor(ms / 1_000)} s` : duration(ms / 1_000);
}

/** The age of a reading. Below 10 s with a tenth, because a new one comes each second. */
export const exactly = (ms: number): string =>
  (ms < 10_000 ? `${(Math.floor(Math.max(0, ms) / 100) / 10).toFixed(1)} s` : old(ms));
