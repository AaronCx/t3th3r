// How the page writes a number. The list of all readings has the exact one.

export const DASH = '—';

/** A reading that can be missing. A missing one is a dash, and never 0. */
export type Reading = number | null | undefined;

/** A number and what stands small behind it. */
export interface Shown {
  value: string;
  unit: string;
}

export const joined = ({ value, unit }: Shown): string => `${value} ${unit}`;

const GB = 2 ** 30;
const TB = 1024 * GB;
/** From so many bytes on, a size would be "1,000 GB". */
const LARGE = 999.5 * GB;

const whole = (value: number): string => Math.round(value).toLocaleString('en-US');
/** The hub gives at most two decimals. */
const digits = (value: number, least = 0): string =>
  value.toLocaleString('en-US', { minimumFractionDigits: least, maximumFractionDigits: 2 });

/** With one decimal below 100. Something small is not 0. */
function short(value: number): string {
  if (value === 0) {
    return '0';
  }
  if (value < 0.05) {
    return '<0.1';
  }
  return value < 99.95 ? value.toFixed(1) : whole(value);
}

/** Cut, so that 89.99% is below the limit of 90%, and 100% is really full. */
export function percent(value: Reading): string {
  if (value == null) {
    return DASH;
  }
  return value > 0 && value < 1 ? '<1%' : `${Math.floor(value)}%`;
}

/** Cut like a percent, because this has a limit too. */
export function degrees(value: Reading): string {
  return value == null ? DASH : String(Math.floor(value));
}

export function memory(bytes: Reading): Shown {
  if (bytes == null) {
    return { value: DASH, unit: '' };
  }
  return bytes < LARGE ? { value: short(bytes / GB), unit: 'GB' } : { value: short(bytes / TB), unit: 'TB' };
}

/** Whole from 4 GB on, because a system keeps a little of it for itself: 15.99 GB are "16 GB". */
const round = (total: number): number => (total < 4 * GB ? total : Math.round(total / GB) * GB);

/** All the memory that is built in. */
export function installed(total: Reading): Shown {
  if (total == null || total < 4 * GB || total >= LARGE) {
    return memory(total);
  }
  return { value: whole(total / GB), unit: 'GB' };
}

/** A part of the memory, and all of it as the unit: "14.9" and "of 16 GB". */
export function used(bytes: Reading, total: Reading): Shown {
  if (total == null) {
    return memory(bytes);
  }
  const all = installed(total);
  const unit = `of ${all.value} ${all.unit}`;
  if (bytes == null) {
    return { value: DASH, unit };
  }
  // Without this, 31.2 of 31.2 GB would be "31.2 of 31 GB".
  const part = bytes <= total ? Math.min(bytes, round(total)) : bytes;
  return { value: short(part / (all.unit === 'TB' ? TB : GB)), unit };
}

/** A part of something that is no hardware, in the unit of that: "5.2" and "of 16.5 GB". */
export function partOf(bytes: number, all: number): Shown {
  const { value, unit } = memory(all);
  return { value: short(bytes / (unit === 'TB' ? TB : GB)), unit: `of ${value} ${unit}` };
}

export function watts(value: Reading): string {
  return value == null ? DASH : short(value);
}

export function energy(wattHours: Reading): Shown {
  if (wattHours == null) {
    return { value: DASH, unit: '' };
  }
  if (wattHours < 99.5) {
    return { value: wattHours > 0 && wattHours < 0.5 ? '<1' : whole(wattHours), unit: 'Wh' };
  }
  const digits = { minimumFractionDigits: 1, maximumFractionDigits: 1 };
  return { value: (wattHours / 1000).toLocaleString('en-US', digits), unit: 'kWh' };
}

export function rpm(value: Reading): string {
  return value == null ? DASH : `${whole(value)} rpm`;
}

export function duration(seconds: Reading): string {
  if (seconds == null) {
    return DASH;
  }
  const minutes = Math.floor(seconds / 60);
  const hours = Math.floor(minutes / 60);
  if (hours >= 24) {
    return `${Math.floor(hours / 24)} d ${hours % 24} h`;
  }
  return hours > 0 ? `${hours} h ${minutes % 60} min` : `${minutes} min`;
}

const MB = 2 ** 20;
const EXACT: Record<string, (value: number) => string> = {
  percent: (value) => `${digits(value)}%`,
  count: (value) => digits(value),
  bytes: (value) => (value === 0 ? '0 GB' : value < MB ? '<1 MB'
    : value < GB / 10 ? `${whole(value / MB)} MB` : `${digits(value / GB, 2)} GB`),
  seconds: duration,
  watts: (value) => `${digits(value)} W`,
  celsius: (value) => `${digits(value)} °C`,
  rpm,
  level: (value) => `level ${value}`,
};

/** With all that the hub says, for the list of all readings. */
export function exact(value: Reading, unit: string): string {
  if (value == null) {
    return DASH;
  }
  return Object.hasOwn(EXACT, unit) ? EXACT[unit]!(value) : `${digits(value)} ${unit}`;
}

/** "1 GPU" or "2 GPUs". */
export function count(number: number, one: string): string {
  return `${whole(number)} ${one}${number === 1 ? '' : 's'}`;
}
