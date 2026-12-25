// The connection to the hub as a machine with states. It has no timer and asks nothing: it takes what has
// happened and says what has to be open now.
//
// Whoever uses it calls `step` for everything that happens, and with a `tick` each second. When `start` is
// another number afterwards, everything of the one before ends: the stream, the open questions, and the
// data that came with this event. Then it opens what the phase wants:
//
// - `ask`: a question for `/v1/devices`
// - `open`: a new stream
// - `live`: once for each start, `/` for `newPage` and the history

import { JUMP_MS, arrive, since, type Times } from './age.ts';

export type Phase = 'ask' | 'open' | 'live' | 'wait' | 'closed' | 'hidden' | 'pairing';

export interface Link {
  /** Every answer and event carries the number of its start. */
  start: number;
  phase: Phase;
  /** When the phase began. All times but those of `times` are by the own clock. */
  since: number;
  /** When the next try begins. Only in `wait`. */
  next: number | null;
  /** The ticks since the last start or error. */
  ticks: number;
  /** The errors since the last event. */
  tries: number;
  /** The status of the last answer, if the hub has answered with an error. */
  error: number | null;
  /** Since when the page tries without a rest. */
  trying: number;
  /** The time of the last step. */
  looked: number;
  /** The last event of a stream. `-Infinity` if nobody knows any more when that was. */
  heard: number | null;
  /** The newest answer or event. It says how old the values are. Null if nobody knows that. */
  times: Times | null;
  /** Another number means that a clock was set, so the points of the graphs have wrong times. */
  clears: number;
  /** Null until the hub has said it. */
  paired: boolean | null;
}

export type Event =
  /** The page has loaded, came back, or somebody has clicked. */
  | { kind: 'start' }
  | { kind: 'hidden' }
  /** The pairing page has just got the machines. */
  | { kind: 'paired' }
  | { kind: 'tick' }
  /** Of `/v1/devices`. `now_ms` is null if the answer has none. */
  | { kind: 'answer'; start: number; status: number; now_ms: number | null }
  | { kind: 'event'; start: number; now_ms: number }
  /** The event with this name. */
  | { kind: 'closed'; start: number }
  /** No answer, or the end of the stream. */
  | { kind: 'failed'; start: number };

const ANSWER_MS = 10_000;
const SILENCE_MS = 5_000;
const UNREACHABLE_MS = 60_000;
const WAITS_MS = [1_000, 2_000, 4_000, 8_000];
const LAST_WAIT_MS = 10_000;
/** So much before its second can a tick come. Otherwise the page would wait for the one after it. */
const EARLY_MS = 200;

/** Before the first start. */
export const newLink = (time: number): Link => ({
  start: 0, phase: 'hidden', since: time, next: null, ticks: 0, tries: 0, error: null, trying: time, looked: time,
  heard: null, times: null, clears: 0, paired: null,
});

/** Ends the start before. */
const end = (link: Link, phase: Phase, time: number): Link => ({
  ...link, start: link.start + 1, phase, since: time, next: null, ticks: 0, looked: time,
});

function fail(link: Link, time: number, error: number | null = null): Link {
  const wait = WAITS_MS[link.tries] ?? LAST_WAIT_MS;
  return { ...end(link, 'wait', time), next: time + wait, tries: link.tries + 1, error };
}

/** Somebody has set the own clock back. Without this, old values would look new again when it shows the time
 * of the last event for the second time. */
const forget = (link: Link): Link => ({
  ...link, heard: link.heard === null ? null : -Infinity, times: null, clears: link.clears + 1,
});

