import { expect, test } from "@playwright/test";
import contract from "../contracts/shell-identity.json";

const PATH = "/api/internal/identity";
const SHELL_APP = "http://127.0.0.1:3101";
const headers = { "x-zeile-shell-nonce": contract.nonce };

test("o servidor iniciado pelo shell desktop prova sua identidade", async ({
  request,
}) => {
  const response = await request.get(`${SHELL_APP}${PATH}`, { headers });

  expect(response.status()).toBe(204);
  expect(response.headers()["x-zeile-shell-proof"]).toBe(
    contract.proofs.frontend,
  );
});

test("a prova acompanha o nonce de cada pedido", async ({ request }) => {
  const other = await request.get(`${SHELL_APP}${PATH}`, {
    headers: { "x-zeile-shell-nonce": "f".repeat(64) },
  });
  const malformed = await request.get(`${SHELL_APP}${PATH}`);

  expect(other.status()).toBe(204);
  expect(other.headers()["x-zeile-shell-proof"]).toMatch(/^[0-9a-f]{64}$/);
  expect(other.headers()["x-zeile-shell-proof"]).not.toBe(
    contract.proofs.frontend,
  );
  expect(malformed.status()).toBe(400);
});

test("sem o segredo no processo a rota não existe", async ({ request }) => {
  const response = await request.get(PATH, { headers });

  expect(response.status()).toBe(404);
  expect(response.headers()["x-zeile-shell-proof"]).toBeUndefined();
});
