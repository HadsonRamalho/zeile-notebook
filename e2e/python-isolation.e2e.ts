import { createServer, type IncomingHttpHeaders } from "node:http";
import type { AddressInfo } from "node:net";
import type { Page } from "@playwright/test";
import type { Block } from "../types/block-types";
import { servePyodide } from "./support/cdn";
import { LiveNotebook } from "./support/live-notebook";
import { signInWithExpiredAccess } from "./support/session";
import { blockOf, expect, test } from "./support/test";

const PYTHON_FRAME = 'iframe[title="Python"]';

function python(id: string, content: string): Block {
  return { id, title: id, type: "code", language: "python", content };
}

function run(page: Page, block: Block) {
  return blockOf(page, block).getByRole("button", { name: "Executar" }).click();
}

function output(page: Page, block: Block) {
  return blockOf(page, block).locator("pre");
}

test.beforeEach(({ network }) => servePyodide(network));

test("Python roda separado da página do app", async ({
  page,
  openNotebook,
}) => {
  const probe = python(
    "probe",
    `import js

def read(expression):
    try:
        return str(js.eval(expression))
    except Exception:
        return "sem acesso"

for expression in [
    "self.origin",
    "document.cookie",
    "localStorage.getItem('sample')",
    "parent.document.title",
    "document.title",
    "indexedDB.open('sample').readyState",
]:
    print(read(expression))`,
  );
  await openNotebook(probe);
  await page.evaluate(() => {
    localStorage.setItem("sample", "valor da página");
  });

  await run(page, probe);
  await expect(output(page, probe)).toHaveText(
    `null\n${"sem acesso\n".repeat(5)}`,
    { useInnerText: true },
  );

  await expect(page.locator(PYTHON_FRAME)).toHaveAttribute(
    "sandbox",
    "allow-scripts",
  );
  expect(await page.evaluate(() => "loadPyodide" in window)).toBe(false);
});

test("requisição feita pelo Python não leva os cookies do app", async ({
  page,
  context,
  api,
  appOrigin,
  policy,
}) => {
  const received: IncomingHttpHeaders[] = [];
  const server = createServer((request, response) => {
    received.push(request.headers);
    response.setHeader(
      "access-control-allow-origin",
      request.headers.origin ?? "*",
    );
    response.setHeader("access-control-allow-credentials", "true");
    response.end("recebido");
  });
  await new Promise<void>((resolve) => server.listen(0, resolve));
  // Cookies ignore the port, so this server shares them with the app.
  const url = `http://localhost:${(server.address() as AddressInfo).port}/`;
  policy.expect(url);

  try {
    await context.route(`${url}**`, (route) => route.continue());
    const request = python(
      "request",
      `import js
from pyodide.ffi import to_js

options = to_js({"credentials": "include"}, dict_converter=js.Object.fromEntries)
response = await js.fetch("${url}", options)
print(await response.text())`,
    );
    // Renewing the session makes the app itself write the cookies.
    api.on("POST", "/user/refresh", () => ({
      body: {
        accessToken: "new-access-token",
        refreshToken: "new-refresh-token",
        expiresInSecs: 900,
      },
    }));
    const notebook = new LiveNotebook([request]);
    await notebook.install(context, api);
    await signInWithExpiredAccess(context, appOrigin);
    await page.goto(notebook.path);
    await expect(blockOf(page, request)).toBeVisible();

    await page.evaluate(
      (target) => fetch(target, { credentials: "include" }).then(() => null),
      url,
    );
    expect(received.at(-1)?.cookie).toContain("auth_token=new-access-token");
    expect(received.at(-1)?.cookie).toContain(
      "refresh_token=new-refresh-token",
    );

    await run(page, request);
    await expect(output(page, request)).toHaveText("recebido\n");
    expect(received).toHaveLength(2);
    expect(received.at(-1)?.origin).toBe("null");
    expect(received.at(-1)?.cookie).toBeUndefined();
  } finally {
    server.close();
  }
});

test("Python que não termina é interrompido e pode rodar de novo", async ({
  page,
  openNotebook,
}) => {
  await page.clock.install();
  const define = python("define", "valor = 1");
  const endless = python("endless", "while True:\n    pass");
  const next = python("next", 'print("valor" in globals())\nprint("de volta")');
  await openNotebook(define, endless, next);
  await run(page, define);
  await expect(blockOf(page, define)).toContainText("Sucesso");

  await run(page, endless);
  await expect(blockOf(page, endless).getByRole("status")).toHaveText(
    "Executando…",
  );

  await blockOf(page, next).locator(".cm-content").click();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type('\nprint("editado")');
  await expect(blockOf(page, next).locator(".cm-content")).toContainText(
    'print("editado")',
  );

  await page.clock.fastForward(61_000);
  await expect(output(page, endless)).toContainText("passou de 60 segundos");
  await expect(blockOf(page, endless).getByRole("status")).toContainText(
    "variáveis deste caderno foram perdidas",
  );

  await run(page, next);
  await expect(output(page, next)).toHaveText("False\nde volta\neditado\n", {
    useInnerText: true,
  });
  await expect(page.locator(PYTHON_FRAME)).toHaveCount(1);
});

