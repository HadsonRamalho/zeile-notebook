import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  ABANDONED_TIME_LIMIT_MS,
  InterruptibleWorker,
  WORKER_TIME_LIMIT_MS,
  type WorkerOutcome,
} from "./interruptible-worker";
import type { WorkerReply, WorkerRequest } from "./worker-tasks";

/** The worker, played by the test. */
class FakeWorker {
  onmessage: ((event: { data: WorkerReply<string> }) => void) | null = null;
  onerror: (() => void) | null = null;
  readonly received: WorkerRequest<string>[] = [];
  terminated = false;

  postMessage(request: WorkerRequest<string>) {
    this.received.push(request);
  }

  terminate() {
    this.terminated = true;
  }

  get tasks() {
    return this.received.map(({ task }) => task);
  }

  say(reply: WorkerReply<string>) {
    this.onmessage?.({ data: reply });
  }

  succeed(value: string) {
    const id = this.received.at(-1)?.id ?? -1;
    this.say({ type: "succeeded", id, value });
  }

  fail(error: string, usable: boolean) {
    const id = this.received.at(-1)?.id ?? -1;
    this.say({ type: "failed", id, error, usable });
  }
}

function setup() {
  const workers: FakeWorker[] = [];
  const engine = new InterruptibleWorker<string, string>(() => {
    const worker = new FakeWorker();
    workers.push(worker);
    return worker as unknown as Worker;
  });
  const worker = (index: number) => {
    const found = workers[index];
    if (!found) throw new Error(`worker ${index} was not created`);
    return found;
  };
  return { engine, workers, worker };
}

/** `undefined` while the task has not ended. */
async function settled(outcome: Promise<WorkerOutcome<string>>) {
  return Promise.race([outcome, Promise.resolve(undefined)]);
}

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
});

