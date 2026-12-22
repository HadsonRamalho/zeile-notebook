import { catchErrorSync } from "@catcherjs/core";
import type { Edge } from "@xyflow/react";
import type { SchemaTableNode } from "@/features/notebook/components/blocks/database-schema/schema-table-node";
import {
  isRecord,
  pickFields,
  type RawRecord,
  readGraphEdges,
  readGraphNodes,
  readString,
} from "./graph-fields";

export interface DatabaseSchemaGraph {
  nodes: SchemaTableNode[];
  edges: Edge[];
}

const emptyGraph: DatabaseSchemaGraph = { nodes: [], edges: [] };

// content saved before fields had their own `id` used the field's name as
// the handle id; here every field without a stable `id` gets one, preserving
// existing connections by using the old handle (the field's name) as the
// migration reference.
function withStableFieldIds(graph: DatabaseSchemaGraph): DatabaseSchemaGraph {
  let changed = false;
  const idByOldHandle = new Map<string, string>();

  const nodes = graph.nodes.map((node) => {
    const schema = node.data?.schema;
    if (!Array.isArray(schema)) return node;

    const nextSchema = schema.map((field) => {
      if (field.id) return field;
      changed = true;
      const newId = crypto.randomUUID();
      idByOldHandle.set(`${node.id}:${field.title}`, newId);
      return { ...field, id: newId };
    });

    return changed
      ? { ...node, data: { ...node.data, schema: nextSchema } }
      : node;
  });

  if (!changed) return graph;

  const edges = graph.edges.map((edge) => {
    const sourceKey = `${edge.source}:${edge.sourceHandle}`;
    const targetKey = `${edge.target}:${edge.targetHandle}`;
    const sourceHandle =
      idByOldHandle.get(sourceKey) ?? edge.sourceHandle ?? null;
    const targetHandle =
      idByOldHandle.get(targetKey) ?? edge.targetHandle ?? null;
    return { ...edge, sourceHandle, targetHandle };
  });

  return { nodes, edges };
}

function readField(field: unknown): RawRecord[] {
  if (!isRecord(field)) return [];
  const picked = pickFields(field, {
    id: readString,
    title: readString,
    type: readString,
  });
  picked.title ??= "";
  picked.type ??= "";
  return [picked];
}

function readTableData(data: RawRecord): RawRecord {
  const picked = pickFields(data, {
    label: readString,
    schema: (schema) =>
      Array.isArray(schema) ? schema.flatMap(readField) : undefined,
  });
  picked.label ??= "";
  picked.schema ??= [];
  return picked;
}

export function loadDatabaseSchemaGraph(content: string): DatabaseSchemaGraph {
  if (!content) return emptyGraph;
  // old/invalid content: start from an empty schema
  const result = catchErrorSync((): unknown => JSON.parse(content));
  if (result.isOk()) {
    const parsed = result.data;
    if (
      isRecord(parsed) &&
      Array.isArray(parsed.nodes) &&
      Array.isArray(parsed.edges)
    ) {
      return withStableFieldIds({
        nodes: readGraphNodes(
          parsed.nodes,
          "schemaTable",
          readTableData,
        ) as unknown as SchemaTableNode[],
        edges: readGraphEdges(parsed.edges, "deletable") as unknown as Edge[],
      });
    }
  }
  return emptyGraph;
}
