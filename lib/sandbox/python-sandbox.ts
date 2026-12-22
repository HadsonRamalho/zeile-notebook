import { catchError } from "@catcherjs/core";
import { openPythonFrame, type PythonChannel } from "./python-frame";
import {
  type FromPython,
  PYODIDE_BASE_URL,
  PYODIDE_INTEGRITY,
  type PythonOutput,
  parseFromPython,
} from "./python-protocol";

/** Counts only the program: downloading Pyodide and packages is left out. */
export const PYTHON_TIME_LIMIT_MS = 60_000;

export type PythonPhase = "preparing" | "executing";

/** `stateLost`: variables left by previous runs are gone. */
export type PythonOutcome =
  | ({ kind: "success" } & PythonOutput)
  | { kind: "error"; message: string; stateLost: boolean }
  | { kind: "timeout"; stateLost: true }
  | { kind: "stopped"; stateLost: boolean }
  | { kind: "crashed"; stateLost: true }
  | { kind: "unavailable" };

export interface PythonRunOptions {
  signal?: AbortSignal;
  onPhase?: (phase: PythonPhase) => void;
}

interface PendingRun {
  id: number;
  code: string;
  phase: "waiting" | PythonPhase;
  onPhase: ((phase: PythonPhase) => void) | undefined;
  settle: (outcome: PythonOutcome) => void;
}

type OpenChannel = (onMessage: (message: unknown) => void) => PythonChannel;

async function downloadAsset(
  name: string,
  requestedIntegrity: string | undefined,
): Promise<ArrayBuffer | null> {
  const integrity = PYODIDE_INTEGRITY.get(name) ?? requestedIntegrity;
  const result = await catchError(
    (async () => {
      const response = await fetch(`${PYODIDE_BASE_URL}${name}`, {
        credentials: "omit",
        ...(integrity ? { integrity } : {}),
      });
      return response.ok ? response.arrayBuffer() : null;
    })(),
  );
  return result.isOk() ? result.data : null;
}

/**
 * The Python of one notebook. Blocks share its variables and run one at a
 * time. The environment is created by the first run and replaced whenever it
 * has to be interrupted, because a busy worker cannot be stopped otherwise.
 */
export class PythonSandbox {
  private channel: PythonChannel | null = null;
  private ready = false;
  private hasState = false;
  private nextId = 1;
  private queue: PendingRun[] = [];
  private timer: ReturnType<typeof setTimeout> | undefined;

  constructor(private readonly openChannel: OpenChannel = openPythonFrame) {}

  run(
    code: string,
    { signal, onPhase }: PythonRunOptions = {},
  ): Promise<PythonOutcome> {
    if (signal?.aborted) {
      return Promise.resolve({ kind: "stopped", stateLost: false });
    }

    return new Promise((resolve) => {
      const stop = () => this.stop(run);
      const run: PendingRun = {
        id: this.nextId++,
        code,
        phase: "waiting",
        onPhase,
        settle: (outcome) => {
          signal?.removeEventListener("abort", stop);
          resolve(outcome);
        },
      };
      signal?.addEventListener("abort", stop, { once: true });

      onPhase?.("preparing");
      this.queue.push(run);
      if (this.queue.length === 1) this.startNext();
    });
  }

  /** Ends every run and frees the memory. A later run starts from scratch. */
  dispose() {
    const abandoned = this.queue;
    const stateLost = this.hasState;
    this.queue = [];
    this.reset();
    for (const run of abandoned) run.settle({ kind: "stopped", stateLost });
  }

  private startNext() {
    const run = this.queue[0];
    if (!run) return;

    if (!this.channel) {
      const channel = this.openChannel((message) => {
        if (channel === this.channel) this.receive(message);
      });
      this.channel = channel;
      return;
    }
    if (!this.ready) return;

    this.channel.send({ type: "run", id: run.id, code: run.code });
    this.startTimer();
  }

  private receive(raw: unknown) {
    const message = parseFromPython(raw);
    if (!message) return;

    switch (message.type) {
      case "asset":
        this.sendAsset(message);
        return;
      case "ready":
        if (this.ready) return;
        this.ready = true;
        this.startNext();
        return;
      case "unavailable":
        if (!this.ready) this.interrupt({ kind: "unavailable" });
        return;
      case "crashed":
        this.interrupt({ kind: "crashed", stateLost: true });
        return;
    }

    const run = this.queue[0];
    if (!run || run.id !== message.id || !this.ready) return;

    switch (message.type) {
      case "preparing":
        if (run.phase !== "waiting") return;
        run.phase = "preparing";
        clearTimeout(this.timer);
        return;
      case "executing":
        if (run.phase !== "preparing") return;
        run.phase = "executing";
        this.hasState = true;
        this.startTimer();
        run.onPhase?.("executing");
        return;
      case "succeeded": {
        const { type: _, id: __, ...output } = message;
        this.finish({ kind: "success", ...output });
        return;
      }
      case "failed": {
        const error = { kind: "error", message: message.error } as const;
        if (message.usable) this.finish({ ...error, stateLost: false });
        else this.interrupt({ ...error, stateLost: true });
        return;
      }
    }
  }

  private async sendAsset({
    request,
    name,
    integrity,
  }: Extract<FromPython, { type: "asset" }>) {
    const channel = this.channel;
    const body = await downloadAsset(name, integrity);
    if (channel === this.channel) {
      channel?.send({ type: "asset", request, body });
    }
  }

  private startTimer() {
    clearTimeout(this.timer);
    this.timer = setTimeout(
      () => this.interrupt({ kind: "timeout", stateLost: true }),
      PYTHON_TIME_LIMIT_MS,
    );
  }

  private stop(run: PendingRun) {
    const position = this.queue.indexOf(run);
    if (position === 0) {
      this.interrupt({ kind: "stopped", stateLost: this.hasState });
    } else if (position > 0) {
      this.queue.splice(position, 1);
      run.settle({ kind: "stopped", stateLost: false });
    }
  }

  private finish(outcome: PythonOutcome) {
    clearTimeout(this.timer);
    this.queue.shift()?.settle(outcome);
    this.startNext();
  }

  private interrupt(outcome: PythonOutcome) {
    this.reset();
    this.finish(outcome);
  }

  private reset() {
    clearTimeout(this.timer);
    this.channel?.close();
    this.channel = null;
    this.ready = false;
    this.hasState = false;
  }
}
