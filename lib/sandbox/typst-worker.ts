import { appFileUrl } from "./app-file";
import { serveTasks } from "./worker-tasks";

interface TypstSnippet {
  svg: (o: { mainContent: string }) => Promise<string>;
  pdf: (o: { mainContent: string }) => Promise<Uint8Array | undefined>;
  addSource: (path: string, content: string) => Promise<void>;
  setCompilerInitOptions: (options: {
    getModule: () => Promise<Response>;
  }) => void;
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

// At 28 MB, the only part of Typst that does not ship with the app.
const TYPST_COMPILER_URL =
  "https://cdn.jsdelivr.net/npm/@myriaddreamin/typst-ts-web-compiler@0.7.0/pkg/typst_ts_web_compiler_bg.wasm";
const TYPST_COMPILER_INTEGRITY =
  "sha384-YB32Rpk4pOvEGytOZweRBgdbuwNueLVpzJUQojjit/A8AveMWxDW8eT9ROz98jDo";

async function loadTypst(): Promise<TypstSnippet> {
  const bundleUrl = appFileUrl(
    new URL(
      "@myriaddreamin/typst.ts/dist/esm/contrib/all-in-one-lite.bundle.js",
      import.meta.url,
    ),
  );
  const rendererUrl = appFileUrl(
    new URL(
      "@myriaddreamin/typst-ts-renderer/pkg/typst_ts_renderer_bg.wasm",
      import.meta.url,
    ),
  );

  // The bundle publishes itself on `window` while it loads.
  Object.assign(self, { window: self });
  const { $typst } = (await import(
    /* turbopackIgnore: true */ /* webpackIgnore: true */ bundleUrl
  )) as { $typst: TypstSnippet };
  Reflect.deleteProperty(self, "window");

  $typst.setCompilerInitOptions({
    getModule: () =>
      fetch(TYPST_COMPILER_URL, { integrity: TYPST_COMPILER_INTEGRITY }),
  });
  $typst.setRendererInitOptions({ getModule: () => rendererUrl });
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
