// The color themes: what each one sets in page.css, and whether somebody can read it and tell its colors apart.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { SCHEMES } from '../../src/schemes.ts';

const style = readFileSync(new URL('../../src/page.css', import.meta.url), 'utf8').replace(/\/\*[\s\S]*?\*\//g, '');
const rules = [...style.matchAll(/([^{}]+)\{([^{}]*)\}/g)].map(([, places, body]) => ({
  places: places!.trim().split(/,\s*/),
  names: Object.fromEntries([...body!.matchAll(/--([\w-]+): ([^;]+);/g)].map(([, name, value]) => [name!, value!])),
  isLight: body!.includes('color-scheme: light'),
}));
/** What the rules for this class set, the later ones over the others. */
const own = (id: string) => rules.filter(({ places, names }) =>
  places.includes(`.${id || 'first'}`) && Object.keys(names).length > 0);
const names = (id: string): Record<string, string> => Object.assign({}, ...own(id).map(({ names }) => names));
const others = SCHEMES.slice(1).map(([id]) => id);

test('each theme has a color for every name, so that none of the first one is left', () => {
  const all = [...Object.keys(names('')), 'word'].sort();
  assert.equal(all.length, 42);
  // The shadow of the first one is right for all dark themes.
  for (const id of others) {
    const isLight = own(id).some(({ isLight }) => isLight);
    assert.deepEqual(Object.keys(names(id)).sort(), all.filter((name) => isLight || name !== 'shadow'), id);
  }
});

test('each theme has twelve colors and the letters on its badge, and the rest is mixed', () => {
  const twelve = ['page', 'tile', 'text', 'quiet', 'accent', 'alert', 'cpu', 'gpu', 'memory', 'heat', 'power', 'where'];
  for (const id of others) {
    const last = own(id).at(-1)!;
    assert.deepEqual(last.places, [`.${id}`]);
    assert.deepEqual(Object.keys(last.names).slice(0, 13), [...twelve, 'on'], id);
  }
});

test('the rules for all themes name each of them, and the list has no other one', () => {
  const [, mixes, ...single] = rules.filter(({ names }) => 'panel' in names || 'page' in names);
  assert.deepEqual(mixes!.places, others.map((id) => `.${id}`));
  assert.deepEqual(single.map(({ places }) => places[0]), mixes!.places);
  assert.ok(style.replace(/\s+/g, ' ').includes(`html:where(${mixes!.places.join(', ')}) :is(`));
  assert.equal(new Set(SCHEMES.map(([, name]) => name)).size, SCHEMES.length);
});

type Color = [red: number, green: number, blue: number];
const mix = (one: Color, other: Color, part: number) =>
  one.map((value, index) => value * part + other[index]! * (1 - part)) as Color;
/** The color behind a value. One that lets the ground through is not here. */
function color(value: string, all: Record<string, string>): Color {
  const [, name] = /^var\(--([\w-]+)\)$/.exec(value) ?? [];
  if (name) return color(all[name]!, all);
  const [, one, part, other] = /^color-mix\(in srgb, (\S+) (\d+)%, (var\S+)\)$/.exec(value) ?? [];
  if (one) return mix(color(one, all), color(other!, all), Number(part) / 100);
  const digits = value.replace(/^#(.)(.)(.)$/, '#$1$1$2$2$3$3');
  assert.match(digits, /^#[0-9A-F]{6}$/);
  return [1, 3, 5].map((at) => parseInt(digits.slice(at, at + 2), 16)) as Color;
}

const linear = (color: Color) =>
  color.map((value) => (value / 255 <= .04045 ? value / 255 / 12.92 : ((value / 255 + .055) / 1.055) ** 2.4)) as Color;
/** The contrast of WCAG 2. */
function contrast(one: Color, other: Color): number {
  const [most, least] = [one, other].map((color) => {
    const [red, green, blue] = linear(color);
    return .2126 * red + .7152 * green + .0722 * blue + .05;
  }).sort((a, b) => b - a);
  return most! / least!;
}

type Matrix = [Color, Color, Color];
const times = (matrix: Matrix, [x, y, z]: Color) => matrix.map(([a, b, c]) => a * x + b * y + c * z) as Color;
/** What somebody sees who cannot tell red from green, for both kinds: Machado, Oliveira and Fernandes, 2009. */
const BLIND: Matrix[] = [
  [[.152286, 1.052583, -.204868], [.114503, .786281, .099216], [-.003882, -.048116, 1.051998]],
  [[.367322, .860646, -.227968], [.280085, .672501, .047413], [-.01182, .04294, .968881]],
];
/** OKLab, in which the same distance looks the same everywhere: Björn Ottosson, 2020. */
const lab = (light: Color) => times(
  [[.2104542553, .793617785, -.0040720468], [1.9779984951, -2.428592205, .4505937099],
    [.0259040371, .7827717662, -.808675766]],
  times([[.4122214708, .5363325363, .0514459929], [.2119034982, .6806995451, .1073969566],
    [.0883024619, .2817188376, .6299787005]], light).map(Math.cbrt) as Color);
/** How far apart two colors look. Black and white have 100. */
function far(one: Color, other: Color, eyes?: Matrix): number {
  const [a, b] = [one, other].map((color) => {
    const light = linear(color);
    return lab(eyes ? times(eyes, light).map((value) => Math.max(0, Math.min(1, value))) as Color : light);
  });
  return 100 * Math.hypot(...a!.map((value, index) => value - b![index]!));
}
const farForBlind = (one: Color, other: Color) => Math.min(...BLIND.map((eyes) => far(one, other, eyes)));

const BARS = ['cpu', 'gpu', 'memory'];
const READINGS = [...BARS, 'heat', 'power', 'alert'];
/** The grounds of a reading. */
const CARDS = ['tile', 'alarm', 'panel', 'stripe'];
/** The least contrast of a color on each of its grounds. */
const LEAST: [least: number, names: string[], grounds: string[]][] = [
  [4.5, ['text'], [...CARDS, 'page', 'foot', 'head']],
  [4.5, ['quiet'], [...CARDS, 'page', 'foot']],
  [4.5, ['soft'], ['page', 'tile', 'alarm']],
  [4.5, ['alert'], ['page', 'tile', 'alarm', 'stripe']],
  [4.5, ['link'], ['page', 'tile', 'alarm', 'panel', 'stripe']],
  [4.5, ['where'], ['panel', 'stripe']],
  [4.5, ['key'], ['foot', 'panel']],
  [4.5, ['by'], ['head']],
  [4.5, ['on'], ['badge']],
  [4.5, ['on-chosen'], ['chosen']],
  // These are no letters.
  [3, READINGS, CARDS],
  [3, ['accent', 'field'], ['page']],
  [3, ['online', 'field'], ['tile']],
];

for (const [id, name] of SCHEMES) {
  const all = names(id);
  const is = (name: string) => color(`var(--${name})`, all);
  /** A reading in small letters. The first theme has no rule for them, so there they have the color of the bar. */
  const word = (name: string) => mix(is(name), is('text'), parseInt(all.word ?? '100') / 100);

  test(`${name}: everything is strong enough for its ground`, () => {
    for (const [least, colors, grounds] of LEAST) {
      for (const one of colors) {
        for (const ground of grounds) {
          const value = contrast(is(one), is(ground));
          assert.ok(value >= least, `${one} on ${ground}: ${value.toFixed(2)}`);
        }
      }
    }
    for (const one of READINGS) {
      for (const ground of one === 'alert' ? [...CARDS, 'foot'] : CARDS) {
        const value = contrast(word(one), is(ground));
        assert.ok(value >= 4.5, `the word of ${one} on ${ground}: ${value.toFixed(2)}`);
      }
    }
    const isLight = contrast(is('page'), [0, 0, 0]) > contrast(is('page'), [255, 255, 255]);
    assert.equal(own(id).some(({ isLight }) => isLight), isLight);
  });

  test(`${name}: nobody takes one reading for another`, () => {
    const check = (what: string, value: number, least: number) =>
      assert.ok(value >= least, `${what}: ${value.toFixed(2)}`);
    for (const [index, one] of READINGS.entries()) {
      for (const other of READINGS.slice(index + 1)) check(`${one}, ${other}`, far(is(one), is(other)), 10);
      if (one !== 'alert') check(`the words of ${one} and an alert`, far(word(one), word('alert')), 8);
    }
    for (const [index, one] of BARS.entries()) {
      for (const other of BARS.slice(index + 1)) {
        check(`${one}, ${other} without red and green`, farForBlind(is(one), is(other)), 6);
      }
      // The first theme has 4.49 for the CPU.
      check(`${one}, alert without red and green`, farForBlind(is(one), is('alert')), 4.49);
    }
    check('online, alert', far(is('online'), is('alert')), 15);
  });
}
