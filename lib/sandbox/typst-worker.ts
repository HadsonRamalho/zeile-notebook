import { serveTasks } from "./worker-tasks";

interface TypstSnippet {
  svg: (o: { mainContent: string }) => Promise<string>;
  pdf: (o: { mainContent: string }) => Promise<Uint8Array | undefined>;
  addSource: (path: string, content: string) => Promise<void>;
  setCompilerInitOptions: (options: { getModule: () => string }) => void;
  setRendererInitOptions: (options: { getModule: () => string }) => void;
  getCompiler: () => Promise<unknown>;
  getRenderer: () => Promise<unknown>;
}

export interface TypstResults {
  /** `null`: too large for the page to show. */
  svg: string | null;
  pdf: Uint8Array<ArrayBuffer>;
}

export interface TypstTask {
  format: keyof TypstResults;
  content: string;
  /** Files the document can import, by path. */
  sources: Record<string, string>;
}

const MAX_SVG_LENGTH = 32 * 1024 * 1024;

const TYPST_VERSION = "0.7.0";

const TYPST_BUNDLE_URL = `https://cdn.jsdelivr.net/npm/@myriaddreamin/typst.ts@${TYPST_VERSION}/dist/esm/contrib/all-in-one-lite.bundle.js`;

const TYPST_COMPILER_WASM_URL = `https://cdn.jsdelivr.net/npm/@myriaddreamin/typst-ts-web-compiler@${TYPST_VERSION}/pkg/typst_ts_web_compiler_bg.wasm`;

const TYPST_RENDERER_WASM_URL = `https://cdn.jsdelivr.net/npm/@myriaddreamin/typst-ts-renderer@${TYPST_VERSION}/pkg/typst_ts_renderer_bg.wasm`;

// dynamic import() via Function keeps the bundler from trying to resolve the
// CDN URL at build time — the package is only fetched when a Typst block exists.
const dynamicImport = new Function("specifier", "return import(specifier)") as (
  specifier: string,
) => Promise<{ $typst: TypstSnippet }>;

async function loadTypst(): Promise<TypstSnippet> {
  // The bundle publishes itself on `window` while it loads.
  Object.assign(self, { window: self });
  const { $typst } = await dynamicImport(TYPST_BUNDLE_URL);
  Reflect.deleteProperty(self, "window");

  $typst.setCompilerInitOptions({ getModule: () => TYPST_COMPILER_WASM_URL });
  $typst.setRendererInitOptions({ getModule: () => TYPST_RENDERER_WASM_URL });
  await Promise.all([$typst.getCompiler(), $typst.getRenderer()]);
  return $typst;
}

serveTasks<TypstTask, TypstResults[keyof TypstResults]>(async () => {
  const typst = await loadTypst();
  const added = new Map<string, string>();

  return async ({ format, content, sources }) => {
    for (const [path, source] of Object.entries(sources)) {
      if (added.get(path) === source) continue;
      await typst.addSource(path, source);
      added.set(path, source);
    }

    if (format === "svg") {
      const svg = await typst.svg({ mainContent: content });
      return svg.length > MAX_SVG_LENGTH ? null : svg;
    }
    const pdf = await typst.pdf({ mainContent: content });
    if (!pdf) throw new Error();
    return new Uint8Array(pdf);
  };
});
