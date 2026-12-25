// What a screen reader says about the machines by itself. Never a number, or it would not be quiet for a second.
import type { components } from './api.d.ts';
import { fullName, visible } from './names.ts';
import { alertWords } from './words.ts';

type Devices = components['schemas']['Devices'];

/** What is new since `before`: a state, or an alert that has begun or ended. */
export function news(before: Devices, all: Devices): string {
  const states = ({ devices }: Devices) =>
    new Map(devices.map(({ id, name, state }) => [id, `${fullName(name)}: ${visible(state)}`]));
  // Two names can look equal.
  const alerts = ({ alerts, devices }: Devices) => new Map(alerts.map(({ kind, device }) => {
    const [start, end] = alertWords(visible(kind));
    return [`${kind} ${device}`, start + fullName(devices.find(({ id }) => id === device)?.name ?? '') + end];
  }));
  const [was, is, old, now] = [states(before), states(all), alerts(before), alerts(all)];
  return [
    ...[...is].filter(([id, text]) => was.get(id) !== text).map(([, text]) => text),
    ...before.devices.filter(({ id }) => !is.has(id)).map(({ name }) => `${fullName(name)}: not in the list any more`),
    ...[...now].filter(([id]) => !old.has(id)).map(([, text]) => `Alert: ${text}`),
    ...[...old].filter(([id]) => !now.has(id)).map(([, text]) => `This alert is over: ${text}`),
  ].map((text) => `${text}.`).join(' ');
}
