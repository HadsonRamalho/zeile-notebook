import type { Page } from "@playwright/test";
import type { Block, DrawingElement } from "../types/block-types";
import type { LiveNotebook } from "./support/live-notebook";
import type { ExternalNetwork } from "./support/network";
import { expect, test } from "./support/test";

// Complete elements, so that Excalidraw has nothing to fill in when it opens
// them. Ids and indexes follow the same order.
function element(
  id: string,
  index: string,
  extra: Record<string, unknown> = {},
): DrawingElement {
  return {
    id,
    type: "rectangle",
    x: 40,
    y: 120,
    width: 120,
    height: 80,
    angle: 0,
    strokeColor: "#1e1e1e",
    backgroundColor: "#a5d8ff",
    fillStyle: "solid",
    strokeWidth: 2,
    strokeStyle: "solid",
    roughness: 0,
    opacity: 100,
    groupIds: [],
    frameId: null,
    index,
    roundness: null,
    seed: 1,
    version: 1,
    versionNonce: 1,
    isDeleted: false,
    boundElements: [],
    updated: 1,
    link: null,
    locked: false,
    ...extra,
  };
}

const INNER_PAGE_REQUEST = "https://embedded.test/loaded.png";

const htmlPage = element("page-html", "a5", {
  type: "iframe",
  x: 300,
  customData: {
    generationData: {
      status: "done",
      html: `<img src="${INNER_PAGE_REQUEST}">`,
    },
  },
});

const linkedPage = element("page-link", "a6", {
  type: "embeddable",
  x: 500,
  link: "https://www.youtube.com/watch?v=gkGMXY0wekg",
});

function drawing(...elements: DrawingElement[]): Block {
  return {
    id: "drawing",
    title: "Excalidraw",
    type: "drawing",
    content: "",
    scene: { elements: Object.fromEntries(elements.map((e) => [e.id, e])) },
  };
}

function savedElements(notebook: LiveNotebook): DrawingElement[] {
  return Object.values(notebook.block("drawing")?.scene?.elements ?? {});
}

function savedTypes(notebook: LiveNotebook): unknown[] {
  return savedElements(notebook)
    .map((e) => e.type)
    .sort();
}

async function waitForCanvas(page: Page) {
  const canvas = page.locator(".excalidraw canvas.interactive");
  await expect(canvas).toBeVisible();
  return canvas;
}

async function pasteOnCanvas(page: Page, text: string) {
  const canvas = await waitForCanvas(page);
  await canvas.click({ position: { x: 700, y: 300 } });
  await page.evaluate((pasted) => {
    const clipboardData = new DataTransfer();
    clipboardData.setData("text/plain", pasted);
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: clipboardData });
    document.dispatchEvent(event);
  }, text);
}

/** Passes once no page has written to the notebook for a while. */
async function expectWritesToSettle(page: Page, notebook: LiveNotebook) {
  await expect
    .poll(async () => {
      const before = notebook.writes;
      await page.waitForTimeout(1500);
      return notebook.writes - before;
    })
    .toBe(0);
}

async function expectNoEmbeddedPage(page: Page, network: ExternalNetwork) {
  await page.waitForTimeout(1000);
  await expect(page.locator(".excalidraw iframe")).toHaveCount(0);
  expect(network.blocked).not.toContain(INNER_PAGE_REQUEST);
  expect(network.blocked.filter((url) => url.includes("youtube"))).toEqual([]);
}

test("abrir um desenho salvo não carrega páginas incorporadas", async ({
  page,
  network,
  openNotebook,
}) => {
  const notebook = await openNotebook(
    drawing(element("a-shape", "a0"), htmlPage, linkedPage),
  );
  await waitForCanvas(page);

  await expectNoEmbeddedPage(page, network);
  await expectWritesToSettle(page, notebook);
  expect(notebook.writes).toBe(0);
});

test("colar elementos mantém as formas e deixa a página incorporada de fora", async ({
  page,
  network,
  openNotebook,
}) => {
  const notebook = await openNotebook(drawing(element("a-shape", "a0")));
  await pasteOnCanvas(
    page,
    JSON.stringify({
      type: "excalidraw/clipboard",
      elements: [
        element("b-shape", "a1", { type: "ellipse" }),
        htmlPage,
        linkedPage,
      ],
      files: {},
    }),
  );

  await expect
    .poll(() => savedTypes(notebook))
    .toEqual(["ellipse", "rectangle"]);
  await expectNoEmbeddedPage(page, network);
  expect(savedTypes(notebook)).toEqual(["ellipse", "rectangle"]);
});

