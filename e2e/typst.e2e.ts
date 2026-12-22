import { readFile } from "node:fs/promises";
import * as Automerge from "@automerge/automerge";
import type { Download, Page } from "@playwright/test";
import JSZip from "jszip";
import type { Block } from "../types/block-types";
import { moduleFor, serveTypst } from "./support/cdn";
import { blockOf, expect, test } from "./support/test";

function typst(content: string, id = "typst"): Block {
  return { id, title: id, type: "typst", content };
}

function preview(page: Page, block: Block) {
  return blockOf(page, block).locator(".typst-preview");
}

async function write(page: Page, block: Block, content: string) {
  await blockOf(page, block).locator(".cm-content").click();
  await page.keyboard.press("ControlOrMeta+A");
  await page.keyboard.insertText(content);
}

async function contentOf(download: Download) {
  return readFile(await download.path());
}

test.beforeEach(({ network }) => serveTypst(network));

test("Typst mostra o documento e acompanha a edição", async ({
  page,
  openNotebook,
}) => {
  const document = typst(
    '= Titulo\n\nTexto com #link("https://example.test/pagina?a=1&b=2")[link] e #link("mailto:ada@example.test")[contato].',
  );
  const notebook = await openNotebook(document);

  await expect(preview(page, document)).toContainText("Titulo");
  const links = preview(page, document).locator("a");
  await expect(links).toHaveCount(2);
  await expect(links.nth(0)).toHaveAttribute(
    "xlink:href",
    "https://example.test/pagina?a=1&b=2",
  );
  await expect(links.nth(0)).toHaveAttribute("target", "_blank");
  await expect(links.nth(1)).toHaveAttribute(
    "xlink:href",
    "mailto:ada@example.test",
  );
  // The glyphs are drawn, and the page keeps the proportions of the paper.
  await expect(preview(page, document).locator("use").first()).toBeAttached();
  const box = await preview(page, document).locator("svg").boundingBox();
  expect((box?.height ?? 0) / (box?.width ?? 1)).toBeCloseTo(842 / 596, 1);

  await write(page, document, "Primeira #pagebreak() Segunda");
  await expect(preview(page, document).locator(".typst-page")).toHaveText([
    "Primeira ",
    "Segunda",
  ]);
  await expect
    .poll(() => notebook.block("typst")?.content)
    .toBe("Primeira #pagebreak() Segunda");

  await write(page, document, "Primeira");
  await expect(preview(page, document).locator(".typst-page")).toHaveText([
    "Primeira",
  ]);
});

test("Typst mostra o erro e volta ao corrigir", async ({
  page,
  openNotebook,
}) => {
  const document = typst("#nada()");
  await openNotebook(document);

  await expect(blockOf(page, document)).toContainText(
    "Erro ao renderizar Typst",
  );
  await write(page, document, "corrigido");
  await expect(preview(page, document)).toContainText("corrigido");
});

test("Typst importa um template publicado", async ({
  page,
  api,
  openNotebook,
}) => {
  const templateId = "0d9f8a52-6a50-4c41-8f7e-0a4a0b1c2d3e";
  api.on("GET", `/template/${templateId}`, () => ({
    body: {
      id: templateId,
      name: "Carta",
      version: {
        version: 1,
        namedSources: { carta: "#let saudacao = [Prezados]" },
      },
    },
  }));
  const reference: Block = {
    id: "reference",
    title: "Template",
    type: "template_ref",
    content: "",
    metadata: { type: "template_ref", props: { templateId } },
  };
  const document = typst('#import "/templates/carta.typ": *\n#saudacao');
  await openNotebook(document, reference);

  await expect(blockOf(page, reference)).toContainText(
    '#import "/templates/carta.typ": *',
  );
  await expect(preview(page, document)).toContainText("Prezados");
});

test("documento Typst é exportado em PDF e PNG", async ({
  page,
  openNotebook,
}) => {
  const document = typst("= Titulo\n\n#rect(fill: red) #pagebreak() Segunda");
  await openNotebook(document);
  const block = blockOf(page, document);
  await expect(preview(page, document)).toContainText("Titulo");

  const [pdf] = await Promise.all([
    page.waitForEvent("download"),
    block.getByRole("button", { name: "PDF" }).click(),
  ]);
  expect(pdf.suggestedFilename()).toBe("documento.pdf");
  expect((await contentOf(pdf)).subarray(0, 5).toString()).toBe("%PDF-");

  const [png] = await Promise.all([
    page.waitForEvent("download"),
    block.getByRole("button", { name: "PNG" }).click(),
  ]);
  expect(png.suggestedFilename()).toBe("documento.png");
  const image = await contentOf(png);
  expect(image.subarray(1, 4).toString()).toBe("PNG");
  // The first page of an A4 document, with 3 pixels per point.
  expect(image.readUInt32BE(16)).toBe(596 * 3);
  expect(image.readUInt32BE(20)).toBe(842 * 3);
});

