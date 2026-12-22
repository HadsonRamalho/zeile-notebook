// Guards the container settings: which privileges and ports the compose files may
// declare, and that the image and the CI use the same compilers.
// Usage: node check_config.mjs (needs `docker compose`; no daemon, no .env).
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  copyFileSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "../..");

const SERVER_COMPOSE = "rust-server/docker-compose.yml";
const OVERLAYS = ["rust-server/container/compose.test.yml"];
const DATABASE_PORTS = [5432];
const LOOPBACK = ["127.0.0.1", "::1"];

const SANDBOX_SYSCALLS = ["clone", "mount", "pivot_root", "umount2", "unshare"];
const DOCKER_SECCOMP_SHA256 =
  "3e30a4b18c1cab37399d130ba2abfbaa15827f1db45c451253314c635f57907d";

const read = (path) => readFileSync(resolve(root, path), "utf8");

const securityOptions = (service) =>
  (service.security_opt ?? []).map((option) =>
    option.replace(/^([a-z-]+)[:=]/, "$1="),
  );

const isServer = (file, name) => file === SERVER_COMPOSE && name === "api";

export function composeProblems(file, config) {
  const problems = [];

  for (const [name, service] of Object.entries(config.services ?? {})) {
    const report = (message) => problems.push(`${file}: ${name}: ${message}`);
    const options = securityOptions(service);

    if (service.privileged) report("privileged is not allowed");
    if (service.cap_add?.length) report(`cap_add ${service.cap_add}`);
    if (service.devices?.length) report("devices are not allowed");
    if (/^(0|root)(:|$)/.test(service.user ?? "")) report("runs as root");

    for (const key of ["pid", "ipc", "network_mode", "userns_mode", "cgroup"]) {
      if (service[key] === "host") report(`${key}: host is not allowed`);
    }

    for (const option of options) {
      const allowed =
        isServer(file, name) && option === "systempaths=unconfined";
      if (option.endsWith("unconfined") && !allowed) report(option);
    }

    for (const volume of service.volumes ?? []) {
      if (/docker\.sock/.test(volume.source ?? "")) {
        report("the Docker socket is not allowed");
      }
    }

    for (const port of service.ports ?? []) {
      const database =
        DATABASE_PORTS.includes(Number(port.target)) ||
        /postgres/.test(service.image ?? "");
      if (database && !LOOPBACK.includes(port.host_ip)) {
        report(`port ${port.target} must be published on 127.0.0.1 only`);
      }
    }

    if (isServer(file, name)) serverProblems(service, options, report);
  }

  return problems;
}

function serverProblems(service, options, report) {
  if (!service.cap_drop?.includes("ALL")) report("cap_drop must be ALL");
  if (!service.init) report("init must be on");

  if (!options.some((o) => /^no-new-privileges(=true)?$/.test(o))) {
    report("no-new-privileges is missing");
  }
  if (!options.some((o) => /^seccomp=.*container\/seccomp\.json$/.test(o))) {
    report("container/seccomp.json is missing");
  }
  if (!options.includes("apparmor=zeile-server")) {
    report("the zeile-server AppArmor profile is missing");
  }

  for (const limit of ["mem_limit", "pids_limit", "cpus"]) {
    if (!(Number(service[limit]) > 0)) report(`${limit} is missing`);
  }

  for (const volume of service.volumes ?? []) {
    if (volume.type !== "volume") {
      report(`${volume.target} must be a named volume, not a host directory`);
    }
  }
}

export function seccompProblems(profile) {
  const { syscalls, ...rest } = profile;
  const base = createHash("sha256")
    .update(JSON.stringify({ ...rest, syscalls: syscalls.slice(0, -1) }))
    .digest("hex");
  const { names, action, args } = syscalls.at(-1);
  const problems = [];

  if (base !== DOCKER_SECCOMP_SHA256) {
    problems.push("seccomp.json: Docker's default rules were changed");
  }
  if (
    action !== "SCMP_ACT_ALLOW" ||
    args ||
    names.join() !== SANDBOX_SYSCALLS.join()
  ) {
    problems.push(`seccomp.json: only ${SANDBOX_SYSCALLS} may be added`);
  }

  return problems;
}

export function dockerfileProblems(dockerfile, toolchains) {
  const problems = [];
  const users = [...dockerfile.matchAll(/^USER\s+(\S+)/gm)].map((m) => m[1]);
  const value = (text, name) =>
    text.match(new RegExp(`^(?:ENV |ARG )?${name}=(\\S+)`, "m"))?.[1];

  if (!users.length || /^(0|root)(:|$)/.test(users.at(-1))) {
    problems.push("Dockerfile: the server must run as an ordinary user");
  }

  for (const step of dockerfile.replace(/\\\n/g, " ").match(/^RUN .*$/gm)) {
    if (
      /\bcurl -|\bcurl http/.test(step) &&
      !step.includes("sha256sum --check")
    ) {
      problems.push(`Dockerfile: download without checksum: ${step}`);
    }
  }

  for (const tool of ["GO", "ZIG", "WASMTIME"]) {
    for (const name of [`${tool}_VERSION`, `${tool}_SHA256`]) {
      const image = value(dockerfile, name);
      if (!image || image !== value(toolchains, name)) {
        problems.push(
          `${name} differs between Dockerfile and install_ci_toolchains.sh`,
        );
      }
    }
  }

  return problems;
}

// Works on a copy beside an empty .env: the settings must not depend on the values
// of the machine, and Compose refuses a missing env_file.
export function composeConfig(file) {
  const directory = mkdtempSync(join(tmpdir(), "zeile-compose-"));

  try {
    const copy = join(directory, basename(file));
    copyFileSync(resolve(root, file), copy);
    writeFileSync(join(directory, ".env"), "");

    const output = execFileSync(
      "docker",
      ["compose", "-f", copy, "config", "--format", "json"],
      { encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] },
    );
    return JSON.parse(output);
  } finally {
    rmSync(directory, { recursive: true });
  }
}

export const composeFiles = () =>
  execFileSync("git", ["ls-files"], { cwd: root, encoding: "utf8" })
    .split("\n")
    .filter((path) => /(^|\/)[^/]*compose[^/]*\.ya?ml$/.test(path));

export function allProblems() {
  const files = composeFiles().filter((file) => !OVERLAYS.includes(file));

  if (!files.includes(SERVER_COMPOSE)) return [`${SERVER_COMPOSE} is missing`];

  return [
    ...files.flatMap((file) => composeProblems(file, composeConfig(file))),
    ...seccompProblems(JSON.parse(read("rust-server/container/seccomp.json"))),
    ...dockerfileProblems(
      read("rust-server/Dockerfile"),
      read("rust-server/scripts/install_ci_toolchains.sh"),
    ),
  ];
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const problems = allProblems();
  for (const problem of problems) console.error(problem);
  if (problems.length) process.exit(1);
  console.error("container settings: ok");
}
