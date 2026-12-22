import { describe, expect, it } from "vitest";
import { devDependencies } from "../../package.json";
import {
  MAX_FIGURE_BYTES,
  MAX_FIGURES,
  MAX_TEXT_LENGTH,
  PYODIDE_BASE_URL,
  parseFromPython,
} from "./python-protocol";

const SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

function png(size = SIGNATURE.length) {
  const file = new Uint8Array(size);
  file.set(SIGNATURE);
  return file;
}

const succeeded = {
  type: "succeeded",
  id: 1,
  output: "olá\n",
  result: "42",
  figures: [png()],
  truncated: false,
};

describe("parseFromPython", () => {
  it("aceita as mensagens do protocolo", () => {
    for (const message of [
      { type: "ready" },
      { type: "unavailable" },
      { type: "crashed" },
      { type: "preparing", id: 1 },
      { type: "executing", id: 1 },
      { type: "failed", id: 1, error: "ZeroDivisionError", usable: true },
      succeeded,
      { ...succeeded, result: undefined, figures: [] },
      {
        type: "asset",
        request: 3,
        name: "numpy-1.26.1-cp311-cp311-emscripten_3_1_46_wasm32.whl",
        integrity: "sha256-g/iZxghgh50evE3GcYbBE4n45fWDP+b6iVVb8nXSqYo=",
      },
    ]) {
      expect(parseFromPython(message)).toEqual(message);
    }
  });

  it("recusa o que não é exatamente uma mensagem do protocolo", () => {
    for (const message of [
      null,
      undefined,
      "ready",
      [],
      {},
      { type: "outra" },
      { type: "preparing" },
      { type: "executing", id: "1" },
      { type: "executing", id: 1.5 },
      { type: "failed", id: 1, error: { message: "x" } },
      { ...succeeded, output: 1 },
      { ...succeeded, result: {} },
      { ...succeeded, figures: undefined },
      { ...succeeded, figures: ["<svg/>"] },
      { ...succeeded, figures: [new Uint8Array(16)] },
    ]) {
      expect(parseFromPython(message)).toBeNull();
    }
  });

  it("só pede arquivos pelo nome, com integridade bem formada", () => {
    for (const name of [
      "../v0.24.0/full/pyodide.js",
      "a/b.whl",
      "https://example.test/a.whl",
      "a.whl?x=1",
      "%2e%2e",
      "",
      ".",
      "a".repeat(201),
    ]) {
      expect(
        parseFromPython({
          type: "asset",
          request: 1,
          name,
          integrity: undefined,
        }),
      ).toBeNull();
    }
    expect(
      parseFromPython({
        type: "asset",
        request: 1,
        name: "a.whl",
        integrity: "md5-x",
      }),
    ).toBeNull();
  });

  it("corta textos acima do limite e avisa", () => {
    const long = "x".repeat(MAX_TEXT_LENGTH + 1);

    expect(parseFromPython({ ...succeeded, output: long })).toMatchObject({
      output: long.slice(1),
      truncated: true,
    });
    expect(parseFromPython({ ...succeeded, result: long })).toMatchObject({
      result: long.slice(1),
      truncated: true,
    });
    expect(
      parseFromPython({ type: "failed", id: 1, error: long, usable: true }),
    ).toMatchObject({ error: long.slice(1) });
  });

  it("limita a quantidade e o tamanho das figuras", () => {
    const many = Array.from({ length: MAX_FIGURES + 1 }, () => png());
    expect(parseFromPython({ ...succeeded, figures: many })).toMatchObject({
      figures: many.slice(1),
      truncated: true,
    });

    const large = [png(), png(MAX_FIGURE_BYTES)];
    expect(parseFromPython({ ...succeeded, figures: large })).toMatchObject({
      figures: [large[0]],
      truncated: true,
    });
  });

  it("descarta campos que não fazem parte da mensagem", () => {
    expect(parseFromPython({ type: "ready", extra: "x" })).toEqual({
      type: "ready",
    });
  });
});

it("os testes usam a mesma versão do Pyodide que o app", () => {
  expect(PYODIDE_BASE_URL).toContain(`/v${devDependencies.pyodide}/`);
});
