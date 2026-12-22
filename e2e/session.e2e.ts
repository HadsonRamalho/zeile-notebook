import type { Page } from "@playwright/test";
import { USER } from "./support/api";
import { LiveNotebook, NOTEBOOK_TITLE } from "./support/live-notebook";
import { signIn, signInWithExpiredAccess } from "./support/session";
import { expect, test } from "./support/test";

const SESSION = {
  accessToken: "new-access-token",
  refreshToken: "new-refresh-token",
  expiresInSecs: 900,
};

/** Only rendered for a signed-in user; shows the initials of USER. */
function accountMenu(page: Page) {
  return page.getByRole("button", { name: "AL", exact: true });
}

test("entrar leva à lista de cadernos", async ({ page, context, api }) => {
  await new LiveNotebook([]).install(context, api);
  api.on("POST", "/user/login", () => ({ body: SESSION }));

  await page.goto("/pt-br/login");
  await page.locator('input[type="email"]').fill(USER.email);
  await page.locator('input[type="password"]').fill("uma senha qualquer");
  await page.locator('button[type="submit"]').click();

  await expect(page).toHaveURL(/\/notebook$/);
  await expect(page.locator("body")).toContainText(NOTEBOOK_TITLE);
});

test("credenciais recusadas mantêm o usuário no login", async ({
  page,
  api,
}) => {
  api.on("POST", "/user/login", () => ({
    status: 401,
    body: { code: "INVALID_CREDENTIALS", message: "Credenciais inválidas" },
  }));

  await page.goto("/pt-br/login");
  await page.locator('input[type="email"]').fill(USER.email);
  await page.locator('input[type="password"]').fill("senha errada");
  await page.locator('button[type="submit"]').click();

  await expect(page.locator('[role="alert"]').first()).toBeVisible();
  await expect(page).toHaveURL(/\/login$/);
});

test("a sessão continua depois que o acesso expira", async ({
  page,
  context,
  api,
  appOrigin,
}) => {
  await new LiveNotebook([]).install(context, api);
  api.on("POST", "/user/refresh", () => ({ body: SESSION }));
  await signInWithExpiredAccess(context, appOrigin);

  await page.goto("/pt-br/notebook");

  await expect(accountMenu(page)).toBeVisible();
  expect(api.requestsTo("POST", "/user/refresh")).toHaveLength(1);
});

test("a sessão continua ao recarregar a página", async ({
  page,
  context,
  api,
  appOrigin,
}) => {
  await new LiveNotebook([]).install(context, api);
  await signIn(context, appOrigin);

  await page.goto("/pt-br/notebook");
  await expect(accountMenu(page)).toBeVisible();
  await page.reload();
  await expect(accountMenu(page)).toBeVisible();
});

test("sair encerra a sessão no servidor e no navegador", async ({
  page,
  context,
  api,
  appOrigin,
}) => {
  await new LiveNotebook([]).install(context, api);
  await signIn(context, appOrigin);
  await page.goto("/pt-br/notebook");

  await accountMenu(page).click();
  await page.getByRole("menuitem", { name: "Sair" }).click();

  await expect(accountMenu(page)).toBeHidden();
  expect(api.requestsTo("POST", "/user/logout")).toHaveLength(1);
  await page.reload();
  await expect(page.locator('a[href="/login"]').first()).toBeVisible();
  await expect(accountMenu(page)).toBeHidden();
});
