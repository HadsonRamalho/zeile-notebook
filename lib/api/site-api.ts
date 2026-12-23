// Also bundled into the service worker, which has no `process` global: nothing
// here may read process.env or import something that does.

/** The API seen through the site's own address, so its cookies are first-party. */
export const SITE_API = "/backend";

/** Asks the server to keep the session in cookies the page cannot read. */
export const COOKIE_MODE = { "x-zeile-session": "cookie" } as const;

const SESSION_LOCK = "zeile-session";

const LOCK_WAIT_MS = 10_000;

/** How long the page waits for an answer it cannot go on without. */
export const ANSWER_MS = 8_000;

/** Null when it fails or takes too long. A late answer still takes effect. */
export function within<T>(
  work: Promise<T>,
  ms: number = ANSWER_MS,
): Promise<T | null> {
  return new Promise((done) => {
    const timer = setTimeout(() => done(null), ms);
    work.then(done, () => done(null)).finally(() => clearTimeout(timer));
  });
}

/**
 * One session change at a time across tabs and the service worker. A tab that
 * holds the lock for too long does not stop the others: they run `ifBusy`.
 */
export async function withSessionLock<T>(
  change: () => Promise<T>,
  ifBusy: () => Promise<T> = change,
): Promise<T> {
  const locks = globalThis.navigator?.locks;
  if (!locks) return change();

  const waiting = new AbortController();
  const timer = setTimeout(() => waiting.abort(), LOCK_WAIT_MS);
  let acquired = false;

  try {
    return await locks.request(
      SESSION_LOCK,
      { signal: waiting.signal },
      async () => {
        acquired = true;
        clearTimeout(timer);
        return await change();
      },
    );
  } catch (error) {
    if (acquired || !waiting.signal.aborted) throw error;
    return ifBusy();
  } finally {
    clearTimeout(timer);
  }
}

export function postToSite(
  path: string,
  body?: unknown,
  signal?: AbortSignal,
): Promise<Response> {
  return fetch(`${SITE_API}${path}`, {
    method: "POST",
    headers: {
      ...COOKIE_MODE,
      ...(body !== undefined && { "Content-Type": "application/json" }),
    },
    ...(body !== undefined && { body: JSON.stringify(body) }),
    ...(signal && { signal }),
  });
}
