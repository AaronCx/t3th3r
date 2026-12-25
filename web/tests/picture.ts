// Takes the picture of the page for the README: node tests/picture.ts in web/. Everything in it is invented.
import { webkit } from '@playwright/test';
import { statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { type Device, desk, fleet, later, list, type Series, studio, sums } from './browser/answers.ts';
import { Fake } from './browser/fake.ts';

const FILE = fileURLToPath(new URL('../../docs/images/page.png', import.meta.url));
const GB = 2 ** 30;
/** It is 14:14 in the picture. */
const TODAY_MS = (14 * 60 + 14) * 60_000;
const DAY = 24 * 3600;

type Values = Record<string, number>;
/** Other numbers for a machine: its own, those of its main GPU, its watts now and its watt hours today. */
function put(device: Device, own: Values, main: Values, watts: number, today: number) {
  const { metrics, gpus, main_gpu } = device;
  for (const [all, values] of [[metrics, own], [gpus.find(({ key }) => key === main_gpu)!.metrics, main]] as const) {
    for (const [name, value] of Object.entries(values)) {
      const { reason, high, ...rest } = all[name]!;
      all[name] = { ...rest, status: rest.status === 'unavailable' ? 'measured' : rest.status, value };
    }
  }
  device.problems = [];
  device.power!.value = watts;
  Object.assign(device.energy_today!, { value: today, covered_ms: TODAY_MS });
}

const machines = [
  studio('Studio', (device) => {
    const own = { cpu_usage: 41, die_temperature: 68, thermal_state: 0, memory_pressure: 2, memory_total: 48 * GB };
    const more = { memory_used: 44.7 * GB, swap_used: 6.2 * GB, system_fan_speed: 1_450, uptime: 10.8 * DAY };
    put(device, { ...own, ...more, system_power: 58 }, { active_residency: 72 }, 58, 640);
    for (const name of ['memory_pressure', 'memory_used']) device.metrics[name]!.high = true;
    device.facts.form_factor!.value = 'desktop';
    list(device, ['model-server', 21.4, 24.6], ['python3', 9.1, 3.8], ['Example Browser', 5.2, 4.1],
      ['Example Editor', 2.3, 1.9], ['Terminal', 0.6, 0.4]);
  }),
  desk('Desk', (device) => {
    // Only the graphics card.
    device.gpus.shift();
    const main = { busiest_engine_usage: 96, temperature: 64, fan_speed: 1_620, vram_total: 16 * GB };
    const own = { cpu_usage: 34, memory_used: 19.4 * GB, uptime: 2.05 * DAY, page_file_used: 0.3 * GB, gpu_count: 1 };
    put(device, { ...own, processor_power: 65 }, { ...main, vram_used: 12.8 * GB, board_power: 221 }, 286, 2_380);
    list(device, ['model-server', 23.8, 9.7], ['Example Game', 4.4, 2.6], ['Example Browser', 2.9, 2.2],
      ['svchost', 1.2, 0.9], ['node', 0.7, 0.5]);
  }),
  studio('Laptop', (device) => {
    const own = { cpu_usage: 17, die_temperature: 46, thermal_state: 0, memory_pressure: 0, memory_total: 16 * GB };
    const more = { memory_used: 9.6 * GB, uptime: 0.4 * DAY, cpu_physical_cores: 8, system_power: 13.6 };
    put(device, { ...own, ...more }, { active_residency: 9, cores: 8 }, 13.6, 90);
    list(device, ['Example Browser', 8.3, 3.2], ['Example Mail', 1.9, 0.8], ['Example Music', 1.4, 0.5],
      ['Terminal', 0.8, 0.3], ['node', 0.5, 0.4]);
  }),
];

let last = 1;
/** 300 seconds that move around some levels, each up to a time, and end at the last one. */
function line(swing: number, highest: number, ...levels: [until: number, level: number][]): Series['pieces'] {
  let now = levels[0]![1];
  const all = Array.from({ length: 300 }, (_, at): [number, number] => {
    last = (last * 48_271) % 2_147_483_647;
    const level = levels.find(([until]) => at < until)![1];
    now += (level - now) * 0.4 + (last / 2_147_483_647 - 0.5) * swing;
    return [at, at === 299 ? level : Math.min(highest, Math.max(0, now))];
  });
  return [all];
}
/** The last second before the gap and the first one after it. */
const GAP = { from: 59, to: 77 };
const gap = ([all]: Series['pieces']): Series['pieces'] =>
  [all!.filter(([at]) => at <= GAP.from), all!.filter(([at]) => at >= GAP.to)];

const lines = {
  Studio: [line(9, 100, [70, 18], [150, 62], [205, 24], [300, 41]),
    line(7, 100, [70, 4], [150, 88], [205, 6], [300, 72]), line(4, 80, [70, 14], [150, 71], [205, 15], [300, 58])],
  Desk: [gap(line(8, 100, [118, 12], [300, 34])), gap(line(4, 100, [118, 3], [300, 96])),
    gap(line(10, 300, [118, 74], [300, 286]))],
  Laptop: [line(8, 100, [190, 9], [235, 44], [300, 17]), line(4, 100, [190, 3], [235, 21], [300, 9]),
    line(1.5, 30, [190, 8], [235, 24], [300, 13.6])],
};
function past({ name, main_gpu, power }: Device): Series[] {
  const isPc = name === 'Desk';
  const [cpu, gpu, watts] = lines[name as keyof typeof lines];
  const measured = { status: 'measured', gpu: null };
  const usage = { ...measured, unit: 'percent' };
  return [
    { ...usage, metric: 'cpu_usage', sources: [isPc ? 'windows_pdh' : 'mach_cpu'], pieces: cpu! },
    { ...usage, metric: isPc ? 'busiest_engine_usage' : 'active_residency', gpu: main_gpu!,
      sources: [isPc ? 'windows_pdh' : 'macos_ioreport'], pieces: gpu! },
    { ...measured, ...power!, metric: 'power', pieces: watts! },
  ];
}

const frozen = fleet(...machines);
const { totals } = frozen;
const { since_ms } = totals.energy_today!;
const all = sums(later(frozen, since_ms + TODAY_MS - frozen.now_ms), {
  power: { ...totals.power!, value: 357.6, machines: 3 },
  energy_today: { ...totals.energy_today!, value: 3_110, machines: 3 },
  cpu_cores: { ...totals.cpu_cores!, value: 28, machines: 3 },
  apple_gpu_cores: { ...totals.apple_gpu_cores!, value: 28, machines: 2 },
  other_gpus: { ...totals.other_gpus!, value: 1 },
  vram: { ...totals.vram!, value: 16 * GB },
  memory: { ...totals.memory!, value: 96 * GB, machines: 3 },
}, {
  machines: { online: 3, stale: 0, offline: 0, paused: 0 },
  price: { cents_per_kwh: 25, from: '2027-01-01' },
  alerts: [{ kind: 'memory_pressure', device: 'Studio', since_ms: since_ms + TODAY_MS - 5 * 60_000 }],
});

const hub = new Fake();
hub.devices = all;
hub.past = (id) => past(machines.find((one) => one.id === id)!);
const start = all.now_ms - 300_000;
hub.breaks = (id) => (id === 'Desk' ? [{
  kind: 'missing', from_ms: start + GAP.from * 1_000, to_ms: start + GAP.to * 1_000, ms: (GAP.to - GAP.from) * 1_000,
}] : []);
await hub.start();
const browser = await webkit.launch();
try {
  // In this zone the invented day begins at midnight.
  const page = await browser.newPage({
    viewport: { width: 1360, height: 860 }, deviceScaleFactor: 1.5, timezoneId: 'Etc/GMT+8', locale: 'en-US',
  });
  await page.clock.setFixedTime(all.now_ms);
  await page.goto(hub.address);
  await page.locator('.card .cap', { hasText: 'last 5 minutes' }).nth(2).waitFor();
  await page.screenshot({ path: FILE, fullPage: true });
  console.log(`${FILE}: ${Math.round(statSync(FILE).size / 1024)} KB`);
} finally {
  await browser.close();
  hub.stop();
}
