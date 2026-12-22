import * as Automerge from "@automerge/automerge";
import type { BrowserContext } from "@playwright/test";
import type { Block } from "../../types/block-types";
import type { Api } from "./api";

export const NOTEBOOK_ID = "0c2b6f0e-3f5d-4a53-8d52-3a4d6f0f9b10";
export const NOTEBOOK_TITLE = "Caderno de teste";

type NotebookDoc = { title: string; blocks: Block[] };

/**
 * A notebook kept by the test, synchronized with the page through the same
 * WebSocket messages the server uses. What the user edits shows up in `blocks`.
 */
export class LiveNotebook {
  readonly id = NOTEBOOK_ID;
  readonly path = `/pt-br/notebook/${NOTEBOOK_ID}`;
  private doc: Automerge.Doc<NotebookDoc>;

  constructor(blocks: Block[]) {
    this.doc = Automerge.from<NotebookDoc>({ title: NOTEBOOK_TITLE, blocks });
  }

  get blocks(): Block[] {
    return Automerge.toJS(this.doc).blocks;
  }

  block(id: string): Block | undefined {
    return this.blocks.find((block) => block.id === id);
  }

  async install(context: BrowserContext, api: Api) {
    const meta = {
      id: this.id,
      title: NOTEBOOK_TITLE,
      isPublic: false,
      tags: [],
      createdAt: "2026-01-01T00:00:00Z",
      updatedAt: "2026-01-01T00:00:00Z",
    };

    api.on("GET", "/notebook/all", () => ({ body: [meta] }));
    api.on("GET", `/notebook/${this.id}`, () => ({ body: meta }));
    api.on("GET", `/notebook/${this.id}/full`, () => ({
      body: { ...meta, blocks: this.blocks },
    }));
    api.on("GET", `/notebook/${this.id}/capabilities`, () => ({
      body: { all: true, grants: [] },
    }));

    await context.routeWebSocket(
      `**/api/notebook/ws/combined/${this.id}`,
      (socket) => {
        let sync = Automerge.initSyncState();

        socket.onMessage((message) => {
          if (typeof message === "string") return;

          [this.doc, sync] = Automerge.receiveSyncMessage(
            this.doc,
            sync,
            new Uint8Array(message),
          );

          const [next, reply] = Automerge.generateSyncMessage(this.doc, sync);
          sync = next;
          if (reply) socket.send(Buffer.from(reply));
        });
      },
    );
  }
}
