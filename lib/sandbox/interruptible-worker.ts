import type { WorkerReply } from "./worker-tasks";

/** Counts only the task: loading the engine is left out. */
export const WORKER_TIME_LIMIT_MS = 60_000;

/** How long a task whose result is no longer wanted may delay the next ones. */
export const ABANDONED_TIME_LIMIT_MS = 10_000;

/** After `timeout`, `crashed` or a started `stopped`, the engine's state is gone. */
export type WorkerOutcome<Value> =
  | { kind: "success"; value: Value }
  | { kind: "error"; message: string }
  | { kind: "timeout" }
  | { kind: "stopped"; started: boolean }
  | { kind: "crashed" }
  | { kind: "unavailable" };

export interface WorkerRun<Value> {
  outcome: Promise<WorkerOutcome<Value>>;
  /** Interrupts the task. */
  stop: () => void;
  /** Gives up the result, but lets a task that is almost done keep the engine. */
  abandon: () => void;
}

interface Entry<Task, Value> {
  id: number;
  task: Task;
  onStart: (() => void) | undefined;
  settle: (outcome: WorkerOutcome<Value>) => void;
}

/**
 * Runs tasks one at a time in a worker that stays alive between them. A busy
 * worker cannot be interrupted, so stopping a task means replacing the worker.
 */
export class InterruptibleWorker<Task, Value> {
  private worker: Worker | null = null;
  private ready = false;
  private nextId = 1;
  private queue: Entry<Task, Value>[] = [];
  private running: Entry<Task, Value> | null = null;
  private startedAt = 0;
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly createWorker: () => Worker) {}

  /** Loads the engine ahead of the first task. */
  prepare() {
    if (this.worker) return;
    const worker = this.createWorker();
    this.worker = worker;
    this.ready = false;

    worker.onmessage = ({ data }: MessageEvent<WorkerReply<Value>>) => {
      if (worker === this.worker) this.receive(data);
    };
    worker.onerror = () => {
      if (worker !== this.worker) return;
      if (!this.ready) this.fail();
      else if (this.running) this.interrupt({ kind: "crashed" });
    };
  }

  run(task: Task, onStart?: () => void): WorkerRun<Value> {
    const entry: Entry<Task, Value> = {
      id: this.nextId++,
      task,
      onStart,
      settle: () => {},
    };
    const outcome = new Promise<WorkerOutcome<Value>>((resolve) => {
      entry.settle = resolve;
    });
    this.queue.push(entry);
    this.startNext();

    return {
      outcome,
      stop: () => {
        if (this.running === entry) {
          this.interrupt({ kind: "stopped", started: true });
        } else {
          this.cancel(entry);
        }
      },
      abandon: () => {
        if (this.running !== entry) {
          this.cancel(entry);
          return;
        }
        entry.settle({ kind: "stopped", started: true });
        const elapsed = Date.now() - this.startedAt;
        this.limit(Math.max(ABANDONED_TIME_LIMIT_MS - elapsed, 0));
      },
    };
  }

  private startNext() {
    if (this.running || this.queue.length === 0) return;
    this.prepare();
    if (!this.ready) return;

    const entry = this.queue.shift();
    if (!entry) return;
    this.running = entry;
    this.startedAt = Date.now();
    this.limit(WORKER_TIME_LIMIT_MS);
    this.worker?.postMessage({ id: entry.id, task: entry.task });
    entry.onStart?.();
  }

  private receive(reply: WorkerReply<Value>) {
    switch (reply.type) {
      case "ready":
        this.ready = true;
        this.startNext();
        return;
      case "unavailable":
        this.fail();
        return;
      case "succeeded":
        if (reply.id === this.running?.id)
          this.finish({ kind: "success", value: reply.value });
        return;
      case "failed":
        if (reply.id !== this.running?.id) return;
        if (reply.usable) this.finish({ kind: "error", message: reply.error });
        else this.interrupt({ kind: "crashed" });
        return;
    }
  }

  private limit(ms: number) {
    clearTimeout(this.timer);
    this.timer = setTimeout(() => this.interrupt({ kind: "timeout" }), ms);
  }

  private cancel(entry: Entry<Task, Value>) {
    const position = this.queue.indexOf(entry);
    if (position < 0) return;
    this.queue.splice(position, 1);
    entry.settle({ kind: "stopped", started: false });
  }

  private finish(outcome: WorkerOutcome<Value>) {
    clearTimeout(this.timer);
    this.running?.settle(outcome);
    this.running = null;
    this.startNext();
  }

  private interrupt(outcome: WorkerOutcome<Value>) {
    this.close();
    this.finish(outcome);
  }

  /** The engine did not load, so no waiting task can run. A later one retries. */
  private fail() {
    const waiting = this.queue;
    this.queue = [];
    this.close();
    for (const entry of waiting) entry.settle({ kind: "unavailable" });
  }

  private close() {
    this.worker?.terminate();
    this.worker = null;
    this.ready = false;
  }
}
