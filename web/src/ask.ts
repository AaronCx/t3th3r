const LIMIT_MS = 10_000;

/** Ends the work after 10 s, because `fetch` has no limit. `end` can end it before. */
export async function limited<T>(work: (signal: AbortSignal) => Promise<T>, end = new AbortController()): Promise<T> {
  const limit = setTimeout(() => end.abort(), LIMIT_MS);
  try {
    return await work(end.signal);
  } finally {
    clearTimeout(limit);
  }
}
