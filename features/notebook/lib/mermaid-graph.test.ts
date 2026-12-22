import { describe, expect, it } from "vitest";
import {
  contentToMermaidText,
  defaultMermaidContent,
  loadMermaidGraph,
} from "./mermaid-graph";

const saved = {
  direction: "LR",
  nodes: [
    {
      id: "A",
      type: "mermaid",
      position: { x: -12.5, y: 40 },
      data: { label: "Início", shape: "stadium" },
      measured: { width: 96, height: 44 },
      selected: true,
      dragging: false,
    },
    {
      id: "B",
      type: "mermaid",
      position: { x: 200, y: 0 },
      data: { label: "", shape: "diamond" },
    },
  ],
  edges: [
    {
      id: "e-A-B-0",
      source: "A",
      target: "B",
      type: "mermaidEdge",
      data: { label: "Sim" },
    },
    {
      source: "B",
      sourceHandle: "t",
      target: "A",
      targetHandle: null,
      type: "mermaidEdge",
      data: {},
      id: "xy-edge__Bt-A",
      selected: false,
    },
  ],
};

function load(graph: { nodes: unknown[]; edges?: unknown[] }) {
  return loadMermaidGraph(JSON.stringify({ edges: [], ...graph }));
}

describe("loadMermaidGraph", () => {
  it("returns a graph saved by the editor byte for byte", () => {
    const content = JSON.stringify(saved);

    expect(JSON.stringify(loadMermaidGraph(content))).toBe(content);
  });

  it("round trips the default diagram", () => {
    const graph = loadMermaidGraph(defaultMermaidContent);

    expect(graph.nodes.map((n) => n.data.label)).toEqual([
      "Início",
      "Decisão",
      "Fim",
    ]);
    expect(loadMermaidGraph(JSON.stringify(graph))).toEqual(graph);
    expect(contentToMermaidText(JSON.stringify(graph))).toContain('|"Sim"|');
  });

  it("keeps only the known fields of a node", () => {
    const extra = {
      style: { position: "fixed" },
      domAttributes: { title: "x" },
      className: "x",
      ariaLabel: "x",
      zIndex: 9999,
      width: 5000,
      parentId: "B",
    };
    const [node] = load({
      nodes: [
        {
          ...saved.nodes[0],
          ...extra,
          data: { ...saved.nodes[0]?.data, extra: 1 },
        },
      ],
    }).nodes;

    expect(node).toEqual(saved.nodes[0]);
  });

  it("keeps only the known fields of an edge", () => {
    const extra = {
      style: { position: "fixed" },
      domAttributes: { title: "x" },
      className: "x",
      markerEnd: "x",
      zIndex: 9999,
    };
    const { edges } = load({
      nodes: saved.nodes,
      edges: [{ ...saved.edges[0], ...extra, data: { label: "Sim", extra } }],
    });

    expect(edges).toEqual([saved.edges[0]]);
  });

  it("replaces invalid values with safe defaults", () => {
    const { nodes } = load({
      nodes: [
        {
          id: "A",
          position: { x: "1", y: 2 },
          data: { label: {}, shape: "x" },
        },
        { id: "B", type: "group", measured: { width: null, height: 1 } },
      ],
    });

    expect(nodes).toEqual([
      {
        id: "A",
        type: "mermaid",
        position: { x: 0, y: 0 },
        data: { label: "", shape: "rect" },
      },
      {
        id: "B",
        type: "mermaid",
        position: { x: 0, y: 0 },
        data: { label: "", shape: "rect" },
      },
    ]);
  });

  it("does not accept a position that overflows to infinity", () => {
    const [node] = loadMermaidGraph(
      '{"nodes":[{"id":"A","position":{"x":1e999,"y":0}}],"edges":[]}',
    ).nodes;

    expect(node?.position).toEqual({ x: 0, y: 0 });
  });

  it("drops entries that cannot be a node or an edge", () => {
    const graph = load({
      nodes: [null, 1, "A", [], {}, { id: 3 }, saved.nodes[1]],
      edges: [null, { id: "e" }, { id: "e", source: "A", target: {} }],
    });

    expect(graph.nodes).toEqual([saved.nodes[1]]);
    expect(graph.edges).toEqual([]);
  });

  it.each([
    "null",
    "5",
    "[]",
    '"x"',
    '{"nodes":{}}',
    "{",
  ])("does not throw for %s", (content) => {
    expect(() => loadMermaidGraph(content)).not.toThrow();
  });
});
