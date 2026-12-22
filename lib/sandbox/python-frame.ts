import {
  MAX_FIGURE_BYTES,
  MAX_FIGURES,
  MAX_TEXT_LENGTH,
  PYODIDE_BASE_URL,
  type ToPython,
} from "./python-protocol";

/**
 * Matplotlib backend for a worker, which has no document to draw on:
 * `plt.show()` hands the open figures over as PNG files.
 */
const MATPLOTLIB_BACKEND = `
import io

from matplotlib._pylab_helpers import Gcf
from matplotlib.backend_bases import FigureManagerBase
from matplotlib.backends.backend_agg import FigureCanvasAgg

import _zeile_output

FigureCanvas = FigureCanvasAgg
FigureManager = FigureManagerBase


def show(*args, **kwargs):
    for manager in Gcf.get_all_fig_managers():
        file = io.BytesIO()
        manager.canvas.figure.savefig(file, format="png")
        _zeile_output.figure(file.getvalue())
    Gcf.destroy_all()
`;

const PYTHON_SETUP = `
import builtins


def _input(prompt="", /):
    raise RuntimeError("input() is not available here: assign the value to a variable instead")


builtins.input = _input
del builtins, _input
`;

/** Runs in the worker, next to the user's code. */
export const PYTHON_WORKER_SOURCE = `
const BASE_URL = ${JSON.stringify(PYODIDE_BASE_URL)};
const MAX_TEXT_LENGTH = ${MAX_TEXT_LENGTH};
const MAX_FIGURES = ${MAX_FIGURES};
const MAX_FIGURE_BYTES = ${MAX_FIGURE_BYTES};

const send = self.postMessage.bind(self);
const networkFetch = self.fetch.bind(self);
const assetRequests = new Map();
let nextAssetRequest = 1;

function requestAsset(name, integrity) {
  return new Promise((resolve) => {
    const request = nextAssetRequest++;
    assetRequests.set(request, resolve);
    send({ type: "asset", request, name, integrity });
  });
}

// The service worker does not see downloads made from an opaque origin, and the
// browser may not cache them, so the page downloads the Pyodide files.
self.fetch = async (input, init) => {
  const url = typeof input === "string" ? input : (input.url ?? String(input));
  if (!url.startsWith(BASE_URL)) return networkFetch(input, init);

  const name = url.slice(BASE_URL.length);
  const body = await requestAsset(name, init?.integrity || undefined);
  if (!body) throw new TypeError("Failed to fetch " + url);
  return new Response(body, {
    headers: {
      "Content-Type": name.endsWith(".wasm")
        ? "application/wasm"
        : "application/octet-stream",
    },
  });
};

let current = null;

function startOutput() {
  current = { output: "", figures: [], figureBytes: 0, truncated: false };
  return current;
}

function clip(target, text, room) {
  if (text.length > room) target.truncated = true;
  return text.slice(0, Math.max(room, 0));
}

function print(text) {
  if (!current) return;
  current.output += clip(
    current,
    text + "\\n",
    MAX_TEXT_LENGTH - current.output.length,
  );
}

function addFigure(file) {
  const png = file.toJs();
  file.destroy();
  if (!current) return;
  if (
    current.figures.length >= MAX_FIGURES ||
    current.figureBytes + png.byteLength > MAX_FIGURE_BYTES
  ) {
    current.truncated = true;
    return;
  }
  current.figureBytes += png.byteLength;
  current.figures.push(png);
}

async function start() {
  const scripts = ["pyodide.js", "pyodide.asm.js"];
  const sources = await Promise.all(
    scripts.map(async (name) => (await self.fetch(BASE_URL + name)).text()),
  );
  scripts.forEach((name, index) => {
    (0, eval)(sources[index] + "\\n//# sourceURL=" + BASE_URL + name);
  });

  const pyodide = await self.loadPyodide({
    indexURL: BASE_URL,
    env: { MPLBACKEND: "module://zeile_matplotlib" },
  });
  pyodide.registerJsModule("_zeile_output", { figure: addFigure });
  pyodide.FS.writeFile(
    "/lib/python3.11/site-packages/zeile_matplotlib.py",
    ${JSON.stringify(MATPLOTLIB_BACKEND)},
  );
  pyodide.runPython(${JSON.stringify(PYTHON_SETUP)});
  return pyodide;
}

function isUsable(pyodide) {
  try {
    pyodide.runPython("None");
    return true;
  } catch {
    return false;
  }
}

async function run(pyodide, id, code) {
  const target = startOutput();
  send({ type: "preparing", id });
  try {
    pyodide.setStdout({ batched: print });
    await pyodide.loadPackagesFromImports(code);
    send({ type: "executing", id });
    const value = await pyodide.runPythonAsync(code);
    const result =
      value === undefined
        ? undefined
        : clip(target, String(value), MAX_TEXT_LENGTH);
    send({
      type: "succeeded",
      id,
      output: target.output,
      result,
      figures: target.figures,
      truncated: target.truncated,
    });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    send({
      type: "failed",
      id,
      error: message.slice(0, MAX_TEXT_LENGTH),
      usable: isUsable(pyodide),
    });
  } finally {
    current = null;
  }
}

const started = start();
started.then(
  () => send({ type: "ready" }),
  () => send({ type: "unavailable" }),
);

self.onmessage = async ({ data }) => {
  if (data.type === "asset") {
    assetRequests.get(data.request)?.(data.body);
    assetRequests.delete(data.request);
  } else if (data.type === "run") {
    await run(await started, data.id, data.code);
  }
};
`;