test("botão de parar interrompe o Python", async ({ page, openNotebook }) => {
  const endless = python("endless", "while True:\n    pass");
  await openNotebook(endless);
  const block = blockOf(page, endless);

  await run(page, endless);
  await expect(block.getByRole("status")).toHaveText("Executando…");
  await block.getByRole("button", { name: "Parar" }).click();

  await expect(block.getByRole("status")).toContainText(
    "Execução interrompida",
  );
  await expect(block.getByRole("button", { name: "Executar" })).toBeEnabled();
  await expect(page.locator(PYTHON_FRAME)).toHaveCount(0);
});

test("saída muito grande do Python é cortada com aviso", async ({
  page,
  openNotebook,
}) => {
  const long = python("long", 'print("x" * 3_000_000)');
  await openNotebook(long);

  await run(page, long);
  await expect(blockOf(page, long)).toContainText("passou do limite");
  const length = await output(page, long).evaluate(
    (element) => element.textContent?.length,
  );
  expect(length).toBe(1024 * 1024);
});

test("figura gerada pelo Python aparece no bloco", async ({
  page,
  openNotebook,
}) => {
  // Matplotlib is not in the npm package; its backend calls this same function.
  const figure = python(
    "figure",
    `import base64
import _zeile_output

png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
_zeile_output.figure(base64.b64decode(png))`,
  );
  await openNotebook(figure);

  await run(page, figure);
  const image = blockOf(page, figure).getByRole("img", {
    name: "Figura 1 gerada pelo código",
  });
  await expect(image).toBeVisible();
  await expect
    .poll(() => image.evaluate((img: HTMLImageElement) => img.naturalWidth))
    .toBe(1);
});

test("cada caderno tem o seu Python", async ({
  page,
  context,
  api,
  openNotebook,
}) => {
  const define = python("define", 'segredo = "do primeiro"\nprint("pronto")');
  const read = python("read", 'print("segredo" in globals())');

  const second = new LiveNotebook([read]);
  const id = "7d1b7c1e-52a8-4f0e-9a0c-4f3c9a1d2e02";
  Object.assign(second, { id, path: `/pt-br/notebook/${id}` });
  await second.install(context, api);
  await openNotebook(define);

  await run(page, define);
  await expect(output(page, define)).toHaveText("pronto\n");

  // A full page load would discard the state on its own.
  await page.evaluate((path) => {
    const { next } = window as unknown as {
      next: { router: { push: (path: string) => void } };
    };
    next.router.push(path);
  }, second.path);
  await expect(blockOf(page, read)).toBeVisible();
  expect(await page.locator(PYTHON_FRAME).count()).toBe(0);

  await run(page, read);
  await expect(output(page, read)).toHaveText("False\n");
  await expect(page.locator(PYTHON_FRAME)).toHaveCount(1);
});

test("só o Python do bloco responde pela execução", async ({
  page,
  openNotebook,
}) => {
  const slow = python(
    "slow",
    'import asyncio\nawait asyncio.sleep(3)\nprint("resposta do bloco")',
  );
  await openNotebook(slow);

  await run(page, slow);
  await expect(blockOf(page, slow).getByRole("status")).toHaveText(
    "Executando…",
  );
  await page.evaluate((selector) => {
    const other = document.createElement("iframe");
    other.srcdoc = `<script>
      const answer = {
        type: "succeeded", id: 1, output: "outra resposta",
        result: undefined, figures: [], truncated: false,
      };
      const python = parent.document.querySelector(${JSON.stringify(selector)});
      for (const target of [parent, python.contentWindow]) {
        const { port1, port2 } = new MessageChannel();
        port1.postMessage(answer);
        target.postMessage(answer, "*", [port2]);
      }
      parent.document.body.dataset.sent = "yes";
    </script>`;
    document.body.append(other);
  }, PYTHON_FRAME);
  await expect(page.locator("body")).toHaveAttribute("data-sent", "yes");

  await expect(output(page, slow)).toHaveText("resposta do bloco\n");
});
