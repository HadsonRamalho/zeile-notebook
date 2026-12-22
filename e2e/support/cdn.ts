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

/** Bundles code of the repository, or of a package, for the browser. */
export async function moduleFor(contents: string, plugins: Plugin[] = []) {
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
    "https://cdn.jsdelivr.net/npm/sql.js@1.14.1/dist/sql-wasm.wasm",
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

const TYPST_VERSION = "0.7.0";

const TYPST_FILES = {
  "typst.ts": "dist/esm/contrib/all-in-one-lite.bundle.js",
  "typst-ts-web-compiler": "pkg/typst_ts_web_compiler_bg.wasm",
  "typst-ts-renderer": "pkg/typst_ts_renderer_bg.wasm",
};

const TYPST_FONTS = [
  "DejaVuSansMono-Bold.ttf",
  "DejaVuSansMono-BoldOblique.ttf",
  "DejaVuSansMono-Oblique.ttf",
  "DejaVuSansMono.ttf",
  "LibertinusSerif-Bold.otf",
  "LibertinusSerif-BoldItalic.otf",
  "LibertinusSerif-Italic.otf",
  "LibertinusSerif-Regular.otf",
  "LibertinusSerif-Semibold.otf",
  "LibertinusSerif-SemiboldItalic.otf",
  "NewCM10-Bold.otf",
  "NewCM10-BoldItalic.otf",
  "NewCM10-Italic.otf",
  "NewCM10-Regular.otf",
  "NewCMMath-Bold.otf",
  "NewCMMath-Book.otf",
  "NewCMMath-Regular.otf",
];

export const TYPST_COMPILER_URL = `https://cdn.jsdelivr.net/npm/@myriaddreamin/typst-ts-web-compiler@${TYPST_VERSION}/${TYPST_FILES["typst-ts-web-compiler"]}`;

/** Typst itself. Its fonts are not on npm, so a font from KaTeX replaces them. */
export function serveTypst(network: ExternalNetwork) {
  for (const [name, path] of Object.entries(TYPST_FILES)) {
    network.serveFile(
      `https://cdn.jsdelivr.net/npm/@myriaddreamin/${name}@${TYPST_VERSION}/${path}`,
      packages.resolve(`@myriaddreamin/${name}/${path}`),
      path.endsWith(".wasm") ? "application/wasm" : "text/javascript",
    );
  }
  for (const font of TYPST_FONTS) {
    network.serveFile(
      `https://cdn.jsdelivr.net/gh/typst/typst-assets@v0.13.1/files/fonts/${font}`,
      packages.resolve("katex/dist/fonts/KaTeX_Main-Regular.ttf"),
      "font/ttf",
    );
  }
}
