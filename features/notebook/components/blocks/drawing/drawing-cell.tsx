"use client";

import "@excalidraw/excalidraw/index.css";
import { Maximize2, Minimize2 } from "lucide-react";
import dynamic from "next/dynamic";
import { useTheme } from "next-themes";
import { useCallback, useEffect, useRef, useState } from "react";
import {
  readSceneElements,
  sceneSignature,
  withoutEmbeddedPages,
} from "@/features/notebook/lib/drawing-scene";
import { cn } from "@/lib/utils";
import type { DrawingElement } from "@/types/block-types";
import type { Notebook } from "@/types/notebook-types";

interface ExcalidrawCanvasProps {
  excalidrawAPI: (api: ExcalidrawApi) => void;
  initialData: { elements: unknown };
  theme: "light" | "dark";
  viewModeEnabled: boolean;
  onChange: (elements: readonly DrawingElement[]) => void;
}

const ExcalidrawCanvas = dynamic(
  async () => {
    const { Excalidraw, MainMenu } = await import("@excalidraw/excalidraw");
    return function ZeileExcalidrawCanvas({
      excalidrawAPI,
      initialData,
      theme,
      viewModeEnabled,
      onChange,
    }: ExcalidrawCanvasProps) {
      return (
        <Excalidraw
          excalidrawAPI={excalidrawAPI as never}
          initialData={initialData as never}
          theme={theme}
          viewModeEnabled={viewModeEnabled}
          onChange={(els: unknown) => onChange(els as DrawingElement[])}
          validateEmbeddable={false}
          onPaste={(data) => {
            if (!data.elements) return true;
            const allowed = withoutEmbeddedPages(data.elements);
            const nothingLeft =
              allowed.length === 0 && data.elements.length > 0;
            data.elements = allowed;
            return !nothingLeft;
          }}
          UIOptions={{
            canvasActions: {
              changeViewBackgroundColor: false,
              export: false,
              loadScene: false,
              saveToActiveFile: false,
              toggleTheme: false,
              saveAsImage: true,
              clearCanvas: true,
            },
            tools: { image: false },
          }}
        >
          <MainMenu>
            <MainMenu.DefaultItems.SaveAsImage />
            <MainMenu.DefaultItems.ClearCanvas />
          </MainMenu>
        </Excalidraw>
      );
    };
  },
  { ssr: false },
);

type ExcalidrawApi = {
  getSceneElements: () => readonly DrawingElement[];
  updateScene: (scene: {
    elements?: readonly DrawingElement[];
    appState?: Record<string, unknown>;
  }) => void;
};

interface DrawingCellProps {
  doc: Notebook | null;
  blockId: string;
  updateDrawingScene: (
    blockId: string,
    elements: readonly DrawingElement[],
  ) => void;
  canWrite: boolean;
}

export function DrawingCell({
  doc,
  blockId,
  updateDrawingScene,
  canWrite,
}: DrawingCellProps) {
  const { resolvedTheme } = useTheme();
  const [fullscreen, setFullscreen] = useState(false);
  const apiRef = useRef<ExcalidrawApi | null>(null);
  const wrapperRef = useRef<HTMLDivElement>(null);
  // Content signature of the last synced state (applied or sent).
  // It's the sole source of truth for detecting echo and breaking the loop,
  // without depending on timing between updateScene and onChange.
  const lastSyncedSig = useRef<string>("");
  const commitTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  useEffect(() => {
    const api = apiRef.current;
    if (!api) return;
    const remote = readSceneElements(doc, blockId);
    const sig = sceneSignature(remote);
    if (sig === lastSyncedSig.current) return;
    lastSyncedSig.current = sig;
    api.updateScene({ elements: remote });
  }, [doc, blockId]);

  useEffect(() => {
    return () => {
      if (commitTimer.current) clearTimeout(commitTimer.current);
    };
  }, []);

  // biome-ignore lint/correctness/useExhaustiveDependencies: resolvedTheme não é lido no corpo, mas dispara o re-cálculo da cor computada quando o tema muda
  useEffect(() => {
    const api = apiRef.current;
    if (!api || !wrapperRef.current) return;
    const cardColor = getComputedStyle(wrapperRef.current).backgroundColor;
    api.updateScene({ appState: { viewBackgroundColor: cardColor } });
  }, [resolvedTheme]);

  const onChange = useCallback(
    (received: readonly DrawingElement[]) => {
      const elements = withoutEmbeddedPages(received);
      // Files and library items dropped on the canvas skip the filters above.
      if (elements.length !== received.length) {
        apiRef.current?.updateScene({ elements });
      }
      if (!canWrite) return;
      const sig = sceneSignature(elements);
      // No real content change (or echo of what we just applied).
      if (sig === lastSyncedSig.current) return;
      lastSyncedSig.current = sig;
      if (commitTimer.current) clearTimeout(commitTimer.current);
      commitTimer.current = setTimeout(() => {
        updateDrawingScene(blockId, elements);
      }, 250);
    },
    [blockId, updateDrawingScene, canWrite],
  );

  const initial = readSceneElements(doc, blockId);

  return (
    <div
      ref={wrapperRef}
      style={
        fullscreen
          ? undefined
          : {
              height: 480,
              minHeight: 480,
              maxHeight: 960,
              resize: "vertical",
              overflow: "auto",
            }
      }
      className={cn(
        "print:!h-auto print:!max-h-none print:!overflow-visible",
        fullscreen
          ? "fixed inset-0 z-overlay bg-background"
          : "relative w-full rounded-lg border bg-card",
      )}
    >
      <button
        type="button"
        onClick={() => setFullscreen((v) => !v)}
        className={cn(
          "print:hidden absolute right-2 top-2 rounded-md border border-border bg-card/85 p-1.5 text-foreground/70 shadow-lg backdrop-blur hover:bg-foreground/[0.06] hover:text-foreground",
          fullscreen ? "z-overlay-controls" : "z-10",
        )}
        title={fullscreen ? "Sair da tela cheia" : "Tela cheia"}
        aria-label={fullscreen ? "Sair da tela cheia" : "Tela cheia"}
      >
        {fullscreen ? <Minimize2 size={16} /> : <Maximize2 size={16} />}
      </button>
      <ExcalidrawCanvas
        excalidrawAPI={(api) => {
          apiRef.current = api;
          // Initial state already reflects the doc: should not generate an echo commit.
          lastSyncedSig.current = sceneSignature(initial);
        }}
        initialData={{ elements: initial as never }}
        theme={resolvedTheme === "dark" ? "dark" : "light"}
        viewModeEnabled={!canWrite}
        onChange={onChange}
      />
    </div>
  );
}
