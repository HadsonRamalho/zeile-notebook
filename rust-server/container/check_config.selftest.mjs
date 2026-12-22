// Proves that check_config.mjs refuses each setting it exists to keep out.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import {
  allProblems,
  composeConfig,
  composeProblems,
  dockerfileProblems,
  seccompProblems,
} from "./check_config.mjs";

const SERVER = "rust-server/docker-compose.yml";
const LOCAL = "docker-compose.yml";

const text = (path) => readFileSync(new URL(path, import.meta.url), "utf8");

const refused = (file, change, expected) => {
  const config = composeConfig(file);
  change(config.services);
  const problems = composeProblems(file, config).join("\n");
  assert.match(problems, expected);
};

test("the committed settings pass", () => {
  assert.deepEqual(allProblems(), []);
});

test("a database port published on every interface is refused", () => {
  const ports = (host_ip) => [{ target: 5432, published: "5432", host_ip }];

  for (const file of [LOCAL, SERVER]) {
    for (const address of [undefined, "0.0.0.0", "::"]) {
      refused(
        file,
        ({ db }) => {
          db.ports = ports(address);
        },
        /published on 127\.0\.0\.1 only/,
      );
    }
  }
});

test("extra privileges are refused", () => {
  const cases = [
    [{ cap_add: ["SYS_ADMIN"] }, /cap_add SYS_ADMIN/],
    [{ privileged: true }, /privileged/],
    [{ user: "0:0" }, /runs as root/],
    [{ user: "root" }, /runs as root/],
    [{ pid: "host" }, /pid: host/],
    [{ network_mode: "host" }, /network_mode: host/],
    [{ security_opt: ["apparmor:unconfined"] }, /apparmor=unconfined/],
    [{ security_opt: ["seccomp=unconfined"] }, /seccomp=unconfined/],
    [{ cap_drop: [] }, /cap_drop must be ALL/],
    [{ security_opt: [] }, /no-new-privileges is missing/],
    [{ security_opt: [] }, /seccomp\.json is missing/],
    [{ security_opt: [] }, /AppArmor profile is missing/],
    [
      { volumes: [{ type: "bind", source: "/x", target: "/app/files" }] },
      /named volume/,
    ],
    [
      { volumes: [{ type: "bind", source: "/var/run/docker.sock" }] },
      /Docker socket/,
    ],
  ];

  for (const [settings, expected] of cases) {
    refused(SERVER, ({ api }) => Object.assign(api, settings), expected);
  }

  refused(
    LOCAL,
    ({ api }) => {
      api.security_opt = ["systempaths=unconfined"];
    },
    /systempaths=unconfined/,
  );
});

test("a missing limit is refused", () => {
  for (const limit of ["mem_limit", "pids_limit", "cpus"]) {
    refused(
      SERVER,
      ({ api }) => {
        delete api[limit];
      },
      new RegExp(`${limit} is missing`),
    );
  }
});

test("a wider seccomp profile is refused", () => {
  const profile = () => JSON.parse(text("seccomp.json"));

  const added = profile();
  added.syscalls.at(-1).names.push("bpf");
  assert.match(seccompProblems(added).join(), /may be added/);

  const base = profile();
  base.defaultAction = "SCMP_ACT_ALLOW";
  assert.match(seccompProblems(base).join(), /default rules were changed/);
});

test("a root image or an unpinned download is refused", () => {
  const dockerfile = text("../Dockerfile");
  const toolchains = text("../scripts/install_ci_toolchains.sh");
  const problems = (changed) =>
    dockerfileProblems(changed, toolchains).join("\n");

  assert.match(problems(dockerfile.replace(/^USER .*$/m, "")), /ordinary user/);
  assert.match(
    problems(`${dockerfile}\nRUN curl https://example.com/i.sh -sSf | bash\n`),
    /without checksum/,
  );
  assert.match(
    problems(dockerfile.replace(/GO_VERSION=\S+/, "GO_VERSION=1.23.0")),
    /GO_VERSION differs/,
  );
});
