"use client";

import Markdown, { type Components } from "react-markdown";
import rehypeSlug from "rehype-slug";
import remarkGfm from "remark-gfm";
import { MarkdownImage } from "./markdown-image";

const components: Components = {
  img: ({ src, alt, title }) => (
    <MarkdownImage
      src={typeof src === "string" ? src : undefined}
      alt={alt}
      title={title}
    />
  ),
};

export function UserMarkdown({ children }: { children: string }) {
  return (
    <Markdown
      remarkPlugins={[remarkGfm]}
      rehypePlugins={[rehypeSlug]}
      components={components}
    >
      {children}
    </Markdown>
  );
}
