import { join } from "node:path";
import { createContext, runInContext } from "node:vm";
import { build } from "esbuild";
import { describe, expect, it } from "vitest";

const ROOT = join(import.meta.dirname, "..");
const ORIGIN = "https://zeile.test";

async function bundleWorker(): Promise<string> {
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
