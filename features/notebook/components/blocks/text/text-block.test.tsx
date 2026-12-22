import { NextIntlClientProvider } from "next-intl";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import en from "@/messages/en.json";
import ptBr from "@/messages/pt-br.json";
import { TextBlock } from "./text-block";

function render(content: string, locale: "pt-br" | "en" = "pt-br") {
  return renderToStaticMarkup(
    <NextIntlClientProvider
      locale={locale}
      messages={locale === "en" ? en : ptBr}
      timeZone="UTC"
    >
      <TextBlock content={content} onChange={() => {}} />
    </NextIntlClientProvider>,
  );
}

describe("TextBlock", () => {
  it("renders the usual markdown", () => {
    const html = render(
      "# Título\n\n**negrito** [link](https://example.com)\n\n| a |\n| - |\n| 1 |",
    );

    expect(html).toContain('<h1 id="título">Título</h1>');
    expect(html).toContain("<strong>negrito</strong>");
    expect(html).toContain('<a href="https://example.com">link</a>');
    expect(html).toContain("<td>1</td>");
  });

  it("renders an image of the page itself right away", () => {
    expect(render('![Logo](/logo.png "Marca")')).toContain(
      '<img src="/logo.png" alt="Logo" title="Marca"/>',
    );
  });

  it.each([
    "![Foto](https://img.example.com/a.png)",
    "![Foto](//img.example.com/a.png)",
    "![Foto][ref]\n\n[ref]: https://img.example.com/a.png",
    "[![Foto](https://img.example.com/a.png)](https://example.com)",
  ])("asks before loading an image of another origin: %s", (content) => {
    const html = render(content);

    expect(html).not.toContain("<img");
    expect(html).not.toContain("a.png");
    expect(html).toMatch(/<button type="button"[^>]*>/);
    expect(html).toContain("Foto · ");
    expect(html).toContain("Carregar imagem de img.example.com");
  });

  it("translates the button", () => {
    expect(render("![](https://img.example.com/a.png)", "en")).toContain(
      "Load image from img.example.com",
    );
  });
});
