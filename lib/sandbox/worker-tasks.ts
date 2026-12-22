/** The worker side of `InterruptibleWorker`. */
export type WorkerReply<Value> =
  | { type: "ready" }
  | { type: "unavailable" }
  | { type: "succeeded"; id: number; value: Value }
  | { type: "failed"; id: number; error: string; usable: boolean };

export interface WorkerRequest<Task> {
  id: number;
  task: Task;
}

/** A WebAssembly trap or an exhausted stack leaves the engine in a broken state. */
function isUsableAfter(error: unknown): boolean {
  if (!(error instanceof Error)) return true;
  return !(
    error instanceof WebAssembly.RuntimeError ||
    error instanceof RangeError ||
    error.name === "InternalError"
  );
}

/** Answers every task with the engine that `load` returns. */
export function serveTasks<Task, Value>(
  load: () => Promise<(task: Task) => Value | Promise<Value>>,
) {
  const send = (reply: WorkerReply<Value>) => self.postMessage(reply);
  const engine = load();
  engine.then(
    () => send({ type: "ready" }),
    () => send({ type: "unavailable" }),
  );

  self.onmessage = async ({ data }: MessageEvent<WorkerRequest<Task>>) => {
    const { id, task } = data;
    try {
      const run = await engine;
      send({ type: "succeeded", id, value: await run(task) });
    } catch (error) {
      send({
        type: "failed",
        id,
        error: error instanceof Error ? error.message : "",
        usable: isUsableAfter(error),
      });
    }
  };
}
