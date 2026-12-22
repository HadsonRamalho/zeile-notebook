import { describe, expect, it } from "vitest";
import { contentSecurityPolicy, securityHeaders } from "./security-headers.mjs";

function sources(env: Record<string, string>, directive: string): string[] {
  const found = contentSecurityPolicy(env)
    .split("; ")
    .find((entry) => entry.startsWith(`${directive} `));
  return found?.split(" ").slice(1) ?? [];
}

const PRODUCTION = {
  NODE_ENV: "production",
  NEXT_PUBLIC_API: "https://api.zeile.test/api",
  NEXT_PUBLIC_WS_URL: "https://ws.zeile.test/api",
};

describe("política de conteúdo", () => {
  it("libera a API e o WebSocket das variáveis de ambiente", () => {
    const allowed = sources(PRODUCTION, "connect-src");

    expect(allowed).toEqual(
      expect.arrayContaining([
        "https://api.zeile.test",
        "wss://api.zeile.test",
        "https://ws.zeile.test",
        "wss://ws.zeile.test",
      ]),
    );
    expect(allowed.join(" ")).not.toMatch(/localhost|127\.0\.0\.1/);
  });

  it.each([
    [
      "http://api.test:3099/api",
      ["http://api.test:3099", "ws://api.test:3099"],
    ],
    ["ws://api.test", ["ws://api.test", "wss://api.test"]],
    ["wss://api.test/api", ["https://api.test", "wss://api.test"]],
    ["api.test/api", ["https://api.test", "wss://api.test"]],
  ])("aceita o endereço %s", (address, expected) => {
    expect(
      sources({ ...PRODUCTION, NEXT_PUBLIC_WS_URL: address }, "connect-src"),
    ).toEqual(expect.arrayContaining(expected));
  });

  it("sem variáveis, usa a API local padrão", () => {
    expect(sources({ NODE_ENV: "production" }, "connect-src")).toEqual(
      expect.arrayContaining(["http://localhost:3099", "ws://localhost:3099"]),
    );
  });

  it("no desktop, libera também o servidor local", () => {
    expect(
      sources({ ...PRODUCTION, NEXT_DESKTOP: "1" }, "connect-src"),
    ).toEqual(
      expect.arrayContaining([
        "https://api.zeile.test",
        "http://127.0.0.1:3099",
        "ws://127.0.0.1:3099",
      ]),
    );
  });

  it("não libera scripts de outro endereço", () => {
    expect(sources(PRODUCTION, "script-src").join(" ")).not.toMatch(
      /https?:|\*/,
    );
  });

  it("é enviada só em modo de relatório", () => {
    const keys = securityHeaders(PRODUCTION).flatMap(({ headers }) =>
      headers.map(({ key }) => key),
    );
    expect(keys).toContain("Content-Security-Policy-Report-Only");
    expect(keys).not.toContain("Content-Security-Policy");
  });
});
