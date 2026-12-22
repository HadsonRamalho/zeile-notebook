import type { Page } from "@playwright/test";
import type { Block } from "../types/block-types";
import { serveSqlEngine, serveTypst } from "./support/cdn";
import { blockOf, expect, test } from "./support/test";

// A page that stops responding must not hold the other tests for long.
test.describe.configure({ timeout: 45_000 });

const ENDLESS_QUERY =
  "with recursive n(i) as (select 1 union all select i + 1 from n) select count(*) from n";
const HEAVY_DOCUMENT = "#for i in range(100000) { for j in range(100000) { } }";

function sql(id: string, content: string): Block {
  return { id, title: id, type: "sql", content };
}

function typst(id: string, content: string): Block {
  return { id, title: id, type: "typst", content };
}

function button(page: Page, block: Block, name: string) {
  return blockOf(page, block).getByRole("button", { name, exact: true });
}

function status(page: Page, block: Block) {
  return blockOf(page, block).getByRole("status");
}

/** Fails when the page is too busy to answer the keyboard. */
async function write(page: Page, block: Block, content: string) {
  const editor = blockOf(page, block).locator(".cm-content");
  await editor.click();
  await page.keyboard.press("ControlOrMeta+A");
  await page.keyboard.insertText(content);
  await expect(editor).toContainText(content);
}

test("consulta sem fim é interrompida e o SQL volta a funcionar", async ({
  page,
  network,
  openNotebook,
}) => {
  serveSqlEngine(network);
  await page.clock.install();
  const define = sql("define", "create table t (a); select 1 as pronto");
  const endless = sql("endless", ENDLESS_QUERY);
  const next = sql("next", "select 1");
  await openNotebook(define, endless, next);
  await button(page, define, "Executar").click();
  await expect(blockOf(page, define).locator("td")).toHaveText(["1"]);

  await button(page, endless, "Executar").click();
  await expect(status(page, endless)).toHaveText("Executando…");
  await write(page, next, "select count(*) from sqlite_master");

  await page.clock.fastForward(61_000);
  await expect(blockOf(page, endless)).toContainText("passou de 60 segundos");
  await expect(status(page, endless)).toContainText("tabelas foram perdidas");

  await button(page, next, "Executar").click();
  await expect(blockOf(page, next).locator("td")).toHaveText(["0"]);
});

test("botão de parar interrompe a consulta", async ({
  page,
  network,
  openNotebook,
}) => {
  serveSqlEngine(network);
  const endless = sql("endless", ENDLESS_QUERY);
  await openNotebook(endless);

  await button(page, endless, "Executar").click();
  await expect(status(page, endless)).toHaveText("Executando…");
  await button(page, endless, "Parar").click();

  await expect(status(page, endless)).toContainText("Execução interrompida");
  await expect(status(page, endless)).toContainText("tabelas foram perdidas");
  await expect(button(page, endless, "Executar")).toBeEnabled();
});

test("consulta sem fim que devolve linhas termina no limite", async ({
  page,
  network,
  openNotebook,
}) => {
  serveSqlEngine(network);
  const endless = sql(
    "endless",
    "with recursive n(i) as (select 1 union all select i + 1 from n) select i from n",
  );
  await openNotebook(endless);

  await button(page, endless, "Executar").click();
  await expect(status(page, endless)).toContainText("passou do limite");
  await expect(blockOf(page, endless).locator("tbody tr")).toHaveCount(10_000);
});

test("documento Typst pesado é interrompido e o próximo aparece", async ({
  page,
  network,
  openNotebook,
}) => {
  serveTypst(network);
  await page.clock.install();
  const document = typst("document", "primeiro");
  const other = typst("other", "outro");
  await openNotebook(document, other);
  await expect(blockOf(page, document).locator(".typst-preview")).toHaveText(
    "primeiro",
  );
  await expect(blockOf(page, other).locator(".typst-preview")).toHaveText(
    "outro",
  );

  await write(page, document, HEAVY_DOCUMENT);
  await expect(status(page, document)).toHaveText("Compilando o documento…");
  await page.clock.fastForward(61_000);
  await expect(status(page, document)).toContainText("passou de 60 segundos");
  await expect(blockOf(page, document).locator(".typst-preview")).toHaveText(
    "primeiro",
  );

  await write(page, other, "ainda funciona");
  await expect(blockOf(page, other).locator(".typst-preview")).toHaveText(
    "ainda funciona",
  );
});

test("botão de parar interrompe o documento Typst", async ({
  page,
  network,
  openNotebook,
}) => {
  serveTypst(network);
  const document = typst("document", HEAVY_DOCUMENT);
  await openNotebook(document);

  await button(page, document, "Parar").click();
  await expect(status(page, document)).toHaveText("Compilação interrompida.");
  await expect(button(page, document, "Executar")).toBeEnabled();

  await write(page, document, "leve");
  await expect(blockOf(page, document).locator(".typst-preview")).toHaveText(
    "leve",
  );
  await expect(status(page, document)).toHaveText("");
});

test("só o documento Typst mais novo aparece", async ({
  page,
  network,
  openNotebook,
}) => {
  serveTypst(network);
  await page.clock.install();
  const document = typst("document", "primeiro");
  await openNotebook(document);
  const preview = blockOf(page, document).locator(".typst-preview");
  await expect(preview).toHaveText("primeiro");

  await write(page, document, HEAVY_DOCUMENT);
  await expect(status(page, document)).toHaveText("Compilando o documento…");
  await write(page, document, "ultimo");
  await page.clock.runFor(1_000);
  await page.clock.fastForward(11_000);

  await expect(preview).toHaveText("ultimo");
  await expect(status(page, document)).toHaveText("");
});
