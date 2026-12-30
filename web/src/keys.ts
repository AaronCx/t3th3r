// The keys of the page.

/** What a press of a key has to say, as in a `KeyboardEvent`. */
export type Press = Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'repeat' | 'target'>;

export const KEYS = ['s', 'm', 'c', 'h', '1', '2', '3', 't', '?'] as const;
export type Key = (typeof KEYS)[number];

/** Which key of the page this is. A copy with Cmd+C is none, and neither is a letter that somebody types. */
export function keyOf({ key, metaKey, ctrlKey, altKey, repeat, target }: Press): Key | null {
  const isTyping = (target as Element | null)?.closest?.('input, textarea, select, [contenteditable]');
  if (metaKey || ctrlKey || altKey || repeat || isTyping) {
    return null;
  }
  return KEYS.find((one) => one === key.toLowerCase()) ?? null;
}

/** Where an arrow, Home or End leads in a list. `arrows` are the one back and the one on. Null for another key. */
export function step(
  { key, metaKey, ctrlKey, altKey }: Press, [back, on]: [back: string, on: string], from: number, count: number,
): number | null {
  const to = new Map([[back, from - 1], [on, from + 1], ['Home', 0], ['End', count - 1]]).get(key);
  return to === undefined || metaKey || ctrlKey || altKey ? null : Math.max(0, Math.min(to, count - 1));
}
