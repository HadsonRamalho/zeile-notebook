import type { BrowserContext, Page } from "@playwright/test";
import type { Api, ApiReply } from "./api";

const ACCESS = "zeile_access";
const REFRESH = "zeile_refresh";
/** Part of every credential below, so a leak is easy to look for. */
export const SECRET = "only-the-server-knows";

/**
 * The server keeping the session in cookies, reached through the site's own
 * address. Without it, that address answers 404 and the page holds the tokens.
 */
export class CookieSession {
  constructor(
    private readonly context: BrowserContext,
    private readonly api: Api,
    private readonly appOrigin: string,
  ) {}

  async install() {
    const api = this.api;
    const session = { body: { expiresInSecs: 900 } };
    const open = async () => {
      await this.open();
      return session;
    };

    api.on("GET", "/auth/providers", () => ({
      body: { providers: ["github"], cookieSession: true },
    }));
    api.on("POST", "/user/login", open);
    api.on("POST", "/user/oauth/exchange", open);
    api.on("POST", "/user/refresh", async (request) =>
      request.postData() || (await this.has(REFRESH))
        ? open()
        : { status: 401, body: { code: "INVALID_AUTH_TOKEN" } },
    );
    api.on("POST", "/user/logout", async () => {
      await this.context.clearCookies({ name: ACCESS });
      await this.context.clearCookies({ name: REFRESH });
      return {};
    });

    let tickets = 0;
    api.onAny("POST", /^\/notebook\/[^/]+\/ws-ticket$/, () => {
      tickets += 1;
      return { body: { ticket: `${SECRET}-${tickets}`, expiresInSecs: 30 } };
    });

    api.guard = async (path): Promise<ApiReply | null> => {
      if (path.startsWith("/auth/") || (await this.has(ACCESS))) return null;
      if (path !== "/user/me" && !(await this.has(REFRESH))) return null;
      return { status: 401, body: { code: "INVALID_AUTH_TOKEN" } };
    };

    await api.installAt(this.context, `${this.appOrigin}/backend/**`);
  }

  async open() {
    await this.context.addCookies([this.cookie(ACCESS), this.cookie(REFRESH)]);
  }

  async expireAccess() {
    await this.context.clearCookies({ name: ACCESS });
  }

  async has(name = REFRESH): Promise<boolean> {
    const cookies = await this.context.cookies(this.appOrigin);
    return cookies.some((cookie) => cookie.name === name);
  }

  private cookie(name: string) {
    return {
      name,
      value: `${SECRET}-${name}`,
      url: this.appOrigin,
      httpOnly: true,
      sameSite: "Strict" as const,
    };
  }
}

/** Everything a script in the page could read. */
export function readableByPage(page: Page): Promise<string> {
  return page.evaluate(async () => {
    const databases: unknown[] = [];

    for (const { name } of await indexedDB.databases()) {
      if (!name) continue;
      const db = await new Promise<IDBDatabase>((done, fail) => {
        const request = indexedDB.open(name);
        request.onsuccess = () => done(request.result);
        request.onerror = () => fail(request.error);
      });
      for (const store of db.objectStoreNames) {
        databases.push(
          await new Promise((done, fail) => {
            const request = db.transaction(store).objectStore(store).getAll();
            request.onsuccess = () => done(request.result);
            request.onerror = () => fail(request.error);
          }),
        );
      }
      db.close();
    }

    return JSON.stringify([
      document.cookie,
      { ...localStorage },
      { ...sessionStorage },
      databases,
    ]);
  });
}
