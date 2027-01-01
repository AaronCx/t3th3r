// A real hub of this workspace with two invented machines. Everything of it is in a home folder of its own, and it
// listens only on 127.0.0.1.
import { test as base, expect, type Page } from '@playwright/test';
import { type ChildProcess, execFile, spawn } from 'node:child_process';
import { existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as sleep } from 'node:timers/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import { watch } from './fake.ts';

const file = (path: string) => fileURLToPath(new URL(`../../../${path}`, import.meta.url));
const read = (path: string) => readFileSync(file(path), 'utf8');

const isWindows = process.platform === 'win32';
const PROGRAM =
  join(process.env.CARGO_TARGET_DIR ?? file('target'), 'debug', isWindows ? 't3th3r.exe' : 't3th3r');
const LOG = isWindows ? 'T3TH3R/logs/hub.log' : 'Library/Logs/T3TH3R/hub.log';
const BUILD = 'Build the hub with this page first: cargo build --locked --workspace';
/** Somebody can use this one for a real hub. */
const USUAL_PORT = '7433';

/** When the frozen examples were taken. */
const TAKEN_MS = 1_700_000_000_000;
/** The clock of each machine since its start, when the test begins. */
const BOOT_MS = 50_000_000;
const SLOT_MS = 10_000;
const SLOTS = 6;

/** What an agent measures in one step of 10 seconds. */
const watts = (metric: string, source: string, status: string, value: number, gpu?: string) =>
  ({ metric, gpu, source, unit: 'watts', status, n: 10, sum: value * 10, min: value, max: value });
/** The largest programs of the last 5 seconds: name, CPU usage and GB. */
const largest = (source: string, scope: string, ...rows: [string, number, number][]) => {
  const all = rows.map(([name, cpu_percent, size]) => ({ name, cpu_percent, memory_bytes: size * 2 ** 30 }));
  return {
    status: 'measured', source, scope, window_start_unix_ms: TAKEN_MS - 7_000, observed_at_unix_ms: TAKEN_MS - 2_000,
    by_cpu: all, by_memory: [...all].sort((a, b) => b.memory_bytes - a.memory_bytes),
  };
};
/** Ollama gives its models in another order each time. */
const OLLAMA = {
  kind: 'ollama', port: 11434, state: 'up', version: '0.41.0', on_disk: 7, observed_at_unix_ms: TAKEN_MS - 4_000,
  models: ['Example-Small:3b', 'example-chat:8b'].map((name) => ({ name, memory_bytes: 6 * 2 ** 30, context: 32_768 })),
};
const MACHINES = [
  {
    name: 'Desk',
    snapshot: read('crates/proto/tests/fixtures/snapshot-v2-windows.json'),
    series: [
      watts('processor_power', 'windows_pdh', 'estimated', 65.4321),
      watts('board_power', 'windows_nvml', 'measured', 120.125, '0000:01:00.0'),
    ],
    programs: largest('windows_process_list', 'machine', ['model-server', 24.5, 5.25], ['Example Browser', 8, 3.5]),
  },
  {
    name: 'Studio',
    snapshot: read('crates/proto/tests/fixtures/snapshot-v2-macos.json'),
    series: [watts('system_power', 'macos_smc', 'measured', 18.5)],
    programs: largest('macos_libproc', 'account', ['Example Browser', 6.25, 4], ['python3', 2, .5]),
    // The agent of Desk is too old for this.
    servers: { status: 'measured', list: [OLLAMA] },
  },
];

export class Hub {
  address = '';
  #home = mkdtempSync(join(tmpdir(), 't3th3r-page-'));
  #process: ChildProcess | undefined;
  #starts = 0;
  #begun = Date.now();
  #beat: NodeJS.Timeout | undefined;
  #sent = 0;
  #tokens: string[] = [];
  // Also if somebody stops the tests, but not if this process itself gets a SIGKILL.
  #end = () => {
    this.#process?.kill('SIGKILL');
    rmSync(this.#home, { recursive: true, force: true, maxRetries: 5 });
  };

