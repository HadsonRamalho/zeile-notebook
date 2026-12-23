import {
  ANSWER_MS,
  postToSite,
  SITE_API,
  within,
  withSessionLock,
} from "@/lib/api/site-api";
import {
  clearTokens,
  type Session,
  storedAccessToken,
  storedRefreshToken,
  storeSession,
} from "@/lib/api/token-cookies";
import {
  isDesktopRuntime,
  REMOTE_BASE_URL,
  resolve,
  setCloudSessionMode,
} from "@/lib/runtime/router";
import { readStorage, removeStorage, writeStorage } from "@/lib/safe-storage";

// The page cannot see the session cookies, so it remembers whether there is a
// session. Losing this note costs one extra request, never the session.
const STATE_KEY = "zeile_session_state";
const RENEWED_KEY = "zeile_session_renewed_at";

const SUPPORT_MS = 4_000;
const CHECK_MS = 5_000;
const READY_MS = 12_000;

/** The server accepts a token it has replaced for 30 s; this leaves a margin. */
const REPLACED_TOKEN_MS = 25_000;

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

  // Past the limit the page goes on with what it has: the tokens still work, and
  // what was under way finishes on its own.
  preparation ??= within(prepare(), READY_MS).then(() => {});
  return preparation;
}

function hasTokens(): boolean {
  return Boolean(storedRefreshToken("cloud") || storedAccessToken("cloud"));
}

async function prepare() {
  const support = await serverKeepsSession();

  if (support === "no") {
    removeStorage(STATE_KEY);
    return;
  }

  if (support !== "yes") {
    // Everyone else can use the server directly, as a guest or with the tokens.
    if (hasTokens() || !isSignedInByCookie()) return;
    // Only the forwarding is down: signing in again has to be possible.
    if (support === "failing" && (await serverAnswers())) return;

    setCloudSessionMode("cookies");
    return;
  }

  if (hasTokens() && !(await moveTokensToCookies())) return;

  if (readState() === "ending") await endCookieSession();
  if (!readState() && !(await findExistingSession())) return;
  setCloudSessionMode("cookies");
}

/**
 * `no`: the server is older, or this address does not forward to it.
 * `failing`: an error came back. `unknown`: nothing did.
 */
async function serverKeepsSession(): Promise<
  "yes" | "no" | "failing" | "unknown"
> {
  const answer = await within(
    (async () => {
      const response = await fetch(`${SITE_API}/auth/providers`, {
        cache: "no-store",
      });
      if (response.status === 404) return "no";
      if (!response.ok) return "failing";

      const body = await response.json().catch(() => null);
      return body?.cookieSession === true ? "yes" : "no";
    })(),
    SUPPORT_MS,
  );

  return answer ?? "unknown";
}

async function serverAnswers(): Promise<boolean> {
  const response = await within(
    fetch(`${REMOTE_BASE_URL}/auth/providers`, { cache: "no-store" }),
    SUPPORT_MS,
  );
  return response?.ok === true;
}

/**
 * Trades the tokens the page can read for cookies it cannot. False means the
 * page still depends on the tokens.
 */
function moveTokensToCookies(): Promise<boolean> {
  return withSessionLock(tradeTokens, async () => !hasTokens());
}

async function tradeTokens(): Promise<boolean> {
  const refreshToken = storedRefreshToken("cloud");
  // Another tab may have moved them. An access token alone lasts minutes.
  if (!refreshToken) return !storedAccessToken("cloud");

  const askedAt = Date.now();
  const asked = postToSite("/user/refresh", { refreshToken });
  const response = await within(asked);

  if (response?.ok) return keepOnlyCookies(refreshToken, askedAt);

  if (response?.status === 401) {
    if (!isStill(refreshToken)) return false;
    clearTokens("cloud");
    return true;
  }

  // Without an answer the token may already have been replaced, and using it
  // later would end every session. Ask for another one while that is accepted.
  const noAnswer =
    !response || response.status === 502 || response.status === 504;
  if (noAnswer && !(await recoverTokens(refreshToken, askedAt))) {
    asked
      .then(async (late) => {
        if (late.ok && (await keepOnlyCookies(refreshToken, askedAt))) {
          setCloudSessionMode("cookies");
        }
      })
      .catch(() => {});
  }

  return false;
}

/** Another tab may have renewed or moved the tokens in the meantime. */
function isStill(refreshToken: string): boolean {
  return storedRefreshToken("cloud") === refreshToken;
}

async function keepOnlyCookies(
  refreshToken: string,
  askedAt: number,
): Promise<boolean> {
  // Only a clear refusal means the browser dropped the cookies. A failed
  // check does not: by now the old token has been replaced.
  const check = await whoAmI();
  if (!isStill(refreshToken)) return !hasTokens();

  if (check?.status === 401) {
    await recoverTokens(refreshToken, askedAt);
    return false;
  }

  clearTokens("cloud");
  writeState("in");
  return true;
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
  return within(fetch(`${SITE_API}/user/me`, { cache: "no-store" }), CHECK_MS);
}

/** Goes straight to the server: the site's address may be what is failing. */
async function recoverTokens(
  refreshToken: string,
  askedAt: number,
): Promise<boolean> {
  if (Date.now() - askedAt > REPLACED_TOKEN_MS) return false;

  const recovered = await within(
    (async () => {
      const response = await fetch(`${REMOTE_BASE_URL}/user/refresh`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ refreshToken }),
      });
      if (!response.ok) return false;

      const session: Session = await response.json();
      if (isStill(refreshToken)) storeSession(session, "cloud");
      return true;
    })(),
  );

  return recovered === true;
}

/** The browser may drop the note above and keep the cookies. */
async function findExistingSession(): Promise<boolean> {
  const me = await whoAmI();
  if (!me) return false;

  if (me.ok) {
    writeState("in");
    return true;
  }

  // For a guest this is a plain answer; a session waiting for renewal gets 401.
  const response = await within(
    fetch(`${SITE_API}/common`, { cache: "no-store" }),
    CHECK_MS,
  );

  if (response?.ok) writeState("out");
  else if (response?.status === 401) await renewCookieSession();

  return readState() !== null;
}

export function renewCookieSession(): Promise<boolean> {
  const requestedAt = Date.now();

  return withSessionLock(async () => {
    if (Number(readStorage(RENEWED_KEY)) >= requestedAt) {
      return isSignedInByCookie();
    }

    // If the first answer got lost, the cookie it replaced is still accepted.
    const response =
      (await within(postToSite("/user/refresh"))) ??
      (await within(postToSite("/user/refresh")));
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

  const body = await within(response.json());
  return body?.code === "USER_NOT_ACTIVE";
}

export async function endCookieSession(): Promise<void> {
  writeState("ending");

  await withSessionLock(async () => {
    // Given up for good: a late answer would erase the cookies of a new login.
    const request = new AbortController();
    const timer = setTimeout(() => request.abort(), ANSWER_MS);
    const response = await postToSite(
      "/user/logout",
      undefined,
      request.signal,
    ).catch(() => null);
    clearTimeout(timer);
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
