import * as Automerge from "@automerge/automerge";
import { describe, expect, it } from "vitest";
import type { Block, DrawingElement } from "@/types/block-types";
import type { Notebook } from "@/types/notebook-types";
import {
  readSceneElements,
  sceneSignature,
  withoutEmbeddedPages,
  writeSceneElements,
} from "./drawing-scene";

function element(
  id: string,
  extra: Record<string, unknown> = {},
): DrawingElement {
  return {
    id,
    version: 1,
    type: "rectangle",
    x: 0,
    y: 0,
    width: 10,
    height: 10,
    ...extra,
  };
}

function notebook(blocks: Block[]): Notebook {
  return {
    id: "nb-1",
    title: "Caderno",
    userId: null,
    teamId: null,
    isPublic: false,
    createdAt: "2026-07-29T00:00:00Z",
    updatedAt: "2026-07-29T00:00:00Z",
    tags: [],
    blocks,
  };
}

function drawingBlock(
  id: string,
  elements: Record<string, DrawingElement> | undefined = {},
): Block {
  return {
    id,
    title: "Desenho",
    type: "drawing",
    content: "",
    ...(elements === undefined ? {} : { scene: { elements } }),
  };
}

describe("readSceneElements", () => {
  it("devolve os elementos do bloco pedido", () => {
    const doc = notebook([
      drawingBlock("b1", { e1: element("e1"), e2: element("e2") }),
    ]);

    expect(
      readSceneElements(doc, "b1")
        .map((e) => e.id)
        .sort(),
    ).toEqual(["e1", "e2"]);
  });

  it("devolve vazio para doc nulo, bloco inexistente ou bloco sem scene", () => {
    const doc = notebook([drawingBlock("b1", undefined)]);

    expect(readSceneElements(null, "b1")).toEqual([]);
    expect(readSceneElements(doc, "inexistente")).toEqual([]);
    expect(readSceneElements(doc, "b1")).toEqual([]);
  });
});

describe("writeSceneElements", () => {
  it("creates a scene when the block does not have one yet", () => {
    const doc = notebook([drawingBlock("b1", undefined)]);

    writeSceneElements(doc, "b1", [element("e1")]);

    expect(Object.keys(doc.blocks[0]?.scene?.elements ?? {})).toEqual(["e1"]);
  });

  it("does nothing when the block does not exist", () => {
    const doc = notebook([drawingBlock("b1")]);

    expect(() =>
      writeSceneElements(doc, "outro", [element("e1")]),
    ).not.toThrow();
    expect(doc.blocks[0]?.scene?.elements).toEqual({});
  });

  it("remove do scene os elementos ausentes da lista de entrada", () => {
    const doc = notebook([
      drawingBlock("b1", { e1: element("e1"), e2: element("e2") }),
    ]);

    writeSceneElements(doc, "b1", [element("e1")]);

    expect(Object.keys(doc.blocks[0]?.scene?.elements ?? {})).toEqual(["e1"]);
  });

  it("writes a deep copy, not a reference to the input object", () => {
    const doc = notebook([drawingBlock("b1")]);
    const entrada = element("e1", { points: [[0, 0]] });

    writeSceneElements(doc, "b1", [entrada]);
    const gravado = doc.blocks[0]?.scene?.elements.e1;

    expect(gravado).not.toBe(entrada);
    expect(gravado).toEqual(entrada);
  });

  it("rewrites when the content actually changes", () => {
    const doc = notebook([drawingBlock("b1", { e1: element("e1") })]);
    const antes = doc.blocks[0]?.scene?.elements.e1;

    writeSceneElements(doc, "b1", [element("e1", { width: 999 })]);
    const depois = doc.blocks[0]?.scene?.elements.e1;

    expect(depois).not.toBe(antes);
    expect(depois?.width).toBe(999);
  });

  it("echo-loop invariant: does not rewrite when only volatile fields change", () => {
    const doc = notebook([
      drawingBlock("b1", {
        e1: element("e1", {
          version: 1,
          versionNonce: 111,
          updated: 1,
          seed: 7,
        }),
      }),
    ]);
    const antes = doc.blocks[0]?.scene?.elements.e1;

    writeSceneElements(doc, "b1", [
      element("e1", { version: 2, versionNonce: 222, updated: 2, seed: 8 }),
    ]);

    expect(doc.blocks[0]?.scene?.elements.e1).toBe(antes);
  });

  it("echo-loop invariant: a repeated call with the same content is a no-op", () => {
    const doc = notebook([drawingBlock("b1")]);
    writeSceneElements(doc, "b1", [element("e1")]);
    const antes = doc.blocks[0]?.scene?.elements.e1;

    writeSceneElements(doc, "b1", [element("e1")]);

    expect(doc.blocks[0]?.scene?.elements.e1).toBe(antes);
  });

  it("rewrites when a non-volatile field changes together with volatile ones", () => {
    const doc = notebook([
      drawingBlock("b1", { e1: element("e1", { version: 1, x: 0 }) }),
    ]);
    const antes = doc.blocks[0]?.scene?.elements.e1;

    writeSceneElements(doc, "b1", [element("e1", { version: 2, x: 5 })]);

    expect(doc.blocks[0]?.scene?.elements.e1).not.toBe(antes);
  });

  it("treats isDeleted as content, not as a volatile field", () => {
    const doc = notebook([
      drawingBlock("b1", { e1: element("e1", { isDeleted: false }) }),
    ]);
    const antes = doc.blocks[0]?.scene?.elements.e1;

    writeSceneElements(doc, "b1", [element("e1", { isDeleted: true })]);

    expect(doc.blocks[0]?.scene?.elements.e1).not.toBe(antes);
  });
});

