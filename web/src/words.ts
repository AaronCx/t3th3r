// The words of the page for the words of the hub. New ones can come at any time. One that the page does not
// know is shown as it came.

import { visible } from './names.ts';

type Words = Record<string, string>;

// Without `hasOwn`, "constructor" would be a word too.
export const say = (words: Words, word: string): string => (Object.hasOwn(words, word) ? words[word]! : word);

/** Those that say something, in one line. */
export const list = (parts: string[]): string => parts.filter(Boolean).join(', ');

/** "8080, 8081 and 9000". No part has a comma. */
export const withAnd = (parts: unknown[]): string => parts.join(', ').replace(/, (?=[^,]*$)/, ' and ');

export const heatWord = (level: number): string => ['normal', 'warm', 'hot', 'very hot'][level] ?? `level ${level}`;

/** Nothing for a normal one. */
export const pressureWord = (level: number): string =>
  ['', 'pressure raised', 'pressure high'][level] ?? `pressure level ${level}`;

/** The same for a line that begins with "Memory pressure". */
export const pressureLevel = (level: number): string => pressureWord(level).replace(/^pressure /, '') || 'normal';

/** What stands before and behind the name of the machine. */
export function alertWords(kind: string): [string, string] {
  switch (kind) {
    case 'offline':
      return ['', ' is offline'];
    case 'heat':
      return ['', ' is hot'];
    case 'memory_pressure':
      return ['Memory tight on ', ''];
    case 'stale':
      return ['', ' does not answer'];
    case 'server_down':
      return ['Models down on ', ''];
    default:
      return [`${kind}: `, ''];
  }
}

const REASONS: Words = {
  no_window: 'in a moment',
  not_present: 'none here',
  no_driver: 'no driver',
  access_denied: 'not allowed',
  incomplete: 'incomplete',
  out_of_range: 'wrong value',
  read_failed: 'read failed',
  // Only the memory limit of the GPU has this.
  system_default: 'not set, so macOS decides',
};

/** Why there is no value. Without a reason the machine does not send this metric at all. */
export const reasonWord = (reason: string | undefined): string =>
  reason === undefined ? 'not measured' : say(REASONS, reason);

const BREAKS: Words = {
  restarted: 'restarted',
  stopped: 'agent stopped',
  paused: 'paused',
  asleep: 'slept',
  missing: 'no data',
  no_data: 'nothing newer yet',
};

export const breakWord = (kind: string): string => say(BREAKS, kind);

/** What the watts contain. `gpus` is how many GPUs are in them. */
export function scopeWord(scope: string, gpus: number): string {
  const gpu = gpus > 1 ? 'GPUs' : 'GPU';
  const scopes: Words = {
    machine: 'whole machine',
    chip: 'chip only',
    processor_and_gpus: `CPU and ${gpu}`,
    processor: 'CPU only',
    gpus: `${gpu} only`,
  };
  return say(scopes, scope);
}

const SOURCES: Words = {
  macos_ioreport: 'Apple chip counters',
  macos_smc: 'Mac hardware controller',
  windows_nvml: 'NVIDIA driver',
  windows_d3dkmt: 'Windows graphics driver',
  windows_pdh: 'Windows counters',
};

export function sourceWord(source: string): string {
  if (Object.hasOwn(SOURCES, source)) {
    return SOURCES[source]!;
  }
  if (/^(mach|macos)_/.test(source)) {
    return 'macOS';
  }
  return source.startsWith('windows_') ? 'Windows' : source;
}

/** The same behind a value. */
export function from(source: string): string {
  const word = sourceWord(source);
  return `from ${Object.hasOwn(SOURCES, source) ? 'the ' : ''}${word}`;
}

/** All readings, in the order of the list. */
const READINGS: Words = {
  cpu_usage: 'CPU usage',
  cpu_physical_cores: 'CPU cores',
  cpu_logical_cores: 'Logical processors',
  cpu_power: 'Power of the CPU cores',
  processor_power: 'Power of the processor',
  chip_power: 'Power of the chip with its memory',
  ane_power: 'Power of the Neural Engine',
  system_power: 'Power of the whole Mac',
  die_temperature: 'Hottest sensor of CPU and GPU',
  thermal_state: 'Thermal state',
  system_fan_speed: 'Fastest fan',
  memory_total: 'Installed RAM',
  memory_used: 'RAM in use',
  memory_pressure: 'Memory pressure',
  swap_used: 'Swap in use',
  page_file_used: 'Page file in use',
  gpu_wired_limit: 'Memory limit for the GPU',
  gpu_count: 'Number of GPUs',
  uptime: 'Time since the last restart',
  active_residency: 'Time switched on',
  busiest_engine_usage: 'Usage of the busiest part',
  cores: 'GPU cores',
  vram_total: 'VRAM',
  vram_used: 'VRAM in use',
  temperature: 'Temperature',
  fan_speed: 'Fan',
  core_power: 'Power of the GPU',
  board_power: 'Power of the card',
};
const ORDER = Object.keys(READINGS);

