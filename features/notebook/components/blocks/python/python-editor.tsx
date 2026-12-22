"use client";
import { useTranslations } from "next-intl";
import { useCallback, useRef, useState } from "react";
import { usePython } from "@/features/notebook/context/python-context";
import {
  clearCellResult,
  parseInlineTable,
  publishCellResult,
} from "@/features/notebook/stores/cell-results-store";
import {
  PYTHON_TIME_LIMIT_MS,
  type PythonOutcome,
  type PythonPhase,
} from "@/lib/sandbox/python-sandbox";
import type { Block, RunStatus } from "@/types/block-types";
import { BlockEditor } from "../block-editor";
import { CodeBlockShell } from "../default/code-block-shell";
import { EditorConsole } from "../default/editor-console";
import { EditorHeader } from "../default/editor-header";
import { RunButton } from "../default/run-button";
import { PythonFigures } from "./python-figures";

const PHASE_LABEL_KEYS: Record<PythonPhase, string> = {
  preparing: "preparing",
  executing: "executing",
};

const NO_FIGURES: Uint8Array<ArrayBuffer>[] = [];

interface PythonSandboxProps {
  block: Block;
  isDragging: boolean;
  onCodeChange: (newCode: string) => void;
}

export default function PythonSandbox({
  onCodeChange,
  isDragging,
  block,
}: PythonSandboxProps) {
  const t = useTranslations("python");
  const tRun = useTranslations("run_rust");
  const python = usePython();
  const [phase, setPhase] = useState<PythonPhase | null>(null);
  const [outcome, setOutcome] = useState<PythonOutcome | null>(null);
  const runRef = useRef<AbortController | null>(null);

  async function handleRun() {
    if (runRef.current) return;
    const controller = new AbortController();
    runRef.current = controller;

    const next = await python.run(block.content, {
      signal: controller.signal,
      onPhase: setPhase,
    });

    runRef.current = null;
    setPhase(null);
    setOutcome(next);

    const table =
      next.kind === "success"
        ? parseInlineTable(next.output || next.result || "")
        : null;
    if (table) {
      publishCellResult(block.id, { columns: table.columns, rows: table.rows });
    } else {
      clearCellResult(block.id);
    }
  }

  function describe(): { status: RunStatus; output: string; notice: string } {
    if (!outcome) return { status: "idle", output: "", notice: "" };
    const lost =
      "stateLost" in outcome && outcome.stateLost ? t("state_lost") : "";

    switch (outcome.kind) {
      case "success":
        return {
          status: "success",
          output: outcome.output || outcome.result || "",
          notice: outcome.truncated ? t("truncated") : "",
        };
      case "error":
        return {
          status: "error",
          output: tRun("error_prefix", { error: outcome.message }),
          notice: lost,
        };
      case "timeout":
        return {
          status: "error",
          output: t("timed_out", { seconds: PYTHON_TIME_LIMIT_MS / 1000 }),
          notice: lost,
        };
      case "stopped":
        return {
          status: "idle",
          output: "",
          notice: `${t("stopped")} ${lost}`.trim(),
        };
      case "crashed":
        return { status: "error", output: t("crashed"), notice: lost };
      case "unavailable":
        return { status: "error", output: t("unavailable"), notice: "" };
    }
  }

  const { status, output, notice } = describe();
  const message = phase ? t(PHASE_LABEL_KEYS[phase]) : notice;
  const isRunning = phase !== null;

  const handleCodeChange = useCallback(
    (v: string) => {
      onCodeChange(v || "");
    },
    [onCodeChange],
  );

  return (
    <div
      className={`flex flex-col gap-6 w-full mb-6 mt-2 ${
        isDragging ? "pointer-events-none opacity-50" : ""
      }`}
    >
      <CodeBlockShell
        header={
          <EditorHeader
            block={block}
            pageBlocks={[]}
            setBlocksAction={() => {}}
            babelReady={false}
            handleRunSimple={() => {}}
            setShowPreview={() => {}}
            showPreview={false}
          />
        }
        actions={
          <RunButton
            isRunning={isRunning}
            handleRun={handleRun}
            isLoading={false}
            onStop={() => runRef.current?.abort()}
          />
        }
      >
        <div className="relative group bg-card">
          <BlockEditor
            content={block.content}
            language="python"
            onChange={handleCodeChange}
            readOnly={isDragging}
            minHeight="280px"
            className="border-none rounded-none"
            onBlur={() => {}}
            onRun={handleRun}
            type="code"
          />
        </div>

        {!isDragging && (
          <>
            <EditorConsole status={status} output={output} />
            <p
              role="status"
              className={
                message
                  ? "bg-muted/30 px-4 pb-3 text-sm text-muted-foreground print:hidden"
                  : "sr-only"
              }
            >
              {message}
            </p>
            <PythonFigures
              figures={
                outcome?.kind === "success" ? outcome.figures : NO_FIGURES
              }
            />
          </>
        )}
      </CodeBlockShell>
    </div>
  );
}
