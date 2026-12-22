import { createRequire } from "node:module";
import { build } from "esbuild";
import type { ExternalNetwork } from "./network";

const packages = createRequire(`${process.cwd()}/package.json`);

/** Bundles code of the repository, or of a package, for the browser. */
export async function moduleFor(contents: string) {
  const { outputFiles } = await build({
    stdin: { contents, resolveDir: process.cwd() },
    bundle: true,
    write: false,
    format: "esm",
    platform: "browser",
    define: { "process.env.NODE_ENV": '"production"' },
  });

  return {
    contentType: "text/javascript",
    body: Buffer.from(outputFiles[0]?.contents ?? []),
  };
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

export const TYPST_COMPILER_URL =
  "https://cdn.jsdelivr.net/npm/@myriaddreamin/typst-ts-web-compiler@0.7.0/pkg/typst_ts_web_compiler_bg.wasm";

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

/** The compiler. Its fonts are not on npm, so a font from KaTeX replaces them. */
export function serveTypst(network: ExternalNetwork) {
  network.serveFile(
    TYPST_COMPILER_URL,
    packages.resolve(
      "@myriaddreamin/typst-ts-web-compiler/pkg/typst_ts_web_compiler_bg.wasm",
    ),
    "application/wasm",
  );
  for (const font of TYPST_FONTS) {
    network.serveFile(
      `https://cdn.jsdelivr.net/gh/typst/typst-assets@v0.13.1/files/fonts/${font}`,
      packages.resolve("katex/dist/fonts/KaTeX_Main-Regular.ttf"),
      "font/ttf",
    );
  }
}
