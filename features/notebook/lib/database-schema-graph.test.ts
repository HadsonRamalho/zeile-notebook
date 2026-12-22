import { describe, expect, it } from "vitest";
import { loadDatabaseSchemaGraph } from "./database-schema-graph";

const saved = {
  nodes: [
    {
      id: "users",
      type: "schemaTable",
      position: { x: 0, y: 12 },
      data: {
        label: "users",
        schema: [{ id: "users-id", title: "id", type: "uuid" }],
      },
      measured: { width: 288, height: 90 },
      selected: false,
      dragging: false,
    },
  ],
  edges: [
    {
      id: "self",
      type: "deletable",
      source: "users",
      target: "users",
      sourceHandle: "users-id",
      targetHandle: "users-id",
      selected: true,
    },
  ],
};

describe("loadDatabaseSchemaGraph", () => {
  it("returns a schema saved by the editor byte for byte", () => {
    const content = JSON.stringify(saved);

    expect(JSON.stringify(loadDatabaseSchemaGraph(content))).toBe(content);
  });

  it("gives ids to fields saved without one and moves their connections", () => {
    const graph = loadDatabaseSchemaGraph(
      JSON.stringify({
        nodes: [
          {
            ...saved.nodes[0],
            data: { label: "users", schema: [{ title: "id", type: "uuid" }] },
          },
        ],
        edges: [{ ...saved.edges[0], sourceHandle: "id", targetHandle: "id" }],
      }),
    );
    const fieldId = graph.nodes[0]?.data.schema[0]?.id;

    expect(fieldId).toBeTruthy();
    expect(graph.edges[0]?.sourceHandle).toBe(fieldId);
    expect(graph.edges[0]?.targetHandle).toBe(fieldId);
  });

  it("keeps only the known fields", () => {
    const extra = {
      style: { position: "fixed" },
      domAttributes: {},
      zIndex: 9,
    };
    const graph = loadDatabaseSchemaGraph(
      JSON.stringify({
        nodes: [{ ...saved.nodes[0], ...extra }],
        edges: [{ ...saved.edges[0], ...extra, markerEnd: "x", data: {} }],
      }),
    );

    expect(graph).toEqual(saved);
  });

  it("tolerates invalid tables and fields", () => {
    const graph = loadDatabaseSchemaGraph(
      JSON.stringify({
        nodes: [
          null,
          { id: "a", data: null },
          {
            id: "b",
            data: { label: 1, schema: [null, { id: "f", title: {} }] },
          },
        ],
        edges: [null],
      }),
    );

    expect(graph.nodes.map((n) => n.data)).toEqual([
      { label: "", schema: [] },
      { label: "", schema: [{ id: "f", title: "", type: "" }] },
    ]);
    expect(graph.edges).toEqual([]);
  });

  it.each([
    "",
    "null",
    "5",
    "[]",
    "{",
    '{"nodes":{}}',
  ])("starts empty for %j", (content) => {
    expect(loadDatabaseSchemaGraph(content)).toEqual({ nodes: [], edges: [] });
  });
});
