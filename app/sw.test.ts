import { join } from "node:path";
import { createContext, runInContext } from "node:vm";
import { build, type Plugin } from "esbuild";
import { describe, expect, it } from "vitest";

const ROOT = join(import.meta.dirname, "..");
const ORIGIN = "https://zeile.test";

/** Replaces the IndexedDB wrapper by a value the test can see. */
const queueInMemory: Plugin = {
  name: "queue-in-memory",
  setup(worker) {
    worker.onResolve({ filter: /^idb-keyval$/ }, () => ({
      path: "queue",
      namespace: "memory",
    }));
    worker.onLoad({ filter: /.*/, namespace: "memory" }, () => ({
      contents: `
        export const get = async () => self.queue;
        export const del = async () => { self.queue = undefined; };
        export const update = async (_, change) => { self.queue = change(self.queue); };
      `,
    }));
  },
};

async function bundleWorker(plugins: Plugin[] = []): Promise<string> {
  const result = await build({
    absWorkingDir: ROOT,
    entryPoints: ["app/sw.ts"],
    bundle: true,
    write: false,
    platform: "browser",
    format: "esm",
    define: {
      "process.env.NODE_ENV": '"production"',
      "self.__SW_MANIFEST": "[]",
    },
    logLevel: "silent",
    plugins,
  });

  const output = result.outputFiles[0];
  if (!output) throw new Error("esbuild produced no output for app/sw.ts");
  return output.text;
}

function workerScope() {
  const listeners = new Set<string>();
  const scope: Record<string, unknown> = {
    addEventListener: (type: string) => listeners.add(type),
    registration: { scope: `${ORIGIN}/` },
    location: new URL(`${ORIGIN}/sw.js`),
    navigator: { userAgent: "" },
    skipWaiting: () => Promise.resolve(),
    URL,
    Request,
    Response,
    Headers,
  };
  scope.self = scope;
  return { context: createContext(scope), listeners };
}

describe("service worker", () => {
  it("evaluates in a scope without the process global and registers its handlers", async () => {
    const { context, listeners } = workerScope();

    runInContext(await bundleWorker(), context);

    expect([...listeners]).toEqual(
      expect.arrayContaining([
        "install",
        "activate",
        "fetch",
        "sync",
        "push",
        "notificationclick",
      ]),
    );
  });
});

type Listener = (event: unknown) => void;

async function startWorker(queue: unknown[], fetch: typeof globalThis.fetch) {
  const { context } = workerScope();
  const scope = context.self as Record<string, unknown>;
  const listeners = new Map<string, Listener[]>();
  const pages = [
    new Request(`${ORIGIN}/auth-callback?token=secret-token`),
    new Request(`${ORIGIN}/notebook`),
  ];

  Object.assign(scope, {
    queue,
    fetch,
    clients: { claim: async () => {} },
    setTimeout,
    clearTimeout,
    addEventListener: (type: string, listener: Listener) =>
      listeners.set(type, [...(listeners.get(type) ?? []), listener]),
    caches: {
      keys: async () => [],
      open: async (name: string) => ({
        keys: async () => (name === "navigations" ? [...pages] : []),
        delete: async (page: Request) => pages.splice(pages.indexOf(page), 1),
      }),
    },
  });
  runInContext(await bundleWorker([queueInMemory]), context);

  return {
    pages,
    queued: () => scope.queue as { id: string }[],
    async dispatch(type: string, event: object = {}) {
      const work: Promise<unknown>[] = [];
      for (const listener of listeners.get(type) ?? []) {
        listener({
          ...event,
          waitUntil: (p: Promise<unknown>) => work.push(p),
        });
      }
      await Promise.allSettled(work);
    },
  };
}

function queuedBy(userId: string) {
  return {
    id: `of-${userId}`,
    url: "/backend/notebook/one",
    method: "PATCH",
    body: "{}",
    userId,
  };
}

const OLD_ENTRY = {
  id: "old",
  url: "https://api.test/api/notebook/one",
  method: "PATCH",
  headers: { Authorization: "Bearer secret-token" },
  body: "{}",
  timestamp: 1,
};

describe("offline changes sent by the service worker", () => {
  it("renews the session and sends only what the signed-in person queued", async () => {
    const calls: [string, RequestInit | undefined][] = [];
    let renewed = false;
    const worker = await startWorker(
      [queuedBy("ada"), queuedBy("grace"), OLD_ENTRY],
      (async (url: string, init?: RequestInit) => {
        calls.push([url, init]);
        if (url.endsWith("/refresh")) renewed = true;
        return renewed
          ? Response.json({ id: "ada" })
          : new Response(null, { status: 401 });
      }) as typeof fetch,
    );

    await worker.dispatch("sync", { tag: "zeile-retry-queue" });

    expect(calls.map(([url]) => url)).toEqual([
      "/backend/user/me",
      "/backend/user/refresh",
      "/backend/user/me",
      "/backend/notebook/one",
    ]);
    expect(JSON.stringify(calls)).not.toContain("Authorization");
    expect(worker.queued().map(({ id }) => id)).toEqual(["of-grace"]);
  });

  it("forgets credentials left by earlier versions when it starts", async () => {
    const worker = await startWorker([queuedBy("ada"), OLD_ENTRY], fetch);

    await worker.dispatch("activate");

    expect(JSON.stringify(worker.queued())).not.toContain("secret-token");
    expect(worker.queued()).toHaveLength(1);
    expect(worker.pages.map(({ url }) => url)).toEqual([`${ORIGIN}/notebook`]);
  });
});
