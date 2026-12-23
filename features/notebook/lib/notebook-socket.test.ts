import { ok } from "@catcherjs/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const scheme = { session: "cookies", signedIn: true };
let tickets = 0;
const fetchSocketTicket = vi.fn();

vi.mock("@/lib/api/cloud-session", () => ({
  sessionReady: async () => {},
  isSignedInByCookie: () => scheme.signedIn,
}));
vi.mock("@/lib/api/notebook-service", () => ({ fetchSocketTicket }));
vi.mock("@/lib/runtime/router", () => ({
  resolve: () => ({
    wsHost: "api.test/api",
    wsSecure: true,
    session: scheme.session,
  }),
}));

class FakeSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static all: FakeSocket[] = [];
  readyState = FakeSocket.CONNECTING;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: (() => void) | null = null;

  constructor(
    readonly url: string,
    readonly protocols?: string[],
  ) {
    FakeSocket.all.push(this);
  }

  close() {
    this.readyState = 3;
    this.onclose?.();
  }
}

const { subscribeNotebookSocket } = await import("./notebook-socket");
let handle: ReturnType<typeof subscribeNotebookSocket>;

async function subscribe(token = "") {
  handle = subscribeNotebookSocket("one", token, {});
  await vi.advanceTimersByTimeAsync(0);
}

describe("notebook socket", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("WebSocket", FakeSocket);
    FakeSocket.all = [];
    tickets = 0;
    scheme.session = "cookies";
    scheme.signedIn = true;
    fetchSocketTicket.mockReset().mockImplementation(async () => {
      tickets += 1;
      return ok({ ticket: `ticket-${tickets}`, expiresInSecs: 30 });
    });
  });

  afterEach(() => {
    handle.unsubscribe();
    vi.useRealTimers();
  });

  it("takes a new ticket for each connection", async () => {
    await subscribe();
    FakeSocket.all[0]?.close();
    await vi.advanceTimersByTimeAsync(1000);

    expect(FakeSocket.all.map((socket) => socket.protocols)).toEqual([
      ["zeile_ticket", "ticket-1"],
      ["zeile_ticket", "ticket-2"],
    ]);
  });

  it("tries again instead of connecting as a guest when no ticket comes", async () => {
    const { err } = await import("@catcherjs/core");
    fetchSocketTicket.mockResolvedValueOnce(err(new TypeError("offline")));

    await subscribe();
    expect(FakeSocket.all).toHaveLength(0);

    await vi.advanceTimersByTimeAsync(1000);
    expect(FakeSocket.all[0]?.protocols).toEqual(["zeile_ticket", "ticket-1"]);
  });

  it("connects a guest without asking for a ticket", async () => {
    scheme.signedIn = false;
    await subscribe();

    expect(FakeSocket.all[0]?.protocols).toBeUndefined();
    expect(fetchSocketTicket).not.toHaveBeenCalled();
  });

  it("does not open a connection nobody is waiting for", async () => {
    handle = subscribeNotebookSocket("one", "", {});
    handle.unsubscribe();
    await vi.advanceTimersByTimeAsync(1000);

    expect(FakeSocket.all).toHaveLength(0);
  });

  it("keeps using the token where the page still holds it", async () => {
    scheme.session = "bearer";
    await subscribe("local-token");

    expect(FakeSocket.all[0]?.protocols).toEqual([
      "access_token",
      "local-token",
    ]);
  });
});
