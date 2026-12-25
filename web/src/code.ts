// The code that somebody types on the pairing page. The rules are those of `crates/hub/src/pairing.rs`.

export const LETTERS = 'BCDFGHJKLMNPQRSTVWXZ';
const LENGTH = 8;
/** What an empty field shows. */
export const EMPTY = '____-____';

/** The first letters and digits, large ones. A wrong letter stays, so that the page can say it. `toUpperCase` for
 * all of them would make two letters of some. */
export function typed(text: string): string {
  // Somebody can also paste the link, or the whole line of the hub.
  const code = /(?:#|code: ?)([a-z]{4}-?[a-z]{4})/i.exec(text)?.[1] ?? text;
  return [...code].filter((sign) => /[\p{L}\p{N}]/u.test(sign)).slice(0, LENGTH)
    .map((sign) => (sign >= 'a' && sign <= 'z' ? sign.toUpperCase() : sign)).join('');
}

/** The first letter that no code has. */
export const wrongIn = (code: string): string | undefined => [...code].find((letter) => !LETTERS.includes(letter));

export const isCode = (code: string): boolean => code.length === LENGTH && !wrongIn(code);

/** The way the hub prints it. */
export const dashed = (code: string): string => (code.length > 4 ? `${code.slice(0, 4)}-${code.slice(4)}` : code);
