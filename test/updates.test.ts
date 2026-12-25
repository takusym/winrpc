import { afterAll, describe, expect, test } from "bun:test";
import {
  chmodSync, cpSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, symlinkSync, writeFileSync,
} from "fs";
import { tmpdir } from "os";
import { delimiter, join } from "path";
import { tooltipFor } from "../src/tray";
import { stateFile } from "../updates.mjs";

// Updates (README "Updates") of the JavaScript, against a registry of our own on 127.0.0.1 that knows a
// newer winrpc, 9.9.9. A global install is laid out in a temporary directory as bun lays one out;
// nothing is installed. The binary's side is rs/tests/updates.rs.

const repo = join(import.meta.dir, "..");
const version: string = JSON.parse(readFileSync(join(repo, "package.json"), "utf8")).version;

const registry = Bun.serve({
  hostname: "127.0.0.1",
  port: 0,
  fetch(req) {
    const m = /^\/winrpc\/([^/]+)$/.exec(new URL(req.url).pathname);
    if (!m) return new Response("{}", { status: 404 });
    return Response.json({ version: m[1] === "latest" ? "9.9.9" : decodeURIComponent(m[1]) });
  },
});
const registryUrl = `http://127.0.0.1:${registry.port}/`;

const made: string[] = [];
function tmp(prefix: string): string {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  made.push(dir);
  return dir;
}
afterAll(() => {
  registry.stop(true);
  for (const dir of made) rmSync(dir, { recursive: true, force: true });
});

/** The package as it ships, in bun's global layout, with this checkout's node_modules. */
const installed = (() => {
  const root = join(tmp("winrpc-global-"), "install", "global", "node_modules", "winrpc");
  mkdirSync(root, { recursive: true });
  for (const file of ["package.json", "updates.mjs"]) cpSync(join(repo, file), join(root, file));
  cpSync(join(repo, "src"), join(root, "src"), { recursive: true });
  symlinkSync(join(repo, "node_modules"), join(root, "node_modules"), "junction");
  return root;
})();

/** A user's shell: updates on, the cache in `cache`, and our registry. */
function userEnv(cache: string, extra: Record<string, string> = {}): Record<string, string> {
  const env: Record<string, string | undefined> = {
    ...process.env,
    npm_config_registry: registryUrl,
    NPM_CONFIG_REGISTRY: registryUrl,
    XDG_CACHE_HOME: cache,
    LOCALAPPDATA: cache,
  };
  for (const name of [
    "CI", "CONTINUOUS_INTEGRATION", "GITHUB_ACTIONS", "GITLAB_CI", "BUILDKITE", "TF_BUILD", "JENKINS_URL", "NODE_ENV",
    "NO_UPDATE_NOTIFIER", "WINRPC_UPDATES", "WINRPC_NO_UPDATE_NOTIFIER", "WINRPC_URL", "WINRPC_TOKEN", "SUDO_USER",
  ]) {
    delete env[name];
  }
  return { ...(env as Record<string, string>), ...extra };
}

async function run(args: string[], env: Record<string, string>) {
  const proc = Bun.spawn(["bun", ...args], { cwd: repo, env, stdout: "pipe", stderr: "pipe" });
  const [stdout, stderr, code] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  return { stdout, stderr, code };
}

/** The state of the copy at `root`: each copy keeps its own. */
const state = (cache: string, root: string) => {
  try {
    return readFileSync(stateFile("winrpc", { XDG_CACHE_HOME: cache, LOCALAPPDATA: cache }, process.platform, root), "utf8");
  } catch {
    return "";
  }
};

/** Every state file in `cache`, of any copy. */
const stateFiles = (cache: string) => {
  try {
    return readdirSync(join(cache, "winrpc")).filter((name) => name.startsWith("update-check"));
  } catch {
    return [];
  }
};