describe("sceneSignature", () => {
  it("ignora a ordem dos elementos", () => {
    const a = element("a");
    const b = element("b");

    expect(sceneSignature([a, b])).toBe(sceneSignature([b, a]));
  });

  it("ignora a ordem das chaves dentro do elemento", () => {
    const a = { id: "a", version: 1, x: 1, y: 2 } as DrawingElement;
    const b = { y: 2, x: 1, version: 1, id: "a" } as DrawingElement;

    expect(sceneSignature([a])).toBe(sceneSignature([b]));
  });

  it("ignores volatile fields", () => {
    const antes = element("a", {
      version: 1,
      versionNonce: 1,
      updated: 1,
      seed: 1,
    });
    const depois = element("a", {
      version: 9,
      versionNonce: 9,
      updated: 9,
      seed: 9,
    });

    expect(sceneSignature([antes])).toBe(sceneSignature([depois]));
  });

  it("changes when the content changes", () => {
    expect(sceneSignature([element("a", { x: 0 })])).not.toBe(
      sceneSignature([element("a", { x: 1 })]),
    );
  });

  it("changes when an element is removed", () => {
    expect(sceneSignature([element("a"), element("b")])).not.toBe(
      sceneSignature([element("a")]),
    );
  });

  it("changes when an element is marked as deleted", () => {
    expect(sceneSignature([element("a", { isDeleted: false })])).not.toBe(
      sceneSignature([element("a", { isDeleted: true })]),
    );
  });

  it("is stable for an empty scene", () => {
    expect(sceneSignature([])).toBe("");
  });

  it("sobrevive a round-trip por JSON, como no CRDT", () => {
    const els = [element("a", { nested: { b: 1, a: 2 }, list: [1, 2, 3] })];
    const roundTrip = JSON.parse(JSON.stringify(els)) as DrawingElement[];

    expect(sceneSignature(roundTrip)).toBe(sceneSignature(els));
  });
});

const EMBEDDED_TYPES = ["iframe", "embeddable", "magicframe"];

describe("embedded pages in a scene", () => {
  const shapes = [
    element("rect", { link: "https://example.com/doc" }),
    element("frame", { type: "frame", name: "Quadro" }),
    element("text", { type: "text", text: "iframe", frameId: "frame" }),
    element("arrow", {
      type: "arrow",
      points: [
        [0, 0],
        [5, 5],
      ],
    }),
  ];

  it("keeps every other element untouched on a read and write round trip", () => {
    const doc = notebook([drawingBlock("b1")]);

    writeSceneElements(doc, "b1", shapes);

    expect(readSceneElements(doc, "b1")).toEqual(shapes);
  });

  it("returns the same list when there is nothing to leave out", () => {
    expect(withoutEmbeddedPages(shapes)).toBe(shapes);
  });

  it.each(EMBEDDED_TYPES)("leaves %s out when reading", (type) => {
    const doc = notebook([
      drawingBlock("b1", {
        rect: element("rect"),
        page: element("page", { type, link: "https://example.com" }),
      }),
    ]);

    expect(readSceneElements(doc, "b1").map((e) => e.id)).toEqual(["rect"]);
  });

  it.each(EMBEDDED_TYPES)("leaves %s out when writing", (type) => {
    const doc = notebook([drawingBlock("b1")]);

    writeSceneElements(doc, "b1", [
      element("rect"),
      element("page", { type, link: "https://example.com" }),
    ]);

    expect(Object.keys(doc.blocks[0]?.scene?.elements ?? {})).toEqual(["rect"]);
  });

  it("ignores entries that are not elements", () => {
    const doc = notebook([
      drawingBlock("b1", {
        rect: element("rect"),
        broken: null as unknown as DrawingElement,
      }),
    ]);

    expect(readSceneElements(doc, "b1").map((e) => e.id)).toEqual(["rect"]);
  });
});