export function step(before: Link, event: Event, time: number): Link {
  const link = time - before.looked < -JUMP_MS ? forget(before) : before;
  if (event.kind === 'hidden') {
    return end(link, 'hidden', time);
  }
  const isResting = link.phase === 'hidden' || link.phase === 'closed' || link.phase === 'pairing';
  // There is a tick each second. So the computer has slept, or somebody has set its clock.
  const hasSlept = Math.abs(time - link.looked) > JUMP_MS;
  if (event.kind === 'start' || (hasSlept && !isResting)) {
    const trying = isResting || hasSlept ? time : link.trying;
    return { ...end(link, 'ask', time), tries: 0, trying };
  }
  const same = { ...link, looked: time };
  if (event.kind === 'tick') {
    return tick({ ...same, ticks: link.ticks + 1 }, time);
  }
  if (event.kind === 'paired') {
    return { ...same, paired: true };
  }
  if (event.start !== link.start || isResting) {
    return same;
  }
  switch (event.kind) {
    case 'answer':
      return answer(same, event.status, event.now_ms, time);
    case 'event':
      return next(same, event.now_ms, time);
    case 'closed':
      // The hub ends the oldest stream of this browser. Another try would end the next one.
      return end(link, 'closed', time);
    case 'failed':
      return fail(link, time);
  }
}

function tick(link: Link, time: number): Link {
  switch (link.phase) {
    case 'wait':
      return time >= (link.next ?? 0) - EARLY_MS ? end(link, 'ask', time) : link;
    case 'ask':
    case 'open':
      return time - link.since >= ANSWER_MS ? fail(link, time) : link;
    case 'live':
      return since(link.heard ?? 0, time) >= SILENCE_MS ? fail(link, time) : link;
    default:
      return link;
  }
}

function answer(link: Link, status: number, now_ms: number | null, time: number): Link {
  if (status === 401) {
    return { ...link, phase: 'pairing', since: time, paired: false, heard: null, times: null };
  }
  if (status !== 200 || now_ms === null || !Number.isFinite(now_ms)) {
    return fail(link, time, status === 200 ? null : status);
  }
  return { ...begin(link, now_ms, time), phase: 'open', since: time, paired: true };
}

function next(link: Link, now_ms: number, time: number): Link {
  if (!Number.isFinite(now_ms)) {
    return fail(link, time);
  }
  if (link.phase !== 'live') {
    return { ...begin(link, now_ms, time), phase: 'live', since: time, tries: 0, heard: time };
  }
  const times = arrive(link.times, now_ms, time, link.since);
  if (!times) {
    return { ...end(link, 'ask', time), clears: link.clears + 1 };
  }
  return { ...link, times, heard: time };
}

/** The first answer of a question or a stream. */
function begin(link: Link, now_ms: number, time: number): Link {
  const { times: before, clears } = link;
  const times = arrive(null, now_ms, time, link.since);
  const isSet = before && times && Math.abs(times.lowest - before.lowest) > JUMP_MS;
  return { ...link, times, clears: isSet ? clears + 1 : clears };
}

/** What the chip says. The values do not follow it, but `freshness`. */
export function chip(link: Link, time: number): 'connecting' | 'live' | 'reconnecting' | 'unreachable' | 'closed' {
  if (link.phase === 'closed') {
    return 'closed';
  }
  const silence = link.heard === null ? Infinity : since(link.heard, time);
  if (silence < SILENCE_MS) {
    return 'live';
  }
  if (silence >= UNREACHABLE_MS && time - link.trying >= UNREACHABLE_MS) {
    return 'unreachable';
  }
  return link.heard === null ? 'connecting' : 'reconnecting';
}

/** The seconds until the next try, or null while the page tries. No tick comes after exactly a second, so by the
 * clock some of them would leave out a number. */
export const untilNext = ({ next, since, ticks }: Link): number | null =>
  (next === null ? null : Math.max(1, (next - since) / 1_000 - ticks));

/** The version in this `/` for which the page has to load itself again, or null. `own` is the version of the
 * page, and `last` the one for which it did that before. */
export function newPage(html: string, own: string, last: string | null): string | null {
  const version = /\/page\.js\?v=([0-9a-z]+)/.exec(html)?.[1];
  return version !== undefined && version !== own && version !== last ? version : null;
}
