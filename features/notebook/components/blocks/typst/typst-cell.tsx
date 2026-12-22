"use client";

import { catchError } from "@catcherjs/core";
import { Download, FileImage, Maximize2, Minimize2 } from "lucide-react";
import { useTranslations } from "next-intl";
import { useCallback, useEffect, useRef, useState } from "react";
import { useIsSlow } from "@/features/notebook/hooks/use-is-slow";
import {
  WORKER_TIME_LIMIT_MS,
  type WorkerOutcome,
  type WorkerRun,
} from "@/lib/sandbox/interruptible-worker";
import { typstPageToPng } from "@/lib/sandbox/typst-svg";
import { cn } from "@/lib/utils";
import { compileTypst, subscribeTypstSources } from "@/stores/typst-store";
import type { Block, BlockMetadata } from "@/types/block-types";
import { BlockEditor } from "../block-editor";
import { RunButton } from "../default/run-button";
import { TypstPreview } from "./typst-preview";
import { TypstTemplateControls } from "./typst-template-controls";

export const defaultTypstContent =
  "= Documento Typst\n\nEste é um documento *Typst* renderizado direto no navegador.";

type Interruption = Exclude<
  WorkerOutcome<unknown>["kind"],
  "success" | "error"
>;

const INTERRUPTION_KEYS: Record<Interruption, string> = {
  timeout: "timed_out",
  stopped: "stopped",
  crashed: "crashed",
  unavailable: "unavailable",
};

interface TypstCellProps {
  content: string;
  onChange: (content: string) => void;
  canWrite: boolean;
  block?: Block;
  notebookId?: string | undefined;
  pageBlocks?: Block[];
  updateBlockMetadata?: (id: string, metadata: BlockMetadata) => void;
}

function downloadBlob(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob);
  const anchor = document.createElement("a");
  anchor.href = url;
  anchor.download = filename;
  anchor.click();
  URL.revokeObjectURL(url);
}

