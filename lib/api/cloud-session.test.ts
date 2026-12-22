import { beforeEach, describe, expect, it, vi } from "vitest";
import type { QueuedRequest } from "@/lib/background-sync-queue";

/** What the page can read, shared by its tabs. */
const readable = new Map<string, string>();
const storage = new Map<string, string>();
const database = new Map<string, unknown>();

vi.mock("cookies-next", () => ({
  getCookie: (name: string) => readable.get(name),
  setCookie: (name: string, value: string) => {
    readable.set(name, value);
  },
  deleteCookie: (name: string) => {
    readable.delete(name);
  },
}));

vi.mock("idb-keyval", () => ({
  get: async (key: string) => database.get(key),
  del: async (key: string) => {
    database.delete(key);
  },
  update: async (key: string, change: (value: unknown) => unknown) => {
    database.set(key, change(database.get(key)));
  },
}));

type Reply = { status?: number; body?: unknown };

/** The server side: it alone knows the cookies. */
class Server {
  supported = true;
  keepsCookies = true;
  access = false;
  refresh = false;
  overrides = new Map<string, () => Reply>();
  requests: { path: string; url: string; init: RequestInit }[] = [];

  to(path: string) {
    return this.requests.filter((request) => request.path === path);
  }

  private open(): Reply {
    this.access = this.keepsCookies;
    this.refresh = this.keepsCookies;
    return { body: { expiresInSecs: 900 } };
  }

  private reply(path: string, init: RequestInit, viaSite: boolean): Reply {
    const override = this.overrides.get(path);
    if (override) return override();
    if (viaSite && !this.supported) return { status: 404 };

    const tokens = {
      accessToken: "access-old-way",
      refreshToken: "refresh-old-way",
      expiresInSecs: 900,
    };

    switch (path) {
      case "/auth/providers":
        return { body: { providers: [], cookieSession: true } };
      case "/user/login":
      case "/user/oauth/exchange":
        return viaSite ? this.open() : { body: tokens };
      case "/user/refresh":
        if (!viaSite) return { body: tokens };
        if (!init.body && !this.refresh) return { status: 401 };
        return this.open();
      case "/user/logout":
        this.access = false;
        this.refresh = false;
        return {};
      default:
        if (!viaSite || this.access) return { body: { id: "ada" } };
        if (this.refresh || path === "/user/me") return { status: 401 };
        return { body: [] };
    }
  }

  readonly fetch = vi.fn(async (url: string, init: RequestInit = {}) => {
    const viaSite = url.startsWith("/backend");
    const path = url.replace(/^\/backend|^.*\/api/, "");
    this.requests.push({ path, url, init });
    await new Promise((done) => setTimeout(done, 1));
    const { status = 200, body } = this.reply(path, init, viaSite);
    return new Response(body === undefined ? null : JSON.stringify(body), {
      status,
    });
  });
}

let server: Server;

/** A fresh page load: module state starts over, browser storage does not. */
async function openTab() {
  vi.resetModules();
  const cloud = await import("./cloud-session");
  const session = await import("./session");
  const { createResultApi } = await import("./base");
  const router = await import("@/lib/runtime/router");
  return { ...cloud, ...session, api: createResultApi("user"), router };
}

function readableText() {
  return JSON.stringify([[...readable], [...storage], [...database]]);
}

beforeEach(() => {
  vi.unstubAllGlobals();
  readable.clear();
  storage.clear();
  database.clear();
  server = new Server();

  let last: Promise<unknown> = Promise.resolve();
  vi.stubGlobal("document", {});
  vi.stubGlobal("window", {
    location: new URL("https://zeile.test"),
    localStorage: {
      getItem: (key: string) => storage.get(key) ?? null,
      setItem: (key: string, value: string) => storage.set(key, value),
      removeItem: (key: string) => storage.delete(key),
    },
  });
  vi.stubGlobal("navigator", {
    onLine: true,
    locks: {
      request: (_name: string, change: () => Promise<unknown>) => {
        const run = last.then(change);
        last = run.catch(() => {});
        return run;
      },
    },
  });
  vi.stubGlobal("fetch", server.fetch);
});

