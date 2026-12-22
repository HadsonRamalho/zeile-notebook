import {
  test as base,
  expect,
  type Locator,
  type Page,
} from "@playwright/test";
import type { Block } from "../../types/block-types";
import { Api } from "./api";
import { PolicyViolations } from "./csp";
import { LiveNotebook } from "./live-notebook";
import { ExternalNetwork } from "./network";
import { signIn } from "./session";

export { expect };

interface Fixtures {
  appOrigin: string;
  network: ExternalNetwork;
  api: Api;
  /** No test may end with a violation it did not announce. */
  policy: PolicyViolations;
  /** Opens the real notebook page, signed in, with the given blocks. */
  openNotebook: (...blocks: Block[]) => Promise<LiveNotebook>;
}

export const test = base.extend<Fixtures>({
  appOrigin: async ({ baseURL }, provide) => {
    await provide(new URL(baseURL ?? "http://localhost:3100").origin);
  },

  network: [
    async ({ context, appOrigin }, provide) => {
      const network = new ExternalNetwork(appOrigin);
      await network.install(context);
      await provide(network);
    },
    { auto: true },
  ],

  // Depends on `network` because the most recent route wins in Playwright.
  api: [
    async ({ context, appOrigin, network: _ }, provide) => {
      const api = new Api();
      await api.install(context, appOrigin);
      await provide(api);
    },
    { auto: true },
  ],

  policy: [
    async ({ context, api }, provide) => {
      const policy = new PolicyViolations(api);
      await policy.install(context);
      await provide(policy);
      expect(policy.unexpected()).toEqual([]);
    },
    { auto: true },
  ],

  openNotebook: async ({ page, context, api, appOrigin }, provide) => {
    await provide(async (...blocks) => {
      const notebook = new LiveNotebook(blocks);
      await notebook.install(context, api);
      await signIn(context, appOrigin);
      await page.goto(notebook.path);
      return notebook;
    });
  },
});

export function blockOf(page: Page, block: Block): Locator {
  return page.locator(`[data-block-id="${block.id}"]`);
}

/** Replaces the text of a block with one line, as the user would. */
export async function writeBlock(page: Page, block: Block, content: string) {
  const editor = blockOf(page, block).locator(".cm-content");
  await editor.click();
  await expect(editor).toBeFocused();
  await page.keyboard.press("ControlOrMeta+A");
  // In Firefox, text inserted over several selected lines replaces only a part.
  await page.keyboard.press("Delete");
  await page.keyboard.insertText(content);
  await expect(editor).toHaveText(content);
}
