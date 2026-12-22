"use client";

import { useState } from "react";
import defaultCode from "@/contracts/initial-code.json";
import { DOCS_PLAYGROUND_NOTEBOOK_ID } from "@/lib/docs-playground";
import type { Block } from "@/types/block-types";
import { ZigEditor } from "./zig-editor";

interface ZigEditorMDXProps {
  id?: string;
  title?: string;
  initialCode?: string;
}

export function ZigEditorMDX({
  id = "mdx-example",
  title = "Exemplo Interativo",
  initialCode = defaultCode.zig,
}: ZigEditorMDXProps) {
  const [code, setCode] = useState(initialCode);

  const block: Block = {
    id,
    title,
    type: "code",
    content: code,
    language: "zig",
  };

  return (
    <ZigEditor
      block={block}
      onCodeChange={setCode}
      isDragging={false}
      notebookId={DOCS_PLAYGROUND_NOTEBOOK_ID}
    />
  );
}
