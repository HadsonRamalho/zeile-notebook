import * as Automerge from "@automerge/automerge";
import type { BrowserContext, WebSocketRoute } from "@playwright/test";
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
  /** One entry per open page. */
  private readonly peers = new Map<WebSocketRoute, Automerge.SyncState>();

  /** How many times a page connected. */
  connections = 0;

  constructor(blocks: Block[]) {
    this.doc = Automerge.from<NotebookDoc>({ title: NOTEBOOK_TITLE, blocks });
  }

  get blocks(): Block[] {
    return Automerge.toJS(this.doc).blocks;
  }

  block(id: string): Block | undefined {
    return this.blocks.find((block) => block.id === id);
  }

  /** How many changes the open pages made to the notebook. */
  get writes(): number {
    return Automerge.getAllChanges(this.doc).length - 1;
  }

  async disconnect() {
    const sockets = [...this.peers.keys()];
    this.peers.clear();
    await Promise.all(sockets.map((socket) => socket.close()));
  }

  private sendPending(socket: WebSocketRoute, state: Automerge.SyncState) {
    const [next, message] = Automerge.generateSyncMessage(this.doc, state);
    this.peers.set(socket, next);
    if (message) socket.send(Buffer.from(message));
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
        this.connections += 1;
        this.peers.set(socket, Automerge.initSyncState());
        socket.onClose(() => this.peers.delete(socket));

        socket.onMessage((message) => {
          const state = this.peers.get(socket);
          if (typeof message === "string" || !state) return;

          const [doc, received] = Automerge.receiveSyncMessage(
            this.doc,
            state,
            new Uint8Array(message),
          );
          this.doc = doc;
          this.peers.set(socket, received);

          for (const [peer, peerState] of this.peers) {
            this.sendPending(peer, peerState);
          }
        });
      },
    );
  }
}
