import { createContext, runInContext } from "node:vm";
import { describe, expect, it } from "vitest";
import { PYTHON_RELAY_SOURCE, PYTHON_WORKER_SOURCE } from "./python-frame";

type Listener = (event: { source: unknown; ports: unknown[] }) => void;

class FakeWorker {
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onerror: (() => void) | null = null;
  terminated = false;
  readonly received: unknown[] = [];

  postMessage(message: unknown) {
    this.received.push(message);
  }

  terminate() {
    this.terminated = true;
  }
}

/** Runs the frame's script with the browser parts it touches replaced. */
function openRelay() {
  const page = {};
  const listeners = new Set<Listener>();
  const workers: FakeWorker[] = [];
  const window = {
    parent: page,
    addEventListener: (_: string, listener: Listener) =>
      listeners.add(listener),
    removeEventListener: (_: string, listener: Listener) =>
      listeners.delete(listener),
  };
  const port = {
    sent: [] as unknown[],
    onmessage: null as ((event: { data: unknown }) => void) | null,
    postMessage(message: unknown) {
      this.sent.push(message);
    },
  };
  runInContext(
    PYTHON_RELAY_SOURCE,
    createContext({
      window,
      Blob: class {},
      URL: { createObjectURL: () => "blob:null/worker" },
      Worker: class extends FakeWorker {
        constructor() {
          super();
          workers.push(this);
        }
      },
    }),
  );

  return {
    page,
    port,
    workers,
    connect: (source: unknown, ports: unknown[] = [port]) => {
      for (const listener of [...listeners]) listener({ source, ports });
    },
  };
}

describe("quadro isolado do Python", () => {
  it("o código do worker é JavaScript válido", () => {
    expect(() => new Function(PYTHON_WORKER_SOURCE)).not.toThrow();
  });

  it("só aceita a conexão da página que o criou, uma vez", () => {
    const { connect, page, workers } = openRelay();
    connect({});
    connect(page, []);
    expect(workers).toHaveLength(0);

    connect(page);
    connect(page);
    expect(workers).toHaveLength(1);
  });

  it("repassa as mensagens nos dois sentidos", () => {
    const { connect, page, port, workers } = openRelay();
    connect(page);
    workers[0]?.onmessage?.({ data: { type: "ready" } });
    port.onmessage?.({ data: { type: "run", id: 1, code: "a" } });

    expect(port.sent).toEqual([{ type: "ready" }]);
    expect(workers[0]?.received).toEqual([{ type: "run", id: 1, code: "a" }]);
  });

  it("encerra o worker que envia mensagens sem parar", () => {
    const { connect, page, port, workers } = openRelay();
    connect(page);
    for (let i = 0; i < 5000; i++) workers[0]?.onmessage?.({ data: i });

    expect(workers[0]?.terminated).toBe(true);
    expect(port.sent).toHaveLength(1001);
    expect(port.sent.at(-1)).toEqual({ type: "crashed" });
  });

  it("avisa quando o worker não inicia; depois disso, erro solto não o encerra", () => {
    const failed = openRelay();
    failed.connect(failed.page);
    failed.workers[0]?.onerror?.();
    expect(failed.port.sent).toEqual([{ type: "crashed" }]);

    const running = openRelay();
    running.connect(running.page);
    running.workers[0]?.onmessage?.({ data: { type: "ready" } });
    running.workers[0]?.onerror?.();
    expect(running.workers[0]?.terminated).toBe(false);
  });
});
