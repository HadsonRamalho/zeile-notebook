export const REPORT_PATH = "/api/csp-report";

/**
 * Hosts the browser contacts besides the app and its API, by directive.
 * Everything else the blocks need is served by the app.
 */
const EXTERNAL = {
  connect: [
    // Pyodide and its packages; the Typst compiler and its fonts.
    "https://cdn.jsdelivr.net",
    // Packages a Typst document imports.
    "https://packages.typst.org",
    // Packages a Python block installs with micropip.
    "https://pypi.org",
    "https://files.pythonhosted.org",
    // Fonts of the drawings, embedded in what is exported.
    "https://esm.sh",
  ],
  font: ["https://esm.sh"],
  frame: [
    // Preview of the TSX block in Sandpack mode.
    "https://*.codesandbox.io",
    // Videos of the home page.
    "https://player.vimeo.com",
  ],
};

/**
 * Both schemes of an API address: the notebook opens its WebSocket on the same
 * hosts, and the environment may name them with either one, or with none.
 *
 * @param {string | undefined} address
 */
function apiSources(address) {
  if (!address || address.startsWith("/")) return [];
  const [, scheme = "https", host] =
    address.match(/^(?:(\w+):\/\/)?([^/]+)/) ?? [];
  if (!host) return [];
  const secure = scheme === "https" || scheme === "wss";
  return secure
    ? [`https://${host}`, `wss://${host}`]
    : // On a secure page the WebSocket becomes `wss` whatever the address says.
      [`http://${host}`, `ws://${host}`, `wss://${host}`];
}

/** @param {Record<string, string | undefined>} env */
export function contentSecurityPolicy(env) {
  const desktop =
    env.NEXT_DESKTOP === "1" ||
    env.NEXT_PUBLIC_RUNTIME === "desktop" ||
    env.NODE_ENV === "development";

  const api = [
    ...new Set(
      [
        env.NEXT_PUBLIC_API || "http://localhost:3099",
        env.NEXT_PUBLIC_RUST_NOTEBOOK_API,
        env.NEXT_PUBLIC_WS_URL,
        ...(desktop
          ? [
              env.NEXT_PUBLIC_LOCAL_API || "http://127.0.0.1:3099",
              env.NEXT_PUBLIC_LOCAL_WS,
            ]
          : []),
      ].flatMap(apiSources),
    ),
  ];

  /** @type {Record<string, string[]>} */
  const directives = {
    "default-src": ["'self'"],
    // Next starts from inline scripts. Python, TSX and Sandpack turn text into
    // code, inside frames that inherit this policy.
    "script-src": [
      "'self'",
      "'unsafe-inline'",
      "'unsafe-eval'",
      "'wasm-unsafe-eval'",
    ],
    "style-src": ["'self'", "'unsafe-inline'"],
    // Images in a text block may come from any host, after a click.
    "img-src": ["'self'", "data:", "blob:", "https:", ...api.filter(isHttp)],
    "font-src": ["'self'", "data:", ...EXTERNAL.font],
    "connect-src": ["'self'", "data:", "blob:", ...api, ...EXTERNAL.connect],
    "media-src": ["'self'", "data:", "blob:"],
    "worker-src": ["'self'", "blob:"],
    "frame-src": ["'self'", "blob:", ...EXTERNAL.frame],
    "object-src": ["'none'"],
    "base-uri": ["'self'"],
    "form-action": ["'self'"],
    "frame-ancestors": ["'self'"],
    "report-uri": [REPORT_PATH],
  };
  return Object.entries(directives)
    .map(([name, sources]) => `${name} ${sources.join(" ")}`)
    .join("; ");
}

/** @param {string} source */
function isHttp(source) {
  return source.startsWith("http");
}

/** @param {Record<string, string | undefined>} env */
export function securityHeaders(env) {
  return [
    {
      source: "/(.*)",
      headers: [
        { key: "X-Content-Type-Options", value: "nosniff" },
        { key: "X-Frame-Options", value: "SAMEORIGIN" },
        { key: "Referrer-Policy", value: "strict-origin-when-cross-origin" },
      ],
    },
    {
      // The service worker repeats the requests of the pages, images from any
      // host included, so their limits would not fit it.
      source: "/((?!sw\\.js).*)",
      headers: [
        {
          key: "Content-Security-Policy-Report-Only",
          value: contentSecurityPolicy(env),
        },
      ],
    },
  ];
}