// Mirrors the guard in drawing-cell.tsx over real documents: commits only when
// the signature of the visible scene differs from the last synced one.
class Replica {
  commits = 0;
  private synced: string;

  constructor(public doc: Automerge.Doc<Notebook>) {
    this.synced = sceneSignature(this.visible());
  }

  visible() {
    return readSceneElements(this.doc, "b1");
  }

  onCanvasChange(received: readonly DrawingElement[]) {
    const elements = withoutEmbeddedPages(received);
    const signature = sceneSignature(elements);
    if (signature === this.synced) return;
    this.synced = signature;
    this.commits++;
    this.doc = Automerge.change(this.doc, (d) =>
      writeSceneElements(d, "b1", elements),
    );
  }

  receive(other: Replica) {
    this.doc = Automerge.merge(this.doc, Automerge.clone(other.doc));
    const remote = this.visible();
    this.synced = sceneSignature(remote);
    // The canvas reports every scene it is given, with bumped versions.
    this.onCanvasChange(
      remote.map((e) => ({ ...e, version: e.version + 1, versionNonce: 9 })),
    );
  }
}

describe("replicas sharing an old scene with an embedded page", () => {
  function replicas() {
    const base = Automerge.from(
      notebook([
        drawingBlock("b1", {
          rect: element("rect"),
          circle: element("circle", { type: "ellipse" }),
          page: element("page", { type: "embeddable", link: "https://a.test" }),
        }),
      ]) as unknown as Record<string, unknown>,
    ) as unknown as Automerge.Doc<Notebook>;
    return [
      new Replica(Automerge.clone(base)),
      new Replica(Automerge.clone(base)),
    ] as const;
  }

  const ids = (replica: Replica) =>
    replica
      .visible()
      .map((e) => e.id)
      .sort();

  it("does not write anything just by opening the scene", () => {
    const [a, b] = replicas();
    const before = Automerge.getHeads(a.doc);

    a.onCanvasChange(a.visible());
    b.onCanvasChange(b.visible());
    a.receive(b);
    b.receive(a);

    expect(a.commits + b.commits).toBe(0);
    expect(Automerge.getHeads(a.doc)).toEqual(before);
  });

  it("settles after one edit and keeps the other elements", () => {
    const [a, b] = replicas();

    a.onCanvasChange([...a.visible(), element("new")]);
    for (let round = 0; round < 5; round++) {
      b.receive(a);
      a.receive(b);
    }

    expect(a.commits).toBe(1);
    expect(b.commits).toBe(0);
    expect(ids(a)).toEqual(["circle", "new", "rect"]);
    expect(ids(b)).toEqual(ids(a));
    expect(Automerge.getHeads(b.doc)).toEqual(Automerge.getHeads(a.doc));
  });

  it("keeps the edits both replicas made at the same time", () => {
    const [a, b] = replicas();

    a.onCanvasChange([...a.visible(), element("from-a")]);
    b.onCanvasChange([...b.visible(), element("from-b")]);
    for (let round = 0; round < 5; round++) {
      a.receive(b);
      b.receive(a);
    }

    expect(a.commits + b.commits).toBe(2);
    expect(ids(a)).toEqual(["circle", "from-a", "from-b", "rect"]);
    expect(ids(b)).toEqual(ids(a));
  });

  it("does not commit when the canvas receives only an embedded page", () => {
    const [a] = replicas();

    a.onCanvasChange([...a.visible(), element("extra", { type: "iframe" })]);

    expect(a.commits).toBe(0);
  });
});
