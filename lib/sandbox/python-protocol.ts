/** Messages exchanged between the page and the isolated Python environment. */

export const PYODIDE_BASE_URL =
  "https://cdn.jsdelivr.net/pyodide/v0.25.0/full/";

/**
 * The files Python starts from. Packages are checked against the hashes in
 * `pyodide-lock.json`.
 */
export const PYODIDE_INTEGRITY: ReadonlyMap<string, string> = new Map([
  [
    "pyodide.js",
    "sha384-b4IZetZNE8bVncsQqlcH4ZZFC58BslGU2LVj47xUtIMOw72axMESbPe8spBylXnd",
  ],
  [
    "pyodide.asm.js",
    "sha384-Pi2F19KmmsPcmyfqO+9VXOJr0ADDi2/PvUaBFCJPSycHUCUy8bXDSR/GfX4NordU",
  ],
  [
    "pyodide.asm.wasm",
    "sha384-rRGENAGMVMFqlUlfKUom/hKaYCJZyq9ngvA4jOJccxdyU6KLcMck5Q+1KpnBebBG",
  ],
  [
    "pyodide-lock.json",
    "sha384-DCVAOT1rHrDaFvFCTQlMo+NleRy6fiFfOkr722NmRY6gGCBHNXGU/T2WuVfd3puD",
  ],
  [
    "python_stdlib.zip",
    "sha384-7EP6Q5xL4RBy8eutll4FI8QhZFCaWZ7doJVB3in/RyAHndWblbCpTBYHUfdz4+Tb",
  ],
]);

export const MAX_TEXT_LENGTH = 1024 * 1024;
export const MAX_FIGURES = 20;
export const MAX_FIGURE_BYTES = 16 * 1024 * 1024;

export type ToPython =
  | { type: "run"; id: number; code: string }
  | { type: "asset"; request: number; body: ArrayBuffer | null };

export interface PythonOutput {
  output: string;
  result: string | undefined;
  /** PNG files, in the order the program showed them. */
  figures: Uint8Array<ArrayBuffer>[];
  /** Part of what the program produced went over a limit and was dropped. */
  truncated: boolean;
}

export type FromPython =
  | { type: "ready" }
  | { type: "unavailable" }
  | { type: "crashed" }
  | {
      type: "asset";
      request: number;
      name: string;
      integrity: string | undefined;
    }
  | { type: "preparing"; id: number }
  | { type: "executing"; id: number }
  | ({ type: "succeeded"; id: number } & PythonOutput)
  | { type: "failed"; id: number; error: string; usable: boolean };

const PNG_SIGNATURE = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
// A file of the Pyodide distribution: a bare name, never a path.
const ASSET_NAME = /^[A-Za-z0-9][A-Za-z0-9._+-]{0,199}$/;
const INTEGRITY = /^sha(256|384|512)-[A-Za-z0-9+/]+={0,2}$/;

function isId(value: unknown): value is number {
  return Number.isSafeInteger(value);
}

function isPng(value: unknown): value is Uint8Array<ArrayBuffer> {
  return (
    value instanceof Uint8Array &&
    PNG_SIGNATURE.every((byte, index) => value[index] === byte)
  );
}

function parseSucceeded(
  id: number,
  data: Record<string, unknown>,
): FromPython | null {
  const { output, result, figures } = data;
  if (typeof output !== "string") return null;
  if (result !== undefined && typeof result !== "string") return null;
  if (!Array.isArray(figures)) return null;

  let truncated =
    data.truncated === true ||
    output.length > MAX_TEXT_LENGTH ||
    (result?.length ?? 0) > MAX_TEXT_LENGTH;

  const accepted: Uint8Array<ArrayBuffer>[] = [];
  let bytes = 0;
  for (const figure of figures.slice(0, MAX_FIGURES)) {
    if (!isPng(figure)) return null;
    bytes += figure.byteLength;
    if (bytes > MAX_FIGURE_BYTES) break;
    accepted.push(figure);
  }
  if (accepted.length < figures.length) truncated = true;

  return {
    type: "succeeded",
    id,
    output: output.slice(0, MAX_TEXT_LENGTH),
    result: result?.slice(0, MAX_TEXT_LENGTH),
    figures: accepted,
    truncated,
  };
}

/**
 * The code being run controls everything on the other side, so nothing in the
 * message is assumed: whatever is not exactly an expected message is `null`.
 */
export function parseFromPython(message: unknown): FromPython | null {
  if (typeof message !== "object" || message === null) return null;
  const data = message as Record<string, unknown>;

  switch (data.type) {
    case "ready":
    case "unavailable":
    case "crashed":
      return { type: data.type };
    case "asset": {
      const { request, name, integrity } = data;
      if (!isId(request)) return null;
      if (typeof name !== "string" || !ASSET_NAME.test(name)) return null;
      if (integrity === undefined)
        return { type: "asset", request, name, integrity };
      if (typeof integrity !== "string" || !INTEGRITY.test(integrity))
        return null;
      return { type: "asset", request, name, integrity };
    }
    case "preparing":
    case "executing":
      return isId(data.id) ? { type: data.type, id: data.id } : null;
    case "succeeded":
      return isId(data.id) ? parseSucceeded(data.id, data) : null;
    case "failed":
      if (!isId(data.id) || typeof data.error !== "string") return null;
      return {
        type: "failed",
        id: data.id,
        error: data.error.slice(0, MAX_TEXT_LENGTH),
        usable: data.usable === true,
      };
    default:
      return null;
  }
}
