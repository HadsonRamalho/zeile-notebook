import {
  acceptCloudSession,
  endCookieSession,
  isSignedInByCookie,
  renewCookieSession,
} from "@/lib/api/cloud-session";
import { COOKIE_MODE } from "@/lib/api/site-api";
import {
  clearTokens,
  type Session,
  storedAccessToken,
  storedRefreshToken,
  storeSession,
} from "@/lib/api/token-cookies";
import {
  type AccountType,
  getActiveAccount,
  resolve,
} from "@/lib/runtime/router";

export { type Session, storedRefreshToken, storeSession };

/** Stands for the token a renewal yields when the page never gets to see it. */
const HIDDEN_TOKEN = "cookie";

function inCookies(account: AccountType): boolean {
  return resolve("auth", account).session === "cookies";
}

/** Headers for the requests that start a session. */
export function sessionHeaders(account: AccountType): Record<string, string> {
  return inCookies(account) ? { ...COOKIE_MODE } : {};
}

export function acceptSession(session: Session, account: AccountType) {
  if (account === "cloud" && inCookies(account)) acceptCloudSession(session);
  else storeSession(session, account);
}

export async function hasSession(account: AccountType): Promise<boolean> {
  if (inCookies(account)) return isSignedInByCookie();

  return Boolean(storedAccessToken(account) ?? (await renewSession(account)));
}

export function clearSession(account: AccountType = getActiveAccount()) {
  clearTokens(account);
}

// One renewal at a time. Without this, a burst of expired requests would
// renew in parallel: the first rotation invalidates the others' refresh, the
// server reads that as reuse of a leaked token, and drops all of the user's sessions.
let renewalInProgress: Promise<string | null> | null = null;

export function renewSession(
  account: AccountType = getActiveAccount(),
): Promise<string | null> {
  renewalInProgress ??= performRenewal(account).finally(() => {
    renewalInProgress = null;
  });

  return renewalInProgress;
}

async function performRenewal(account: AccountType): Promise<string | null> {
  if (inCookies(account)) {
    const renewed = isSignedInByCookie() && (await renewCookieSession());
    return renewed ? HIDDEN_TOKEN : null;
  }

  const refreshToken = storedRefreshToken(account);

  if (!refreshToken) {
    return null;
  }

  const target = resolve("auth", account);

  try {
    const response = await fetch(`${target.baseUrl}/user/refresh`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ refreshToken }),
    });

    if (!response.ok) {
      clearSession(account);
      return null;
    }

    const session: Session = await response.json();
    storeSession(session, account);

    return session.accessToken;
  } catch {
    // A network failure is not an invalid session: keeping the refresh
    // allows retrying once the connection comes back.
    return null;
  }
}

export async function endSessionOnServer(
  account: AccountType = getActiveAccount(),
) {
  if (inCookies(account)) {
    await endCookieSession();
    return;
  }

  const refreshToken = storedRefreshToken(account);

  if (!refreshToken) {
    return;
  }

  const target = resolve("auth", account);

  try {
    await fetch(`${target.baseUrl}/user/logout`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ refreshToken }),
    });
  } catch {
    // Local logout happens either way.
  }
}