// Enough for every package of a program to be requested at once.
const MAX_UNANSWERED_MESSAGES = 1000;

/**
 * Runs in the frame, out of reach of the user's code: relays messages and cuts
 * a worker that floods the page.
 */
export const PYTHON_RELAY_SOURCE = `
window.addEventListener("message", function connect(event) {
  const port = event.ports[0];
  if (event.source !== window.parent || !port) return;
  window.removeEventListener("message", connect);

  const worker = new Worker(
    URL.createObjectURL(
      new Blob([${JSON.stringify(PYTHON_WORKER_SOURCE).replaceAll("<", "\\u003c")}], {
        type: "text/javascript",
      }),
    ),
  );
  const stop = () => {
    worker.onmessage = null;
    worker.terminate();
    port.postMessage({ type: "crashed" });
  };

  let started = false;
  let unanswered = 0;
  worker.onmessage = ({ data }) => {
    started = true;
    unanswered += 1;
    if (unanswered > ${MAX_UNANSWERED_MESSAGES}) stop();
    else port.postMessage(data);
  };
  // After the start, an uncaught error is one more error of the user's code.
  worker.onerror = () => {
    if (!started) stop();
  };

  port.onmessage = ({ data }) => {
    unanswered = 0;
    worker.postMessage(data, data.body ? [data.body] : []);
  };
});
`;

export interface PythonChannel {
  send: (message: ToPython) => void;
  close: () => void;
}

/**
 * Opens an empty Python environment in a hidden frame. Without
 * `allow-same-origin` the frame, and the worker it creates, get an opaque
 * origin: a worker created by the page itself would share the app's origin.
 *
 * Messages arrive only through the private port, so no other window can talk
 * in the environment's place.
 */
export function openPythonFrame(
  onMessage: (message: unknown) => void,
): PythonChannel {
  const { port1: port, port2: framePort } = new MessageChannel();
  port.onmessage = ({ data }) => onMessage(data);

  const frame = document.createElement("iframe");
  frame.setAttribute("sandbox", "allow-scripts");
  frame.referrerPolicy = "no-referrer";
  frame.title = "Python";
  frame.hidden = true;
  frame.srcdoc = `<!DOCTYPE html><meta charset="utf-8"><script>${PYTHON_RELAY_SOURCE}</script>`;
  frame.addEventListener(
    "load",
    () => frame.contentWindow?.postMessage("connect", "*", [framePort]),
    { once: true },
  );
  document.body.append(frame);

  return {
    send: (message) =>
      port.postMessage(
        message,
        message.type === "asset" && message.body ? [message.body] : [],
      ),
    close: () => {
      port.onmessage = null;
      port.close();
      frame.remove();
    },
  };
}
