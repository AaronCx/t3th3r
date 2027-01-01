// The four files that the build wrote for the hub. CI also builds them again and compares.
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { gzipSync } from 'node:zlib';
import { build, normalizePath } from 'vite';
import config from '../../vite.config.js';

const read = (path: string) => readFileSync(new URL(path, import.meta.url));
const [html, script, style, scheme] = ['page.html', 'page.js', 'page.css', 'scheme.js'].map((name) =>
  read(`../../../crates/hub/src/server/${name}`));

// 60,000 was enough until the table of the programs came, with its details, tabs and keys: about 9,100 more. The choice
// of the columns, the explanation and what a screen reader hears need another 3,000. The color themes need 3,500, and
// only 1,000 of that are the colors of the eleven new ones. The rest is mostly the list to choose from. The model
// servers on the cards, in the notes and in the details need 4,100. CI counts with Node 22, and there the same files
// have about 280 bytes more than with Node 26.
test('the page stays small', () => {
  const sizes = [html, script, style].map((file) => gzipSync(file, { level: 9 }).length);
  // The hub sends the last one as it is.
  const total = sizes.reduce((sum, size) => sum + size, scheme.length);
  assert.ok(total <= 77_000, `${total} bytes after gzip`);
});

test('the script begins with the whole licenses of the packages in it', () => {
  const [licenses] = script.toString().split('*/', 1);
  for (const file of ['svelte/LICENSE.md', 'esm-env/LICENSE']) {
    assert.ok(licenses.includes(read(`../../node_modules/${file}`).toString()), file);
  }
});

test('the page names the three files with the number of their content', () => {
  const number = createHash('sha256').update(script).update(style).update(scheme).digest('hex').slice(0, 12);
  const names = html.toString().match(/\/(page|scheme)\.[^"]+/g);
  assert.deepEqual(names, ['/scheme.js', '/page.js', '/page.css'].map((name) => `${name}?v=${number}`));
});

// Each package in the page needs its license text at the top of the script.
for (const [folder, importer, line] of [
  ['node_modules/invented', 'main.ts', "import 'invented/a.js';"],
  ['node_modules/svelte/node_modules/invented', 'main.ts', "import 'invented/a.js';"],
  ['node_modules/invented', 'main.ts', "import 'invented/a.css';"],
  ['node_modules/invented', 'page.css', "@import 'invented/a.css';"],
]) {
  test(`the build stops at a new package: ${folder}, ${line}`, async (t) => {
    const place = mkdtempSync(join(tmpdir(), 'page-'));
    t.after(() => { rmSync(place, { recursive: true }); });
    const invented = join(place, folder);
    mkdirSync(invented, { recursive: true });
    writeFileSync(join(invented, 'a.js'), 'globalThis.invented = 1;');
    writeFileSync(join(invented, 'a.css'), 'b { color: red }');
    const uses = {
      name: 'uses',
      enforce: 'pre' as const,
      transform: (code: string, id: string) => (id.endsWith(`/src/${importer}`) ? `${line}\n${code}` : null),
    };
    await assert.rejects(build({
      ...config,
      configFile: false,
      root: fileURLToPath(new URL('../..', import.meta.url)),
      logLevel: 'silent',
      resolve: { alias: { invented: normalizePath(invented) } },
      plugins: [uses, ...config.plugins],
      build: { ...config.build, write: false },
    }), /invented is new in the page/);
  });
}
