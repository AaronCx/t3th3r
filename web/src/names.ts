// The names of machines. The hub refuses only control characters, so a name can have invisible letters and
// such that turn the text around.

/** Instead of the name of a program or a model, if somebody does not want to show them. */
export const HIDDEN = 'hidden';

/** A name in two parts. Only `text` can be cut on the page. */
export interface Name {
  text: string;
  /** What the hub adds to the second machine with the same name, such as " (2)". */
  number: string;
}

/** Text of a machine without the letters that nobody can see, and on one line. */
export function visible(raw: string): string {
  // One letter at a time. In a whole text, the engine of Safari can miss one behind a ligature.
  const letters = [...raw].filter((letter) => !/[\p{DI}\p{Bidi_C}]/u.test(letter));
  return letters.join('').replace(/\s+/g, ' ');
}

export function nameOf(raw: string): Name {
  const [, text = '', number = ''] = /^(.*?)( \(\d{1,4}\))?\s*$/.exec(visible(raw)) ?? [];
  return { text: text.trim() || 'unnamed', number };
}

/** For titles and screen readers. */
export function fullName(raw: string): string {
  const { text, number } = nameOf(raw);
  return text + number;
}
