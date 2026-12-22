import type { Page } from "@playwright/test";
import type { Block } from "../types/block-types";
import { serveSqlEngine } from "./support/cdn";
import { LiveNotebook } from "./support/live-notebook";
import { blockOf, expect, test } from "./support/test";

function sql(id: string, content: string): Block {
  return { id, title: id, type: "sql", content };
}

function run(page: Page, block: Block) {
  return blockOf(page, block).getByRole("button", { name: "Executar" }).click();
}

test.beforeEach(({ network }) => serveSqlEngine(network));

test("blocos SQL do mesmo caderno compartilham o banco", async ({
  page,
  openNotebook,
}) => {
  const define = sql("define", "create table t (a); insert into t values (40)");
  const change = sql("change", "update t set a = a + 2; select a from t");
  await openNotebook(define, change);

  await run(page, define);
  await expect(blockOf(page, define)).toContainText(
    "Comando executado, sem resultados para exibir.",
  );
  await run(page, change);
  await expect(blockOf(page, change).locator("td")).toHaveText(["42"]);

  await page.getByRole("button", { name: "Apresentar" }).click();
  await page.getByRole("button", { name: "Próximo bloco" }).click();
  const presentation = page.locator(".z-fullscreen");
  await presentation.getByRole("button", { name: "Executar" }).click();
  await expect(presentation.locator("td")).toHaveText(["44"]);
});

test("SQL mostra um resultado por consulta e continua depois de um erro", async ({
  page,
  openNotebook,
}) => {
  const several = sql(
    "several",
    "select 1 as a; select 'x' as b, null as c; select x'0102' as d",
  );
  const invalid = sql(
    "invalid",
    "create table antes (a); select * from nada; create table depois (a)",
  );
  const check = sql(
    "check",
    "select name from sqlite_master where name in ('antes', 'depois')",
  );
  await openNotebook(several, invalid, check);

  await run(page, several);
  await expect(blockOf(page, several).locator("table")).toHaveCount(3);
  await expect(blockOf(page, several).locator("td")).toHaveText([
    "1",
    "x",
    "null",
    "1,2",
  ]);

  await run(page, invalid);
  await expect(blockOf(page, invalid)).toContainText("no such table: nada");
  await run(page, check);
  await expect(blockOf(page, check).locator("td")).toHaveText(["antes"]);
});

test("o resultado do SQL alimenta um gráfico", async ({
  page,
  openNotebook,
}) => {
  const source = sql(
    "source",
    "select 'Jan' as mes, 12 as vendas union all select 'Fev', 19",
  );
  const chart: Block = {
    id: "chart",
    title: "Gráfico",
    type: "chart",
    content: "",
    metadata: {
      type: "chart",
      props: { chartType: "bar", sourceKind: "cell", sourceBlockId: source.id },
    },
  };
  await openNotebook(source, chart);

  await run(page, source);
  const drawing = blockOf(page, chart).getByRole("img", {
    name: "Gráfico de dados",
  });
  await expect(drawing).toContainText("Jan");
  await expect(drawing).toContainText("Fev · vendas: 19");
});

test("resultado muito grande do SQL é cortado com aviso", async ({
  page,
  openNotebook,
}) => {
  const large = sql(
    "large",
    "with recursive n(i) as (select 1 union all select i + 1 from n where i < 12000) select i from n; create table depois (a)",
  );
  const after = sql("after", "select count(*) from depois");
  await openNotebook(large, after);

  await run(page, large);
  await expect(blockOf(page, large).getByRole("status")).toContainText(
    "passou do limite",
  );
  await expect(blockOf(page, large).locator("tbody tr")).toHaveCount(10_000);
  await run(page, after);
  await expect(blockOf(page, after).locator("td")).toHaveText(["0"]);
});

test("cada caderno tem o seu banco", async ({
  page,
  context,
  api,
  openNotebook,
}) => {
  const define = sql("define", "create table t (a); select 1 as pronto");
  const read = sql("read", "select * from t");

  const second = new LiveNotebook([read]);
  const id = "7d1b7c1e-52a8-4f0e-9a0c-4f3c9a1d2e02";
  Object.assign(second, { id, path: `/pt-br/notebook/${id}` });
  await second.install(context, api);
  const first = await openNotebook(define);

  // A full page load would discard the state on its own.
  const visit = (path: string) =>
    page.evaluate((target) => {
      const { next } = window as unknown as {
        next: { router: { push: (path: string) => void } };
      };
      next.router.push(target);
    }, path);

  await run(page, define);
  await expect(blockOf(page, define).locator("td")).toHaveText(["1"]);

  await visit(second.path);
  await run(page, read);
  await expect(blockOf(page, read)).toContainText("no such table: t");

  await visit(first.path);
  await run(page, define);
  await expect(blockOf(page, define)).toContainText("table t already exists");
});
