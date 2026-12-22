import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PYODIDE_INTEGRITY, type ToPython } from "./python-protocol";
import {
  PYTHON_TIME_LIMIT_MS,
  type PythonOutcome,
  type PythonPhase,
  PythonSandbox,
} from "./python-sandbox";

/** The other side of the channel, played by the test. */
class FakeEnvironment {
  readonly sent: ToPython[] = [];
  closed = false;

  constructor(private readonly deliver: (message: unknown) => void) {}

  get runs() {
    return this.sent.filter((message) => message.type === "run");
  }

  get lastId() {
    return this.runs.at(-1)?.id ?? -1;
  }

  say(message: Record<string, unknown>) {
    this.deliver(message);
  }

  execute() {
    this.say({ type: "preparing", id: this.lastId });
    this.say({ type: "executing", id: this.lastId });
  }

  succeed(output = "", id = this.lastId) {
    this.say({
      type: "succeeded",
      id,
      output,
      result: undefined,
      figures: [],
      truncated: false,
    });
  }
}

function setup() {
  const environments: FakeEnvironment[] = [];
  const sandbox = new PythonSandbox((onMessage) => {
    const environment = new FakeEnvironment(onMessage);
    environments.push(environment);
    return {
      send: (message) => environment.sent.push(message),
      close: () => {
        environment.closed = true;
      },
    };
  });
  const environment = (index: number) => {
    const found = environments[index];
    if (!found) throw new Error(`environment ${index} was not created`);
    return found;
  };
  return { sandbox, environments, environment };
}

/** Outcome so far, without waiting for it. */
function track(promise: Promise<PythonOutcome>) {
  const state: { outcome: PythonOutcome | null } = { outcome: null };
  promise.then((outcome) => {
    state.outcome = outcome;
  });
  return state;
}

const settle = () => vi.advanceTimersByTimeAsync(0);

