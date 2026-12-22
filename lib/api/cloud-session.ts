import { postToSite, SITE_API, withSessionLock } from "@/lib/api/site-api";
import {
  clearTokens,
  type Session,
  storedAccessToken,
  storedRefreshToken,
  storeSession,
} from "@/lib/api/token-cookies";
import {
  isDesktopRuntime,
  resolve,
  setCloudSessionMode,
} from "@/lib/runtime/router";
import { readStorage, removeStorage, writeStorage } from "@/lib/safe-storage";

// The page cannot see the session cookies, so it remembers whether there is a
// session. Losing this note costs one extra request, never the session.
const STATE_KEY = "zeile_session_state";
const RENEWED_KEY = "zeile_session_renewed_at";

/** `ending`: the user left, but the server has not confirmed it yet. */
type SessionState = "in" | "out" | "ending";

function readState(): SessionState | null {
  const value = readStorage(STATE_KEY);
  return value === "in" || value === "out" || value === "ending" ? value : null;
}

function writeState(state: SessionState) {
  writeStorage(STATE_KEY, state);
}

export function isSignedInByCookie(): boolean {
  return readState() === "in";
}

export function usesCookieSession(): boolean {
  return resolve("auth", "cloud").session === "cookies";
}

let preparation: Promise<void> | null = null;

/** Settles how this page keeps the cloud session. Every request waits for it. */
export function sessionReady(): Promise<void> {
  if (typeof document === "undefined" || isDesktopRuntime()) {
    return Promise.resolve();
  }

  preparation ??= prepare().catch(() => {});
  return preparation;
}

async function prepare() {
  const support = await serverKeepsSession();

  if (support === "no") {
    removeStorage(STATE_KEY);
    return;
  }

  const hasTokens = Boolean(
    storedRefreshToken("cloud") || storedAccessToken("cloud"),
  );

  if (support === "unknown") {
    // Offline or a failing server: stay with what worked last time.
    if (readState() && !hasTokens) setCloudSessionMode("cookies");
    return;
  }

  if (hasTokens && !(await moveTokensToCookies())) return;

  if (readState() === "ending") await endCookieSession();
  if (!readState()) await findExistingSession();
  setCloudSessionMode("cookies");
}

/** `no`: the server is older, or this address does not forward to it. */
async function serverKeepsSession(): Promise<"yes" | "no" | "unknown"> {
  const response = await fetch(`${SITE_API}/auth/providers`, {
    cache: "no-store",
  }).catch(() => null);

  if (response?.status === 404) return "no";
  if (!response?.ok) return "unknown";

  const body = await response.json().catch(() => null);
  return body?.cookieSession === true ? "yes" : "no";
}

/**
 * Trades the tokens the page can read for cookies it cannot. False means the
 * page still depends on the tokens.
 */
function moveTokensToCookies(): Promise<boolean> {
  return withSessionLock(async () => {
    const refreshToken = storedRefreshToken("cloud");
    // Another tab may have moved them. An access token alone lasts minutes.
    if (!refreshToken) return !storedAccessToken("cloud");

    const response = await postToSite("/user/refresh", { refreshToken }).catch(
      () => null,
    );

    if (response?.status === 401) {
      clearTokens("cloud");
      return true;
    }

    if (!response?.ok) return false;

    // Only a clear refusal means the browser dropped the cookies. A failed
    // check does not: by now the old token has been replaced.
    const check = await whoAmI();
    if (check?.status === 401 && (await recoverTokens(refreshToken))) {
      return false;
    }

    clearTokens("cloud");
    writeState("in");
    return true;
  });
}

/** Login links from before the cookies bring tokens in the address. */
export async function adoptTokens(session: Session): Promise<void> {
  await sessionReady();
  storeSession(session, "cloud");

  if (usesCookieSession() && !(await moveTokensToCookies())) {
    setCloudSessionMode("bearer");
  }
}

function whoAmI(): Promise<Response | null> {
  return fetch(`${SITE_API}/user/me`, { cache: "no-store" }).catch(() => null);
}

/** The server still accepts a token it has just replaced, for a few seconds. */
async function recoverTokens(refreshToken: string): Promise<boolean> {
  const { baseUrl } = resolve("auth", "cloud");
  const response = await fetch(`${baseUrl}/user/refresh`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ refreshToken }),
  }).catch(() => null);
  if (!response?.ok) return false;

  storeSession((await response.json()) as Session, "cloud");
  return true;
}

/** The browser may drop the note above and keep the cookies. */
async function findExistingSession() {
  if ((await whoAmI())?.ok) {
    writeState("in");
    return;
  }

  // For a guest this is a plain answer; a session waiting for renewal gets 401.
  const response = await fetch(`${SITE_API}/common`, { cache: "no-store" });

  if (response.ok) writeState("out");
  else if (response.status === 401) await renewCookieSession();
}

export function renewCookieSession(): Promise<boolean> {
  const requestedAt = Date.now();

  return withSessionLock(async () => {
    if (Number(readStorage(RENEWED_KEY)) >= requestedAt) {
      return isSignedInByCookie();
    }

    const response = await postToSite("/user/refresh").catch(() => null);
    if (!response) return false;

    if (response.ok) {
      writeStorage(RENEWED_KEY, String(Date.now()));
      writeState("in");
      return true;
    }

    if (await isOver(response)) {
      writeState("out");
    } else if (response.status === 404 || response.status === 415) {
      // The server went back to a version without this. Ask again next time.
      removeStorage(STATE_KEY);
    }

    return false;
  });
}

/** Any other refusal, such as an unavailable server, says nothing about it. */
async function isOver(response: Response): Promise<boolean> {
  if (response.status === 401) return true;
  if (response.status !== 403) return false;

  const body = await response.json().catch(() => null);
  return body?.code === "USER_NOT_ACTIVE";
}

export async function endCookieSession(): Promise<void> {
  writeState("ending");

  await withSessionLock(async () => {
    const response = await postToSite("/user/logout").catch(() => null);
    if (response?.ok) writeState("out");
  });
}

/**
 * Keeps the session a login returned. A server that answered with tokens does
 * not know the cookies, whatever this page had concluded before.
 */
export function acceptCloudSession(session: Partial<Session>) {
  if (session.accessToken && session.refreshToken) {
    removeStorage(STATE_KEY);
    setCloudSessionMode("bearer");
    storeSession(session as Session, "cloud");
    return;
  }

  clearTokens("cloud");
  setCloudSessionMode("cookies");
  writeState("in");
}

/** Redeems the code an OAuth login left in the address bar. */
export async function exchangeLoginCode(code: string): Promise<boolean> {
  await sessionReady();

  const response = await postToSite("/user/oauth/exchange", { code }).catch(
    () => null,
  );
  if (!response?.ok) return false;

  acceptCloudSession(await response.json());
  return true;
}