export const readingWord = (metric: string, platform: string | null): string =>
  (metric === 'memory_total' && platform === 'windows' ? 'RAM that Windows can use' : say(READINGS, metric));

/** One that the page does not know comes last. */
export const placeOf = (metric: string): number => (ORDER.includes(metric) ? ORDER.indexOf(metric) : ORDER.length);

const STATUSES: Words = { measured: 'measured', estimated: 'estimate' };

/** How the agent has got a reading, or why it has none, and where it comes from. */
export function how(
  { status, reason, unit }: { status: string; reason?: string; unit?: string }, sources: string[],
): string {
  // "Processor: none here" would say that the machine has no processor.
  const why = reason === 'not_present' && unit === 'watts' ? 'not measured here' : reasonWord(reason);
  return visible(list([
    status === 'unavailable' ? why : say(STATUSES, status), ...new Set(sources.map(sourceWord)),
  ]));
}

const PROBLEMS: Words = {
  unsupported_version: 'Its agent does not fit this hub. Install the same build on both, the hub first.',
  wrong_clock: 'Clock wrong by over a minute. The readings are right.',
};

export const problemWord = (problem: string): string => say(PROBLEMS, problem);

/** What the chip says about the connection. */
export const CHIPS = {
  connecting: 'Connecting',
  live: 'Live',
  reconnecting: 'Reconnecting',
  unreachable: 'Hub unreachable',
  closed: 'Open elsewhere',
};

/** Its shape. */
export const SIGNS = {
  connecting: 'unknown', live: 'online', reconnecting: 'stale', unreachable: 'look', closed: 'paused',
} as const;

export const NOT_YET = 'Not there yet';
export const SILENT = 'Laptops make no alert when they are silent, and a pause makes none.';
export const WAITING = 'Waiting for the first readings of the hub.';
export const UNREADABLE = 'This page does not fit the hub any more. Reload it.';
export const CLOSED = 'This page is open too many times. The hub has ended the oldest one, and that is this one.';

/** What stands beside "Try now". `since` is the time of the last answer, or null without one. `error` is the status
 * of an answer without readings. */
export const unanswered = (since: string | null, error: number | null): string =>
  (error === null ? `No answer from the hub ${since === null ? 'yet' : `since ${since}`}.`
    : `The hub reports an error (${error}).`);
/** `seconds` is null while the page tries. */
export const nextTry = (seconds: number | null): string =>
  (seconds === null ? 'Trying now.' : `Next try in ${seconds} s.`);

/** What the pairing page says, from top to bottom. */
export interface Said {
  title: string;
  warning?: string;
  texts?: string[];
  /** What stands above the field for a code. Without it there is no field. */
  field?: string;
  hint?: string;
  how?: string;
  command?: string;
}

const COMMAND = 't3th3r hub pair --viewer';
const HOW = 'Run this command on the computer with the hub. It prints a link. Open that link in this browser:';

const UNPAIRED: Said = {
  title: 'This browser is not paired',
  field: 'Open the link of the hub here, or type its code:',
  hint: '8 letters. Small letters and no dash are fine too.',
  how: 'On the computer with the hub, run this command. It prints a code and a link. The code works once, '
    + 'within 10 minutes.',
  command: COMMAND,
};

/** For a zero, "no such letter" alone would lead to an O, and no code has that either. */
export const noSuchLetter = (sign: string): string => `No code has “${sign}”: no digits, no A, E, I, O, U, Y.`;
export const QUESTION: Said = {
  title: 'Pair this browser with the hub?',
  texts: [
    'It can then read the names, the hardware, the newest readings and the last 7 days of all your machines, '
      + 'the names of the programs that use the most there and of the models that are loaded there, '
      + 'and your price of electricity.',
    'It cannot change anything.',
  ],
  how: 'The browser keeps a cookie for 400 days. It counts only for this address. '
    + 'To take it away: t3th3r hub revoke NAME.',
};
export const ANSWERLESS: Said = {
  title: 'The hub does not answer.',
  texts: ['Check that it runs and that Tailscale is on. Then reload this page.'],
};

/** Why the page shows no machines: the status of the answer to the code, or null without a code, and of the
 * one to the question for the machines. */
export function answered(code: number | null, seen: number): Said {
  if (seen !== 401) {
    return { title: `The hub reported an error (${seen}).`, texts: ['Reload this page to try again.'] };
  }
  switch (code) {
    case null:
      return UNPAIRED;
    case 200:
      return {
        title: 'This browser did not keep the cookie of the hub.',
        texts: [`Allow cookies for this page first. ${HOW}`],
        command: COMMAND,
      };
    case 403:
      return {
        ...UNPAIRED,
        // It stays while somebody types the next one.
        warning: 'The hub refused that code. It was wrong, older than 10 minutes or used already.',
        field: 'Type another code:',
        hint: 'After five wrong codes the hub cancels all open ones. A code for a machine does not work here.',
      };
    default:
      return {
        title: `The hub reported an error (${code}) and did not pair this browser.`, texts: [HOW], command: COMMAND,
      };
  }
}
