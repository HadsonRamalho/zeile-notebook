import type { Locator, Page } from "@playwright/test";
import type { Block } from "../types/block-types";
import type { ExternalNetwork } from "./support/network";
import { blockOf, expect, test } from "./support/test";

const IMAGE = "https://images.test/foto.png";
const PIXEL = Buffer.from(
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
  "base64",
);

function text(content: string): Block {
  return { id: "text", title: "Texto", type: "text", content };
}

/** Serves the image and records each time the page asks for it. */
function watchImage(page: Page, network: ExternalNetwork): string[] {
  const requests: string[] = [];
  network.serve(IMAGE, async () => ({ body: PIXEL, contentType: "image/png" }));
  page.on("request", (request) => {
    if (request.url() === IMAGE) requests.push(request.url());
  });
  return requests;
}

const LOAD_LABEL = "Foto · Carregar imagem de images.test";

// The text block itself has the button role, and its name comes from its
// content, so a role query would match both.
function loadButton(page: Page, block: Block): Locator {
  return blockOf(page, block).locator("button", { hasText: LOAD_LABEL });
}

test("imagem do próprio app aparece sem clique", async ({
  page,
  openNotebook,
}) => {
  const block = text("![Logo](/logo.png)");
  await openNotebook(block);

  const image = blockOf(page, block).getByRole("img", { name: "Logo" });
  await expect(image).toBeVisible();
  await expect
    .poll(() =>
      image.evaluate((node) => (node as HTMLImageElement).naturalWidth),
    )
    .toBeGreaterThan(0);
});

test("imagem de outra origem só é buscada depois do clique", async ({
  page,
  network,
  openNotebook,
}) => {
  const requests = watchImage(page, network);
  const block = text(`# Título\n\n![Foto](${IMAGE})`);
  await openNotebook(block);

  await expect(blockOf(page, block).locator("h1")).toBeVisible();
  await page.waitForTimeout(1000);
  expect(requests).toEqual([]);

  const button = loadButton(page, block);
  await expect(button).toBeVisible();
  await expect(button).toHaveAccessibleName(LOAD_LABEL);

  await button.click();

  const image = blockOf(page, block).locator('img[alt="Foto"]');
  await expect(image).toBeFocused();
  await expect
    .poll(() =>
      image.evaluate((node) => (node as HTMLImageElement).naturalWidth),
    )
    .toBe(1);
  expect(requests).toHaveLength(1);
  await expect(blockOf(page, block).locator(".cm-content")).toHaveCount(0);
});

for (const key of ["Enter", "Space"]) {
  test(`${key} no botão carrega a imagem sem abrir o editor`, async ({
    page,
    network,
    openNotebook,
  }) => {
    const requests = watchImage(page, network);
    const block = text(`![Foto](${IMAGE})`);
    await openNotebook(block);

    const button = loadButton(page, block);
    await button.focus();
    await page.keyboard.press(key);

    await expect(blockOf(page, block).locator('img[alt="Foto"]')).toBeFocused();
    await expect.poll(() => requests.length).toBe(1);
    await expect(blockOf(page, block).locator(".cm-content")).toHaveCount(0);
  });
}

test("carregar uma imagem dentro de um link não abre o link", async ({
  page,
  network,
  openNotebook,
}) => {
  const requests = watchImage(page, network);
  const target = "https://example.test/pagina";
  const block = text(`[![Foto](${IMAGE})](${target})`);
  const notebook = await openNotebook(block);

  await loadButton(page, block).click();

  await expect(
    blockOf(page, block).locator(`a[href="${target}"] img[alt="Foto"]`),
  ).toBeFocused();
  await expect.poll(() => requests.length).toBe(1);
  expect(new URL(page.url()).pathname).toBe(notebook.path);
  expect(network.blocked).not.toContain(target);
});
