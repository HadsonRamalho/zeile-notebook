export type RawRecord = Record<string, unknown>;

// Returns `undefined` when the value does not have the expected type.
type FieldReader = (value: unknown) => unknown;

export type FieldReaders = Record<string, FieldReader>;

export function isRecord(value: unknown): value is RawRecord {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

// Copies only the known fields, in the order they were saved: the cells
// compare serialized graphs, so reordering keys would look like an edit.
export function pickFields(raw: RawRecord, readers: FieldReaders): RawRecord {
  const picked: RawRecord = {};
  for (const [key, value] of Object.entries(raw)) {
    if (!Object.hasOwn(readers, key)) continue;
    const read = readers[key]?.(value);
    if (read !== undefined) picked[key] = read;
  }
  return picked;
}

export const readString: FieldReader = (value) =>
  typeof value === "string" ? value : undefined;

export const readBoolean: FieldReader = (value) =>
  typeof value === "boolean" ? value : undefined;

const readFinite: FieldReader = (value) =>
  Number.isFinite(value) ? value : undefined;

const readHandle: FieldReader = (value) =>
  value === null ? null : readString(value);

function readNumbers(first: string, second: string): FieldReader {
  const readers = { [first]: readFinite, [second]: readFinite };
  return (value) => {
    if (!isRecord(value)) return undefined;
    const picked = pickFields(value, readers);
    return first in picked && second in picked ? picked : undefined;
  };
}

const NODE_READERS: FieldReaders = {
  id: readString,
  type: readString,
  position: readNumbers("x", "y"),
  measured: readNumbers("width", "height"),
  selected: readBoolean,
  dragging: readBoolean,
};

const EDGE_READERS: FieldReaders = {
  id: readString,
  type: readString,
  source: readString,
  target: readString,
  sourceHandle: readHandle,
  targetHandle: readHandle,
  selected: readBoolean,
};

export function readGraphNodes(
  raw: readonly unknown[],
  type: string,
  readData: (data: RawRecord) => RawRecord,
): RawRecord[] {
  return raw.flatMap((entry) => {
    if (!isRecord(entry)) return [];
    const node = pickFields(entry, {
      ...NODE_READERS,
      data: (data) => (isRecord(data) ? readData(data) : undefined),
    });
    if (!node.id) return [];
    node.type = type;
    node.position ??= { x: 0, y: 0 };
    node.data ??= readData({});
    return [node];
  });
}

export function readGraphEdges(
  raw: readonly unknown[],
  type: string,
  readData?: (data: RawRecord) => RawRecord,
): RawRecord[] {
  return raw.flatMap((entry) => {
    if (!isRecord(entry)) return [];
    const edge = pickFields(entry, {
      ...EDGE_READERS,
      ...(readData
        ? { data: (data: unknown) => (isRecord(data) ? readData(data) : {}) }
        : {}),
    });
    if (!edge.id || !edge.source || !edge.target) return [];
    edge.type = type;
    return [edge];
  });
}
