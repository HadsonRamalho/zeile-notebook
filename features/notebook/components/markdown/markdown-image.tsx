"use client";

import { ImageIcon } from "lucide-react";
import { useTranslations } from "next-intl";
import { useState, useSyncExternalStore } from "react";
import { externalImageHost } from "@/features/notebook/lib/image-source";

// The button that had the focus is gone once the image takes its place.
function focusLoadedImage(image: HTMLImageElement | null) {
  image?.focus({ preventScroll: true });
}

const subscribeToNothing = () => () => {};

function usePageOrigin(): string | null {
  return useSyncExternalStore(
    subscribeToNothing,
    () => window.location.origin,
    () => null,
  );
}

interface MarkdownImageProps {
  src?: string | undefined;
  alt?: string | undefined;
  title?: string | undefined;
}

export function MarkdownImage({ src, alt, title }: MarkdownImageProps) {
  const t = useTranslations("markdown_image");
  const pageOrigin = usePageOrigin();
  const [allowedSrc, setAllowedSrc] = useState<string | null>(null);

  const host = src ? externalImageHost(src, pageOrigin) : null;

  if (host === null || src === allowedSrc) {
    return (
      // biome-ignore lint/performance/noImgElement: the address and size come from the notebook, so next/image cannot optimize it
      <img
        src={src}
        alt={alt ?? ""}
        title={title}
        {...(host === null
          ? {}
          : {
              referrerPolicy: "no-referrer" as const,
              tabIndex: -1,
              ref: focusLoadedImage,
            })}
      />
    );
  }

  return (
    <button
      type="button"
      title={title}
      // The text block around it opens the editor on click, Enter and Space,
      // and the image may also be inside a link.
      onClick={(e) => {
        e.preventDefault();
        e.stopPropagation();
        setAllowedSrc(src ?? null);
      }}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") e.stopPropagation();
      }}
      className="inline-flex max-w-full cursor-pointer items-center gap-2 rounded-md border border-border bg-muted px-3 py-2 text-left text-sm text-foreground hover:bg-accent hover:text-accent-foreground focus-visible:outline-2 focus-visible:outline-ring"
    >
      <ImageIcon size={16} aria-hidden="true" className="shrink-0" />
      <span className="min-w-0 break-words">
        {alt ? `${alt} · ` : null}
        {t("load_from", { host })}
      </span>
    </button>
  );
}
