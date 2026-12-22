import {
  catchError,
  catchErrorSync,
  err,
  ok,
  type Result,
} from "@catcherjs/core";
import { ApiClientError } from "@/lib/api/base";
import type { Block } from "@/types/block-types";
import { appFileUrl } from "./app-file";

interface BabelGlobal {
  transform: (
    code: string,
    options: { filename: string; presets: string[]; plugins: unknown[][] },
  ) => { code: string };
}

interface AmdWindow extends Window {
  Babel?: BabelGlobal;
  define?: unknown;
  require?: unknown;
}

interface TsxRuntime {
  babel: BabelGlobal;
  /** Source of the scripts that define `React` and `ReactDOM`. */
  react: string[];
}

let runtime: TsxRuntime | null = null;
let loading: Promise<Result<void, unknown>> | null = null;

function loadBabel(): Promise<BabelGlobal> {
  const global = window as AmdWindow;
  // Babel registers itself with a module loader instead of the page if it finds one.
  const { define, require } = global;
  global.define = undefined;
  global.require = undefined;

  return new Promise<BabelGlobal>((resolve, reject) => {
    const script = document.createElement("script");
    // Babel 8 writes JSX in a form that the preview cannot load.
    script.src = appFileUrl(
      new URL("@babel/standalone/babel.min.js", import.meta.url),
    );
    script.onload = () =>
      global.Babel ? resolve(global.Babel) : reject(new Error("Babel"));
    script.onerror = () => reject(new Error("Babel"));
    document.body.append(script);
  }).finally(() => {
    global.define = define;
    global.require = require;
  });
}

/**
 * The page downloads React because the frame has an opaque origin: neither the
 * service worker nor the browser's cache would answer it. The package does not
 * export these files, hence the path.
 */
function loadReact(): Promise<string[]> {
  const files = [
    new URL(
      "../../node_modules/react-18/umd/react.production.min.js",
      import.meta.url,
    ),
    new URL(
      "../../node_modules/react-dom-18/umd/react-dom.production.min.js",
      import.meta.url,
    ),
  ];
  return Promise.all(
    files.map(async (file) => {
      const response = await fetch(appFileUrl(file));
      if (!response.ok) throw new Error(`React: ${response.status}`);
      return response.text();
    }),
  );
}

/** Downloads what `runTsxInSandbox` needs, once per page. A failure can be retried. */
export function loadTsxRuntime(): Promise<Result<void, unknown>> {
  loading ??= catchError(
    Promise.all([loadBabel(), loadReact()]).then(([babel, react]) => {
      runtime = { babel, react };
    }),
  ).then((result) => {
    if (result.isErr()) loading = null;
    return result;
  });
  return loading;
}

function inlineScript(source: string): string {
  return `<script>${source.replace(/<\/(?=script)/gi, "<\\/")}</script>`;
}

function inlineJson(value: unknown): string {
  return JSON.stringify(value).replaceAll("<", "\\u003c");
}

export function runTsxInSandbox(
  block: Block,
  pageBlocks: Block[],
): Result<string | null, ApiClientError | Error> {
  if (typeof window === "undefined") {
    console.error("Window is not defined");
    return ok(null);
  }

  if (!runtime) {
    return err(
      new ApiClientError(
        "O Babel ainda está sendo carregado, aguarde alguns instantes.",
        "BABEL_NOT_READY",
      ),
    );
  }

  const { babel, react } = runtime;
  const transpileResult = catchErrorSync(() => {
    const modulesData = pageBlocks
      .filter(
        (b) =>
          b.type === "code" && b.id !== block.id && b.language === "typescript",
      )
      .reduce(
        (acc, b) => {
          const name = `./${b.title.replace(/[^a-zA-Z0-9]/g, "_")}`;
          const { code: transpilado } = babel.transform(b.content, {
            filename: "module.tsx",
            presets: ["react", "typescript"],
            plugins: [["transform-modules-commonjs"]],
          });
          acc[name] = transpilado;
          return acc;
        },
        {} as Record<string, string>,
      );

    const { code: mainCodeTranspiled } = babel.transform(block.content, {
      filename: "App.tsx",
      presets: ["react", "typescript"],
      plugins: [["transform-modules-commonjs"]],
    });

    return { modulesData, mainCodeTranspiled };
  });

  if (transpileResult.isErr()) return err(transpileResult.error);
  const { modulesData, mainCodeTranspiled } = transpileResult.data;

  const iframeHtml = `
      <!DOCTYPE html>
      <html>
        <head>
          <meta charset="UTF-8">
          ${react.map(inlineScript).join("\n")}
        </head>
        <body style="margin:0; background: #1a1a1a; color: white; font-family: sans-serif;">
          <div id="root"></div>
          <script type="module">
            const { React, ReactDOM } = window;
            Object.defineProperty(window, 'parent', { get: () => undefined });

            const virtualFS = ${inlineJson(modulesData)};
            const mainCode = ${inlineJson(mainCodeTranspiled)};
            const cache = {};

            function require(path) {
              if (path === "react") return React;
              if (cache[path]) return cache[path].exports;
              const code = virtualFS[path];
              if (!code) throw new Error("Módulo não encontrado: " + path);
              const module = { exports: {} };
              cache[path] = module;
              new Function("exports", "module", "require", "React", code)(module.exports, module, require, React);
              return module.exports;
            }

            try {
              const mainModule = { exports: {} };
              new Function("exports", "module", "require", "React", mainCode)(mainModule.exports, mainModule, require, React);

              const Component = mainModule.exports.default || mainModule.exports.App || window.App;

              if (Component) {
                const root = ReactDOM.createRoot(document.getElementById("root"));
                root.render(React.createElement(Component));
              } else {
                throw new Error("Componente App não encontrado. Verifique se usou 'export default' ou 'function App'");
              }
            } catch (e) {
              document.getElementById("root").innerHTML = "<div style='color:#ff5555; padding:20px; font-family:monospace;'><b>Erro de Execução:</b><br/>" + e.message + "</div>";
            }
          </script>
        </body>
      </html>
    `;
  const blob = new Blob([iframeHtml], { type: "text/html" });
  return ok(URL.createObjectURL(blob));
}
