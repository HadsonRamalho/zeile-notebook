import { readFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { build, type Plugin } from "esbuild";
import type { ExternalNetwork } from "./network";

const packages = createRequire(`${process.cwd()}/package.json`);

/**
 * The app compiles TSX with Babel from a CDN. The tests answer with the
 * TypeScript compiler already in the repository behind the same `transform`
 * call, so no extra dependency is needed to exercise the block.
 */
async function babelStandIn() {
  const compiler = await readFile(
    packages.resolve("typescript/lib/typescript.js"),
    "utf8",
  );

  return {
    contentType: "text/javascript",
    body: `${compiler}
window.Babel = {
  transform(code, { filename }) {
    const { outputText, diagnostics } = ts.transpileModule(code, {
      fileName: filename,
      reportDiagnostics: true,
      compilerOptions: {
        jsx: ts.JsxEmit.React,
        module: ts.ModuleKind.CommonJS,
        target: ts.ScriptTarget.ES2022,
        esModuleInterop: true,
      },
    });
    if (diagnostics.length > 0) {
      throw new SyntaxError(
        ts.flattenDiagnosticMessageText(diagnostics[0].messageText, "\\n"),
      );
    }
    return { code: outputText };
  },
};`,
  };
}

/** Makes `react-dom` use the instance the page already loaded as `react`. */
const sharedReact: Plugin = {
  name: "shared-react",
  setup({ onResolve, onLoad }) {
    onResolve({ filter: /^react$/ }, () => ({
      path: "react",
      namespace: "shared-react",
    }));
    onLoad({ filter: /.*/, namespace: "shared-react" }, () => ({
      contents: "module.exports = globalThis.__react;",
    }));
  },
};

async function moduleFor(contents: string, plugins: Plugin[] = []) {
  const { outputFiles } = await build({
    stdin: { contents, resolveDir: process.cwd() },
    bundle: true,
    write: false,
    format: "esm",
    platform: "browser",
    define: { "process.env.NODE_ENV": '"production"' },
    plugins,
  });

  return {
    contentType: "text/javascript",
    body: Buffer.from(outputFiles[0]?.contents ?? []),
  };
}

export function serveTsxDependencies(network: ExternalNetwork) {
  network.serve(
    "https://unpkg.com/@babel/standalone/babel.min.js",
    babelStandIn,
  );
  network.serve("https://esm.sh/react@18", () =>
    moduleFor(
      'import React from "react"; globalThis.__react = React; export default React;',
    ),
  );
  network.serve("https://esm.sh/react-dom@18/client", () =>
    moduleFor(
      'import ReactDOM from "react-dom/client"; export default ReactDOM;',
      [sharedReact],
    ),
  );
}

export function serveSqlEngine(network: ExternalNetwork) {
  network.serveFile(
    "https://sql.js.org/dist/sql-wasm.wasm",
    packages.resolve("sql.js/dist/sql-wasm.wasm"),
    "application/wasm",
  );
}

const PYODIDE_FILES = {
  "pyodide.js": "text/javascript",
  "pyodide.asm.js": "text/javascript",
  "pyodide.asm.wasm": "application/wasm",
  "pyodide-lock.json": "application/json",
  "python_stdlib.zip": "application/zip",
};

export const PYODIDE_URL = "https://cdn.jsdelivr.net/pyodide/v0.25.0/full/";

export function pyodideFile(name: keyof typeof PYODIDE_FILES) {
  return packages.resolve(`pyodide/${name}`);
}

/** Python itself. Packages such as numpy are not part of the npm package. */
export function servePyodide(network: ExternalNetwork) {
  for (const [name, contentType] of Object.entries(PYODIDE_FILES)) {
    network.serveFile(
      `${PYODIDE_URL}${name}`,
      pyodideFile(name as keyof typeof PYODIDE_FILES),
      contentType,
    );
  }
}