test("colar um endereço de vídeo cria um texto", async ({
  page,
  network,
  openNotebook,
}) => {
  const notebook = await openNotebook(drawing(element("a-shape", "a0")));
  await pasteOnCanvas(page, String(linkedPage.link));

  await expect.poll(() => savedTypes(notebook)).toEqual(["rectangle", "text"]);
  await expectNoEmbeddedPage(page, network);
});

const DROPPED = [element("b-shape", "a1", { type: "ellipse" }), htmlPage];

test("soltar um arquivo de desenho deixa a página incorporada de fora", async ({
  page,
  network,
  openNotebook,
}) => {
  const notebook = await openNotebook(drawing(element("a-shape", "a0")));
  const canvas = await waitForCanvas(page);

  const dataTransfer = await page.evaluateHandle(
    (content) => {
      const transfer = new DataTransfer();
      transfer.items.add(
        new File([content], "cena.excalidraw", { type: "application/json" }),
      );
      return transfer;
    },
    JSON.stringify({
      type: "excalidraw",
      version: 2,
      source: "",
      elements: DROPPED,
      appState: {},
      files: {},
    }),
  );
  await canvas.dispatchEvent("drop", { dataTransfer });

  await expect.poll(() => savedTypes(notebook)).toContain("ellipse");
  await expectNoEmbeddedPage(page, network);
  expect(savedTypes(notebook)).not.toContain("iframe");
});

test("soltar um item de biblioteca deixa a página incorporada de fora", async ({
  page,
  network,
  openNotebook,
}) => {
  const notebook = await openNotebook(drawing(element("a-shape", "a0")));
  const canvas = await waitForCanvas(page);

  const dataTransfer = await page.evaluateHandle(
    (content) => {
      const transfer = new DataTransfer();
      transfer.setData("application/vnd.excalidrawlib+json", content);
      return transfer;
    },
    JSON.stringify({
      type: "excalidrawlib",
      version: 2,
      source: "",
      libraryItems: [
        { id: "item", status: "unpublished", created: 1, elements: DROPPED },
      ],
    }),
  );
  await canvas.dispatchEvent("drop", {
    dataTransfer,
    clientX: 700,
    clientY: 400,
  });

  await expect
    .poll(() => savedTypes(notebook))
    .toEqual(["ellipse", "rectangle"]);
  await expectNoEmbeddedPage(page, network);
  expect(savedTypes(notebook)).toEqual(["ellipse", "rectangle"]);
});

test("duas abas com um desenho antigo param de gravar e mantêm as formas", async ({
  page,
  context,
  network,
  openNotebook,
}) => {
  const frame = element("page-frame", "a7", {
    type: "magicframe",
    x: 20,
    y: 100,
    width: 200,
    height: 140,
    name: null,
  });
  const notebook = await openNotebook(
    drawing(
      element("a-shape", "a0", { frameId: frame.id }),
      element("b-arrow", "a1", {
        type: "arrow",
        x: 180,
        width: 110,
        height: 0,
        points: [
          [0, 0],
          [110, 0],
        ],
        startBinding: null,
        endBinding: { elementId: htmlPage.id, focus: 0, gap: 5 },
        lastCommittedPoint: null,
        startArrowhead: null,
        endArrowhead: "arrow",
        elbowed: false,
      }),
      {
        ...htmlPage,
        boundElements: [{ id: "b-arrow", type: "arrow" }],
      },
      frame,
    ),
  );
  const canvas = await waitForCanvas(page);
  const secondPage = await context.newPage();
  await secondPage.goto(notebook.path);
  await waitForCanvas(secondPage);

  await expectWritesToSettle(page, notebook);
  // At most one per page, to clear the references to what was left out.
  expect(notebook.writes).toBeLessThanOrEqual(2);
  await expectNoEmbeddedPage(page, network);
  await expectNoEmbeddedPage(secondPage, network);

  await page.bringToFront();
  const box = await canvas.boundingBox();
  if (!box) throw new Error("the canvas has no size");
  const start = { x: box.x + box.width / 2, y: box.y + box.height * 0.6 };
  await page.mouse.click(start.x, start.y);
  await page.keyboard.press("r");
  await page.mouse.down();
  await page.mouse.move(start.x + 120, start.y + 60, { steps: 8 });
  await page.mouse.up();

  await expect
    .poll(() => savedTypes(notebook))
    .toEqual(["arrow", "rectangle", "rectangle"]);
  await expectWritesToSettle(page, notebook);

  const saved = notebook.block("drawing")?.scene?.elements;
  expect(savedTypes(notebook)).toEqual(["arrow", "rectangle", "rectangle"]);
  expect(saved?.["a-shape"]).toMatchObject({ x: 40, y: 120, frameId: null });
  expect(saved?.["b-arrow"]).toMatchObject({ x: 180, endBinding: null });
});
