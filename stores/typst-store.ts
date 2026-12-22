import {
  InterruptibleWorker,
  type WorkerRun,
} from "@/lib/sandbox/interruptible-worker";
import type { TypstResults, TypstTask } from "@/lib/sandbox/typst-worker";

type SourceMap = Record<string, string>;

const sources: SourceMap = {};
const sourceListeners = new Set<() => void>();

// Typst has no access to JavaScript, so an ordinary worker is enough: it is
// there to keep the page responsive and to make a compilation stoppable.
const compiler = new InterruptibleWorker<
  TypstTask,
  TypstResults[keyof TypstResults]
>(() => new Worker(new URL("../lib/sandbox/typst-worker.ts", import.meta.url)));

export function compileTypst<Format extends keyof TypstResults>(
  format: Format,
  content: string,
): WorkerRun<TypstResults[Format]> {
  return compiler.run({ format, content, sources }) as WorkerRun<
    TypstResults[Format]
  >;
}

export function typstSourcePath(name: string): string {
  const slug =
    name
      .trim()
      .replace(/[^a-zA-Z0-9._-]+/g, "-")
      .replace(/^-+|-+$/g, "") || "src";
  const withExt = slug.endsWith(".typ") ? slug : `${slug}.typ`;
  return `/templates/${withExt}`;
}

/** Makes the files importable by every Typst block, and returns their paths. */
export function registerTypstSources(namedSources: SourceMap): string[] {
  const paths = Object.entries(namedSources).map(([name, content]) => {
    const path = typstSourcePath(name);
    sources[path] = content;
    return path;
  });
  for (const listener of sourceListeners) listener();
  return [...new Set(paths)];
}

export function subscribeTypstSources(callback: () => void): () => void {
  sourceListeners.add(callback);
  return () => {
    sourceListeners.delete(callback);
  };
}