function holdTokens() {
  readable.set("auth_token", "access-old");
  readable.set("refresh_token", "refresh-old");
}

async function signInByCookie() {
  const tab = await openTab();
  await tab.sessionReady();
  const result = await tab.api.post("/user/login", { password: "senha" });
  tab.acceptSession(result.unwrap() as never, "cloud");
  return tab;
}

describe("session kept in cookies", () => {
  it("signs in without leaving anything readable by the page", async () => {
    const tab = await signInByCookie();

    expect(tab.isSignedInByCookie()).toBe(true);
    expect(server.to("/user/login")[0]?.url).toBe("/backend/user/login");
    expect(readable.size).toBe(0);
    expect(readableText()).not.toMatch(/access-|refresh-|senha/);
  });

  it("never sends an Authorization header", async () => {
    const tab = await signInByCookie();
    await tab.api.get("/user/me");

    expect(JSON.stringify(server.requests)).not.toContain("Authorization");
  });

  it("renews once for a burst of expired requests in two tabs", async () => {
    const first = await signInByCookie();
    const second = await openTab();
    await second.sessionReady();
    server.access = false;

    const results = await Promise.all([
      first.api.get("/notebook/all"),
      first.api.get("/user/me"),
      second.api.get("/notebook/all"),
      second.api.get("/user/me"),
    ]);

    expect(results.every((result) => result.isOk())).toBe(true);
    expect(server.to("/user/refresh")).toHaveLength(1);
  });

  it("keeps the session when a renewal fails without an answer about it", async () => {
    const tab = await signInByCookie();
    server.access = false;
    server.overrides.set("/user/refresh", () => ({ status: 503 }));

    expect((await tab.api.get("/user/me")).isErr()).toBe(true);
    expect(tab.isSignedInByCookie()).toBe(true);

    server.overrides.clear();
    expect((await tab.api.get("/user/me")).isOk()).toBe(true);
  });

  it("continues as a guest when the session is over", async () => {
    const tab = await signInByCookie();
    server.access = false;
    server.overrides.set("/user/refresh", () => {
      server.refresh = false;
      return { status: 401 };
    });

    const result = await tab.api.get("/notebook/public/one");

    expect(result.isOk()).toBe(true);
    expect(tab.isSignedInByCookie()).toBe(false);
  });

  it("ends the session on the server", async () => {
    const tab = await signInByCookie();
    await tab.endSessionOnServer("cloud");

    expect(server.refresh).toBe(false);
    expect(tab.isSignedInByCookie()).toBe(false);
  });

  it("finishes an offline logout on the next visit", async () => {
    const tab = await signInByCookie();
    vi.stubGlobal("fetch", async () => {
      throw new TypeError("offline");
    });
    await tab.endSessionOnServer("cloud");
    expect(tab.isSignedInByCookie()).toBe(false);
    expect(server.refresh).toBe(true);

    vi.stubGlobal("fetch", server.fetch);
    const next = await openTab();
    await next.sessionReady();

    expect(server.refresh).toBe(false);
    expect(next.isSignedInByCookie()).toBe(false);
  });

  it("finds the session again when the browser drops the local note", async () => {
    await signInByCookie();
    storage.clear();
    server.access = false;

    const tab = await openTab();
    await tab.sessionReady();

    expect(tab.isSignedInByCookie()).toBe(true);
  });

  it("does not ask a guest's browser to renew", async () => {
    const tab = await openTab();
    await tab.sessionReady();
    await tab.api.get("/notebook/public/one");

    expect(server.to("/user/refresh")).toHaveLength(0);
  });

  it("redeems the code of an OAuth login", async () => {
    const tab = await openTab();

    await expect(tab.exchangeLoginCode("once")).resolves.toBe(true);
    expect(tab.isSignedInByCookie()).toBe(true);
    expect(readableText()).not.toMatch(/access-|refresh-|once/);
  });

  it("refuses an OAuth code the server does not accept", async () => {
    server.overrides.set("/user/oauth/exchange", () => ({ status: 401 }));
    const tab = await openTab();

    await expect(tab.exchangeLoginCode("used")).resolves.toBe(false);
    expect(tab.isSignedInByCookie()).toBe(false);
  });
});

