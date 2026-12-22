// Also bundled into the service worker, which has no `process` global: nothing
// here may read process.env or import something that does.

/** The API seen through the site's own address, so its cookies are first-party. */
export const SITE_API = "/backend";

/** Asks the server to keep the session in cookies the page cannot read. */
export const COOKIE_MODE = { "x-zeile-session": "cookie" } as const;

const SESSION_LOCK = "zeile-session";

/** One session change at a time across tabs and the service worker. */
export async function withSessionLock<T>(change: () => Promise<T>): Promise<T> {
  const locks = globalThis.navigator?.locks;
  return locks ? await locks.request(SESSION_LOCK, change) : await change();
}

export function postToSite(path: string, body?: unknown): Promise<Response> {
  return fetch(`${SITE_API}${path}`, {
    method: "POST",
    headers: {
      ...COOKIE_MODE,
      ...(body !== undefined && { "Content-Type": "application/json" }),
    },
    ...(body !== undefined && { body: JSON.stringify(body) }),
  });
}