beforeEach(() => {
  vi.useFakeTimers();
});

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("PythonSandbox", () => {
  it("cria o ambiente na primeira execução e o reaproveita", async () => {
    const { sandbox, environments, environment } = setup();
    expect(environments).toHaveLength(0);

    const phases: PythonPhase[] = [];
    const first = sandbox.run("a", { onPhase: (phase) => phases.push(phase) });
    expect(environment(0).sent).toEqual([]);
    environment(0).say({ type: "ready" });
    environment(0).execute();
    environment(0).succeed("olá\n");

    expect(await first).toMatchObject({ kind: "success", output: "olá\n" });
    expect(phases).toEqual(["preparing", "executing"]);

    const second = sandbox.run("b");
    environment(0).execute();
    environment(0).succeed();
    await second;
    expect(environments).toHaveLength(1);
  });

  it("roda um bloco por vez, na ordem", async () => {
    const { sandbox, environment } = setup();
    const first = sandbox.run("a");
    const second = sandbox.run("b");
    environment(0).say({ type: "ready" });
    expect(environment(0).runs).toHaveLength(1);

    environment(0).execute();
    environment(0).succeed("a");
    expect(await first).toMatchObject({ output: "a" });
    expect(environment(0).runs).toHaveLength(2);

    environment(0).execute();
    environment(0).succeed("b");
    expect(await second).toMatchObject({ output: "b" });
  });

  it("ignora resposta de outra execução e mensagem fora do protocolo", async () => {
    const { sandbox, environment } = setup();
    const run = track(sandbox.run("a"));
    environment(0).say({ type: "ready" });
    environment(0).execute();

    environment(0).succeed("outra", environment(0).lastId + 1);
    environment(0).say({ type: "succeeded", id: environment(0).lastId });
    await settle();
    expect(run.outcome).toBeNull();
  });

  it("não conta o tempo de download", async () => {
    const { sandbox, environment } = setup();
    const run = track(sandbox.run("a"));
    await vi.advanceTimersByTimeAsync(PYTHON_TIME_LIMIT_MS * 3);
    environment(0).say({ type: "ready" });
    environment(0).say({ type: "preparing", id: environment(0).lastId });
    await vi.advanceTimersByTimeAsync(PYTHON_TIME_LIMIT_MS * 3);
    expect(run.outcome).toBeNull();

    environment(0).say({ type: "executing", id: environment(0).lastId });
    await vi.advanceTimersByTimeAsync(PYTHON_TIME_LIMIT_MS - 1);
    expect(run.outcome).toBeNull();
    await vi.advanceTimersByTimeAsync(1);
    expect(run.outcome).toEqual({ kind: "timeout", stateLost: true });
  });

  it("não deixa o código voltar à fase de download para ganhar tempo", async () => {
    const { sandbox, environment } = setup();
    const run = track(sandbox.run("a"));
    environment(0).say({ type: "ready" });
    environment(0).execute();
    environment(0).execute();
    environment(0).say({ type: "preparing", id: environment(0).lastId });
    await vi.advanceTimersByTimeAsync(PYTHON_TIME_LIMIT_MS);
    expect(run.outcome).toMatchObject({ kind: "timeout" });
  });

  it("interrompe um ambiente que não responde ao pedido de execução", async () => {
    const { sandbox, environment } = setup();
    const run = track(sandbox.run("a"));
    environment(0).say({ type: "ready" });
    await vi.advanceTimersByTimeAsync(PYTHON_TIME_LIMIT_MS);
    expect(run.outcome).toMatchObject({ kind: "timeout" });
  });

  it("encerra o ambiente no limite e roda a fila em um novo", async () => {
    const { sandbox, environments, environment } = setup();
    sandbox.run("while True: pass");
    const next = sandbox.run("b");
    environment(0).say({ type: "ready" });
    environment(0).execute();
    await vi.advanceTimersByTimeAsync(PYTHON_TIME_LIMIT_MS);

    expect(environment(0).closed).toBe(true);
    expect(environments).toHaveLength(2);
    environment(1).say({ type: "ready" });
    environment(1).execute();
    environment(0).succeed("atrasada", environment(1).lastId);
    environment(1).succeed("b");
    expect(await next).toMatchObject({ output: "b" });
  });

  it("para a execução atual e diz se havia variáveis a perder", async () => {
    const { sandbox, environment } = setup();
    const loading = new AbortController();
    const first = sandbox.run("a", { signal: loading.signal });
    loading.abort();
    expect(await first).toEqual({ kind: "stopped", stateLost: false });
    expect(environment(0).closed).toBe(true);

    const executing = new AbortController();
    const second = sandbox.run("b", { signal: executing.signal });
    environment(1).say({ type: "ready" });
    environment(1).execute();
    executing.abort();
    expect(await second).toEqual({ kind: "stopped", stateLost: true });
    expect(environment(1).closed).toBe(true);
  });

  it("tirar da fila um bloco que espera não afeta o que está rodando", async () => {
    const { sandbox, environments, environment } = setup();
    const waiting = new AbortController();
    const first = sandbox.run("a");
    const second = sandbox.run("b", { signal: waiting.signal });
    environment(0).say({ type: "ready" });
    environment(0).execute();
    waiting.abort();
    expect(await second).toEqual({ kind: "stopped", stateLost: false });

    environment(0).succeed("a");
    expect(await first).toMatchObject({ output: "a" });
    expect(environments).toHaveLength(1);
    expect(environment(0).runs).toHaveLength(1);
  });

  it("um erro do código mantém o ambiente; um ambiente quebrado é trocado", async () => {
    const { sandbox, environments, environment } = setup();
    const first = sandbox.run("1 / 0");
    environment(0).say({ type: "ready" });
    environment(0).execute();
    const id = environment(0).lastId;
    environment(0).say({ type: "failed", id, error: "e", usable: true });
    expect(await first).toEqual({
      kind: "error",
      message: "e",
      stateLost: false,
    });

    const second = sandbox.run("b");
    environment(0).execute();
    environment(0).say({
      type: "failed",
      id: id + 1,
      error: "e",
      usable: false,
    });
    expect(await second).toMatchObject({ kind: "error", stateLost: true });
    expect(environment(0).closed).toBe(true);

    sandbox.run("c");
    expect(environments).toHaveLength(2);
  });

  it("tenta carregar de novo depois de uma falha de download", async () => {
    const { sandbox, environments, environment } = setup();
    const first = sandbox.run("a");
    environment(0).say({ type: "unavailable" });
    expect(await first).toEqual({ kind: "unavailable" });

    sandbox.run("a");
    expect(environments).toHaveLength(2);
  });

  it("dispose encerra o ambiente e as execuções", async () => {
    const { sandbox, environment } = setup();
    const first = sandbox.run("a");
    const second = sandbox.run("b");
    environment(0).say({ type: "ready" });
    environment(0).execute();
    sandbox.dispose();

    expect(environment(0).closed).toBe(true);
    expect(await first).toMatchObject({ kind: "stopped" });
    expect(await second).toMatchObject({ kind: "stopped" });
    expect(vi.getTimerCount()).toBe(0);
  });

  it("baixa só arquivos do Pyodide, sem credenciais e com integridade", async () => {
    const fetched = vi.fn(async (url: string, _: RequestInit) =>
      url.endsWith("ausente.whl")
        ? new Response(null, { status: 404 })
        : new Response("conteúdo"),
    );
    vi.stubGlobal("fetch", fetched);
    const { sandbox, environment } = setup();
    sandbox.run("a");
    const { say, sent } = environment(0);
    const ask = say.bind(environment(0));

    ask({ type: "asset", request: 1, name: "a.whl", integrity: "sha256-YQ==" });
    ask({ type: "asset", request: 2, name: "ausente.whl" });
    ask({ type: "asset", request: 3, name: "../../outro.js" });
    await vi.waitFor(() => expect(sent).toHaveLength(2));

    expect(fetched.mock.calls).toEqual([
      [
        "https://cdn.jsdelivr.net/pyodide/v0.25.0/full/a.whl",
        { credentials: "omit", integrity: "sha256-YQ==" },
      ],
      [
        "https://cdn.jsdelivr.net/pyodide/v0.25.0/full/ausente.whl",
        { credentials: "omit" },
      ],
    ]);
    expect(
      sent.find((m) => m.type === "asset" && m.request === 1),
    ).toMatchObject({ body: expect.any(ArrayBuffer) });
    expect(sent).toContainEqual({ type: "asset", request: 2, body: null });
  });

  it("confere os arquivos de base mesmo sem pedido do ambiente", async () => {
    const fetched = vi.fn(
      async (_: string, __: RequestInit) => new Response("conteúdo"),
    );
    vi.stubGlobal("fetch", fetched);
    const { sandbox, environment } = setup();
    sandbox.run("a");
    const { sent } = environment(0);

    environment(0).say({
      type: "asset",
      request: 1,
      name: "pyodide.asm.js",
      integrity: "sha256-YQ==",
    });
    await vi.waitFor(() => expect(sent).toHaveLength(1));

    expect(fetched.mock.calls[0]?.[1].integrity).toBe(
      PYODIDE_INTEGRITY.get("pyodide.asm.js"),
    );
  });
});
