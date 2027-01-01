// Takes the pictures of the page for the README: node tests/picture.ts in web/. Everything in them is invented.
import { webkit } from '@playwright/test';
import { statSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { SCHEMES } from '../src/schemes.ts';
import { type Device, desk, fleet, later, list, ollama, serve, type Series, studio, sums } from './browser/answers.ts';
import { Fake } from './browser/fake.ts';

const file = (name: string) => fileURLToPath(new URL(`../../docs/images/${name}`, import.meta.url));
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
    serve(device, ollama(['example-chat:27b']));
  }),
  desk('Desk', (device) => {
    // Only the graphics card.
    device.gpus.shift();
    const main = { busiest_engine_usage: 96, temperature: 64, fan_speed: 1_620, vram_total: 16 * GB };
    const own = { cpu_usage: 34, memory_used: 19.4 * GB, uptime: 2.05 * DAY, page_file_used: 0.3 * GB, gpu_count: 1 };
    put(device, { ...own, processor_power: 65 }, { ...main, vram_used: 12.8 * GB, board_power: 221 }, 286, 2_380);
    list(device, ['model-server', 23.8, 9.7], ['Example Game', 4.4, 2.6], ['Example Browser', 2.9, 2.2],
      ['svchost', 1.2, 0.9], ['node', 0.7, 0.5]);
    serve(device, ollama(['example-chat:8b', 'example-embed:latest']));
  }),
  studio('Laptop', (device) => {
    const own = { cpu_usage: 17, die_temperature: 46, thermal_state: 0, memory_pressure: 0, memory_total: 16 * GB };
    const more = { memory_used: 9.6 * GB, uptime: 0.4 * DAY, cpu_physical_cores: 8, system_power: 13.6 };
    put(device, { ...own, ...more }, { active_residency: 9, cores: 8 }, 13.6, 90);
    list(device, ['Example Browser', 8.3, 3.2], ['Example Mail', 1.9, 0.8], ['Example Music', 1.4, 0.5],
      ['Terminal', 0.8, 0.3], ['node', 0.5, 0.4]);
    serve(device, ollama());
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
/** The page in a window as wide as this, when all graphs are there. */
async function open(width: number, deviceScaleFactor: number) {
  const page = await browser.newPage({
    // In this zone the invented day begins at midnight.
    viewport: { width, height: 860 }, deviceScaleFactor, timezoneId: 'Etc/GMT+8', locale: 'en-US',
  });
  await page.clock.setFixedTime(all.now_ms);
  await page.goto(hub.address);
  await page.locator('.card .cap', { hasText: 'last 5 minutes' }).nth(2).waitFor();
  return page;
}
try {
  await (await open(1360, 1.5)).screenshot({ path: file('page.png'), fullPage: true });

  // The card of the calm machine in each theme, as far as its graph goes, with some of the page around it.
  const page = await open(1216, 1);
  const card = page.locator('.card', { hasText: 'Laptop' });
  const [{ x, y, width }, graph] = [(await card.boundingBox())!, (await card.locator('.cap').boundingBox())!];
  // Whole pixels, so that nothing is blurred.
  const [left, top] = [Math.round(x - 8), Math.round(y - 8)];
  const clip = { x: left, y: top, width: Math.round(width + 16), height: Math.round(graph.y + graph.height + 6 - top) };
  const cells: string[] = [];
  for (const [id, name] of SCHEMES) {
    const [ground, text] = await page.evaluate((id) => {
      document.documentElement.className = id;
      return [getComputedStyle(document.documentElement).backgroundColor, getComputedStyle(document.body).color];
    }, id);
    const picture = (await page.screenshot({ clip })).toString('base64');
    cells.push(`<figure style="background: ${ground}; color: ${text}">${name}
      <img src="data:image/png;base64,${picture}"></figure>`);
  }
  // The policy of the page of the hub allows no pictures like these.
  const sheet = await browser.newPage();
  await sheet.setContent(`<style>
    html { background: none; }
    body { display: grid; grid-template-columns: repeat(3, ${clip.width}px); gap: 10px; width: fit-content; margin: 0; }
    figure { margin: 0; border-radius: 10px; overflow: hidden; padding-top: 10px; text-align: center; }
    figure { font: 600 17px/20px system-ui; }
    img { display: block; width: 100%; }
  </style>${cells.join('')}`);
  await sheet.locator('img').last().evaluate((one: HTMLImageElement) => one.decode());
  await sheet.locator('body').screenshot({ path: file('themes.png'), omitBackground: true });
  for (const name of ['page.png', 'themes.png']) {
    console.log(`${file(name)}: ${Math.round(statSync(file(name)).size / 1024)} KB`);
  }
} finally {
  await browser.close();
  hub.stop();
}