export function TypstCell({
  content,
  onChange,
  canWrite,
  block,
  notebookId,
  pageBlocks,
  updateBlockMetadata,
}: TypstCellProps) {
  const t = useTranslations("typst");
  const [fullscreen, setFullscreen] = useState(false);
  const [svg, setSvg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState("");
  const [canRetry, setCanRetry] = useState(false);
  const [isCompiling, setIsCompiling] = useState(false);
  const isSlow = useIsSlow(isCompiling);
  const [isExportingPdf, setIsExportingPdf] = useState(false);
  const [isExportingPng, setIsExportingPng] = useState(false);
  const previewRef = useRef<WorkerRun<string | null> | null>(null);
  const activeRuns = useRef(new Set<WorkerRun<unknown>>());

  const follow = useCallback(
    async <Value,>(run: WorkerRun<Value>): Promise<WorkerOutcome<Value>> => {
      activeRuns.current.add(run);
      setIsCompiling(true);
      const outcome = await run.outcome;
      activeRuns.current.delete(run);
      setIsCompiling(activeRuns.current.size > 0);
      return outcome;
    },
    [],
  );

  const describeInterruption = useCallback(
    (kind: Interruption) =>
      t(INTERRUPTION_KEYS[kind], { seconds: WORKER_TIME_LIMIT_MS / 1000 }),
    [t],
  );

  const renderPreview = useCallback(async () => {
    previewRef.current?.abandon();
    const run = compileTypst("svg", content);
    previewRef.current = run;
    const outcome = await follow(run);
    if (previewRef.current !== run) return;

    previewRef.current = null;
    setCanRetry(false);
    setNotice("");
    if (outcome.kind === "success") {
      setSvg(outcome.value);
      setError(outcome.value === null ? t("too_large") : null);
    } else if (outcome.kind === "error") {
      setError(outcome.message || t("render_failed"));
    } else {
      setCanRetry(true);
      setNotice(describeInterruption(outcome.kind));
    }
  }, [content, follow, describeInterruption, t]);

  useEffect(() => {
    const timer = setTimeout(renderPreview, 300);
    return () => clearTimeout(timer);
  }, [renderPreview]);

  useEffect(() => subscribeTypstSources(renderPreview), [renderPreview]);

  useEffect(
    () => () => {
      previewRef.current?.abandon();
      previewRef.current = null;
    },
    [],
  );

  const handleExportPdf = async () => {
    setIsExportingPdf(true);
    setNotice("");
    const outcome = await follow(compileTypst("pdf", content));
    if (outcome.kind === "success") {
      downloadBlob(
        new Blob([outcome.value], { type: "application/pdf" }),
        "documento.pdf",
      );
    } else {
      setNotice(
        outcome.kind === "error"
          ? outcome.message || t("pdf_failed")
          : describeInterruption(outcome.kind),
      );
    }
    setIsExportingPdf(false);
  };

  const handleExportPng = async () => {
    setIsExportingPng(true);
    setNotice("");
    const outcome = await follow(compileTypst("svg", content));
    if (outcome.kind === "success" || outcome.kind === "error") {
      const image = await catchError(
        typstPageToPng(outcome.kind === "success" ? (outcome.value ?? "") : ""),
      );
      if (image.isOk() && image.data) downloadBlob(image.data, "documento.png");
      else setNotice(t("png_failed"));
    } else {
      setNotice(describeInterruption(outcome.kind));
    }
    setIsExportingPng(false);
  };

  const stopAll = () => {
    for (const run of activeRuns.current) run.stop();
  };

  const status = isSlow ? t("compiling") : notice;

  return (
    <div
      className={cn(
        "relative flex w-full flex-col overflow-hidden rounded-lg border bg-card",
        fullscreen && "fixed inset-0 z-overlay overflow-auto",
      )}
    >
      <div
        className={cn(
          "print:hidden absolute right-2 top-2 flex gap-2",
          fullscreen ? "z-overlay-controls" : "z-10",
        )}
      >
        {canWrite && block && updateBlockMetadata && (
          <TypstTemplateControls
            block={block}
            notebookId={notebookId}
            pageBlocks={pageBlocks ?? []}
            updateBlockMetadata={updateBlockMetadata}
          />
        )}
        <button
          type="button"
          onClick={handleExportPdf}
          disabled={isExportingPdf}
          className="flex items-center gap-1 rounded-md border border-border bg-card/85 px-2 py-1.5 text-xs text-muted-foreground shadow-lg backdrop-blur transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
          title={t("export_pdf")}
        >
          <Download size={14} />
          PDF
        </button>
        <button
          type="button"
          onClick={handleExportPng}
          disabled={isExportingPng}
          className="flex items-center gap-1 rounded-md border border-border bg-card/85 px-2 py-1.5 text-xs text-muted-foreground shadow-lg backdrop-blur transition-colors hover:bg-accent hover:text-accent-foreground disabled:opacity-50"
          title={t("export_png")}
        >
          <FileImage size={14} />
          PNG
        </button>
        <button
          type="button"
          onClick={() => setFullscreen((v) => !v)}
          className="rounded-md border border-border bg-card/85 p-1.5 text-foreground/70 shadow-lg backdrop-blur hover:bg-foreground/[0.06] hover:text-foreground"
          title={fullscreen ? t("exit_fullscreen") : t("fullscreen")}
          aria-label={fullscreen ? t("exit_fullscreen") : t("fullscreen")}
        >
          {fullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
        </button>
      </div>
      <div
        className={cn(
          "grid grid-cols-1 gap-3 p-3 pt-12 lg:grid-cols-2 lg:pt-3",
          fullscreen && "min-h-0 flex-1",
        )}
      >
        <div
          style={
            fullscreen
              ? undefined
              : {
                  height: 240,
                  minHeight: 240,
                  maxHeight: 480,
                  resize: "vertical",
                  overflow: "auto",
                }
          }
          className={cn(
            "print:!h-auto print:!max-h-none print:!overflow-visible",
            fullscreen && "h-full min-h-0 overflow-auto",
          )}
        >
          <BlockEditor
            content={content}
            type="text"
            onBlur={() => {}}
            onChange={onChange}
            readOnly={!canWrite}
            minHeight="240px"
            className="h-full bg-muted"
          />
        </div>
        <div
          style={
            fullscreen
              ? undefined
              : {
                  height: 240,
                  minHeight: 240,
                  maxHeight: 480,
                  resize: "vertical",
                  overflow: "auto",
                }
          }
          className={cn(
            "print:!h-auto print:!max-h-none print:!overflow-visible rounded-md border border-border bg-white p-4",
            fullscreen && "h-full min-h-0 overflow-auto",
          )}
        >
          {error ? (
            <p className="text-sm text-destructive">{error}</p>
          ) : svg ? (
            <TypstPreview svg={svg} />
          ) : (
            <p className="text-sm text-neutral-500">{t("empty")}</p>
          )}
        </div>
      </div>
      <div
        className={
          status
            ? "flex items-center justify-between gap-3 border-t border-border px-3 py-2 print:hidden"
            : "sr-only"
        }
      >
        <p role="status" className="text-sm text-muted-foreground">
          {status}
        </p>
        {(isSlow || canRetry) && (
          <RunButton
            isRunning={isSlow}
            isLoading={false}
            handleRun={renderPreview}
            onStop={stopAll}
          />
        )}
      </div>
    </div>
  );
}
