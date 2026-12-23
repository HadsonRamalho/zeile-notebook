import { afterEach, describe, expect, it, vi } from "vitest";
import vercel from "../vercel.json";

const cookies = new Map<string, string>();
vi.mock("next/headers", () => ({
  cookies: async () => ({
    get: (name: string) =>
      cookies.has(name) ? { value: cookies.get(name) } : undefined,
  }),
}));
vi.mock("@/lib/docs", () => ({ getDocPages: () => [] }));

describe("the site's address for the API", () => {
  afterEach(() => {
    cookies.clear();
    vi.unstubAllGlobals();
  });

  it("forwards only the public API and takes the secret from the environment", () => {
    const [route] = vercel.routes;
    const [transform] = route?.transforms ?? [];

    expect(vercel.routes).toHaveLength(1);
    // biome-ignore lint/suspicious/noTemplateCurlyInString: Vercel fills these in
    expect(route?.dest).toBe("${ZEILE_API_ORIGIN}/api/$1");
    expect(route?.env).toEqual(["ZEILE_API_ORIGIN"]);
    expect(transform).toMatchObject({
      op: "set",
      target: { key: "x-zeile-proxy-secret" },
      // biome-ignore lint/suspicious/noTemplateCurlyInString: Vercel fills these in
      args: "${ZEILE_PROXY_SECRET}",
      env: ["ZEILE_PROXY_SECRET"],
    });
  });

  it.each([
    "__Host-zeile_access",
    "zeile_access",
    "auth_token",
  ])("searches the user's notebooks with the session in %s", async (name) => {
    cookies.set(name, "token");
    const fetchSpy = vi.fn(async (_url: string, _init: RequestInit) =>
      Response.json([]),
    );
    vi.stubGlobal("fetch", fetchSpy);
    const { GET } = await import("../app/api/search/route");

    await GET(new Request("https://zeile.test/api/search?query=rust"));

    expect(fetchSpy.mock.calls[0]?.[1].headers).toEqual({
      Authorization: "Bearer token",
    });
  });
});