describe("moving an existing session", () => {
  it("trades the readable tokens for cookies", async () => {
    holdTokens();
    const tab = await openTab();

    expect((await tab.api.get("/user/me")).isOk()).toBe(true);
    expect(tab.isSignedInByCookie()).toBe(true);
    expect(readable.size).toBe(0);
    expect(server.to("/user/refresh")).toHaveLength(1);
  });

  it("moves once when two tabs open together", async () => {
    holdTokens();
    const first = await openTab();
    const second = await openTab();
    await Promise.all([first.sessionReady(), second.sessionReady()]);

    expect(server.to("/user/refresh")).toHaveLength(1);
    expect(second.usesCookieSession()).toBe(true);
  });

  it.each([429, 500, 503])("keeps the tokens on a %i", async (status) => {
    holdTokens();
    server.overrides.set("/user/refresh", () => ({ status }));
    const tab = await openTab();
    await tab.sessionReady();

    expect(readable.get("refresh_token")).toBe("refresh-old");
    expect(tab.usesCookieSession()).toBe(false);
  });

  it("keeps the tokens when the browser refuses the cookies", async () => {
    holdTokens();
    server.keepsCookies = false;
    const tab = await openTab();
    await tab.sessionReady();

    expect(tab.usesCookieSession()).toBe(false);
    expect(readable.get("refresh_token")).toBe("refresh-old-way");
  });

  it("keeps the previous scheme while the server does not know the new one", async () => {
    holdTokens();
    server.supported = false;
    const tab = await openTab();

    expect((await tab.api.get("/user/me")).isOk()).toBe(true);
    expect(readable.get("refresh_token")).toBe("refresh-old");
    expect(server.to("/user/me")[0]?.url).not.toMatch(/^\/backend/);
  });

  it("takes the tokens of a login that started before the update", async () => {
    const tab = await openTab();
    await tab.adoptTokens({
      accessToken: "access-link",
      refreshToken: "refresh-link",
      expiresInSecs: 900,
    });

    expect(tab.isSignedInByCookie()).toBe(true);
    expect(readable.size).toBe(0);
  });
});

describe("other accounts", () => {
  it("leaves the desktop app and its local account as they are", async () => {
    vi.stubGlobal("window", {
      ...window,
      __TAURI_INTERNALS__: {},
    });
    holdTokens();
    readable.set("local_auth_token", "access-local");
    readable.set("local_refresh_token", "refresh-local");
    readable.set("zeile_account", "local");

    const tab = await openTab();
    await tab.api.get("/user/me");

    expect(server.to("/auth/providers")).toHaveLength(0);
    expect(tab.router.resolve("auth", "local")).toMatchObject({
      kind: "local",
      token: "access-local",
    });
    expect(tab.router.resolve("auth", "cloud").token).toBe("access-old");
  });

  it("does not touch the local account when the cloud one moves", async () => {
    holdTokens();
    readable.set("local_refresh_token", "refresh-local");
    const tab = await openTab();
    await tab.sessionReady();

    expect([...readable.keys()]).toEqual(["local_refresh_token"]);
  });
});

describe("offline changes", () => {
  it("stores the change without credentials, under its owner", async () => {
    const tab = await signInByCookie();
    const { rememberQueueOwner } = await import("@/lib/background-sync");
    rememberQueueOwner("ada");
    vi.stubGlobal("fetch", async () => {
      throw new TypeError("offline");
    });

    await tab.api.patch("/notebook/one", { title: "novo" });
    await tab.api.patch("/user/password", { password: "senha" });

    const [entries] = [...database.values()] as QueuedRequest[][];
    expect(entries).toEqual([
      {
        id: expect.any(String),
        url: "/backend/notebook/one",
        method: "PATCH",
        body: JSON.stringify({ title: "novo" }),
        userId: "ada",
      },
    ]);
  });
});
