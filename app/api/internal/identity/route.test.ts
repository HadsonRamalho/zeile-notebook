import { afterEach, describe, expect, it, vi } from "vitest";
import contract from "@/contracts/shell-identity.json";
import { GET } from "./route";

function ask(nonce?: string) {
  return GET(
    new Request("http://127.0.0.1:3000/api/internal/identity", {
      headers: nonce === undefined ? {} : { "x-zeile-shell-nonce": nonce },
    }),
  );
}

afterEach(() => vi.unstubAllEnvs());

describe("identidade do servidor Next para o shell desktop", () => {
  it("responde a prova definida no contrato compartilhado, sem o segredo", async () => {
    vi.stubEnv("ZEILE_SHELL_TOKEN", contract.secret);

    const response = ask(contract.nonce);

    expect(response.status).toBe(204);
    expect(response.headers.get("x-zeile-shell-proof")).toBe(
      contract.proofs.frontend,
    );
    expect(JSON.stringify([...response.headers])).not.toContain(
      contract.secret,
    );
  });

  it.each([
    undefined,
    "",
    "  ",
  ])("não existe quando o processo não tem token (%j)", (token) => {
    vi.stubEnv("ZEILE_SHELL_TOKEN", token);

    const response = ask(contract.nonce);

    expect(response.status).toBe(404);
    expect(response.headers.get("x-zeile-shell-proof")).toBeNull();
  });

  it.each([
    undefined,
    "",
    "abc",
    "z".repeat(64),
    "a".repeat(65),
  ])("recusa nonce malformado (%j)", (nonce) => {
    vi.stubEnv("ZEILE_SHELL_TOKEN", contract.secret);

    const response = ask(nonce);

    expect(response.status).toBe(400);
    expect(response.headers.get("x-zeile-shell-proof")).toBeNull();
  });
});
