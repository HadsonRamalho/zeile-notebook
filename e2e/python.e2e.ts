import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import type { Page } from "@playwright/test";
import JSZip from "jszip";
import { PYODIDE_INTEGRITY } from "../lib/sandbox/python-protocol";
import type { Block } from "../types/block-types";
import { PYODIDE_URL, pyodideFile, servePyodide } from "./support/cdn";
import type { ExternalNetwork } from "./support/network";
import { blockOf, expect, test } from "./support/test";

function python(id: string, content: string): Block {
  return { id, title: id, type: "code", language: "python", content };
}

function run(page: Page, block: Block) {
  return blockOf(page, block).getByRole("button", { name: "Executar" }).click();
}

/** Adds a small pure Python package to the Pyodide distribution. */
async function serveSamplePackage(network: ExternalNetwork) {
  const wheel = new JSZip();
  wheel.file("sample.py", 'GREETING = "olá do pacote"\n');
  const info = "sample-1.0.dist-info";
  wheel.file(
    `${info}/METADATA`,
    "Metadata-Version: 2.1\nName: sample\nVersion: 1.0\n",
  );
  wheel.file(
    `${info}/WHEEL`,
    "Wheel-Version: 1.0\nGenerator: test\nRoot-Is-Purelib: true\nTag: py3-none-any\n",
  );
  wheel.file(`${info}/RECORD`, "");
  const body = await wheel.generateAsync({ type: "nodebuffer" });

  const lock = JSON.parse(
    await readFile(pyodideFile("pyodide-lock.json"), "utf8"),
  );
  lock.packages.sample = {
    ...lock.packages.pytz,
    name: "sample",
    version: "1.0",
    file_name: "sample-1.0-py3-none-any.whl",
    sha256: createHash("sha256").update(body).digest("hex"),
    imports: ["sample"],
    depends: [],
    unvendored_tests: false,
  };

  const lockFile = JSON.stringify(lock);
  network.serve(`${PYODIDE_URL}pyodide-lock.json`, async () => ({
    contentType: "application/json",
    body: lockFile,
  }));
  // The app only accepts the original file, so its hash changes along.
  const { "pyodide-lock.json": original } =
    Object.fromEntries(PYODIDE_INTEGRITY);
  await network.rewriteScripts(
    original ?? "",
    `sha384-${createHash("sha384").update(lockFile).digest("base64")}`,
  );
  network.serve(`${PYODIDE_URL}sample-1.0-py3-none-any.whl`, async () => ({
    contentType: "application/zip",
    body,
  }));
}

test.beforeEach(({ network }) => servePyodide(network));

test("Python mostra a saída, o último valor e o erro", async ({
  page,
  openNotebook,
}) => {
  const printed = python("printed", 'print("olá")\nprint("mundo")\n42');
  const value = python("value", "[n * n for n in range(4)]");
  const failure = python("failure", "1 / 0");
  await openNotebook(printed, value, failure);

  await run(page, printed);
  await expect(blockOf(page, printed).locator("pre")).toHaveText(
    "olá\nmundo\n",
    { useInnerText: true },
  );
  await expect(blockOf(page, printed)).toContainText("Sucesso");

  await run(page, value);
  await expect(blockOf(page, value).locator("pre")).toHaveText("[0, 1, 4, 9]");

  await run(page, failure);
  await expect(blockOf(page, failure).locator("pre")).toContainText(
    "Erro: Traceback (most recent call last)",
  );
  await expect(blockOf(page, failure).locator("pre")).toContainText(
    "ZeroDivisionError: division by zero",
  );
  await expect(blockOf(page, failure)).toContainText("Falha");
});

test("blocos Python do mesmo caderno compartilham variáveis", async ({
  page,
  openNotebook,
}) => {
  const define = python("define", "total = 40\ndef soma(n): return total + n");
  const use = python("use", "print(soma(2))");
  await openNotebook(define, use);

  await run(page, define);
  await expect(blockOf(page, define)).toContainText("Sucesso");
  await run(page, use);
  await expect(blockOf(page, use).locator("pre")).toHaveText("42\n");
});

test("Python instala o pacote que o código importa", async ({
  page,
  network,
  openNotebook,
}) => {
  await serveSamplePackage(network);
  const block = python("package", "import sample\nprint(sample.GREETING)");
  await openNotebook(block);

  await run(page, block);
  await expect(blockOf(page, block).locator("pre")).toHaveText(
    "olá do pacote\n",
  );
});

test("a saída do Python alimenta um gráfico", async ({
  page,
  openNotebook,
}) => {
  const source = python(
    "source",
    'import json\nprint(json.dumps([{"mes": "Jan", "vendas": 12}, {"mes": "Fev", "vendas": 19}]))',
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

test("os blocos Python da documentação funcionam juntos", async ({ page }) => {
  await page.goto("/pt-br/docs");
  const examples = page
    .locator("div.shadow-2xl")
    .filter({ has: page.locator('.cm-content[data-language="python"]') });
  await expect(examples).toHaveCount(2);

  const write = async (index: number, code: string) => {
    await examples.nth(index).locator(".cm-content").click();
    await page.keyboard.press("ControlOrMeta+A");
    await page.keyboard.insertText(code);
    await examples.nth(index).getByRole("button", { name: "Executar" }).click();
  };

  await write(0, 'def ola(): print("Olá! Essa mensagem veio de outro bloco")');
  await expect(examples.nth(0)).toContainText("Sucesso");
  await write(1, "ola()");
  await expect(examples.nth(1).locator("pre")).toHaveText(
    "Olá! Essa mensagem veio de outro bloco\n",
  );
});