describe("InterruptibleWorker", () => {
  it("roda uma tarefa por vez no mesmo worker", async () => {
    const { engine, workers, worker } = setup();
    const onStart = vi.fn();
    const first = engine.run("a");
    const second = engine.run("b", onStart);
    expect(worker(0).tasks).toEqual([]);

    worker(0).say({ type: "ready" });
    expect(worker(0).tasks).toEqual(["a"]);
    expect(onStart).not.toHaveBeenCalled();

    worker(0).succeed("A");
    expect(await first.outcome).toEqual({ kind: "success", value: "A" });
    expect(worker(0).tasks).toEqual(["a", "b"]);
    expect(onStart).toHaveBeenCalledOnce();

    worker(0).fail("erro", true);
    expect(await second.outcome).toEqual({ kind: "error", message: "erro" });
    expect(workers).toHaveLength(1);
    expect(worker(0).terminated).toBe(false);
  });

  it("troca o worker no limite de tempo e roda a próxima tarefa", async () => {
    const { engine, worker } = setup();
    const endless = engine.run("sem fim");
    const next = engine.run("próxima");
    worker(0).say({ type: "ready" });

    vi.advanceTimersByTime(WORKER_TIME_LIMIT_MS - 1);
    expect(await settled(endless.outcome)).toBeUndefined();
    vi.advanceTimersByTime(1);
    expect(await endless.outcome).toEqual({ kind: "timeout" });
    expect(worker(0).terminated).toBe(true);

    worker(0).succeed("atrasada");
    worker(1).say({ type: "ready" });
    expect(worker(1).tasks).toEqual(["próxima"]);
    worker(1).succeed("ok");
    expect(await next.outcome).toEqual({ kind: "success", value: "ok" });
  });

  it("não conta o carregamento no limite", async () => {
    const { engine, worker } = setup();
    const run = engine.run("a");
    vi.advanceTimersByTime(WORKER_TIME_LIMIT_MS * 2);
    expect(await settled(run.outcome)).toBeUndefined();

    worker(0).say({ type: "ready" });
    worker(0).succeed("A");
    expect(await run.outcome).toEqual({ kind: "success", value: "A" });
    vi.advanceTimersByTime(WORKER_TIME_LIMIT_MS * 2);
    expect(worker(0).terminated).toBe(false);
  });

  it("parar só troca o worker quando a tarefa já começou", async () => {
    const { engine, workers, worker } = setup();
    const running = engine.run("a");
    const waiting = engine.run("b");
    worker(0).say({ type: "ready" });

    waiting.stop();
    expect(await waiting.outcome).toEqual({ kind: "stopped", started: false });
    expect(worker(0).terminated).toBe(false);

    running.stop();
    expect(await running.outcome).toEqual({ kind: "stopped", started: true });
    expect(worker(0).terminated).toBe(true);
    expect(workers).toHaveLength(1);

    running.stop();
    const next = engine.run("c");
    worker(1).say({ type: "ready" });
    running.stop();
    worker(1).succeed("C");
    expect(await next.outcome).toEqual({ kind: "success", value: "C" });
  });

  it("uma tarefa abandonada perde a vez ou termina em pouco tempo", async () => {
    const { engine, worker } = setup();
    const old = engine.run("antiga");
    const replaced = engine.run("substituída");
    worker(0).say({ type: "ready" });

    vi.advanceTimersByTime(ABANDONED_TIME_LIMIT_MS / 2);
    old.abandon();
    replaced.abandon();
    const latest = engine.run("nova");
    expect((await old.outcome).kind).toBe("stopped");
    expect((await replaced.outcome).kind).toBe("stopped");
    expect(worker(0).terminated).toBe(false);

    vi.advanceTimersByTime(ABANDONED_TIME_LIMIT_MS / 2);
    expect(worker(0).terminated).toBe(true);
    worker(1).say({ type: "ready" });
    expect(worker(1).tasks).toEqual(["nova"]);
    worker(1).succeed("ok");
    expect(await latest.outcome).toEqual({ kind: "success", value: "ok" });
  });

  it("uma tarefa abandonada que termina logo não custa o worker", async () => {
    const { engine, worker } = setup();
    engine.run("antiga").abandon();
    const running = engine.run("a");
    worker(0).say({ type: "ready" });
    running.abandon();
    const latest = engine.run("nova");

    worker(0).succeed("A");
    expect(worker(0).tasks).toEqual(["a", "nova"]);
    worker(0).succeed("ok");
    expect(await latest.outcome).toEqual({ kind: "success", value: "ok" });
    expect(worker(0).terminated).toBe(false);
  });

  it("troca o worker que ficou inutilizável", async () => {
    const { engine, worker } = setup();
    const broken = engine.run("a");
    worker(0).say({ type: "ready" });
    worker(0).fail("unreachable", false);
    expect(await broken.outcome).toEqual({ kind: "crashed" });
    expect(worker(0).terminated).toBe(true);

    const silent = engine.run("b");
    worker(1).say({ type: "ready" });
    worker(1).onerror?.();
    expect(await silent.outcome).toEqual({ kind: "crashed" });
    expect(worker(1).terminated).toBe(true);
  });

  it("avisa todas as tarefas quando o carregamento falha e tenta de novo depois", async () => {
    const { engine, workers, worker } = setup();
    engine.prepare();
    const first = engine.run("a");
    const second = engine.run("b");
    worker(0).say({ type: "unavailable" });
    expect(await first.outcome).toEqual({ kind: "unavailable" });
    expect(await second.outcome).toEqual({ kind: "unavailable" });
    expect(workers).toHaveLength(1);

    const retry = engine.run("a");
    worker(1).onerror?.();
    expect(await retry.outcome).toEqual({ kind: "unavailable" });

    const last = engine.run("a");
    worker(2).say({ type: "ready" });
    worker(2).succeed("A");
    expect(await last.outcome).toEqual({ kind: "success", value: "A" });
  });
});