test("o caderno é exportado com o documento Typst", async ({
  page,
  openNotebook,
}) => {
  const document = typst("= Titulo");
  await openNotebook(document);
  await expect(preview(page, document)).toContainText("Titulo");

  const exportAs = async (format: string) => {
    await page.getByRole("button", { name: "Exportar", exact: true }).click();
    const [download] = await Promise.all([
      page.waitForEvent("download"),
      page.getByRole("button", { name: format, exact: true }).last().click(),
    ]);
    return contentOf(download);
  };

  const zip = await JSZip.loadAsync(
    await exportAs("Markdown + imagens (.zip)"),
  );
  const asset = await zip.file("assets/typst.pdf")?.async("string");
  expect(asset?.slice(0, 5)).toBe("%PDF-");
  expect(await zip.file("assets/typst.typst")?.async("string")).toBe(
    "= Titulo",
  );

  const pdf = (await exportAs("PDF")).toString("latin1");
  const width = Number(/\/Width (\d+)/.exec(pdf)?.[1]);
  expect(width).toBeGreaterThan(300);
});

test("a página pública mostra o documento Typst", async ({ page, api }) => {
  const document = typst("= Publicado");
  api.on("GET", "/notebook/public/publicado", () => ({
    body: {
      title: "Caderno",
      ownerName: "Ada",
      documentData: Array.from(
        Automerge.save(
          Automerge.from({ title: "Caderno", blocks: [document] }),
        ),
      ),
    },
  }));
  await page.goto("/pt-br/p/publicado");

  await expect(page.locator(".typst-preview")).toContainText("Publicado");
});

test("só links comuns continuam no documento Typst", async ({
  page,
  openNotebook,
}) => {
  const others = [
    "javascript:alert(1)",
    "JaVaScRiPt:alert(1)",
    "  javascript:alert(1)",
    "java\\tscript:alert(1)",
    "java\\nscript:alert(1)",
    "\\u{1}javascript:alert(1)",
    "javascript&colon;alert(1)",
    "&#106;avascript:alert(1)",
    "vbscript:alert(1)",
    "data:text/html,<b>oi</b>",
    "DATA:text/html;base64,PGI+b2k8L2I+",
    "blob:https://example.test/1",
  ];
  const document = typst(
    [
      '#link("HTTPS://example.test/")[comum] #link(<fim>)[interno]',
      ...others.map((target) => `#link("${target}")[outro]`),
      "= Fim <fim>",
    ].join("\n\n"),
  );
  await openNotebook(document);
  await expect(preview(page, document)).toContainText("Fim");

  const links = await preview(page, document)
    .locator("a")
    .evaluateAll((elements) =>
      elements.map((element) => element.getAttribute("xlink:href")),
    );
  expect(links).toEqual([
    "HTTPS://example.test/",
    "#",
    ...others.map(() => null),
  ]);
  await expect(preview(page, document)).toContainText("outro");
  await expect(preview(page, document).locator("[onclick]")).toHaveCount(0);
  await expect(preview(page, document).locator("script")).toHaveCount(0);
});

test("o desenho do Typst só mantém o que é permitido", async ({ page }) => {
  const { body } = await moduleFor(
    'export { sanitizeTypstSvg } from "./lib/sandbox/typst-svg.ts";',
  );
  await page.goto("/pt-br/login");
  const kept = await page.evaluate(
    async ([code, svg]) => {
      const url = URL.createObjectURL(
        new Blob([code ?? ""], { type: "text/javascript" }),
      );
      const { sanitizeTypstSvg } = (await import(url)) as {
        sanitizeTypstSvg: (svg: string) => DocumentFragment;
      };
      const container = document.createElement("div");
      container.append(sanitizeTypstSvg(svg ?? ""));
      document.body.append(container);
      await new Promise((resolve) => setTimeout(resolve, 200));
      return { html: container.innerHTML, ran: "ran" in window };
    },
    [
      body.toString(),
      `<svg onload="window.ran=1" viewBox="0 0 9 9">
        <style>.a { fill: red }</style>
        <script>window.ran=1</script>
        <a href="java&#115;cript:window.ran=1"><rect width="1"></rect></a>
        <a xlink:href="&#x6A;avascript&colon;window.ran=1"></a>
        <a xlink:href="https://example.test/"></a>
        <a href="#parte"></a>
        <a><animate attributeName="href" to="javascript:window.ran=1"></animate></a>
        <image xlink:href="data:image/png;base64,AAAA" onerror="window.ran=1"></image>
        <image xlink:href="https://example.test/i.png"></image>
        <use href="#parte"></use>
        <use href="https://example.test/i.svg#parte"></use>
        <foreignObject width="1"><h5:div class="tsel">texto</h5:div></foreignObject>
        <foreignObject><img src="x" onerror="window.ran=1"><iframe srcdoc="<b>1</b>"></iframe><form action="javascript:1"><button>b</button></form></foreignObject>
      </svg>`,
    ],
  );

  expect(kept.ran).toBe(false);
  expect(kept.html.replace(/\s*\n\s*/g, "")).toBe(
    [
      '<svg viewBox="0 0 9 9">',
      "<style>.a { fill: red }</style>",
      '<a><rect width="1"></rect></a>',
      "<a></a>",
      '<a xlink:href="https://example.test/"></a>',
      '<a href="#parte"></a>',
      "<a></a>",
      '<image xlink:href="data:image/png;base64,AAAA"></image>',
      "<image></image>",
      '<use href="#parte"></use>',
      "<use></use>",
      '<foreignObject width="1"><h5:div class="tsel">texto</h5:div></foreignObject>',
      "<foreignObject>b</foreignObject>",
      "</svg>",
    ].join(""),
  );
});
