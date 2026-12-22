"use client";

import { useTranslations } from "next-intl";
import { useEffect, useState } from "react";

export function PythonFigures({
  figures,
}: {
  figures: Uint8Array<ArrayBuffer>[];
}) {
  const t = useTranslations("python");
  const [urls, setUrls] = useState<string[]>([]);

  useEffect(() => {
    const created = figures.map((figure) =>
      URL.createObjectURL(new Blob([figure], { type: "image/png" })),
    );
    setUrls(created);
    return () => {
      for (const url of created) URL.revokeObjectURL(url);
    };
  }, [figures]);

  if (urls.length === 0) return null;

  return (
    <div className="flex flex-col items-start gap-4 border-t border-border p-4">
      {urls.map((url, index) => (
        // biome-ignore lint/performance/noImgElement: next/image cannot serve a blob URL created in the browser
        <img
          key={url}
          src={url}
          alt={t("figure_alt", { number: index + 1 })}
          className="max-w-full rounded-md bg-white"
        />
      ))}
    </div>
  );
}
