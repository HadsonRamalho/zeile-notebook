"use client";

import { useLayoutEffect, useRef } from "react";
import { TypstDrawing } from "@/lib/sandbox/typst-svg";

export function TypstPreview({ svg }: { svg: string }) {
  const containerRef = useRef<HTMLDivElement>(null);

  const drawingRef = useRef<TypstDrawing>(null);

  useLayoutEffect(() => {
    if (!containerRef.current) return;
    drawingRef.current ??= new TypstDrawing(containerRef.current);
    drawingRef.current.update(svg);
  }, [svg]);

  return (
    <div
      ref={containerRef}
      className="typst-preview [&_svg]:h-auto [&_svg]:w-full"
    />
  );
}