async function waitFor(what: string, ok: () => boolean) {
  const end = Date.now() + 15_000;
  while (!ok()) {
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}`);
    await Bun.sleep(100);
  }
}

describe("winrpc upgrade", () => {
  test("--check from a checkout reports the newer version and leaves the checkout alone", async () => {
    const r = await run(["src/index.ts", "upgrade", "--check"], userEnv(tmp("winrpc-cache-")));
    expect(r.stdout).toBe(
      `winrpc 9.9.9 is available (this is ${version}).\nUpdate it where it was installed (a checkout).\n`,
    );
    expect(r.code).toBe(0);
  });

  test("--check from a global install names the command that updates it", async () => {
    const r = await run([join(installed, "src", "index.ts"), "upgrade", "--check"], userEnv(tmp("winrpc-cache-")));
    expect(r.stdout).toBe(`winrpc 9.9.9 is available (this is ${version}).\nUpdate: bun add -g winrpc@latest\n`);
    expect(r.code).toBe(0);
  });

  test("an option it does not have is turned down, and nothing is installed", async () => {
    const r = await run(["src/index.ts", "upgrade", "--chek"], userEnv(tmp("winrpc-cache-")));
    expect(r.stderr).toContain("Unknown argument: chek");
    expect(r.code).toBe(1);
  });

  /**
   * npm's global layout: <prefix>/lib/node_modules/winrpc, its command in <prefix>/bin, and an npm first
   * on PATH that only writes down its arguments, so that an install shows instead of happening.
   */
  function npmInstall() {
    const prefix = tmp("winrpc-npm-");
    const root = join(prefix, "lib", "node_modules", "winrpc");
    mkdirSync(root, { recursive: true });
    for (const file of ["package.json", "updates.mjs"]) cpSync(join(repo, file), join(root, file));
    cpSync(join(repo, "src"), join(root, "src"), { recursive: true });
    symlinkSync(join(repo, "node_modules"), join(root, "node_modules"));
    mkdirSync(join(prefix, "bin"));
    symlinkSync(join(root, "src", "index.ts"), join(prefix, "bin", "winrpc"));
    const fakes = join(prefix, "fakes");
    mkdirSync(fakes);
    const log = join(prefix, "npm-was-asked");
    writeFileSync(join(fakes, "npm"), `#!/bin/sh\necho "$@" >> '${log}'\n`);
    chmodSync(join(fakes, "npm"), 0o755);
    const env = () => userEnv(tmp("winrpc-cache-"), { PATH: `${fakes}${delimiter}${process.env.PATH}` });
    return { cli: join(root, "src", "index.ts"), log, env };
  }

  test.skipIf(process.platform === "win32")("--help prints the usage, exits 0 and installs nothing", async () => {
    const npm = npmInstall();
    const r = await run([npm.cli, "upgrade", "--help"], npm.env());
    expect(r.stdout).toContain("winrpc upgrade");
    expect(r.code).toBe(0);
    expect(existsSync(npm.log)).toBe(false);
  });

  test.skipIf(process.platform === "win32")("installs with the package manager that installed it (here, a stand-in npm)", async () => {
    const npm = npmInstall();
    const r = await run([npm.cli, "upgrade"], npm.env());
    expect(r.stderr).toContain("Running: npm install -g winrpc@latest");
    expect(r.code).toBe(0);
    expect(readFileSync(npm.log, "utf8")).toBe("install -g winrpc@latest\n");
  });
});

describe("the check a command starts", () => {
  test("asks the registry in the background", async () => {
    const cache = tmp("winrpc-cache-");
    const r = await run([join(installed, "src", "index.ts"), "--help"], userEnv(cache));
    expect(r.code).toBe(0);
    await waitFor("the background check", () => state(cache, installed).includes("latest=9.9.9"));
    expect(state(cache, installed)).toContain("command=bun add -g winrpc@latest");
  });

  test.each([
    ["in CI", { CI: "true" }],
    ["under sudo", { SUDO_USER: "someone" }],
  ])("is off %s: no state file, nothing printed", async (_, extra) => {
    const cache = tmp("winrpc-cache-");
    const r = await run([join(installed, "src", "index.ts"), "--help"], userEnv(cache, extra));
    expect(r.code).toBe(0);
    expect(r.stderr).toBe("");
    await Bun.sleep(1000);
    expect(stateFiles(cache)).toEqual([]);
  });
});

describe("the tray's tooltip", () => {
  const port = process.env.PORT ?? "12371";
  test("is the server's state, then the first line of an update notice", () => {
    expect(tooltipFor(true, null)).toBe(`winrpc :${port} — up`);
    expect(
      tooltipFor(false, "winrpc 9.9.9 is available (this is 0.1.0). Update: bun add -g winrpc@latest\n(WINRPC_UPDATES=off turns these notices off.)"),
    ).toBe(`winrpc :${port} — down\nwinrpc 9.9.9 is available (this is 0.1.0). Update: bun add -g winrpc@latest`);
  });

  test("stays within what Windows shows", () => {
    expect(tooltipFor(true, `winrpc 0.1.0 is deprecated: ${"x".repeat(200)}`).length).toBeLessThanOrEqual(120);
  });
});
