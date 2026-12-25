import { afterAll, describe, expect, test } from "bun:test";
import { cpSync, mkdirSync, mkdtempSync, readFileSync, rmSync, symlinkSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import { join } from "path";

// Versions between server and clients (README "Versions", src/peer.ts): what the server says, and only to a
// caller with the token, what the clients send, and the notice, with old peers on either side. Old servers
// are stand-ins on 127.0.0.1 that answer as winrpc 0.1.0 does (no version headers); an old client is a
// request without them. The binary's side of `winrpc lock` is held to the same texts by the `peer: …` cases
// of rs/parity.json.

const dir = mkdtempSync(join(tmpdir(), "winrpc-peer-"));
process.env.IM_UI_LOCK_PATH = join(dir, "im-ui.lock");
// The same fake token as test/lease.test.ts, which may have loaded src/auth.ts first.
process.env.WINRPC_TOKEN = "test-token-0123456789abcdef";
delete process.env.WINRPC_URL;

const { clientHeaders, isOlder, ownVersion, peerOf, PROTOCOL, serverNotice } = await import("../src/peer");
const { makeApp } = await import("../src/server");
const { TOKEN } = await import("../src/auth");
const { statusLine } = await import("../src/tray");

const repo = join(import.meta.dir, "..");
const version: string = JSON.parse(readFileSync(join(repo, "package.json"), "utf8")).version;
/** This checkout's version, as it gives it to a peer. */
const own = `${version}+checkout`;

const servers: { stop(force?: boolean): unknown }[] = [];
afterAll(() => {
  for (const s of servers) s.stop(true);
  rmSync(dir, { recursive: true, force: true });
});

const URL_ = "http://winbox:12371";
const UPGRADE_THERE = "Update the server: `winrpc upgrade` on that machine, then restart `winrpc serve`.";

describe("src/peer.ts", () => {
  test("this copy's version: package.json's, +checkout in a checkout, plain in an install", () => {
    expect(ownVersion()).toBe(own);
    const installed = join(dir, "global", "node_modules", "winrpc");
    mkdirSync(join(installed, "src"), { recursive: true });
    writeFileSync(join(installed, "package.json"), JSON.stringify({ name: "winrpc", version: "0.2.0" }));
    expect(ownVersion(join(installed, "src"))).toBe("0.2.0");
    writeFileSync(join(installed, "package.json"), JSON.stringify({ name: "winrpc", version: "0.2.0 beta" }));
    expect(ownVersion(join(installed, "src"))).toBeNull();
    expect(ownVersion(join(dir, "nowhere"))).toBeNull();
  });

  test("what an answer says of the server", () => {
    const of = (headers: Record<string, string>) => peerOf(new Headers(headers));
    expect(of({ "X-Winrpc-Version": "0.2.0", "X-Winrpc-Protocol": "1" })).toEqual({ version: "0.2.0", protocol: 1 });
    expect(of({})).toEqual({ version: null, protocol: null });
    expect(of({ "x-winrpc-protocol": "007" }).protocol).toBe(7);
    for (const p of ["", "1.0", "-1", "one", "1234567890", "1, 1"]) expect(of({ "x-winrpc-protocol": p }).protocol).toBeNull();
    for (const v of ["", "0.1.0 beta", "0.1.0, 0.2.0", "1".repeat(65)]) expect(of({ "x-winrpc-version": v }).version).toBeNull();
  });

  test("the headers a client sends", () => {
    expect(clientHeaders("0.2.0")).toEqual({ "x-winrpc-version": "0.2.0", "x-winrpc-protocol": "1" });
    expect(clientHeaders(null)).toEqual({ "x-winrpc-protocol": "1" });
  });

  test("older by version, never a checkout's", () => {
    expect(isOlder("0.1.0", "0.2.0")).toBe(true);
    expect(isOlder("0.1.9", "0.2.0+checkout")).toBe(true);
    expect(isOlder("0.2.0", "0.2.0")).toBe(false);
    expect(isOlder("0.3.0", "0.2.0")).toBe(false);
    expect(isOlder("0.1.0+checkout", "0.2.0")).toBe(false);
    expect(isOlder("abc", "0.2.0")).toBe(false);
    expect(isOlder(null, "0.2.0")).toBe(false);
  });

  // The same texts as rs/src/peer.rs's tests.
  test("the notices", () => {
    const notice = (version: string | null, protocol: number | null, mine: string | null) => serverNotice(URL_, { version, protocol }, mine);
    expect(notice(null, null, "0.2.0")).toBeNull();
    expect(notice("0.2.0", 1, "0.2.0")).toBeNull();
    expect(notice("0.3.0", 1, "0.2.0")).toBeNull();
    expect(notice("0.1.0+checkout", 1, "0.2.0")).toBeNull();
    expect(notice("0.1.0", 1, "0.2.0")).toBe(`The winrpc server at ${URL_} runs winrpc 0.1.0, older than this client (0.2.0). ${UPGRADE_THERE}`);
    expect(notice("0.1.0", null, "0.2.0")).toBe(`The winrpc server at ${URL_} runs winrpc 0.1.0, older than this client (0.2.0). ${UPGRADE_THERE}`);
    expect(notice("0.1.0", 0, "0.2.0")).toBe(
      `The winrpc server at ${URL_} speaks protocol 0 (winrpc 0.1.0); this client speaks protocol 1 (winrpc 0.2.0). ${UPGRADE_THERE}`,
    );
    expect(notice("0.1.0+checkout", 0, null)).toBe(
      `The winrpc server at ${URL_} speaks protocol 0 (winrpc 0.1.0+checkout); this client speaks protocol 1. Update the server: pull its checkout, then restart \`winrpc serve\`.`,
    );
    expect(notice(null, 2, "0.2.0")).toBe(
      `The winrpc server at ${URL_} speaks protocol 2; this client speaks protocol 1 (winrpc 0.2.0). Update this client: \`winrpc upgrade\` here.`,
    );
    expect(notice("0.9.0", 2, "0.2.0+checkout")).toBe(
      `The winrpc server at ${URL_} speaks protocol 2 (winrpc 0.9.0); this client speaks protocol 1 (winrpc 0.2.0+checkout). Update this client: pull this checkout.`,
    );
  });
});

describe("the server says its version, to a caller with the token only", () => {
  const app = makeApp();
  const call = (path: string, headers: Record<string, string> = {}) => app.handle(new Request(`http://local${path}`, { headers }));
  const auth = { authorization: `Bearer ${TOKEN}` };
  const says = (res: Response) => ({ version: res.headers.get("x-winrpc-version"), protocol: res.headers.get("x-winrpc-protocol") });
  const NOTHING = { version: null, protocol: null };

  test("/health with the token: the version and protocol in its headers and in the JSON", async () => {
    const res = await call("/health", auth);
    expect(res.status).toBe(200);
    expect(says(res)).toEqual({ version: own, protocol: String(PROTOCOL) });
    const body = await res.json();
    expect(Object.keys(body)).toEqual(["ok", "uptime", "pid", "version", "protocol"]);
    expect(body).toMatchObject({ ok: true, pid: process.pid, version: own, protocol: PROTOCOL });
  });

  test("/version too", async () => {
    const res = await call("/version", auth);
    expect(says(res)).toEqual({ version: own, protocol: "1" });
    expect(await res.json()).toMatchObject({ platform: process.platform, version: own, protocol: PROTOCOL });
  });

  test("an unauthenticated request gets no version, in its headers or its body: /health and the 401 as before", async () => {
    const basic = (user: string) => `Basic ${Buffer.from(`${user}:`).toString("base64")}`;
    for (const headers of [{}, { authorization: "Bearer wrong-token-0123456789" }, { authorization: basic("wrong-token-0123456789") }, clientHeaders("0.9.0")]) {
      const health = await call("/health", headers);
      expect(health.status).toBe(200);
      expect(says(health)).toEqual(NOTHING);
      const body = await health.json();
      expect(Object.keys(body)).toEqual(["ok", "uptime", "pid"]);
      expect(JSON.stringify(body)).not.toContain(own);
      for (const path of ["/lock", "/version"]) {
        const res = await call(path, headers);
        expect(res.status).toBe(401);
        expect(says(res)).toEqual(NOTHING);
        expect(res.headers.get("www-authenticate")).toBe('Basic realm="winrpc"');
        expect(await res.text()).toBe("Unauthorized — include access token in URL: http://<token>@host:port");
      }
    }
    // The token as Basic, as a browser sends http://<token>@host: authenticated.
    expect(says(await call("/health", { authorization: basic(TOKEN) }))).toEqual({ version: own, protocol: "1" });
  });

  test("an old client (no version headers) and a new one get the same answer", async () => {
    const old = await call("/lock", auth);
    const fresh = await call("/lock", { ...auth, ...clientHeaders("0.9.0") });
    expect(old.status).toBe(200);
    expect(fresh.status).toBe(200);
    expect(await old.json()).toEqual(await fresh.json());
    expect(says(old)).toEqual(says(fresh));
  });

  test("an old client over HTTP: winrpc 0.1.0's fetch of /lock", async () => {
    const server = makeApp().listen({ hostname: "127.0.0.1", port: 0 });
    servers.push(server);
    const res = await fetch(`http://127.0.0.1:${server.server!.port}/lock`, { headers: auth });
    expect(res.status).toBe(200);
    expect(await res.json()).toEqual({ locked: false, lease: null });
    expect(res.headers.get("x-winrpc-version")).toBe(own);
  });
});

describe("the client compares", () => {
  /** A server that answers every request with `reply`, and keeps the headers it was sent. */
  function standIn(reply: () => Response) {
    const seen: Headers[] = [];
    const server = Bun.serve({
      hostname: "127.0.0.1",
      port: 0,
      fetch(req) {
        seen.push(req.headers);
        return reply();
      },
    });
    servers.push(server);
    return { url: `http://127.0.0.1:${server.port}`, seen };
  }
  const answer = (body: unknown, headers: Record<string, string> = {}, status = 200) => () => Response.json(body, { status, headers });
  const UNLOCKED = { locked: false, lease: null };

  async function winrpc(args: string[], stdin?: string) {
    const env: Record<string, string | undefined> = { ...process.env, WINRPC_UPDATES: "off" };
    for (const name of ["WINRPC_URL", "WINRPC_TOKEN", "WINRPC_LEASE", "FORCE_COLOR"]) delete env[name];
    const cwd = mkdtempSync(join(dir, "cwd-"));
    const proc = Bun.spawn([process.execPath, join(repo, "src", "index.ts"), ...args], {
      cwd,
      env: env as Record<string, string>,
      stdin: stdin === undefined ? "ignore" : new Blob([stdin]),
      stdout: "pipe",
      stderr: "pipe",
    });
    const [stdout, stderr, code] = await Promise.all([new Response(proc.stdout).text(), new Response(proc.stderr).text(), proc.exited]);
    return { stdout, stderr, code };
  }

  test("against an old server (no version headers): as before, not a word more; it was sent ours", async () => {
    const s = standIn(answer(UNLOCKED));
    const r = await winrpc(["lock", "--url", s.url]);
    expect(r).toEqual({ stdout: `${JSON.stringify(UNLOCKED, null, 2)}\n`, stderr: "", code: 0 });
    expect(s.seen[0].get("x-winrpc-version")).toBe(own);
    expect(s.seen[0].get("x-winrpc-protocol")).toBe("1");
  });

  test("against this server: nothing to say", async () => {
    const server = makeApp().listen({ hostname: "127.0.0.1", port: 0 });
    servers.push(server);
    const r = await winrpc(["lock", "--url", `http://${TOKEN}@127.0.0.1:${server.server!.port}`]);
    expect(r).toEqual({ stdout: `${JSON.stringify(UNLOCKED, null, 2)}\n`, stderr: "", code: 0 });
  });

  /**
   * A real winrpc server of an older version: the package as it ships, inside a node_modules (so not a
   * checkout) at `version`, with this checkout's node_modules, in a process of its own.
   */
  async function olderServer(version: string) {
    const root = join(mkdtempSync(join(dir, "older-")), "node_modules", "winrpc");
    mkdirSync(root, { recursive: true });
    cpSync(join(repo, "updates.mjs"), join(root, "updates.mjs"));
    cpSync(join(repo, "src"), join(root, "src"), { recursive: true });
    writeFileSync(join(root, "package.json"), JSON.stringify({ ...JSON.parse(readFileSync(join(repo, "package.json"), "utf8")), version }));
    symlinkSync(join(repo, "node_modules"), join(root, "node_modules"), "junction");
    const start = `const { makeApp } = await import(${JSON.stringify(join(root, "src", "server.ts"))}); console.log(makeApp().listen({ hostname: "127.0.0.1", port: 0 }).server.port);`;
    const proc = Bun.spawn([process.execPath, "-e", start], {
      cwd: mkdtempSync(join(dir, "cwd-")),
      env: { ...process.env, WINRPC_TOKEN: TOKEN, IM_UI_LOCK_PATH: join(dir, "older.lock"), WINRPC_UPDATES: "off" } as Record<string, string>,
      stdout: "pipe",
      stderr: "inherit",
    });
    servers.push({ stop: () => proc.kill() });
    const { value } = await proc.stdout.getReader().read();
    return `127.0.0.1:${Number(new TextDecoder().decode(value).trim())}`;
  }

  test("against a real older server: the notice through the token; without it, the 401 as before and no notice", async () => {
    const at = await olderServer("0.0.1");
    const authed = await winrpc(["lock", "--url", `http://${TOKEN}@${at}`]);
    expect(authed).toEqual({
      stdout: `${JSON.stringify(UNLOCKED, null, 2)}\n`,
      stderr: `The winrpc server at http://${at} runs winrpc 0.0.1, older than this client (${own}). ${UPGRADE_THERE}\n`,
      code: 0,
    });
    const anonymous = await winrpc(["lock", "--url", `http://${at}`]);
    expect(anonymous).toEqual({
      stdout: "",
      stderr: "HTTP 401 Unauthorized on /lock\nUnauthorized — include access token in URL: http://***@host:port\n",
      code: 1,
    });
  });

  test("against an older server: says so before the answer, and how to update it", async () => {
    const s = standIn(answer({ ok: false, error: "no such lease (expired or released)" }, { "X-Winrpc-Version": "0.0.1", "X-Winrpc-Protocol": "1" }, 410));
    const r = await winrpc(["lock", "--url", s.url]);
    expect(r.stderr).toBe(
      `The winrpc server at ${s.url} runs winrpc 0.0.1, older than this client (${own}). ${UPGRADE_THERE}\nHTTP 410 Gone on /lock\n{"ok":false,"error":"no such lease (expired or released)"}\n`,
    );
    expect(r.code).toBe(1);
  });

  test("against a server on a newer protocol: update this client", async () => {
    const s = standIn(answer(UNLOCKED, { "X-Winrpc-Version": "99.0.0", "X-Winrpc-Protocol": String(PROTOCOL + 1) }));
    const r = await winrpc(["lock", "--url", s.url]);
    expect(r.stderr).toBe(
      `The winrpc server at ${s.url} speaks protocol ${PROTOCOL + 1} (winrpc 99.0.0); this client speaks protocol ${PROTOCOL} (winrpc ${own}). Update this client: pull this checkout.\n`,
    );
    expect(r.code).toBe(0);
  });

  test("ahk-repl says it once, whatever the number of lines", async () => {
    const s = standIn(answer({ ok: true, stdout: "done", stderr: "", exitCode: 0 }, { "X-Winrpc-Version": "0.0.1", "X-Winrpc-Protocol": "1" }));
    const r = await winrpc(["ahk-repl", s.url], "MsgBox 1\nMsgBox 2\nMsgBox 3\n");
    expect(r.stdout).toBe("done\ndone\ndone\n");
    expect(r.stderr).toBe(`The winrpc server at ${s.url} runs winrpc 0.0.1, older than this client (${own}). ${UPGRADE_THERE}\n`);
    expect(s.seen.map((h) => h.get("x-winrpc-version"))).toEqual([own, own, own]);
  });
});

describe("the tray", () => {
  const port = process.env.PORT ?? "12371";
  test("shows the server's version, and marks one older than the tray", () => {
    expect(statusLine(null, "0.2.0")).toBe(`winrpc :${port} — DOWN`);
    expect(statusLine({ ok: true, uptime: 90, pid: 7 }, "0.2.0")).toBe(`winrpc :${port} — up 1m (pid 7)`);
    expect(statusLine({ ok: true, uptime: 90, pid: 7, version: "0.2.0" }, "0.2.0")).toBe(`winrpc 0.2.0 :${port} — up 1m (pid 7)`);
    expect(statusLine({ ok: true, uptime: 90, pid: 7, version: "0.1.0" }, "0.2.0")).toBe(`winrpc 0.1.0 :${port} — up 1m (pid 7), older than this tray (0.2.0)`);
    expect(statusLine({ ok: true, uptime: 90, pid: 7, version: "0.1.0+checkout" }, "0.2.0")).toBe(`winrpc 0.1.0+checkout :${port} — up 1m (pid 7)`);
    expect(statusLine({ ok: true, uptime: 90, pid: 7, version: { evil: 1 } }, "0.2.0")).toBe(`winrpc :${port} — up 1m (pid 7)`);
  });
});