  constructor() {
    process.once('exit', this.#end);
  }

  /** Starts it, or starts it again on the same port. */
  async start() {
    if (!existsSync(PROGRAM)) throw new Error(BUILD);
    const port = this.address ? new URL(this.address).port : '0';
    const one = spawn(PROGRAM, ['hub', 'run', '--listen', `127.0.0.1:${port}`], { env: this.#env, stdio: 'ignore' });
    this.#process = one;
    this.#starts += 1;
    const found = await eventually('the hub starts', () => {
      if (one.exitCode !== null) throw new Error(`The hub has ended with the code ${one.exitCode}.`);
      const log = existsSync(join(this.#home, LOG)) ? readFileSync(join(this.#home, LOG), 'utf8') : '';
      return [...log.matchAll(/ listening port=(\d+) tailscale=no$/gm)][this.#starts - 1]?.[1];
    });
    if (found === USUAL_PORT) throw new Error('This port is for a real hub.');
    this.address = `http://127.0.0.1:${found}`;
    const page = await (await fetch(this.address)).text();
    if (page !== read('crates/hub/src/server/page.html')) throw new Error(BUILD);
  }

  async stop() {
    const one = this.#process!;
    const ended = new Promise((done) => { one.once('exit', done); });
    one.kill();
    await ended;
    this.#process = undefined;
  }

  /** Pairs the two machines, and from now on they send each second. */
  async connect() {
    for (const [index, { name }] of MACHINES.entries()) {
      const code = await this.code();
      const { token } = await this.#post('/v1/pair', { code, node_id: String(index + 1).padStart(32, '0'), name });
      this.#tokens.push(token);
    }
    await this.#send();
    this.#beat = setInterval(() => {
      // The hub can be away for a moment.
      this.#send().catch(() => {});
    }, 1_000);
  }

  /** The machines say nothing any more. */
  silence() {
    clearInterval(this.#beat);
  }

  /** A new code for a machine, or with a name for a browser. */
  async code(viewer?: string): Promise<string> {
    const said = await this.#run('pair', ...(viewer === undefined ? [] : ['--viewer', viewer]));
    const code = /^Code: ([A-Z]{4}-[A-Z]{4}) /.exec(said)?.[1];
    // Without the text, because it can have the address of this computer.
    if (!code) throw new Error('hub pair has no code.');
    return code;
  }

  revoke(name: string) {
    return this.#run('revoke', name);
  }

  remove() {
    this.silence();
    process.off('exit', this.#end);
    this.#end();
  }

  get #env() {
    return { ...process.env, HOME: this.#home, LOCALAPPDATA: this.#home };
  }

  async #run(...words: string[]) {
    return (await promisify(execFile)(PROGRAM, ['hub', ...words], { env: this.#env })).stdout;
  }

  async #send() {
    this.#sent += 1;
    const seq = SLOTS * 10 + this.#sent;
    for (const [index, { snapshot, series, ...more }] of MACHINES.entries()) {
      const now = Date.now();
      const boot_ms = BOOT_MS + now - this.#begun;
      const live = moved({ ...JSON.parse(snapshot), ...more }, now - TAKEN_MS);
      // The minute before the test. The energy of today comes only from there.
      const buckets = this.#sent > 1 ? [] : Array.from({ length: SLOTS }, (_, slot) => {
        const first_seq = slot * 10 + 1;
        const first = boot_ms - (SLOTS - slot) * SLOT_MS;
        return {
          first_seq, last_seq: first_seq + 9, n: 10, first_boot_ms: first, last_boot_ms: first + 9_000,
          first_awake_ms: first, last_awake_ms: first + 9_000, max_step_ms: 1_000, max_wake_step_ms: 0, paused_ms: 0,
          series,
        };
      });
      const body = {
        sent_at_unix_ms: now, sent_boot_ms: boot_ms, live: { ...live, seq, boot_ms, awake_ms: boot_ms }, buckets,
      };
      const { rejected } = await this.#post('/v1/ingest', body, this.#tokens[index]);
      if (rejected !== 0) throw new Error('The hub does not take the invented readings.');
    }
  }

  async #post(path: string, body: object, token?: string) {
    const headers = { 'Content-Type': 'application/json', ...(token && { Authorization: `Bearer ${token}` }) };
    const answer = await fetch(this.address + path, { method: 'POST', headers, body: JSON.stringify(body) });
    if (!answer.ok) throw new Error(`${path} has the answer ${answer.status}.`);
    return answer.json();
  }
}

async function eventually<T>(what: string, look: () => T | undefined): Promise<T> {
  for (const end = Date.now() + 20_000; Date.now() < end; await sleep(20)) {
    const found = look();
    if (found !== undefined) return found;
  }
  throw new Error(`Not in time: ${what}`);
}

/** Moves every time in a snapshot. */
function moved<T>(json: T, by: number): T {
  if (Array.isArray(json)) return json.map((one) => moved(one, by)) as T;
  if (json === null || typeof json !== 'object') return json;
  return Object.fromEntries(Object.entries(json).map(([name, value]) =>
    [name, name.endsWith('_unix_ms') ? value + by : moved(value, by)])) as T;
}

/** Opens the link of `hub pair --viewer`, and clicks. */
export async function pair(page: Page, hub: Hub, name = 'Phone') {
  await page.goto(`${hub.address}/#${await hub.code(name)}`);
  await page.getByRole('button', { name: 'Pair this browser' }).click();
}

export const test = base.extend<{ hub: Hub; faults: string[] }>({
  /** With both machines. */
  hub: async ({}, use) => {
    const hub = new Hub();
    try {
      await hub.start();
      await hub.connect();
      await use(hub);
    } finally {
      hub.remove();
    }
  },
  baseURL: ({ hub }, use) => use(hub.address),
  faults: [async ({ page, baseURL }, use) => {
    const faults = await watch(page, baseURL!);
    await use(faults);
    expect(faults).toEqual([]);
  }, { auto: true }],
});
export { expect };
