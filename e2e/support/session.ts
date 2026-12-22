import type { BrowserContext } from "@playwright/test";

/** Single place that knows how the browser holds a session. */
export async function signIn(context: BrowserContext, appOrigin: string) {
  await context.addCookies([
    {
      name: "auth_token",
      value: "test-access-token",
      url: appOrigin,
      sameSite: "Lax",
    },
    {
      name: "refresh_token",
      value: "test-refresh-token",
      url: appOrigin,
      sameSite: "Lax",
    },
  ]);
}

/** The access token already expired; only the renewal credential is left. */
export async function signInWithExpiredAccess(
  context: BrowserContext,
  appOrigin: string,
) {
  await context.addCookies([
    {
      name: "refresh_token",
      value: "test-refresh-token",
      url: appOrigin,
      sameSite: "Lax",
    },
  ]);
}
