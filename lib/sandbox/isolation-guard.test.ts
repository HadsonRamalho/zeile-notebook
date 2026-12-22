import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";

const ROOT = join(import.meta.dirname, "../..");
const SOURCES = [
  "app",
  "components",
  "content",
  "context",
  "domain",
  "features",
  "hooks",
  "lib",
  "public",
  "stores",
];

const files = SOURCES.flatMap((directory) =>
  readdirSync(join(ROOT, directory), { recursive: true, withFileTypes: true })
    .filter((entry) => entry.isFile())
    .map((entry) => relative(ROOT, join(entry.parentPath, entry.name)))
    .filter(
      (path) =>
        /\.(tsx?|jsx?|mjs|mdx?|html)$/.test(path) && !path.includes(".test."),
    ),
).map((path) => ({ path, text: readFileSync(join(ROOT, path), "utf8") }));

function filesWith(pattern: RegExp) {
  return files.filter(({ text }) => pattern.test(text)).map(({ path }) => path);
}

describe("isolamento do código executado no navegador", () => {
  it("lê os arquivos do app", () => {
    expect(filesWith(/sandbox="allow-scripts"/)).toContain(
      "features/notebook/components/blocks/tsx/tsx-editor.tsx",
    );
  });

  it("nenhum iframe recebe a origem do app", () => {
    // The comment that explains the rule is the only place that names it.
    const named = files
      .map(({ path, text }) => ({
        path,
        text: text.replace(/^\s*(\/\/|\/?\*).*$/gm, ""),
      }))
      .filter(({ text }) => /allow-same-origin/.test(text));
    expect(named.map(({ path }) => path)).toEqual([]);
  });

  it("só o worker isolado carrega o Pyodide", () => {
    expect(filesWith(/loadPyodide|from "pyodide|import\("pyodide/)).toEqual([
      "lib/sandbox/python-frame.ts",
    ]);
    expect(filesWith(/cdn\.jsdelivr\.net\/pyodide/)).toEqual([
      "lib/sandbox/python-protocol.ts",
    ]);
    expect(filesWith(/openPythonFrame\(|PYTHON_WORKER_SOURCE\b/)).toEqual([
      "lib/sandbox/python-frame.ts",
    ]);
  });

  it("só os workers carregam o SQL e o Typst", () => {
    expect(
      filesWith(/^import (?!type\b).*"sql\.js"|import\("sql\.js/m),
    ).toEqual(["lib/sandbox/sql-worker.ts"]);
    expect(filesWith(/@myriaddreamin\/typst/)).toEqual([
      "lib/sandbox/typst-worker.ts",
    ]);
  });

  it("o motor SQL é da versão instalada", () => {
    const { version } = JSON.parse(
      readFileSync(join(ROOT, "node_modules/sql.js/package.json"), "utf8"),
    ) as { version: string };
    const worker = readFileSync(
      join(ROOT, "lib/sandbox/sql-worker.ts"),
      "utf8",
    );
    expect(worker).toContain(`/sql.js@${version}/dist/sql-wasm.wasm`);
    expect(filesWith(/sql\.js\.org/)).toEqual([]);
  });

  it("todo pacote do unpkg tem versão exata", () => {
    const withoutVersion =
      /unpkg\.com\/(?!(?:@[\w.-]+\/)?[\w.-]+@\d+\.\d+\.\d+\/)/;
    expect(filesWith(withoutVersion)).toEqual([]);
  });
});
