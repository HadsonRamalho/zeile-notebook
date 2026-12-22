import type { Block } from "../types/block-types";
import { serveSqlEngine, serveTsxDependencies } from "./support/cdn";
import { blockOf, expect, test } from "./support/test";

test("texto em Markdown é exibido e editado", async ({
  page,
  openNotebook,
}) => {
  const text: Block = {
    id: "text",
    title: "Texto",
    type: "text",
    content:
      "# Título\n\nUm **negrito** e um [link](https://example.test/pagina).\n\n| a | b |\n|---|---|\n| 1 | 2 |",
  };
  const notebook = await openNotebook(text);
  const block = blockOf(page, text);

  await expect(block.locator("h1")).toHaveText("Título");
  await expect(block.locator("strong")).toHaveText("negrito");
  await expect(block.locator("a")).toHaveAttribute(
    "href",
    "https://example.test/pagina",
  );
  await expect(block.locator("td")).toHaveText(["1", "2"]);

  await block.locator("h1").click();
  await block.locator(".cm-content").click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("\n\nfim do texto");

  await expect
    .poll(() => notebook.block("text")?.content)
    .toMatch(/\| 1 \| 2 \|\n\nfim do texto$/);
});

test("LaTeX mostra a fórmula ou o erro", async ({ page, openNotebook }) => {
  const valid: Block = {
    id: "latex-valid",
    title: "LaTeX",
    type: "latex",
    content: "a^2 + b^2 = c^2",
  };
  const invalid: Block = { ...valid, id: "latex-invalid", content: "\\frac{1" };
  await openNotebook(valid, invalid);

  await expect(
    blockOf(page, valid).locator(".katex-preview .katex-html"),
  ).toBeVisible();
  await expect(blockOf(page, invalid)).toContainText("KaTeX parse error");
});

test("Mermaid abre o texto salvo e grava o que muda", async ({
  page,
  openNotebook,
}) => {
  const diagram: Block = {
    id: "mermaid",
    title: "Mermaid",
    type: "mermaid",
    content: "graph TD\n  A[Início] --> B{Decisão}",
  };
  const notebook = await openNotebook(diagram);
  const block = blockOf(page, diagram);

  await expect(block.locator(".react-flow__node")).toHaveText([
    "Início",
    "Decisão",
  ]);
  await expect(block.locator(".react-flow__edge")).toHaveCount(1);

  await block.getByTitle("Adicionar nó").click();

  await expect(block.locator(".react-flow__node")).toHaveCount(3);
  await expect
    .poll(() => {
      const content = notebook.block("mermaid")?.content ?? "";
      return content.startsWith("{") ? JSON.parse(content).nodes.length : 0;
    })
    .toBe(3);
});

test("Mermaid abre um grafo já salvo pelo editor", async ({
  page,
  openNotebook,
}) => {
  const diagram: Block = {
    id: "mermaid",
    title: "Mermaid",
    type: "mermaid",
    content: JSON.stringify({
      direction: "LR",
      nodes: [
        {
          id: "a",
          type: "mermaid",
          position: { x: 0, y: 0 },
          data: { label: "Entrada", shape: "stadium" },
        },
        {
          id: "b",
          type: "mermaid",
          position: { x: 240, y: 0 },
          data: { label: "Saída", shape: "rect" },
        },
      ],
      edges: [
        {
          id: "e",
          source: "a",
          target: "b",
          type: "mermaidEdge",
          data: { label: "passo" },
        },
      ],
    }),
  };
  await openNotebook(diagram);
  const block = blockOf(page, diagram);

  await expect(block.locator(".react-flow__node")).toHaveText([
    "Entrada",
    "Saída",
  ]);
  await expect(block).toContainText("passo");
});

test("SQL executa consultas e mostra erros", async ({
  page,
  network,
  openNotebook,
}) => {
  serveSqlEngine(network);
  const query: Block = {
    id: "sql",
    title: "SQL",
    type: "sql",
    content:
      "create table people (name text, born integer);\ninsert into people values ('Ada', 1815), ('Alan', null);\nselect name, born from people order by name;",
  };
  const invalid: Block = {
    ...query,
    id: "sql-invalid",
    content: "select * from missing_table;",
  };
  await openNotebook(query, invalid);

  await blockOf(page, query).getByRole("button", { name: "Executar" }).click();
  await expect(blockOf(page, query).locator("th")).toHaveText(["name", "born"]);
  await expect(blockOf(page, query).locator("td")).toHaveText([
    "Ada",
    "1815",
    "Alan",
    "null",
  ]);

  await blockOf(page, invalid)
    .getByRole("button", { name: "Executar" })
    .click();
  await expect(blockOf(page, invalid)).toContainText(
    "no such table: missing_table",
  );
});

