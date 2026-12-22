import { readFile } from "node:fs/promises";
import type { BrowserContext, Request, Route } from "@playwright/test";

interface Served {
  body: string | Buffer;
  contentType: string;
}

/**
 * Everything the page asks for outside the app itself. Nothing leaves the
 * machine: a URL is either served from a local copy or aborted and recorded.
 */
export class ExternalNetwork {
  readonly blocked: string[] = [];
  private readonly served = new Map<string, () => Promise<Served>>();

  constructor(private readonly appOrigin: string) {}

  async install(context: BrowserContext) {
    await context.route(/^https?:/, (route, request) =>
      this.handle(route, request),
    );
    await context.routeWebSocket(/^wss?:/, (socket) => {
      this.blocked.push(socket.url());
      socket.close();
    });
  }

  /** Answers `url` with a body produced on first use. */
  serve(url: string, load: () => Promise<Served>) {
    this.served.set(url, load);
  }

  /** Answers `url` with a local file, usually a package from node_modules. */
  serveFile(url: string, path: string, contentType: string) {
    this.serve(url, async () => ({ body: await readFile(path), contentType }));
  }

  /** The local copy that answers `url`. */
  async bodyOf(url: string): Promise<Buffer> {
    const load = this.served.get(url);
    if (!load) throw new Error(`nothing answers ${url}`);
    return Buffer.from((await load()).body);
  }

  private async handle(route: Route, request: Request) {
    const url = request.url();

    if (new URL(url).origin === this.appOrigin) {
      await route.continue();
      return;
    }

    const load = this.served.get(url);
    if (!load) {
      this.blocked.push(url);
      await route.abort("blockedbyclient");
      return;
    }

    const { body, contentType } = await load();
    await route.fulfill({
      body,
      contentType,
      headers: { "access-control-allow-origin": "*" },
    });
  }
}
