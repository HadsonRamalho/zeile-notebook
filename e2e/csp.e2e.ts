import { readFile } from "node:fs/promises";
import type { Page } from "@playwright/test";
import type { Block } from "../types/block-types";
import {
  PYODIDE_URL,
  pyodideFile,
  servePyodide,
  serveTypst,
  TYPST_COMPILER_URL,
} from "./support/cdn";
import { blockOf, expect, test } from "./support/test";

const POLICY = "content-security-policy-report-only";

function run(page: Page, block: Block) {
  return blockOf(page, block).getByRole("button", { name: "Executar" }).click();
}

const component: Block = {
  id: "tsx",
  title: "Componente_0",
  type: "code",
  language: "typescript",
  content: `import { useState, version } from "react";
import { Label } from "./Componente_1";
export default function App() {
  const [count, setCount] = useState<number>(0);
  return <button type="button" onClick={() => setCount(count + 1)}><Label text={version} />: {count}</button>;
}`,
};

const imported: Block = {
  ...component,
  id: "tsx-imported",
  title: "Componente_1",
  content: `import React from "react";
export const Label = ({ text }: { text: string }) => <b>React {text}</b>;`,
};

test("toda resposta leva a política, só em modo de relatório", async ({
  page,
  request,
}) => {
  const scripts: string[] = [];
  page.on("request", (sent) => {
    if (sent.resourceType() === "script") scripts.push(sent.url());
  });
  await page.goto("/pt-br/login");
  const script = scripts.find((url) => url.includes("/_next/static/"));

  // A worker follows the policy sent with its own script.
  for (const path of ["/pt-br/login", "/pt-br/p/exemplo", script ?? ""]) {
    const headers = (await request.get(path)).headers();
    expect(headers[POLICY]).toContain("default-src 'self'");
    expect(headers["content-security-policy"]).toBeUndefined();
    expect(headers["x-content-type-options"]).toBe("nosniff");
    expect(headers["x-frame-options"]).toBe("SAMEORIGIN");
    expect(headers["referrer-policy"]).toBe("strict-origin-when-cross-origin");
  }

  // The service worker repeats requests to any host.
  const serviceWorker = (await request.get("/sw.js")).headers();
  expect(serviceWorker["x-content-type-options"]).toBe("nosniff");
  expect(serviceWorker[POLICY]).toBeUndefined();
});

test("a política acusa um endereço desconhecido na página, no Worker e no iframe", async ({
  page,
  policy,
  browserName,
}) => {
  const origin = "https://unknown.test";
  // Playwright does not intercept the reports Firefox sends, the only trace of
  // what a worker does.
  const seen = ["frame", "page"];
  if (browserName === "chromium") seen.push("frame-worker", "worker");
  policy.expect(origin);
  await page.goto("/pt-br/login");

  await page.evaluate((target) => {
    const ask = (from: string) => `fetch("${target}/${from}").catch(() => {});`;
    const worker = (from: string) =>
      `new Worker(URL.createObjectURL(new Blob([${JSON.stringify(ask(from))}])));`;

    for (const code of [ask("page"), worker("worker")]) {
      const script = document.createElement("script");
      script.textContent = code;
      document.body.append(script);
    }
    const frame = document.createElement("iframe");
    frame.setAttribute("sandbox", "allow-scripts");
    frame.srcdoc = `<script>${ask("frame")}${worker("frame-worker")}</script>`;
    document.body.append(frame);
  }, origin);

  await expect
    .poll(() => policy.all().sort())
    .toEqual(seen.map((from) => `connect-src ${origin}/${from}`).sort());
});

test("SQL e TSX rodam só com arquivos do próprio app", async ({
  page,
  network,
  openNotebook,
}) => {
  const query: Block = {
    id: "sql",
    title: "SQL",
    type: "sql",
    content: "select 40 + 2 as answer;",
  };
  await openNotebook(query, component, imported);

  await run(page, query);
  await expect(blockOf(page, query).locator("td")).toHaveText(["42"]);

  await run(page, component);
  const button = page
    .frameLocator('iframe[title="TsxPreview"]')
    .getByRole("button");
  await expect(button).toHaveText("React 18.3.1: 0");
  await button.click();
  await expect(button).toHaveText("React 18.3.1: 1");

  // The preview of the other TSX mode is a page of its own.
  expect(
    network.blocked.filter(
      (url) => !new URL(url).hostname.endsWith(".codesandbox.io"),
    ),
  ).toEqual([]);
});

test("TSX no modo Sandpack abre a página de prévia", async ({
  page,
  openNotebook,
}) => {
  await openNotebook(component);
  const block = blockOf(page, component);

  await block.getByRole("button", { name: "Modo Nativo" }).click();
  await page.getByRole("option", { name: "Modo Sandpack" }).click();

  await expect(block.locator('iframe[src*=".codesandbox.io"]')).toBeAttached();
});

for (const path of [
  "",
  "/docs",
  "/explore",
  "/login",
  "/signup",
  "/p/exemplo",
]) {
  test(`a página ${path || "inicial"} respeita a política`, async ({
    page,
  }) => {
    await page.goto(`/pt-br${path}`);
    await page.waitForLoadState("load");
    // Violations of what loads after the first render.
    await page.waitForTimeout(1000);
  });
}

test("o Python não usa um arquivo diferente do esperado", async ({
  page,
  network,
  openNotebook,
}) => {
  servePyodide(network);
  const original = await readFile(pyodideFile("pyodide.asm.js"), "utf8");
  network.serve(`${PYODIDE_URL}pyodide.asm.js`, async () => ({
    contentType: "text/javascript",
    body: `${original}\n// changed`,
  }));
  const block: Block = {
    id: "python",
    title: "main.py",
    type: "code",
    language: "python",
    content: 'print("rodou")',
  };
  await openNotebook(block);

  await run(page, block);
  await expect(blockOf(page, block)).toContainText(
    "Não foi possível carregar o Python",
  );
});

test("o Typst não usa um arquivo diferente do esperado", async ({
  page,
  network,
  openNotebook,
}) => {
  serveTypst(network);
  // An empty custom section: still a valid module with the same behaviour.
  const original = await network.bodyOf(TYPST_COMPILER_URL);
  network.serve(TYPST_COMPILER_URL, async () => ({
    contentType: "application/wasm",
    body: Buffer.concat([original, Buffer.from([0, 1, 0])]),
  }));
  const block: Block = {
    id: "typst",
    title: "Typst",
    type: "typst",
    content: "apareceu",
  };
  await openNotebook(block);

  await expect(blockOf(page, block)).toContainText(
    "Não foi possível carregar o Typst",
  );
});