test("TSX executa um componente interativo", async ({
  page,
  network,
  openNotebook,
}) => {
  serveTsxDependencies(network);
  const component: Block = {
    id: "tsx",
    title: "Componente_0",
    type: "code",
    language: "typescript",
    content: `import { useState } from "react";
export default function App() {
  const [count, setCount] = useState<number>(0);
  return <button type="button" onClick={() => setCount(count + 1)}>cliques: {count}</button>;
}`,
  };
  await openNotebook(component);

  await blockOf(page, component)
    .getByRole("button", { name: "Executar" })
    .click();

  const button = page
    .frameLocator('iframe[title="TsxPreview"]')
    .getByRole("button");
  await expect(button).toHaveText("cliques: 0");
  await button.click();
  await expect(button).toHaveText("cliques: 1");
});

test("TSX mostra o erro do componente", async ({
  page,
  network,
  openNotebook,
}) => {
  serveTsxDependencies(network);
  const component: Block = {
    id: "tsx",
    title: "Componente_0",
    type: "code",
    language: "typescript",
    content: 'throw new Error("falhou de propósito");',
  };
  await openNotebook(component);

  await blockOf(page, component)
    .getByRole("button", { name: "Executar" })
    .click();

  await expect(
    page.frameLocator('iframe[title="TsxPreview"]').locator("#root"),
  ).toContainText("falhou de propósito");
});

test("desenho abre a cena salva e grava um elemento novo", async ({
  page,
  openNotebook,
}) => {
  const drawing: Block = {
    id: "drawing",
    title: "Excalidraw",
    type: "drawing",
    content: "",
    scene: {
      elements: {
        saved: {
          id: "saved",
          type: "rectangle",
          x: 0,
          y: 0,
          width: 120,
          height: 80,
          angle: 0,
          strokeColor: "#1e1e1e",
          backgroundColor: "#a5d8ff",
          fillStyle: "solid",
          strokeWidth: 2,
          strokeStyle: "solid",
          roughness: 0,
          opacity: 100,
          groupIds: [],
          frameId: null,
          index: "a0",
          roundness: null,
          seed: 1,
          version: 1,
          versionNonce: 1,
          isDeleted: false,
          boundElements: null,
          updated: 1,
          link: "https://example.test/pagina",
          locked: false,
        },
      },
    },
  };
  const notebook = await openNotebook(drawing);

  const canvas = blockOf(page, drawing).locator("canvas.interactive");
  await expect(canvas).toBeVisible();
  const box = await canvas.boundingBox();
  if (!box) throw new Error("the canvas has no size");

  const start = { x: box.x + box.width / 2, y: box.y + box.height * 0.6 };
  await page.mouse.click(start.x, start.y);
  await page.keyboard.press("r");
  await page.mouse.move(start.x, start.y);
  await page.mouse.down();
  await page.mouse.move(start.x + 120, start.y + 60, { steps: 8 });
  await page.mouse.up();

  await expect
    .poll(() =>
      Object.values(notebook.block("drawing")?.scene?.elements ?? {})
        .map((element) => element.type)
        .sort(),
    )
    .toEqual(["rectangle", "rectangle"]);
  expect(notebook.block("drawing")?.scene?.elements.saved).toMatchObject({
    backgroundColor: "#a5d8ff",
    link: "https://example.test/pagina",
    width: 120,
  });
});

test("bloco compilado envia o código e mostra o resultado", async ({
  page,
  api,
  openNotebook,
}) => {
  const program: Block = {
    id: "go",
    title: "main.go",
    type: "code",
    language: "go",
    content: "package main\n\nfunc main() {}\n",
  };
  api.on("POST", "/run/go", () => ({
    body: { status: "ok", errorCode: null, stdout: "olá do Go", stderr: "" },
  }));
  const notebook = await openNotebook(program);
  const block = blockOf(page, program);

  await block.getByRole("button", { name: "Executar" }).click();
  await expect(block.locator("pre")).toHaveText("olá do Go");
  expect(api.requestsTo("POST", "/run/go")[0]?.postDataJSON()).toEqual({
    code: program.content,
    notebookId: notebook.id,
  });

  api.on("POST", "/run/go", () => ({
    body: {
      status: "compile_error",
      errorCode: "COMPILE_ERROR",
      stdout: "",
      stderr: "undefined: x",
    },
  }));
  await block.getByRole("button", { name: "Executar" }).click();
  await expect(block.locator("pre")).toHaveText("undefined: x");
  await expect(block).toContainText("Falha");
});
