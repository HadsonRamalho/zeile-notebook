export const dynamic = "force-dynamic";

const MAX_REPORT_BYTES = 16 * 1024;
const MAX_FIELD_LENGTH = 200;

async function readLimited(request: Request): Promise<string | null> {
  const reader = request.body?.getReader();
  if (!reader) return null;

  const decoder = new TextDecoder();
  let text = "";
  let bytes = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) return text + decoder.decode();
    bytes += value.byteLength;
    if (bytes > MAX_REPORT_BYTES) {
      await reader.cancel();
      return null;
    }
    text += decoder.decode(value, { stream: true });
  }
}

function parseReport(text: string): Record<string, unknown> | null {
  try {
    const report = JSON.parse(text)?.["csp-report"];
    return typeof report === "object" ? report : null;
  } catch {
    return null;
  }
}

/** Paths and queries may name notebooks and carry tokens, so they are left out. */
function originOf(value: unknown): string {
  if (typeof value !== "string") return "";
  const { origin = "null", protocol = "" } = URL.canParse(value)
    ? new URL(value)
    : {};
  return (origin === "null" ? protocol || value : origin).slice(
    0,
    MAX_FIELD_LENGTH,
  );
}

/** The kind of page: `/pt-br/notebook/<id>` is `/pt-br/notebook`. */
function pageOf(value: unknown): string {
  if (typeof value !== "string" || !URL.canParse(value)) return "";
  return new URL(value).pathname
    .split("/")
    .slice(0, 3)
    .join("/")
    .slice(0, MAX_FIELD_LENGTH);
}

/** Receives what the content security policy would have blocked, and logs it. */
export async function POST(request: Request) {
  const text = await readLimited(request);
  const report = text === null ? null : parseReport(text);
  if (!report) return new Response(null, { status: 400 });

  const blocked = originOf(report["blocked-uri"]);
  const source = originOf(report["source-file"]);
  const fromExtension = [blocked, source].some((origin) =>
    /^[\w-]+-extension:/.test(origin),
  );
  if (!fromExtension) {
    const directive =
      report["effective-directive"] ?? report["violated-directive"];
    console.warn(
      JSON.stringify({
        event: "csp-violation",
        directive: String(directive ?? "").slice(0, MAX_FIELD_LENGTH),
        blocked,
        source,
        page: pageOf(report["document-uri"]),
      }),
    );
  }
  return new Response(null, { status: 204 });
}
