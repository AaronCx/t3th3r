// The colors of the page. Each one has its name at the top of page.css, so that a theme can change it there.
import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { test } from 'node:test';
import { SCHEMES } from '../../src/schemes.ts';

const SOURCE = new URL('../../src/', import.meta.url);
const read = (file: string) => readFileSync(new URL(file, SOURCE), 'utf8');
const pictures = readdirSync(SOURCE).filter((file) => file.endsWith('.svelte'));
const style = read('page.css').replace(/\/\*[\s\S]*?\*\//g, '');
const block = style.match(/^html,\n\.first \{[^}]*\}/m)![0];
const names = Object.fromEntries([...block.matchAll(/--([\w-]+): ([^;]+);/g)].map(([, name, value]) => [name, value]));

test('the first theme keeps its 40 colors and its shadow', () => {
  assert.deepEqual(names, {
    page: '#0C0E12', tile: '#161A22', alarm: '#1C1A1D', panel: '#0F1218', stripe: '#1A1F28', head: '#2C3340',
    foot: '#222A35', text: '#F5F5F4', soft: '#D6D3D1', quiet: '#A8A29E', on: '#F5F5F4', 'on-chosen': '#FFF',
    accent: '#2F74E0', 'accent-line': '#2F74E080', badge: '#2B6CD6', chosen: '#1D62C9', sign: '#3B82F6',
    link: '#6EA8F5', alert: '#F97316', 'alert-line': '#F9731688', online: '#34C759', key: '#FF9A3D', by: '#8FD062',
    where: '#7CC7D9', cpu: '#70B445', gpu: '#C39DEE', memory: '#408DEA', heat: '#D9629A', power: '#F9D544',
    'dot-2': '#A855F7', 'dot-3': '#D97706', 'dot-4': '#3F9142', grid: '#FFFFFF12', rule: '#FFFFFF17',
    edge: '#FFFFFF1C', chip: '#FFFFFF1F', code: '#FFFFFF26', strong: '#FFFFFF33', dots: '#FFFFFF55', field: '#6B7280',
    shadow: '#000B',
  });
});

test('a name that a rule asks for is there, and none is there for nothing', () => {
  const all = [style, ...pictures.map(read)].join('\n');
  const used = new Set([...all.matchAll(/var\(--([\w-]+)/g)].map(([, name]) => name));
  // Each reading gives its bar the first one, and the second one is made of it. The third one is in the other themes.
  assert.deepEqual([...used].sort(), [...Object.keys(names), 'color', 'empty', 'word'].sort());
});

// A wrong name is hard to see in the first theme, where --panel is nearly --page.
test('what the page is known by has the right name', () => {
  for (const [rule, line] of [
    ['.first', 'background: var(--page)'],
    ['.first', 'color-scheme: dark'],
    ['body', 'color: var(--text)'],
    ['.card', 'background: var(--tile)'],
    ['.card.alert', 'border-color: var(--alert)'],
    ['.card.alert', 'background: var(--alarm)'],
    ['.panel', 'background: var(--panel)'],
    ['.panel', 'border: 1.5px solid var(--accent)'],
    ['legend', 'color: var(--link)'],
    ['.logo', 'border: 1.5px solid var(--sign)'],
    ['.tr:nth-child(even)', 'background: var(--stripe)'],
    ['.tr.th', 'background: var(--head)'],
    ['.keys', 'background: var(--foot)'],
    ['.mode b', 'background: var(--badge)'],
    ['.mode b', 'color: var(--on)'],
    ['.tr.sel', 'background: var(--chosen)'],
    ['.tr.sel', 'color: var(--on-chosen)'],
    ['.sign', 'color: var(--quiet)'],
    ['.sign.online', 'color: var(--online)'],
    ['.sign.look', 'color: var(--alert)'],
    ['.where', 'color: var(--where)'],
    ['.th button.by', 'color: var(--by)'],
    ['.keys button b', 'color: var(--key)'],
    ['.row b', 'color: var(--color, var(--text))'],
    ['.m', '--color: var(--memory)'],
    [':is(.chart, .cap) .cpu', '--color: var(--cpu)'],
    ['.more', '--color: var(--gpu)'],
    ['.m.heat', '--color: var(--heat)'],
    [':is(.chart, .cap) .power', '--color: var(--power)'],
    ['.more.high', '--color: var(--alert)'],
    ['.code', 'border: 1.5px solid var(--field)'],
    ['.cmd', 'border: 1px solid var(--code)'],
  ]) {
    const own = style.split(`\n${rule} {`).slice(1).map((rest) => rest.split('}')[0]);
    assert.ok(own.join().includes(`\n  ${line};`), `${rule} has no ${line}`);
  }
  assert.ok(read('Logo.svelte').includes('stroke="var(--sign)"'));
});

const KNOWN = ['none', 'solid', 'round', 'inset', 'inherit', 'transparent', 'currentColor', 'var', 'calc', 'color-mix',
  'in', 'srgb', 'linear-gradient', 'conic-gradient', 'repeating-conic-gradient'];
/** The colors in these values. A word that is not known here counts as one, like `white` or `rgb`. */
function colors(values: Iterable<RegExpMatchArray>): string[] {
  const words = [...values].flatMap(([, value]) =>
    value!.replace(/--[\w-]+/g, '').match(/#\w+|(?<![\w.])[a-z][\w-]*/gi) ?? []);
  return [...new Set(words)].filter((word) => !KNOWN.includes(word));
}

test('no other rule has a color of its own, except what lies behind a sheet', () => {
  // The themes have a test of their own.
  const rest = SCHEMES.slice(1).reduce((rest, [id]) => rest.replace(new RegExp(`^\\.${id}(,| \\{)[^}]*\\}`, 'gm'), ''),
    style.replace(block, ''));
  const kinds = /(?:--[\w-]+|[\w-]*(?:color|background|border|outline|shadow|fill|stroke)[\w-]*):\s*([^;{}]+)[;}]/g;
  assert.deepEqual(colors(rest.matchAll(kinds)), ['#0009']);
});

test('no picture has a color of its own, except the housings of the machines', () => {
  // The explanation has the words "in this color:".
  const kinds = /(?<!this )\b(?:color|fill|stroke)[=:]\s*["'{]?([^"'};]*)/g;
  const own = pictures.map((file) => [file, colors(read(file).matchAll(kinds))]);
  assert.deepEqual(own.filter(([, found]) => found!.length > 0), [['Picture.svelte', [
    '#4A4F59', '#2A3342', '#8C8983', '#D6D4D0', '#F1EFEC', '#55534F', '#FFF', '#3A404C', '#20252F', '#2A2F39',
  ]]]);
});
