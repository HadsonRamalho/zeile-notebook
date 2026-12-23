import { deleteCookie, getCookie, setCookie } from "cookies-next";
import type { components } from "@/lib/api/generated/openapi-types";
import {
  type AccountType,
  getActiveAccount,
  REFRESH_COOKIE_MAX_AGE,
  refreshCookieName,
  tokenCookieName,
} from "@/lib/runtime/router";

export type Session = components["schemas"]["SessionResponse"];

/// Margin to renew before expiry: the access token cookie expires a bit
/// before the token itself, so the client never gets to send an expired token.
const MARGIN_SECS = 30;

/// Session the page itself keeps: the desktop app, local accounts, and a server
/// that cannot keep it in cookies yet.
export function storeSession(
  session: Session,
  account: AccountType = getActiveAccount(),
) {
  const maxAge = Math.max(session.expiresInSecs - MARGIN_SECS, 60);

  // Not every browser assumes `lax`. Without it, code running in a sandboxed
  // frame could make requests that carry these cookies.
  setCookie(tokenCookieName(account), session.accessToken, {
    maxAge,
    sameSite: "lax",
  });
  setCookie(refreshCookieName(account), session.refreshToken, {
    maxAge: REFRESH_COOKIE_MAX_AGE,
    sameSite: "lax",
  });
}

export function clearTokens(account: AccountType = getActiveAccount()) {
  deleteCookie(tokenCookieName(account));
  deleteCookie(refreshCookieName(account));
}

export function storedRefreshToken(
  account: AccountType = getActiveAccount(),
): string | undefined {
  return getCookie(refreshCookieName(account)) as string | undefined;
}

export function storedAccessToken(
  account: AccountType = getActiveAccount(),
): string | undefined {
  return getCookie(tokenCookieName(account)) as string | undefined;
}
