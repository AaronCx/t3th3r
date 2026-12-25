// What electricity costs, always from the watts and the watt-hours and never from a rounded amount. `price` is
// the one of a kilowatt-hour in cents. Every cost on the page is an estimate, because the loss in the power
// supply is never in it.

import type { Shown } from './numbers.ts';

/** 30 days. */
const MONTH_HOURS = 720;

/** The cents for so many watts in an hour, or for so many watt-hours. */
export const costOf = (value: number, price: number): number => (value * price) / 1_000;

const digits = (value: number, places: number): string =>
  value.toLocaleString('en-US', { minimumFractionDigits: places, maximumFractionDigits: places });

/** The rounded number decides the form, so that 99.96 is no "100.0". */
export function perHour(watts: number, price: number): Shown {
  const cents = costOf(watts, price);
  if (Number(cents.toFixed(1)) >= 100) {
    return { value: dollars(cents), unit: '/h' };
  }
  if (cents > 0 && cents < 0.005) {
    return { value: '<0.01', unit: '¢/h' };
  }
  const places = cents === 0 ? 0 : Number(cents.toFixed(2)) < 1 ? 2 : 1;
  return { value: cents.toFixed(places), unit: '¢/h' };
}

/** The unit of `perHour` for a sentence. */
export const inWords = (unit: string): string => unit.replace('¢', 'cents').replace('/h', ' an hour').trim();

/** What a month costs if nothing changes. */
export function monthly(watts: number, price: number): string {
  const cents = costOf(watts, price) * MONTH_HOURS;
  if (cents === 0) {
    return '$0';
  }
  return Math.round(cents) < 1_000 ? dollars(cents) : `$${digits(cents / 100, 0)}`;
}

export const dollars = (cents: number): string =>
  cents > 0 && cents < 0.5 ? '<$0.01' : `$${digits(Math.round(cents) / 100, 2)}`;

/** In words up to a dollar. */
export function cents(amount: number): string {
  if (amount > 0 && amount < 0.5) {
    return 'less than 1 cent';
  }
  const whole = Math.round(amount);
  return whole < 100 ? `${whole} cent${whole === 1 ? '' : 's'}` : dollars(amount);
}
