"use client";

import { sql } from "@codemirror/lang-sql";
import { EditorView } from "@codemirror/view";
import { vscodeDark, vscodeLight } from "@uiw/codemirror-theme-vscode";
import CodeMirror from "@uiw/react-codemirror";
import { Database, Terminal } from "lucide-react";
import { useTranslations } from "next-intl";
import { useTheme } from "next-themes";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useIsSlow } from "@/features/notebook/hooks/use-is-slow";
import {
  type CellValue,
  clearCellResult,
  publishCellResult,
} from "@/features/notebook/stores/cell-results-store";
import { useIsTouchDevice } from "@/hooks/use-is-touch-device";
import { useLocalStorage } from "@/hooks/use-local-storage";
import {
  WORKER_TIME_LIMIT_MS,
  type WorkerOutcome,
  type WorkerRun,
} from "@/lib/sandbox/interruptible-worker";
import type { SqlOutput } from "@/lib/sandbox/sql-script";
import { getNotebookDatabase } from "@/stores/sql-db-store";
import { RunButton } from "../default/run-button";

export const defaultSqlContent =
  "create table if not exists people (id integer primary key, name text);\ninsert into people (name) values ('Ada Lovelace');\nselect * from people;";

type SqlPhase = "preparing" | "executing";

const PHASE_LABEL_KEYS: Record<SqlPhase, string> = {
  preparing: "preparing",
  executing: "executing",
};

interface SqlCellProps {
  content: string;
  onChange: (content: string) => void;
  canWrite: boolean;
  notebookId: string;
  blockId?: string;
}

export function SqlCell({
  content,
  onChange,
  canWrite,
  notebookId,
  blockId,
}: SqlCellProps) {
  const t = useTranslations("sql");
  const { resolvedTheme } = useTheme();
  const isTouchDevice = useIsTouchDevice();
  const [fontSize] = useLocalStorage<number>("editor-font-size", 14);
  const localContentRef = useRef(content);
  const [phase, setPhase] = useState<SqlPhase | null>(null);
  const [outcome, setOutcome] = useState<WorkerOutcome<SqlOutput> | null>(null);
  const runRef = useRef<WorkerRun<SqlOutput> | null>(null);
  const isSlow = useIsSlow(phase !== null);

  useEffect(() => getNotebookDatabase(notebookId).prepare(), [notebookId]);

  const extensions = useMemo(
    () => [
      sql(),
      EditorView.lineWrapping,
      EditorView.theme({ "&": { fontSize: `${fontSize}px` } }),
    ],
    [fontSize],
  );

  const handleChange = useCallback(
    (val: string) => {
      localContentRef.current = val;
      onChange(val);
    },
    [onChange],
  );

  async function handleRun() {
    if (runRef.current) return;
    setPhase("preparing");
    const run = getNotebookDatabase(notebookId).run(
      localContentRef.current,
      () => setPhase("executing"),
    );
    runRef.current = run;
    const next = await run.outcome;

    runRef.current = null;
    setPhase(null);
    setOutcome(next);
    if (!blockId) return;
    const first = next.kind === "success" ? next.value.tables[0] : undefined;
    if (first) {
      publishCellResult(blockId, {
        columns: first.columns,
        rows: first.values as CellValue[][],
      });
    } else {
      clearCellResult(blockId);
    }
  }

  function describe(): { error: string; notice: string } {
    switch (outcome?.kind) {
      case undefined:
        return { error: "", notice: "" };
      case "success":
        return {
          error: "",
          notice: outcome.value.truncated ? t("truncated") : "",
        };
      case "error":
        return { error: outcome.message || t("failed"), notice: "" };
      case "timeout":
        return {
          error: t("timed_out", { seconds: WORKER_TIME_LIMIT_MS / 1000 }),
          notice: t("state_lost"),
        };
      case "stopped":
        return {
          error: "",
          notice: outcome.started
            ? `${t("stopped")} ${t("state_lost")}`
            : t("stopped"),
        };
      case "crashed":
        return { error: t("crashed"), notice: t("state_lost") };
      case "unavailable":
        return { error: t("unavailable"), notice: "" };
    }
  }

  const { error, notice } = phase ? { error: "", notice: "" } : describe();
  const progress = phase && isSlow ? t(PHASE_LABEL_KEYS[phase]) : "";
  const status = phase ? progress : notice;
  const tables = outcome?.kind === "success" ? outcome.value.tables : null;

  return (
    <div className="flex w-full flex-col overflow-hidden rounded-xl border border-border bg-card shadow-2xl">
      <div className="flex items-center justify-between gap-2 border-b border-border bg-card px-4 py-2 print:hidden">
        <div className="flex items-center gap-2 text-muted-foreground">
          <Terminal size={16} />
          <span className="text-xs font-mono uppercase tracking-widest">
            query.sql
          </span>
          <span className="hidden items-center gap-1 text-xs text-muted-foreground/70 sm:flex">
            <Database size={12} />
            {t("shared_database")}
          </span>
        </div>
        <RunButton
          isRunning={phase !== null}
          isLoading={false}
          handleRun={handleRun}
          onStop={() => runRef.current?.stop()}
        />
      </div>

      <div
        style={{
          height: 200,
          minHeight: 200,
          maxHeight: 400,
          resize: "vertical",
          overflow: "auto",
        }}
        className="print:!h-auto print:!max-h-none print:!overflow-visible"
      >
        <CodeMirror
          value={localContentRef.current}
          height="100%"
          theme={resolvedTheme === "dark" ? vscodeDark : vscodeLight}
          extensions={extensions}
          autoFocus={!isTouchDevice}
          onChange={handleChange}
          editable={canWrite}
          basicSetup={{
            lineNumbers: true,
            foldGutter: false,
            highlightActiveLine: false,
            indentOnInput: true,
            autocompletion: true,
            tabSize: 2,
          }}
          className="text-sm w-full h-full overflow-auto"
        />
      </div>

      {error && (
        <p className="border-t border-border px-3 py-2 text-sm text-destructive">
          {error}
        </p>
      )}

      <p
        role="status"
        className={
          status
            ? "border-t border-border px-3 py-2 text-sm text-muted-foreground"
            : "sr-only"
        }
      >
        {status}
      </p>

      {tables?.length === 0 && (
        <p className="border-t border-border px-3 py-2 text-sm text-muted-foreground">
          {t("no_results")}
        </p>
      )}

      {tables?.map((result, resultIndex) => (
        <div
          // biome-ignore lint/suspicious/noArrayIndexKey: results have no stable identity across runs
          key={resultIndex}
          className="overflow-x-auto border-t border-border"
        >
          <table className="w-full text-left text-xs">
            <thead>
              <tr className="bg-muted/50">
                {result.columns.map((column) => (
                  <th
                    key={column}
                    className="whitespace-nowrap px-3 py-2 font-medium text-muted-foreground"
                  >
                    {column}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {result.values.map((row, rowIndex) => (
                <tr
                  // biome-ignore lint/suspicious/noArrayIndexKey: rows have no stable identity across runs
                  key={rowIndex}
                  className="border-t border-border"
                >
                  {row.map((cell, cellIndex) => (
                    <td
                      // biome-ignore lint/suspicious/noArrayIndexKey: cells have no stable identity across runs
                      key={cellIndex}
                      className="whitespace-nowrap px-3 py-1.5"
                    >
                      {cell === null ? (
                        <span className="text-muted-foreground italic">
                          null
                        </span>
                      ) : (
                        String(cell)
                      )}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ))}
    </div>
  );
}
