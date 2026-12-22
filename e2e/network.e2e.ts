import { expect, test } from "./support/test";

test("nenhuma requisição externa sai do teste", async ({
  page,
  network,
  policy,
}) => {
  policy.expect("https://example.test");
  await page.goto("/pt-br/login");

  const outcome = await page.evaluate(() =>
    fetch("https://example.test/recurso").then(
      () => "respondeu",
      () => "bloqueada",
    ),
  );

  expect(outcome).toBe("bloqueada");
  expect(network.blocked).toContain("https://example.test/recurso");
});
