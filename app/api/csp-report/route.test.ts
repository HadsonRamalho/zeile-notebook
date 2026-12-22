import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { REPORT_PATH } from "@/lib/security-headers.mjs";
import { POST } from "./route";

function send(body: string) {
  return POST(
    new Request(`https://zeile.test${REPORT_PATH}`, { method: "POST", body }),
  );
}

function report(fields: Record<string, unknown>) {
  return JSON.stringify({ "csp-report": fields });
}

const log = vi.spyOn(console, "warn");

beforeEach(() => {
  log.mockReset();
  log.mockImplementation(() => {});
});
afterEach(() => vi.unstubAllGlobals());

describe("relatórios da política de conteúdo", () => {
  it("registra a origem barrada, sem caminhos nem parâmetros", async () => {
    const response = await send(
      report({
        "effective-directive": "connect-src",
        "blocked-uri": "https://cdn.test/pasta/arquivo.js?token=abc",
        "source-file": "https://zeile.test/_next/static/a.js",
        "document-uri": "https://zeile.test/pt-br/notebook/1234?token=abc",
      }),
    );

    expect(response.status).toBe(204);
    expect(log.mock.calls.map(([line]) => JSON.parse(line))).toEqual([
      {
        event: "csp-violation",
        directive: "connect-src",
        blocked: "https://cdn.test",
        source: "https://zeile.test",
        page: "/pt-br/notebook",
      },
    ]);
  });

  it.each([
    ["eval", "eval"],
    ["data", "data"],
    ["blob:null/1234", "blob:"],
    [undefined, ""],
  ])("aceita o endereço barrado %j", async (uri, expected) => {
    await send(report({ "blocked-uri": uri }));

    expect(JSON.parse(log.mock.calls[0]?.[0]).blocked).toBe(expected);
  });

  it("ignora o que vem de extensões do navegador", async () => {
    const response = await send(
      report({
        "blocked-uri": "https://cdn.test/a.js",
        "source-file": "moz-extension://1234/content.js",
      }),
    );

    expect(response.status).toBe(204);
    expect(log).not.toHaveBeenCalled();
  });

  it.each([
    "",
    "texto",
    "null",
    "[]",
    '{"csp-report":null}',
    '{"csp-report":"texto"}',
    report({ "blocked-uri": "x".repeat(20_000) }),
  ])("recusa um corpo inválido ou grande demais", async (body) => {
    expect((await send(body)).status).toBe(400);
    expect(log).not.toHaveBeenCalled();
  });
});
