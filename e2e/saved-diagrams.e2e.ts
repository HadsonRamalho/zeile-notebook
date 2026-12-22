import type { Block } from "../types/block-types";
import { blockOf, expect, test } from "./support/test";

const mermaidGraph = {
  direction: "LR",
  nodes: [
    {
      id: "a",
      type: "mermaid",
      position: { x: 0, y: 0 },
      data: { label: "Entrada", shape: "stadium" },
    },
    {
      id: "b",
      type: "mermaid",
      position: { x: 240, y: 60 },
      data: { label: "Saída", shape: "rect" },
    },
  ],
  edges: [
    {
      id: "e",
      source: "a",
      target: "b",
      type: "mermaidEdge",
      data: { label: "passo" },
    },
  ],
};

const schemaGraph = {
  nodes: [
    {
      id: "people",
      type: "schemaTable",
      position: { x: 0, y: 0 },
      data: {
        label: "pessoas",
        schema: [{ id: "people-id", title: "id", type: "uuid" }],
      },
    },
    {
      id: "notes",
      type: "schemaTable",
      position: { x: 320, y: 40 },
      data: {
        label: "notas",
        schema: [{ id: "notes-person", title: "pessoa_id", type: "uuid" }],
      },
    },
  ],
  edges: [
    {
      id: "people-notes",
      type: "deletable",
      source: "people",
      target: "notes",
      sourceHandle: "people-id",
      targetHandle: "notes-person",
    },
  ],
};

function mermaidBlock(graph: unknown): Block {
  return {
    id: "mermaid",
    title: "Mermaid",
    type: "mermaid",
    content: JSON.stringify(graph),
  };
}

function schemaBlock(graph: unknown): Block {
  return {
    id: "schema",
    title: "Esquema",
    type: "database_schema",
    content: JSON.stringify(graph),
  };
}

test("desenho, Mermaid e esquema salvos aparecem como foram gravados", async ({
  page,
  openNotebook,
}) => {
  const mermaid = mermaidBlock(mermaidGraph);
  const schema = schemaBlock(schemaGraph);
  const shape = {
    id: "shape",
    type: "rectangle",
    x: 40,
    y: 120,
    width: 200,
    height: 100,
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
    index: "a0",
    roundness: null,
    seed: 1,
    version: 1,
    versionNonce: 1,
    isDeleted: false,
    boundElements: [],
    updated: 1,
    link: null,
    locked: false,
  };
  const drawing: Block = {
    id: "drawing",
    title: "Excalidraw",
    type: "drawing",
    content: "",
    scene: { elements: { shape } },
  };
  const notebook = await openNotebook(drawing, mermaid, schema);

  const mermaidNodes = blockOf(page, mermaid).locator(".react-flow__node");
  await expect(mermaidNodes).toHaveText(["Entrada", "Saída"]);
  await expect(mermaidNodes.nth(1)).toHaveAttribute(
    "style",
    /translate\(240px, ?60px\)/,
  );
  await expect(blockOf(page, mermaid)).toContainText("passo");
  await expect(blockOf(page, mermaid).locator(".react-flow__edge")).toHaveCount(
    1,
  );

  const tables = blockOf(page, schema).locator(".react-flow__node");
  await expect(tables).toHaveCount(2);
  await expect(tables.nth(0).locator("input").first()).toHaveValue("pessoas");
  await expect(tables.nth(1).locator("input").nth(1)).toHaveValue("pessoa_id");
  await expect(tables.nth(1)).toHaveAttribute(
    "style",
    /translate\(320px, ?40px\)/,
  );
  await expect(blockOf(page, schema).locator(".react-flow__edge")).toHaveCount(
    1,
  );

  const canvas = blockOf(page, drawing).locator("canvas.static");
  await expect
    .poll(() =>
      canvas.evaluate((node) => {
        const { width, height } = node as HTMLCanvasElement;
        const pixels = (node as HTMLCanvasElement)
          .getContext("2d")
          ?.getImageData(0, 0, width, height).data;
        let filled = 0;
        for (let i = 0; pixels && i < pixels.length; i += 4) {
          if (
            pixels[i] === 0xa5 &&
            pixels[i + 1] === 0xd8 &&
            pixels[i + 2] === 0xff
          ) {
            filled++;
          }
        }
        return filled;
      }),
    )
    .toBeGreaterThan(10_000);

  expect(notebook.block("drawing")?.scene?.elements).toEqual({ shape });
  expect(JSON.parse(notebook.block("mermaid")?.content ?? "")).toMatchObject(
    mermaidGraph,
  );
  expect(JSON.parse(notebook.block("schema")?.content ?? "")).toMatchObject(
    schemaGraph,
  );
});

for (const [name, block] of [
  ["Mermaid", { graph: mermaidGraph, create: mermaidBlock }],
  ["esquema de banco", { graph: schemaGraph, create: schemaBlock }],
] as const) {
  test(`${name} ignora estilo e atributos gravados junto do nó`, async ({
    page,
    openNotebook,
  }) => {
    const [first, second] = block.graph.nodes;
    const diagram = block.create({
      ...block.graph,
      nodes: [
        {
          ...first,
          className: "extra-class",
          style: { position: "fixed", opacity: 0.5 },
          domAttributes: { title: "extra-title" },
        },
        second,
      ],
    });
    await openNotebook(diagram);

    const nodes = blockOf(page, diagram).locator(".react-flow__node");
    await expect(nodes).toHaveCount(2);
    await expect(nodes.first()).toHaveCSS("position", "absolute");
    await expect(nodes.first()).toHaveCSS("opacity", "1");
    await expect(nodes.first()).not.toHaveClass(/extra-class/);
    await expect(nodes.first()).not.toHaveAttribute("title", "extra-title");
  });
}
