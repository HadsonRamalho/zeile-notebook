import type { BrowserContext, Request, Route } from "@playwright/test";
import catalog from "../../contracts/permission-catalog.json";
import type { components } from "../../lib/api/generated/openapi-types";

type Schemas = components["schemas"];

export const USER: Schemas["User"] = {
  id: "5b0f4d1e-7c1a-4f7e-9d59-0d1f5a3c1a01",
  publicId: 1,
  name: "Ada Lovelace",
  email: "ada@example.test",
  role: "User",
  isActive: true,
  primaryProvider: "Email",
  createdAt: "2026-01-01T00:00:00Z",
  updatedAt: "2026-01-01T00:00:00Z",
};

export interface ApiReply {
  status?: number;
  body?: unknown;
}

type Handler = (request: Request) => ApiReply | Promise<ApiReply>;

/**
 * Stand-in for the server's HTTP API. Every route has an answer: the ones the
 * app needs to open a page are below, and an unknown GET is an empty list.
 */
export class Api {
  readonly requests: Request[] = [];
  /** Answers before any handler, unless it returns null. */
  guard: ((path: string) => Promise<ApiReply | null>) | null = null;
  private readonly handlers = new Map<string, Handler>();
  private readonly patterns: [string, RegExp, Handler][] = [];

  constructor() {
    this.on("GET", "/user/me", () => ({ body: USER }));
    this.on("GET", "/permissions/catalog", () => ({ body: catalog }));
    this.on("GET", "/auth/providers", () => ({ body: { providers: [] } }));
    this.on("GET", "/notifications/", () => ({
      body: { items: [], unreadCount: 0 },
    }));
    this.on("GET", "/capabilities", () => ({
      body: {
        sandbox: true,
        languages: ["rust", "go", "cpp", "zig"].map((language) => ({
          language,
          available: true,
          missing: [],
        })),
      } satisfies Schemas["CapabilitiesReport"],
    }));
  }

  /** Later registrations replace earlier ones, so a test can override a default. */
  on(method: string, path: string, handler: Handler) {
    this.handlers.set(`${method} ${path}`, handler);
  }

  onAny(method: string, path: RegExp, handler: Handler) {
    this.patterns.push([method, path, handler]);
  }

  requestsTo(method: string, path: string): Request[] {
    return this.requests.filter(
      (request) => request.method() === method && pathOf(request) === path,
    );
  }

  async install(context: BrowserContext, appOrigin: string) {
    await this.installAt(context, `${appOrigin}/api/**`);
  }

  async installAt(context: BrowserContext, url: string) {
    await context.route(url, (route, request) => this.handle(route, request));
  }

  private handlerFor(method: string, path: string): Handler | undefined {
    return (
      this.handlers.get(`${method} ${path}`) ??
      this.patterns.find(
        ([itsMethod, pattern]) => itsMethod === method && pattern.test(path),
      )?.[2]
    );
  }

  private async handle(route: Route, request: Request) {
    this.requests.push(request);

    const method = request.method();
    const path = pathOf(request);
    const isSession = method === "POST" && path.startsWith("/user/");
    const refusal = isSession ? null : await this.guard?.(path);
    const { status = 200, body } = refusal ??
      (await this.handlerFor(method, path)?.(request)) ?? {
        body: method === "GET" ? [] : null,
      };

    await route.fulfill({
      status,
      contentType: "application/json",
      body: body === undefined || body === null ? "" : JSON.stringify(body),
    });
  }
}

function pathOf(request: Request): string {
  return new URL(request.url()).pathname.replace(/^\/(api|backend)/, "");
}
