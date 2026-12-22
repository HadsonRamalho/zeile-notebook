import { beforeEach, describe, expect, it, vi } from "vitest";

const database = new Map<string, unknown>();

vi.mock("idb-keyval", () => ({
  get: async (key: string) => database.get(key),
  set: async (key: string, value: unknown) => {
    database.set(key, value);
  },
  del: async (key: string) => {
    database.delete(key);
  },
  update: async (key: string, change: (value: unknown) => unknown) => {
    database.set(key, change(database.get(key)));
  },
}));

const { queueRequest } = await import("./background-sync");
const queue = await import("./background-sync-queue");

const stored = () => JSON.stringify([...database.values()]);

describe("offline queue", () => {
  beforeEach(() => {
    database.clear();
    vi.stubGlobal("window", {
      localStorage: { getItem: () => "ada", setItem() {}, removeItem() {} },
    });
  });

  it.each([
    "/backend",
    "https://api.test/api",
  ])("never stores a token (%s)", async (base) => {
    await queueRequest(`${base}/notebook/one`, {
      method: "PATCH",
      headers: { Authorization: "Bearer secret-token" },
      body: "{}",
    });

    expect(stored()).not.toContain("secret-token");
  });

  it.each([
    "login",
    "register",
    "refresh",
    "password",
    "password/reset",
    "oauth/exchange",
  ])("never stores the body of /user/%s", async (route) => {
    await queueRequest(`/backend/user/${route}`, {
      method: "POST",
      body: JSON.stringify({ password: "secret-password" }),
    });

    expect(stored()).not.toContain("secret-password");
  });

  it("removes entries stored by earlier versions and keeps the current ones", async () => {
    const current = {
      id: "new",
      url: "/backend/notebook/one",
      method: "PATCH",
      body: "{}",
      userId: "ada",
    };
    database.set(queue.BACKGROUND_SYNC_QUEUE_KEY, [
      {
        id: "old",
        url: "https://api.test/api/user/login",
        method: "POST",
        headers: { Authorization: "Bearer secret-token" },
        body: JSON.stringify({ password: "secret-password" }),
        timestamp: 1,
      },
      current,
    ]);

    await queue.purgeOldEntries();

    expect(database.get(queue.BACKGROUND_SYNC_QUEUE_KEY)).toEqual([current]);
  });
});
