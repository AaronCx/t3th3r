// The keys of the page.

/** What a press of a key has to say, as in a `KeyboardEvent`. */
export type Press = Pick<KeyboardEvent, 'key' | 'metaKey' | 'ctrlKey' | 'altKey' | 'repeat' | 'target'>;

/** Which key of the page this is. A copy with Cmd+C is none, and neither is a letter that somebody types. */
export function keyOf({ key, metaKey, ctrlKey, altKey, repeat, target }: Press): 'c' | null {
  const isTyping = (target as Element | null)?.closest?.('input, textarea, select, [contenteditable]');
  if (metaKey || ctrlKey || altKey || repeat || isTyping) {
    return null;
  }
  return key.toLowerCase() === 'c' ? 'c' : null;
}
