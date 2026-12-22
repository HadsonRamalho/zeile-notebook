import type { Page } from "@playwright/test";
import { USER } from "./support/api";
import {
  CookieSession,
  readableByPage,
  SECRET,
} from "./support/cookie-session";
import { LiveNotebook, NOTEBOOK_TITLE } from "./support/live-notebook";
import { signIn, signInWithExpiredAccess } from "./support/session";
import { test as base, expect } from "./support/test";

const PASSWORD = "uma senha qualquer";

const test = base.extend<{ session: CookieSession; notebook: LiveNotebook }>({
  session: async ({ context, api, appOrigin }, provide) => {
    const session = new CookieSession(context, api, appOrigin);
    await session.install();
    await provide(session);
  },
  notebook: async ({ context, api }, provide) => {
    const notebook = new LiveNotebook([]);
    await notebook.install(context, api);
    await provide(notebook);
  },
});

function accountMenu(page: Page) {
  return page.getByRole("button", { name: "AL", exact: true });
}

async function expectNothingReadable(page: Page) {
  const readable = await readableByPage(page);
  expect(readable).not.toContain(SECRET);
  expect(readable).not.toContain(PASSWORD);
  expect(readable).not.toMatch(/auth_token|refresh_token|test-access-token/);
}

test("entrar não deixa a sessão ao alcance da página", async ({
  page,
  session,
  notebook: _,
}) => {
  await page.goto("/pt-br/login");
  await page.locator('input[type="email"]').fill(USER.email);
  await page.locator('input[type="password"]').fill(PASSWORD);
  await page.locator('button[type="submit"]').click();

  await expect(page).toHaveURL(/\/notebook$/);
  await expect(page.locator("body")).toContainText(NOTEBOOK_TITLE);
  expect(await session.has()).toBe(true);
  await expectNothingReadable(page);
});

for (const [name, start] of [
  ["com acesso válido", signIn],
  ["com acesso vencido", signInWithExpiredAccess],
] as const) {
  test(`uma sessão antiga ${name} passa para os cookies`, async ({
    page,
    context,
    api,
    appOrigin,
    session,
    notebook: _,
  }) => {
    await start(context, appOrigin);
    await page.goto("/pt-br/notebook");

    await expect(accountMenu(page)).toBeVisible();
    expect(await session.has()).toBe(true);
    expect(api.requestsTo("POST", "/user/refresh")).toHaveLength(1);
    await expectNothingReadable(page);

    await page.reload();
    await expect(accountMenu(page)).toBeVisible();
  });
}

test("duas abas renovam sem perder a sessão", async ({
  page,
  context,
  session,
  notebook: _,
}) => {
  await session.open();
  await page.goto("/pt-br/notebook");
  await expect(accountMenu(page)).toBeVisible();

  await session.expireAccess();
  const other = await context.newPage();
  await Promise.all([page.reload(), other.goto("/pt-br/notebook")]);

  await expect(accountMenu(page)).toBeVisible();
  await expect(accountMenu(other)).toBeVisible();
});

test("sair apaga os cookies da sessão", async ({
  page,
  session,
  notebook: _,
}) => {
  await session.open();
  await page.goto("/pt-br/notebook");
  await accountMenu(page).click();
  await page.getByRole("menuitem", { name: "Sair" }).click();

  await expect(accountMenu(page)).toBeHidden();
  await expect.poll(() => session.has()).toBe(false);
  await page.reload();
  await expect(page.locator('a[href="/login"]').first()).toBeVisible();
});

test("o login por provedor termina com a troca do código", async ({
  page,
  api,
  session,
  notebook: _,
}) => {
  await page.goto("/pt-br/auth-callback?code=codigo-de-uso-unico");

  await expect(page).toHaveURL(/\/notebook$/);
  await expect(accountMenu(page)).toBeVisible();
  expect(await session.has()).toBe(true);
  expect(api.requestsTo("POST", "/user/oauth/exchange")).toHaveLength(1);
  await expectNothingReadable(page);
});

test("um código recusado volta ao login com aviso", async ({
  page,
  api,
  session: _,
}) => {
  api.on("POST", "/user/oauth/exchange", () => ({
    status: 401,
    body: { code: "INVALID_AUTH_TOKEN" },
  }));
  await page.goto("/pt-br/auth-callback?code=ja-usado");

  await expect(page).toHaveURL(/\/login/);
  await expect(page.locator('[role="alert"]').first()).toBeVisible();
});

test("o vínculo é confirmado pela página que o iniciou", async ({
  page,
  api,
  session,
}) => {
  await session.open();
  api.on("GET", "/user/auth/methods", () => ({
    body: { password: true, providers: [] },
  }));
  await page.goto("/pt-br/profile?link_code=codigo&provider=github");

  await expect
    .poll(() => api.requestsTo("POST", "/user/link/github/confirm").length)
    .toBe(1);
  await expect(page).toHaveURL(/\/profile$/);
});

test("cada conexão do caderno usa um tíquete novo", async ({
  page,
  api,
  session,
  notebook,
}) => {
  const path = `/notebook/${notebook.id}/ws-ticket`;
  await session.open();
  await page.goto(notebook.path);
  await expect.poll(() => notebook.connections).toBeGreaterThan(0);
  const before = notebook.connections;

  await notebook.disconnect();

  await expect.poll(() => notebook.connections).toBeGreaterThan(before);
  expect(api.requestsTo("POST", path).length).toBeGreaterThanOrEqual(
    notebook.connections,
  );
  await expectNothingReadable(page);
});

test("sem resposta de /backend, a página abre e a sessão antiga continua", async ({
  page,
  context,
  appOrigin,
  notebook: _,
}) => {
  await context.route(`${appOrigin}/backend/**`, () => {});

  await page.goto("/pt-br/login");
  await expect(page.locator('input[type="email"]')).toBeVisible();

  await signIn(context, appOrigin);
  await page.goto("/pt-br/notebook");
  await expect(accountMenu(page)).toBeVisible();
  await expect(page.locator("body")).toContainText(NOTEBOOK_TITLE);
});
