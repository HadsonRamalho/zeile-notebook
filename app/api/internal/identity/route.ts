import { createHmac } from "node:crypto";

export const dynamic = "force-dynamic";

const NONCE = /^[0-9a-f]{64}$/i;

/**
 * Lets the desktop shell confirm that it is talking to the Next server it started. The shell
 * passes the secret through the environment; without it (cloud) the route does not exist.
 */
export function GET(request: Request) {
  const secret = process.env.ZEILE_SHELL_TOKEN?.trim();
  if (!secret) return new Response(null, { status: 404 });

  const nonce = request.headers.get("x-zeile-shell-nonce") ?? "";
  if (!NONCE.test(nonce)) return new Response(null, { status: 400 });

  const proof = createHmac("sha256", secret)
    .update(`zeile-shell/v1/frontend/${nonce}`)
    .digest("hex");

  return new Response(null, {
    status: 204,
    headers: { "x-zeile-shell-proof": proof, "cache-control": "no-store" },
  });
}
