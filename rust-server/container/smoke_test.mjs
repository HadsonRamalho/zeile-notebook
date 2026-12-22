// Runs the four languages through the API of a running server.
// Usage: node smoke_test.mjs http://127.0.0.1:3099
import assert from "node:assert/strict";

const base = process.argv[2];
const HELLO = "hello from the block";

const LANGUAGES = {
  "/api/run": {
    hello: `use std::collections::HashMap;\nfn main() { let m = HashMap::from([(1, "${HELLO}")]); println!("{}", m[&1]); }`,
    invalid: "fn main() { not_declared(); }",
    endless: "fn main() { loop { std::hint::black_box(0); } }",
  },
  "/api/run/go": {
    hello: `package main\n\nimport "fmt"\n\nfunc main() { fmt.Println("${HELLO}") }\n`,
    invalid: "package main\n\nfunc main() { not_declared() }\n",
    endless: "package main\n\nfunc main() { for {} }\n",
  },
  "/api/run/cpp": {
    hello: `#include <iostream>\n#include <regex>\nint main() { if (std::regex_match("ab", std::regex("a.*"))) std::cout << "${HELLO}" << std::endl; }\n`,
    invalid: "int main() { not_declared(); }\n",
    endless: "int main() { volatile int i = 0; while (true) { i = i + 1; } }\n",
  },
  "/api/run/zig": {
    hello: `const std = @import("std");\npub fn main() void { std.debug.print("", .{}); _ = std.fs.File.stdout().write("${HELLO}\\n") catch {}; }\n`,
    invalid: "pub fn main() void { not_declared(); }\n",
    endless:
      "pub fn main() void { var i: u32 = 0; const p: *volatile u32 = &i; while (true) { p.* +%= 1; } }\n",
  },
};

let token;

async function request(method, path, body) {
  const response = await fetch(base + path, {
    method,
    headers: {
      "content-type": "application/json",
      ...(token && { authorization: `Bearer ${token}` }),
    },
    body: body && JSON.stringify(body),
  });
  const text = await response.text();
  assert.ok(response.ok, `${method} ${path}: ${response.status} ${text}`);
  return text ? JSON.parse(text) : null;
}

async function untilReady() {
  for (let attempt = 0; attempt < 60; attempt++) {
    const response = await fetch(`${base}/health/ready`).catch(() => null);
    if (response?.ok) return;
    await new Promise((done) => setTimeout(done, 1000));
  }
  assert.fail("the server did not become ready");
}

await untilReady();

const session = await request("POST", "/api/user/register", {
  name: "Container Test",
  email: `container-${Date.now()}@example.com`,
  passwordHash: "a-long-test-password-1",
  primaryProvider: "Email",
});
token = session.accessToken;

const notebookId = await request("POST", "/api/notebook/create", {
  title: "container",
  blockTitle: "block",
  blockContent: "",
});

const { languages } = await request("GET", "/api/capabilities");
assert.deepEqual(
  languages.filter((l) => !l.available),
  [],
  "every language must be available",
);
assert.equal(languages.length, 4);

async function behaves([route, { hello, invalid, endless }]) {
  const run = async (code) => {
    const started = Date.now();
    const body = await request("POST", route, { code, notebookId });
    console.error(`${route}: ${body.status} in ${Date.now() - started} ms`);
    return body;
  };

  const ok = await run(hello);
  assert.equal(ok.status, "ok", JSON.stringify(ok));
  assert.equal(ok.stdout, `${HELLO}\n`);

  const refused = await run(invalid);
  assert.equal(refused.status, "compile_error", JSON.stringify(refused));
  assert.match(refused.stderr, /not_declared/);

  const interrupted = await run(endless);
  assert.equal(interrupted.status, "timeout", JSON.stringify(interrupted));

  const again = await run(hello);
  assert.equal(again.stdout, `${HELLO}\n`, JSON.stringify(again));
}

await Promise.all(Object.entries(LANGUAGES).map(behaves));
console.error("the four languages run, report errors and are interrupted");
