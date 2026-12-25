#!/usr/bin/env node
// Writes rs/parity.json, the parity cases of the Rust port of winrpc, for
// rustify's runner (templates/parity/parity.mjs). `--check` fails instead
// when the committed file is not what this writes.
//
//   node rs/parity.gen.mjs [--check]
//
// Every case runs behind rs/parity/with-mock.mjs, which starts a stand-in
// for a winrpc server on 127.0.0.1 (WINRPC_PARITY_MOCK says what it
// answers), puts its address where a case says MOCKHOST (its port for
// MOCKPORT), and writes down what it was asked (<ROOT>/requests.log, which
// the `after` line of a case prints). No case reaches a real server, runs
// AutoHotkey or PowerShell, or starts `winrpc serve` or `winrpc tray`.
//
// A case marked "handback" is meant to reach the JavaScript (on every
// system, or on those it names); the others are answered by the binary.
// The order of requests is compared where the stand-in takes them one at a
// time ("serial"); elsewhere the log is sorted, as connections opened at
// once are not served in one order.
// A case whose binary hands a GET back after making it is asked twice: its
// log is compared as `sort -u`, which says which requests were made, not
// how many.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const out = path.join(here, "parity.json");

const cases = [];
const LOG = "cat <ROOT>/requests.log";
const LOG_ONCE_OR_TWICE = "sort -u <ROOT>/requests.log";
// What the JavaScript prints of these names the stand-in's address, which
// rs/parity/with-mock.mjs puts back as MOCKHOST only in what goes through
// a pipe: they keep pipes in the run with --tty stdout,stderr too.
const ADDRESS_SHOWN = false;
const COLOUR_ON_WINDOWS = { win32: "bun's colours on Windows were not compared" };
// Into a terminal (the run with --tty) the JavaScript answers `ahk-repl` on
// both sides, and what becomes of several lines at once in its readline and
// its requests is not the same from one run to the next.
const MANY_LINES = false;
const NO_TTY_ON_WINDOWS = { win32: "no terminal on Windows (the runner's pseudo-terminal needs Linux or macOS)" };

function add(name, args, o = {}) {
  if (cases.some((c) => c.name === name)) throw new Error(`two cases named ${name}`);
  const c = { name, args };
  if (o.mock) c.env = { ...(c.env || {}), WINRPC_PARITY_MOCK: JSON.stringify(o.mock) };
  if (o.env) c.env = { ...(c.env || {}), ...o.env };
  for (const key of ["stdin", "files", "setup", "tty", "skip", "timeout", "normalize", "capture"]) if (o[key] !== undefined) c[key] = o[key];
  c.after = o.after ?? [o.twice ? LOG_ONCE_OR_TWICE : LOG];
  if (o.back) c.handback = o.back;
  cases.push(c);
  return c;
}

// ═══════════════════════════ what a winrpc server answers ═══════════════════════════
//
// The shapes of src/server.ts: GET /lock, /lock/acquire, the 401 of
// src/auth.ts, a route's error as onError writes it.

const FAKE = "fake-token-0123456789abcdef";
const UNLOCKED = { locked: false, lease: null };
const LEASED = {
  locked: true, holder: "lease:flow-a", pid: 4242, host: "WINBOX", expiresIn: 119873,
  lease: { owner: "flow-a", label: "file picker", acquired_at: "2026-11-27T10:00:00.000Z", expires_at: "2026-11-27T10:02:00.000Z" },
};
const BUSY = { locked: true, holder: "ahk-eval", pid: 4242, host: "WINBOX", expiresIn: 59000, lease: null };
const UNAUTHORIZED = { status: 401, body: "Unauthorized — include access token in URL: http://<token>@host:port", headers: [["Content-Type", "text/plain;charset=utf-8"], ["WWW-Authenticate", 'Basic realm="winrpc"']] };
const HELD = { ok: false, error: "ui lease held", holder: "flow-a", label: "file picker", expires_at: "2026-11-27T10:02:00.000Z" };
const GONE = { ok: false, error: "no such lease (expired or released)" };
const lockAnswer = (reply) => ({ routes: { "GET /lock": reply } });
// The command's output into regular files (rs/parity/with-mock.mjs "files").
const inFiles = (mock) => ({ ...mock, files: true });
const ok = (json) => lockAnswer({ status: 200, json });
const URL = "http://MOCKHOST";
const TOKEN_URL = `http://${FAKE}@MOCKHOST`;

// ═══════════════════════════ --help ═══════════════════════════

for (const args of [["--help"], ["serve", "--help"], ["lock", "--help"], ["ahk-repl", "--help"], ["tray", "--help"]]) {
  add(`help: ${args.join(" ")}`, args);
}
add("help: ahk-repl --help says WINRPC_URL is set", ["ahk-repl", "--help"], { env: { WINRPC_URL: `http://${FAKE}@127.0.0.1:9` } });
add("help: ahk-repl --help, WINRPC_URL empty is unset", ["ahk-repl", "--help"], { env: { WINRPC_URL: "" } });
add("help: ahk-repl --help, WINRPC_URL from .env.local", ["ahk-repl", "--help"], { files: { ".env.local": `WINRPC_URL=http://${FAKE}@127.0.0.1:9\n` } });
add("help: a token that is a word of the help is masked in it", ["--help"], { env: { WINRPC_TOKEN: "Commands" } });
add("help: a token of seven characters is not masked", ["--help"], { env: { WINRPC_TOKEN: "Options" } });
add("help: the password of WINRPC_URL is masked in it", ["lock", "--help"], { env: { WINRPC_URL: "http://who:Positionals@127.0.0.1:9" } });
add("help: a token padded with spaces is masked trimmed", ["tray", "--help"], { env: { WINRPC_TOKEN: "  system-tray \t" } });
for (const [what, env, back] of [
  ["LANG=en_US.UTF-8", { LANG: "en_US.UTF-8" }],
  ["LANG=en_GB.UTF-8", { LANG: "en_GB.UTF-8" }],
  ["LANG=C.UTF-8", { LANG: "C.UTF-8" }],
  ["LC_ALL=POSIX", { LC_ALL: "POSIX", LANG: "de_DE.UTF-8" }],
  ["LC_MESSAGES=en and LANG=fr_FR", { LC_MESSAGES: "en", LANG: "fr_FR.UTF-8" }],
  ["an empty LC_ALL, LANG=en_US", { LC_ALL: "", LANG: "en_US.UTF-8" }],
  ["LANGUAGE=en_US:de", { LANGUAGE: "en_US:de" }],
  ["LANG=de_DE.UTF-8", { LANG: "de_DE.UTF-8" }, "yargs speaks German (its locales/de.json)"],
  ["LC_ALL=ja_JP.UTF-8 over LANG=en_US", { LC_ALL: "ja_JP.UTF-8", LANG: "en_US.UTF-8" }, "yargs speaks Japanese"],
  ["LANGUAGE=fr", { LANGUAGE: "fr" }, "yargs speaks French"],
  ["LC_MESSAGES=pirate", { LC_MESSAGES: "pirate" }, "yargs speaks pirate"],
  ["LANG=xx_YY", { LANG: "xx_YY" }, "a locale yargs has no file for is not imitated"],
]) {
  add(`help: --help with ${what}`, ["--help"], { env, back });
  if (!back) add(`help: lock --help with ${what}`, ["lock", "--help"], { env });
}
add("help: --help with HOST=0.0.0.0 and PORT=12371", ["--help"], { env: { HOST: "0.0.0.0", PORT: "12371" } });
add("help: --help with HOST set", ["--help"], { env: { HOST: "127.0.0.1" } });
add("help: serve --help with PORT set", ["serve", "--help"], { env: { PORT: "8080" } });
add("help: tray --help with PORT not a number", ["tray", "--help"], { env: { PORT: "x" } });
add("help: tray --help with HOST set", ["tray", "--help"], { env: { HOST: "127.0.0.1" } });
add("help: lock --help with HOST and PORT set", ["lock", "--help"], { env: { HOST: "127.0.0.1", PORT: "8080" } });
add("help: --help with HOST in .env", ["--help"], { files: { ".env": "HOST=127.0.0.1\n" } });
for (const [what, env, back] of [
  ["HOST empty", { HOST: "" }],
  ["HOST=:: and PORT=0", { HOST: "::", PORT: "0" }],
  ["HOST of 32 characters", { HOST: "a-host-name.of-thirty-two.example" .slice(0, 32) }],
  ["HOST of 33 characters", { HOST: "a-host-name.of-thirty-two.example" }, "longer defaults than 32 characters were not compared"],
  ["HOST with a space", { HOST: "my host" }, "yargs may wrap at the space"],
  ["HOST that is the token", { HOST: FAKE, WINRPC_TOKEN: FAKE }],
  ["PORT empty", { PORT: "" }],
  ["PORT=0x1F90", { PORT: "0x1F90" }],
  ["PORT= -12.9abc", { PORT: " -12.9abc" }],
  ["PORT of 25 digits", { PORT: "1234567890123456789012345" }],
]) {
  for (const command of [[], ["serve"], ["tray"]]) add(`help: ${[...command, "--help"].join(" ")} with ${what}`, [...command, "--help"], { env, back: command[0] === "tray" && env.PORT === undefined ? undefined : back });
  add(`usage: --bogus with ${what}`, ["--bogus"], { env, back });
}
add("help: YARGS_DISABLE_WRAP", ["--help"], { env: { YARGS_DISABLE_WRAP: "1" }, back: "yargs does not wrap" });
add("help: stdout is a terminal", ["--help"], { tty: "stdout", skip: NO_TTY_ON_WINDOWS });
add("help: stderr is a terminal", ["lock", "--help"], { tty: "stderr", skip: NO_TTY_ON_WINDOWS });
for (const [what, args] of [
  ["-h", ["-h"]],
  ["help", ["help"]],
  ["lock help", ["lock", "help"]],
  ["lock show --help", ["lock", "show", "--help"]],
  ["--help twice", ["--help", "--help"]],
  ["--version", ["--version"]],
  ["--help of an unknown command", ["frobnicate", "--help"]],
]) {
  add(`help: ${what}`, args);
}
// `lock --version` answers as `--version` does; which package.json yargs
// takes it from is in rs/src/help.rs.
for (const args of [["lock", "--version"], ["serve", "--version", "--port", "x"], ["--version", "help"], ["--version", "--bogus"], ["lock", "--no-version"], ["lock", "--no-help"], ["--help=false", "lock"]]) {
  add(`help: ${args.join(" ")}`, args, { env: { WINRPC_URL: "nope" }, stdin: "" });
}
add("help: --version, a token that is the version", ["--version"], { env: { WINRPC_TOKEN: "12345678" } });

// ═══════════════════════════ what bun does before the program ═══════════════════════════

for (const [what, o, back] of [
  ["BUN_OPTIONS", { env: { BUN_OPTIONS: "--no-env-file" } }, "BUN_OPTIONS changes how bun starts"],
  ["NODE_OPTIONS", { env: { NODE_OPTIONS: "--no-warnings" } }, "NODE_OPTIONS changes how bun starts"],
  ["NODE_ENV", { env: { NODE_ENV: "production" } }, "NODE_ENV changes which .env files bun reads"],
  ["bunfig.toml here", { files: { "bunfig.toml": "telemetry = false\n" } }, "bunfig.toml changes what bun does before the program starts"],
  ["~/.bunfig.toml", { setup: ["echo 'telemetry = false' > <HOME>/.bunfig.toml"] }, "bunfig.toml changes what bun does before the program starts"],
  ["a package.json bun may complain about", { files: { "package.json": "{bad" } }, "a package.json in a shape not compared with bun"],
  ["a tsconfig.json with extends", { files: { "tsconfig.json": '{"extends": "./base.json"}' } }, "a tsconfig.json in a shape not compared with bun"],
  ["a plain package.json", { files: { "package.json": '{"name": "x", "type": "module"}\n' } }],
  ["a plain tsconfig.json with comments", { files: { "tsconfig.json": '// c\n{"compilerOptions": {"strict": true,},}\n' } }],
  ["a package.json above the directory", { setup: ["echo '{bad' > ../package.json"] }, "a package.json in a shape not compared with bun"],
]) {
  add(`bun: --help with ${what}`, ["--help"], { ...o, back });
}

// ═══════════════════════════ lock show ═══════════════════════════

add("lock: unlocked", ["lock", "--url", URL], { mock: ok(UNLOCKED) });
add("lock show: held by a lease", ["lock", "show", `--url=${URL}/`], { mock: ok(LEASED) });
add("lock: held by a running request", ["lock", "--url", URL, "show"], { mock: ok(BUSY) });
add("lock: the token in the URL is sent as a Bearer token", ["lock", "--url", TOKEN_URL], { mock: ok(UNLOCKED) });
add("lock: WINRPC_TOKEN is sent when the URL has none", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { WINRPC_TOKEN: `${FAKE}-env` } });
add("lock: WINRPC_TOKEN is sent untrimmed inside", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { WINRPC_TOKEN: "fake token with spaces" } });
add("lock: the URL's token wins over WINRPC_TOKEN", ["lock", "--url", TOKEN_URL], { mock: ok(UNLOCKED), env: { WINRPC_TOKEN: "fake-other-token-value" } });
add("lock: a password in the URL is not sent", ["lock", "--url", `http://${FAKE}:fake-password@MOCKHOST`], { mock: ok(UNLOCKED) });
add("lock: a password alone in the URL, WINRPC_TOKEN sent", ["lock", "--url", "http://:fake-password@MOCKHOST"], { mock: ok(UNLOCKED), env: { WINRPC_TOKEN: FAKE } });
add("lock: an empty user part", ["lock", "--url", "http://@MOCKHOST"], { mock: ok(UNLOCKED) });
add("lock: WINRPC_URL", ["lock"], { mock: ok(LEASED), env: { WINRPC_URL: TOKEN_URL } });
add("lock: --url wins over WINRPC_URL", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { WINRPC_URL: "http://fake-not-this@127.0.0.1:9" } });
add("lock: WINRPC_LEASE is sent", ["lock", "--url", TOKEN_URL], { mock: ok(LEASED), env: { WINRPC_LEASE: "0123456789abcdef0123456789abcdef" } });
add("lock: an empty WINRPC_LEASE is not sent", ["lock", "--url", TOKEN_URL], { mock: ok(UNLOCKED), env: { WINRPC_LEASE: "" } });
add("lock show: a lease argument is not sent", ["lock", "show", "my-lease", "--url", URL], { mock: ok(UNLOCKED) });
add("lock: options of acquire are taken and not used", ["lock", "--url", URL, "--owner", "me", "--label", "x", "--ttl", "30", "--wait=1.5"], { mock: ok(UNLOCKED) });
add("lock: a path in the URL", ["lock", "--url", "http://MOCKHOST/winrpc/"], { mock: { routes: { "GET /winrpc/lock": { status: 200, json: UNLOCKED } } } });
add("lock: a path in the URL without a slash at the end", ["lock", "--url", "http://MOCKHOST/a/b"], { mock: { routes: { "GET /a/b/lock": { status: 200, json: UNLOCKED } } } });
add("lock: two slashes at the end", ["lock", "--url", "http://MOCKHOST//"], { mock: { routes: { "GET //lock": { status: 200, json: UNLOCKED }, "GET /lock": { status: 200, json: BUSY } } }, back: "bun's fetch asks for /lock where the URL says //lock" });
add("lock: two slashes inside the path", ["lock", "--url", "http://MOCKHOST/a//b"], { mock: { routes: { "GET /a//b/lock": { status: 200, json: UNLOCKED } } }, back: "an empty path segment is not imitated" });
// For localhost bun 1.4.1 and later ask ::1 first, and 127.0.0.1 when ::1
// refuses. bun 1.4.0 on Linux does so only on a machine with another IPv6
// address than ::1, so where something listens on ::1 the binary goes back
// there, before it asks (rs/src/http.rs).
const LOCALHOST_ON_LINUX = { linux: "where bun goes for localhost when ::1 answers depends on its version and on the machine's addresses" };
add("lock: upper-case scheme and host", ["lock", "--url", "HTTP://LOCALHOST:MOCKPORT"], { mock: ok(UNLOCKED) });
add("lock: localhost", ["lock", "--url", `http://${FAKE}@localhost:MOCKPORT/`], { mock: ok(UNLOCKED) });
// The banner says `winrpc listening on http://0.0.0.0:<port>`.
// Linux and macOS connect to it; Windows refuses, and the binary hands back.
add("lock: the host 0.0.0.0", ["lock", "--url", `http://${FAKE}@0.0.0.0:MOCKPORT`], { mock: ok(LEASED), back: { win32: "Windows does not connect to 0.0.0.0, and a failed connection is reported in bun's words" } });
add("lock: a port with leading zeros", ["lock", "--url", "http://127.0.0.1:0MOCKPORT"], { mock: ok(UNLOCKED) });
const REFUSED = "a failed connection is reported in bun's words, which differ by system and by bun's version";
// What the JavaScript prints when bun 1.4.0 on Linux is refused names the
// stand-in's port: pipes in the run with --tty too.
add("lock: localhost, the server on ::1 only", ["lock", "--url", "http://localhost:MOCKPORT"], { mock: { ...ok(UNLOCKED), listen: "::1" }, tty: ADDRESS_SHOWN, back: LOCALHOST_ON_LINUX });
const BOTH = { listen: "both", routes: { "GET /lock": { status: 200, json: { via: "v4" } } }, routes6: { "GET /lock": { status: 200, json: { via: "v6" } } } };
add("lock: localhost, a server on ::1 and another on 127.0.0.1", ["lock", "--url", `http://${FAKE}@localhost:MOCKPORT`], { mock: BOTH, back: LOCALHOST_ON_LINUX });
add("lock: LOCALHOST, servers on both", ["lock", "--url", "http://LOCALHOST:MOCKPORT/x/"], { mock: { ...BOTH, routes: { "GET /x/lock": { status: 200, json: { via: "v4" } } }, routes6: { "GET /x/lock": { status: 200, json: { via: "v6" } } } }, back: LOCALHOST_ON_LINUX });
add("lock: 127.0.0.1, servers on both", ["lock", "--url", "http://127.0.0.1:MOCKPORT"], { mock: BOTH });
add("lock: localhost, servers on both, a 410 from each", ["lock", "--url", "http://localhost:MOCKPORT"], { mock: { listen: "both", routes: { "GET /lock": { status: 410, body: "v4" } }, routes6: { "GET /lock": { status: 410, body: "v6" } } }, twice: true, back: LOCALHOST_ON_LINUX });
add("lock: no server", ["lock", "--url", "http://127.0.0.1:9"], { back: REFUSED });
add("lock: no server, the URL's token masked", ["lock", "--url", `http://${FAKE}@127.0.0.1:9`], { back: REFUSED });
add("lock: no server, WINRPC_URL", ["lock"], { env: { WINRPC_URL: `http://${FAKE}@localhost:9/x/` }, back: REFUSED });

// The answers, as the client prints them. Where bun's colours are not known
// the binary hands a GET back after making it, and the server is asked
// twice. Those cases compare which requests were made.
const notOk = (name, args, mock, o = {}) => add(name, args, { mock, twice: true, ...o });
notOk("lock: 401", ["lock", "--url", URL], lockAnswer(UNAUTHORIZED));
notOk("lock: 404 of another server", ["lock", "--url", URL], lockAnswer({ status: 404, body: "<html><body>Not Found</body></html>\n", headers: [["Content-Type", "text/html"]] }));
notOk("lock: 410 with JSON", ["lock", "--url", URL], lockAnswer({ status: 410, json: GONE }));
notOk("lock: a reason phrase of its own", ["lock", "--url", URL], lockAnswer({ status: 503, reason: "Back Soon, Maybe", body: "{\"ok\":false}" }));
notOk("lock: 500 as onError writes it", ["lock", "--url", URL], lockAnswer({ status: 500, json: { ok: false, stdout: "", stderr: "boom", exitCode: 1 } }));
notOk("lock: 400 with an empty body", ["lock", "--url", URL], lockAnswer({ status: 400, body: "" }));
notOk("lock: 599", ["lock", "--url", URL], lockAnswer({ status: 599, reason: "Odd", body: "x" }));
// The lease-held line of a 423 is written with process.stderr.write and
// process.exit, which on macOS and Windows does not wait for a pipe
// (rs/src/room.rs): these cases print into regular files, where bun loses
// nothing and the binary answers on every system. Through a pipe, the
// `room: …` cases.
const held = (name, args, reply, o = {}) => add(name, args, { mock: inFiles(lockAnswer(reply)), ...o });
held("lock: 423 lease held", ["lock", "--url", URL], { status: 423, json: HELD });
held("lock: 423 without a label", ["lock", "--url", URL], { status: 423, json: { ...HELD, label: undefined } });
held("lock: 423 with an empty label", ["lock", "--url", URL], { status: 423, json: { ...HELD, label: "" } });
held("lock: 423 that is not JSON", ["lock", "--url", URL], { status: 423, body: "locked" });
held("lock: 423 with odd values", ["lock", "--url", URL], { status: 423, json: { holder: 7, label: [], expires_at: [1, null, "a", [2]] } });
held("lock: 423 with objects", ["lock", "--url", URL], { status: 423, json: { holder: {}, label: { a: 1 }, expires_at: null } });
held("lock: 423 with zero and false", ["lock", "--url", URL], { status: 423, json: { holder: false, label: 0, expires_at: true } });
held("lock: 423 with an array", ["lock", "--url", URL], { status: 423, json: [HELD] });
held("lock: 423 is written as it is, the token too", ["lock", "--url", TOKEN_URL], { status: 423, json: { ...HELD, holder: `lease:${FAKE}` } }, { env: { WINRPC_TOKEN: FAKE } });
add("lock: 200 that is not JSON", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: "hello" }) });
add("lock: 200 with an empty body", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: "" }) });
add("lock: 200 with JSON and something after it", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: "{} x" }) });
add("lock: 204", ["lock", "--url", URL], { mock: lockAnswer({ status: 204 }) });
add("lock: 201", ["lock", "--url", URL], { mock: lockAnswer({ status: 201, json: { created: true } }) });
add("lock: chunked", ["lock", "--url", URL], { mock: lockAnswer({ chunks: ['{"locked":', "false,", '"lease":null}'] }) });
add("lock: no length, the connection closed", ["lock", "--url", URL], { mock: lockAnswer({ close: true, body: JSON.stringify(LEASED) }) });
add("lock: HTTP/1.0", ["lock", "--url", URL], { mock: lockAnswer({ raw: `HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n${JSON.stringify(BUSY)}` }) });
add("lock: JSON of every kind", ["lock", "--url", URL], {
  mock: lockAnswer({ status: 200, body: '{"s":"a\\"b\\\\c\\/d\\b\\f\\n\\r\\t\\u0001\\u001f\\u007f\\u2028\\u00e9é😀","n":[0,-0,1,-1,1.0,1e3,-2E2,9007199254740992,9007199254740993,1e400,-1e999],"b":[true,false,null],"e":[[],{}],"nested":{"a":[{"b":[[1]]}]}}' }),
});
add("lock: keys as JavaScript orders them", ["lock", "--url", URL], {
  mock: lockAnswer({ status: 200, body: '{"b":1,"a":2,"10":3,"2":4,"01":5,"-1":6,"4294967294":7,"4294967295":8,"b":9,"__proto__":10,"toString":11}' }),
});
add("lock: whitespace around JSON", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: ' \t\r\n [ 1 , "x" ] \n' }) });
add("lock: a string as the answer", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: '"just text"' }) });
add("lock: null as the answer", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: "null" }) });
add("lock: not quite JSON", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: '{"a":1,}' }) });
add("lock: a control character in a string is not JSON", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: '{"a":"x\ty"}' }) });
add("lock: the token in the answer is masked", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, json: { echo: `Bearer ${FAKE}`, url: `http://${FAKE}@winbox:12371/x` } }), env: { WINRPC_TOKEN: FAKE } });
notOk("lock: the token in an error is masked", ["lock", "--url", TOKEN_URL], lockAnswer({ status: 410, body: `no lease for ${FAKE}` }));
add("lock: a user part of another URL in the answer is masked", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, json: { see: "ftp://anon@files.example/x" } }) });
add("lock: a token shorter than eight characters is not masked", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, json: { echo: "fake123" } }), env: { WINRPC_TOKEN: "fake123" } });
add("lock: the longest secret is masked first", ["lock", "--url", "http://fake-user:fake-user-long@MOCKHOST"], { mock: lockAnswer({ status: 200, json: { a: "fake-user-long fake-user" } }), env: { WINRPC_URL: "http://fake-user:fake-user-long@127.0.0.1:9" } });

// What the binary does not read as bun does: it makes the request, then
// hands back, and the JavaScript asks again.
const twice = (name, args, mock, back, o = {}) => add(name, args, { mock, back, twice: true, ...o });
twice("lock: a redirect", ["lock", "--url", URL], { routes: { "GET /lock": { status: 302, headers: [["Location", "/moved/lock"]] }, "GET /moved/lock": { status: 200, json: UNLOCKED } } }, "fetch follows redirects; the binary does not");
twice("lock: a Content-Encoding", ["lock", "--url", URL], lockAnswer({ status: 200, json: UNLOCKED, headers: [["Content-Encoding", "x-unknown"]] }), "fetch decompresses; the binary does not");
twice("lock: a status of 600", ["lock", "--url", URL], lockAnswer({ raw: "HTTP/1.1 600 Odd\r\nContent-Length: 1\r\n\r\nx" }), "a status outside 200-599 is not imitated");
add("lock: a fraction in the answer", ["lock", "--url", URL], { mock: ok({ ...BUSY, expiresIn: 59000.5 }) });
add("lock: numbers beyond integers", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: '{"n":[18014398509481985,1e21,1e-7,0.1,5e-324,1.7976931348623157e308,123456789012345680000,-2.5e-9]}' }) });
add("lock: a lone surrogate", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: '{"s":"\\ud800"}' }) });
add("lock: a byte order mark", ["lock", "--url", URL], { mock: lockAnswer({ status: 200, body: "﻿{}" }) });
twice("lock: 423 with a holder JavaScript cannot print", ["lock", "--url", URL], lockAnswer({ status: 423, json: { holder: { toString: "x" } } }), "String() throws, and yargs reports it");
add("lock: the connection is closed without an answer", ["lock", "--url", URL], { mock: lockAnswer({ drop: true }), twice: true, normalize: [["127\\.0\\.0\\.1:\\d+", "MOCKHOST"]] });
// The TypeScript throws from res.text() here, and bun's report of it places
// its caret and names an inner frame or not, from one run to the next: those
// two lines are left out of the comparison. So is whether it calls the frame
// of `postJson` async, which changes likewise (seen on a busy Windows). In the run on a terminal, where
// they are in colour, this case keeps pipes.
twice("lock: a body shorter than its length", ["lock", "--url", URL], lockAnswer({ raw: "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n{}" }), "a failed fetch is reported in bun's words", {
  normalize: [["\\n +\\^\\n", "\n^\n"], ["\\n +at text \\(unknown:1:1\\)", ""], ["at async postJson ", "at postJson "]], tty: false,
});
twice("lock: a header line that is not one", ["lock", "--url", URL], lockAnswer({ raw: "HTTP/1.1 200 OK\r\nnot a header\r\nContent-Length: 2\r\n\r\n{}" }), "how bun reads an odd header is not imitated", { tty: ADDRESS_SHOWN });

// Where the binary goes back before it asks.
add("lock: http_proxy", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { http_proxy: "http://127.0.0.1:9" }, back: "fetch may go through a proxy", tty: ADDRESS_SHOWN });
add("lock: HTTPS_PROXY", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { HTTPS_PROXY: "http://127.0.0.1:9" }, back: "fetch may go through a proxy" });
add("lock: NO_PROXY", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { NO_PROXY: "*" }, back: "fetch may go through a proxy" });
add("lock: an https URL", ["lock", "--url", "https://127.0.0.1:9"], { back: "no TLS in the binary" });
add("lock: a token with a space at the end", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { WINRPC_TOKEN: "fake-token " }, back: "fetch trims a header value" });
add("lock: a lease with a tab", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { WINRPC_LEASE: "a\tb" }, back: "fetch checks a header value" });
add("lock: a 200 to a terminal", ["lock", "--url", URL], { mock: ok(LEASED), tty: "stdout", skip: NO_TTY_ON_WINDOWS });
add("lock: a 410 to a terminal", ["lock", "--url", URL], { mock: lockAnswer({ status: 410, json: GONE }), tty: "stderr", skip: NO_TTY_ON_WINDOWS });
add("lock: a 423 to a terminal", ["lock", "--url", URL], { mock: lockAnswer({ status: 423, json: HELD }), tty: "stderr", skip: NO_TTY_ON_WINDOWS });
add("lock: FORCE_COLOR and a 200", ["lock", "--url", URL], { mock: ok(UNLOCKED), env: { FORCE_COLOR: "1" } });
add("lock: FORCE_COLOR and a 410", ["lock", "--url", URL], { mock: lockAnswer({ status: 410, json: GONE }), env: { FORCE_COLOR: "1" }, back: COLOUR_ON_WINDOWS, twice: true });
for (const [what, env, back] of [
  ["FORCE_COLOR empty", { FORCE_COLOR: "" }],
  ["FORCE_COLOR=true", { FORCE_COLOR: "true" }],
  ["FORCE_COLOR=0", { FORCE_COLOR: "0" }, "FORCE_COLOR=0 is not imitated"],
  ["FORCE_COLOR and NO_COLOR", { FORCE_COLOR: "1", NO_COLOR: "1" }, "bun warns about the two together"],
]) {
  // bun 1.4.0's warning has the process's number in it.
  add(`colour: a refusal with ${what}`, ["lock"], { env, back: back ?? COLOUR_ON_WINDOWS, normalize: [["\\(node:\\d+\\)", "(node:PID)"]] });
}
for (const [what, env, back] of [["NO_COLOR=1", { NO_COLOR: "1" }], ["NO_COLOR empty", { NO_COLOR: "" }], ["NO_COLOR=maybe", { NO_COLOR: "maybe" }, "a value of NO_COLOR that is not imitated"], ["no variable", {}]]) {
  add(`colour: a refusal to a terminal with ${what}`, ["lock"], { env, tty: "stderr", skip: NO_TTY_ON_WINDOWS, back });
  add(`colour: a usage error to a terminal with ${what}`, ["lock", "frob"], { env, tty: "stdout,stderr", skip: NO_TTY_ON_WINDOWS, back });
}
add("colour: a refusal, stdout alone a terminal", ["lock"], { tty: "stdout", skip: NO_TTY_ON_WINDOWS, back: "whether bun colours standard error then is not known" });
notOk("lock: NO_COLOR and a 410", ["lock", "--url", URL], lockAnswer({ status: 410, json: GONE }), { env: { NO_COLOR: "1" } });

// ═══════════════════════════ the server's version (src/peer.ts) ═══════════════════════════
//
// A winrpc server says its version and protocol in the headers of every
// answer to a request with its token (X-Winrpc-Version, X-Winrpc-Protocol).
// The stand-in says them only in these cases; everywhere else it answers as
// winrpc 0.1.0 does, or as any winrpc does to a request without the token,
// without them, and the client says nothing more. The client, run from this
// checkout, is `<package.json's version>+checkout`, and every request log
// shows the two headers it sends. A server older than the client, or on
// another protocol, gets a notice through console.error before the answer.
const says = (version, protocol, reply = { status: 200, json: UNLOCKED }) => ({
  ...reply,
  headers: [...(reply.headers || []), ...(version === undefined ? [] : [["X-Winrpc-Version", version]]), ...(protocol === undefined ? [] : [["X-Winrpc-Protocol", protocol]])],
});
// The notice names the stand-in's address, which rs/parity/with-mock.mjs
// puts back as MOCKHOST only in what goes through a pipe: on a terminal,
// this rule does.
const THE_ADDRESS = [["127\\.0\\.0\\.1:\\d+", "MOCKHOST"]];
// `regular`: the output into regular files, as for the 423s above.
const peer = (name, reply, { regular, ...o } = {}) =>
  add(`peer: ${name}`, ["lock", "--url", URL], { mock: regular ? inFiles(lockAnswer(reply)) : lockAnswer(reply), twice: true, normalize: THE_ADDRESS, ...o });
peer("a server newer than this client", says("999.0.0", "1"));
peer("a server older than this client", says("0.0.1", "1"));
peer("an older server that gives no protocol", says("0.0.1", undefined));
peer("an older server, a prerelease", says("0.0.1-beta.2", "1"));
peer("a server run from a checkout is not called older", says("0.0.1+checkout", "1"));
peer("a server on an older protocol", says("0.0.1", "0"));
peer("a server run from a checkout on an older protocol", says("0.0.1+checkout", "0"));
peer("a server on a newer protocol", says("999.0.0", "2"));
peer("a server on a newer protocol that gives no version", says(undefined, "2"));
peer("a protocol with leading zeros", says("999.0.0", "0001"));
peer("a protocol that is not a number", says("0.0.1", "one"));
peer("a protocol of ten digits", says(undefined, "1234567890"));
peer("a version that is not one", says("latest", "1"));
peer("a version with a space", says("0.0.1 beta", "0"));
peer("a version of 65 characters", says(`0.0.1-${"a".repeat(59)}`, "1"));
peer("an empty version", says("", "1"));
peer("the headers in lower case and padded", { raw: "HTTP/1.1 200 OK\r\nx-winrpc-version: \t0.0.1 \r\nx-winrpc-protocol:1\r\nContent-Length: 2\r\n\r\n{}" });
peer("the version given twice", { raw: "HTTP/1.1 200 OK\r\nX-Winrpc-Version: 0.0.1\r\nX-Winrpc-Version: 0.0.1\r\nX-Winrpc-Protocol: 0\r\nContent-Length: 2\r\n\r\n{}" });
peer("the protocol given twice", { raw: "HTTP/1.1 200 OK\r\nX-Winrpc-Version: 0.0.1\r\nX-Winrpc-Protocol: 1\r\nX-Winrpc-Protocol: 1\r\nContent-Length: 2\r\n\r\n{}" });
peer("a 410 from an older server", says("0.0.1", "1", { status: 410, json: GONE }));
peer("the headers on a 401 are read as on any answer (winrpc sends none there)", says("0.0.1", "1", UNAUTHORIZED));
peer("a 423 from an older server", says("0.0.1", "1", { status: 423, json: HELD }), { regular: true });
add("peer: the URL is named without its token, with its path", ["lock", "--url", `http://${FAKE}@MOCKHOST/winrpc/`], {
  mock: { routes: { "GET /winrpc/lock": says("0.0.1", "1") } },
  twice: true,
  normalize: THE_ADDRESS,
});
peer("a token that is a word of the notice is masked in it", says("0.0.1", "0"), { env: { WINRPC_TOKEN: "protocol" } });
peer("NO_COLOR and an older server", says("0.0.1", "1"), { env: { NO_COLOR: "1" } });
// Where the notice decides who answers, an older protocol makes it: whether
// a server is older by its version depends on the package the binary
// belongs to, which is a stand-in of version 0.0.0 where the runner checks
// who answers (--handback).
peer("FORCE_COLOR and a server on an older protocol", says("0.0.1", "0"), { env: { FORCE_COLOR: "1" }, back: COLOUR_ON_WINDOWS });
peer("a server on an older protocol, to a terminal", says("0.0.1", "0"), { tty: "stderr", skip: NO_TTY_ON_WINDOWS });
peer("a newer server to a terminal", says("999.0.0", "1"), { tty: "stderr", skip: NO_TTY_ON_WINDOWS });
add("peer: ahk-repl says it once for three lines", ["ahk-repl", URL], {
  mock: { routes: { "POST /ahk-eval": says("0.0.1", "1", { status: 200, json: { ok: true, stdout: "done", stderr: "", exitCode: 0 } }) } },
  stdin: "MsgBox 1\nMsgBox 2\nMsgBox 3\n",
  tty: MANY_LINES,
  after: ["sort <ROOT>/requests.log"],
  normalize: THE_ADDRESS,
});

// ═══════════════════════════ what a client says before it sends anything ═══════════════════════════

add("lock: no URL", ["lock"]);
add("lock: an empty WINRPC_URL", ["lock"], { env: { WINRPC_URL: "" } });
add("lock: not a URL", ["lock", "--url=notaurl"]);
add("lock: not a URL, with spaces", ["lock", "--url", "my winrpc"]);
add("lock: WINRPC_URL host:port, which is a URL of the scheme host", ["lock"], { env: { WINRPC_URL: "winbox:12371" }, back: "URLs other than http are not imitated" });
add("lock: WINRPC_URL without a scheme", ["lock"], { env: { WINRPC_URL: "192.0.2.1/x" } });
add("lock: an unclosed [ in the host, the token masked", ["lock", "--url", `http://${FAKE}@[bad`]);
add("lock: http:// alone", ["lock", "--url", "http://"]);
add("lock: no host after the user", ["lock", "--url", `http://${FAKE}@`]);
add("lock: a port and no host", ["lock", "--url", "http://:12371"]);
add("lock: a port out of range", ["lock", "--url", "http://127.0.0.1:65536"]);
add("lock: a port that is not a number", ["lock", "--url", "http://127.0.0.1:12a"]);
add("lock: a token given as the URL is masked; an invalid WINRPC_URL adds no secret", ["lock", "--url", "fake-nope-token"], { env: { WINRPC_URL: "http://fake-user-of-a-bad-url@[", WINRPC_TOKEN: "fake-nope-token" } });
add("lock: an ftp URL", ["lock", "--url", "ftp://127.0.0.1:9"], { back: "URLs other than http are not imitated" });
add("lock: http: without slashes", ["lock", "--url", "http:127.0.0.1:9"], { back: "URLs other than http://host are not imitated" });
add("lock: a shortened IPv4 address", ["lock", "--url", "http://127.1:9"], { back: "IPv4 addresses of other spellings are not imitated" });
add("lock: an IPv6 address", ["lock", "--url", "http://[::1]:9"], { back: "IPv6 hosts are not imitated" });
add("lock: a percent escape in the token", ["lock", "--url", "http://fake%2Dtoken@127.0.0.1:9"], { back: "percent escapes are not imitated" });
add("lock: a dot segment in the path", ["lock", "--url", "http://127.0.0.1:9/a/../b"], { back: "dot segments are not imitated" });
add("lock: a query in the URL", ["lock", "--url", "http://127.0.0.1:9/?x=1"], { back: "a query is not imitated" });
add("lock acquire: no --owner", ["lock", "acquire", "--url", URL]);
add("lock acquire: no --owner, a label", ["lock", "acquire", "--label", "x", "--url", URL]);
add("lock acquire: no URL comes first", ["lock", "acquire"]);
add("lock acquire: an invalid URL comes first", ["lock", "acquire", "--url", "nope"]);
add("lock renew: no lease", ["lock", "renew", "--url", URL]);
add("lock release: no lease", ["lock", "release", "--ttl", "5", "--url", URL]);
add("lock renew: an empty WINRPC_LEASE", ["lock", "renew", "--url", URL], { env: { WINRPC_LEASE: "" } });
add("lock release: no lease, no URL", ["lock", "release"]);
add("ahk-repl: no URL", ["ahk-repl"], { stdin: "MsgBox 1\n" });
add("ahk-repl: no URL, a lease", ["ahk-repl", "--lease", "abc"], { stdin: "MsgBox 1\n" });
add("ahk-repl: not a URL", ["ahk-repl", "nope"], { stdin: "MsgBox 1\n" });
add("ahk-repl: an empty WINRPC_URL", ["ahk-repl"], { env: { WINRPC_URL: "" }, stdin: "MsgBox 1\n" });

// ═══════════════════════════ what changes something ═══════════════════════════
//
// The binary sends these itself, once: their logs are compared as they are,
// not as `sort -u`. Whatever may go back does so before the request.

const ACQUIRED = { ok: true, lease: "0123456789abcdef0123456789abcdef", owner: "flow-a", label: "file picker", acquired_at: "2026-11-27T10:00:00.000Z", expires_at: "2026-11-27T10:02:00.000Z" };
const LEASE = ACQUIRED.lease;
const post = (path, reply) => ({ routes: { [`POST ${path}`]: reply } });
const acquires = post("/lock/acquire", { status: 200, json: ACQUIRED });
const acquire = (name, args, o = {}) => add(`lock acquire: ${name}`, ["lock", "acquire", "--owner", "flow-a", "--url", URL, ...args], { mock: acquires, ...o });
add("lock acquire: --owner", ["lock", "acquire", "--owner", "flow-a", "--url", TOKEN_URL], { mock: acquires });
add("lock acquire: every option", ["lock", "acquire", "--owner=flow-a", "--label", "file picker", "--ttl", "90", "--wait", "2.5", "--url", TOKEN_URL], { mock: acquires });
acquire("--ttl and --wait of 0", ["--ttl", "0", "--wait=0"]);
acquire("negative seconds", ["--ttl", "-5", "--wait=-0"]);
acquire("fractions", ["--ttl", "0.001", "--wait", "1.0005"]);
acquire("hexadecimal and exponent", ["--ttl", "0x10", "--wait", "1e3"]);
acquire("seconds that are no number are null", ["--ttl", "abc", "--wait", "1s"]);
acquire("seconds beyond any number", ["--ttl", "1e400", "--wait", "1e22"]);
acquire("--ttl without a value", ["--ttl"]);
acquire("--ttl given twice", ["--ttl", "1", "--ttl", "2"], { back: "an option given twice is an array" });
acquire("--no-label", ["--no-label"], { back: "--no-label is false, not text" });
acquire("an empty label", ["--label="]);
acquire("--label without a value", ["--label"]);
acquire("a label to escape", ["--label", 'say "hi" \\ back\tslash \u00e9\u2028\ud83d\ude00\u007f']);
acquire("a label that is a number", ["--label", "007"]);
acquire("a label in quotes", ["--label='q'"]);
acquire("a lease argument is not sent", [LEASE]);
acquire("WINRPC_LEASE and WINRPC_TOKEN", [], { env: { WINRPC_LEASE: LEASE, WINRPC_TOKEN: FAKE } });
acquire("--url.x", ["--url.x"], { back: "--url.x makes an object" });
add("lock acquire: under a path", ["lock", "acquire", "--owner", "x", "--url", "http://MOCKHOST/winrpc/"], { mock: post("/winrpc/lock/acquire", { status: 200, json: ACQUIRED }) });
add("lock acquire: an empty --owner", ["lock", "acquire", "--owner=", "--url", URL]);
add("lock acquire: localhost", ["lock", "acquire", "--owner", "x", "--url", "http://localhost:MOCKPORT"], { mock: acquires });
add("lock acquire: an answer with half a surrogate pair is not asked for twice", ["lock", "acquire", "--owner", "x", "--url", URL], { mock: post("/lock/acquire", { status: 200, body: '{"n":1.5,"s":"\\ud83d\\ude00"}' }) });
const refused = (name, reply, o = {}) => add(`lock acquire: ${name}`, ["lock", "acquire", "--owner", "flow-b", "--url", URL], { mock: post("/lock/acquire", reply), normalize: [["127\\.0\\.0\\.1:\\d+", "MOCKHOST"]], ...o });
refused("423", { status: 423, json: HELD });
refused("423 that is not JSON", { status: 423, body: "locked" });
refused("401", UNAUTHORIZED);
refused("400", { status: 400, json: { ok: false, error: "owner is required" } });
refused("500 with an empty body", { status: 500, body: "" });
refused("a 200 that is not JSON", { status: 200, body: "hello" });
refused("204", { status: 204 });
refused("chunked", { chunks: ['{"ok":', "true}"] });
refused("no length", { close: true, body: '{"ok":true}' });
refused("closed without an answer", { drop: true });
refused("an older server", { status: 200, json: ACQUIRED, headers: [["X-Winrpc-Version", "0.0.1"], ["X-Winrpc-Protocol", "0"]] });
refused("an older server, held", { status: 423, json: HELD, headers: [["X-Winrpc-Version", "0.0.1"], ["X-Winrpc-Protocol", "0"]] });
refused("FORCE_COLOR and a 410", { status: 410, json: GONE }, { env: { FORCE_COLOR: "1" }, back: COLOUR_ON_WINDOWS });
refused("a terminal and a 410", { status: 410, json: GONE }, { tty: "stderr", skip: NO_TTY_ON_WINDOWS });
refused("a token masked in the answer", { status: 409, body: `no ${FAKE}` }, { env: { WINRPC_TOKEN: FAKE } });
refused("a proxy", { status: 200, json: ACQUIRED }, { env: { NO_PROXY: "*" }, back: "fetch may go through a proxy" });
refused("a header fetch trims", { status: 200, json: ACQUIRED }, { env: { WINRPC_LEASE: "x " }, back: "fetch trims a header value" });
add("lock acquire: no server", ["lock", "acquire", "--owner", "x", "--url", "http://127.0.0.1:9"], { back: REFUSED });
add("lock acquire: standard output full", ["lock", "acquire", "--owner", "x", "--url", URL], { mock: { ...acquires, pipe: { stream: "stdout", fill: 65536 } }, back: { linux: "bun on Linux loses what the pipe has no room for" } });
add("lock acquire: standard output with room", ["lock", "acquire", "--owner", "x", "--url", URL], { mock: { ...acquires, pipe: { stream: "stdout", fill: 0 } } });
const renews = post("/lock/renew", { status: 200, json: { ...ACQUIRED, lease: undefined } });
add("lock renew: a lease", ["lock", "renew", LEASE, "--ttl", "60", "--url", URL], { mock: renews });
add("lock renew: no --ttl", ["lock", "renew", LEASE, "--url", URL], { mock: renews });
add("lock renew: --ttl that is no number", ["lock", "renew", LEASE, "--ttl=x", "--url", URL], { mock: renews });
add("lock renew: a lease that reads as a number", ["lock", "renew", "0012", "--url", URL], { mock: renews });
add("lock renew: the lease argument wins over WINRPC_LEASE", ["lock", "renew", LEASE, "--url", URL], { mock: renews, env: { WINRPC_LEASE: "other" } });
add("lock renew: an empty lease argument", ["lock", "renew", "", "--url", URL], { mock: renews, env: { WINRPC_LEASE: "other" } });
add("lock renew: 410", ["lock", "renew", "--url", URL], { env: { WINRPC_LEASE: "fffffffffffffffffffffffffffffff0" }, mock: post("/lock/renew", { status: 410, json: GONE }) });
add("lock release: WINRPC_LEASE", ["lock", "release", "--url", URL], { env: { WINRPC_LEASE: LEASE }, mock: post("/lock/release", { status: 200, json: { ok: true } }) });
add("lock release: --ttl is not sent", ["lock", "release", LEASE, "--ttl", "5", "--url", TOKEN_URL], { mock: post("/lock/release", { status: 200, json: { ok: true } }) });

const evals = (reply) => post("/ahk-eval", reply);
const EVAL_OK = evals({ status: 200, json: { ok: true, stdout: "done", stderr: "", exitCode: 0 } });
const repl = (name, stdin, mock, o = {}) => add(`ahk-repl: ${name}`, ["ahk-repl", URL], { mock, stdin, after: ["sort <ROOT>/requests.log"], normalize: [["127\\.0\\.0\\.1:\\d+", "MOCKHOST"]], ...o });
repl("lines through a pipe", "MsgBox 1\n\n  WinGetTitle  \n", EVAL_OK);
repl("the last line without an end", "MsgBox 1\nMsgBox 2", EVAL_OK);
repl("CRLF, CR and the separators of Unicode", "a1\r\nb2\rc3\u2028d4\u2029e5\r\n", EVAL_OK);
repl("a byte order mark and odd spaces", "\ufeffa1\u00a0\n\u3000\nb\u0085\n\tc 3\u000b\n", EVAL_OK);
repl("letters beyond ASCII", "MsgBox \u00e9\u9375\ud83d\ude00\n", EVAL_OK);
repl("forty lines", Array.from({ length: 40 }, (_, i) => `Send ${i}\n`).join(""), EVAL_OK, { tty: MANY_LINES });
// One at a time, so that the log says the order. (Of 128 connections and
// more that are opened at once macOS turns some away for a while, and the
// order in which bun's then get through is not that of the lines. The
// binary opens one after the other: rs/tests/ahk_repl.rs holds its order.)
const serial = { ...EVAL_OK, serial: true };
const sends = (count) => Array.from({ length: count }, (_, i) => `Send ${i}\n`).join("");
repl("100 lines, in their order", sends(100), serial, { tty: MANY_LINES, after: [LOG], timeout: 60000 });
// Each answer says which line it is to: printed in the order they arrive.
const echo = { ...evals({ echo: true }), serial: true };
for (const delay of [0, 1, 5, 20]) repl(`100 answers in their order, ${delay} ms each`, sends(100), { ...echo, delay }, { tty: MANY_LINES, after: [LOG], timeout: 60000 });
// Everything before the 423 is printed, nothing after it. (Which of the
// lines behind it still reach the server is chance: no log.)
for (const delay of [0, 5]) {
  repl(`a 423 after 50 answers, ${delay} ms each`, sends(100), { ...evals({ echo: true, nth: { 50: { status: 423, json: HELD } } }), serial: true, delay, files: true }, { tty: MANY_LINES, after: [], timeout: 60000 });
}
// More than bun has under way at once (256), and more than the soft limit of
// open files that is usual on macOS lets a process have sockets, unless it
// raises it: every line is sent.
repl("300 lines", sends(300), serial, { tty: MANY_LINES, timeout: 60000 });
repl("600 lines under a soft limit of 256 open files", sends(600), { ...serial, nofile: 256 }, {
  tty: MANY_LINES, timeout: 60000, skip: { win32: "no such limit on Windows" },
});
// Every line is sent all the same, and the exit code is 1. bun's report is a
// code frame of this package's source, the binary's one line of its own.
const HUNG_UP = [["^[^]*(EPIPE|Broken pipe|pipe is being closed|pipe has been ended)[^]*$", "(the failed write)\n"]];
repl("nobody reads standard output", "MsgBox 1\nMsgBox 2\nMsgBox 3\n", { ...EVAL_OK, hangup: "stdout" }, { tty: MANY_LINES, normalize: HUNG_UP });
repl("nobody reads standard error", "MsgBox 1\nMsgBox 2\n", { ...evals({ json: { stderr: "warn" } }), hangup: "stderr" }, { tty: MANY_LINES });
repl("standard input is a directory", "", { ...EVAL_OK, stdin: "directory" }, { back: "what cannot be read is bun's to report", skip: { win32: "Windows opens no directory as a file" } });
repl("a long line", `x${"0".repeat(100000)}\n`, EVAL_OK);
repl("an empty stdin", "", EVAL_OK);
repl("blank lines only", "\n \r\n\t\n", EVAL_OK);
add("ahk-repl: the lease", ["ahk-repl", "--lease", LEASE, TOKEN_URL], { mock: EVAL_OK, stdin: "MsgBox 1\n" });
add("ahk-repl: WINRPC_URL, WINRPC_TOKEN and WINRPC_LEASE", ["ahk-repl"], { mock: EVAL_OK, stdin: "MsgBox 1\n", env: { WINRPC_URL: URL, WINRPC_TOKEN: FAKE, WINRPC_LEASE: LEASE } });
add("ahk-repl: an empty --lease hides WINRPC_LEASE", ["ahk-repl", "--lease=", URL], { mock: EVAL_OK, stdin: "MsgBox 1\n", env: { WINRPC_LEASE: LEASE } });
add("ahk-repl: 423", ["ahk-repl", TOKEN_URL], { mock: inFiles(evals({ status: 423, json: HELD })), stdin: "MsgBox 1\n" });
add("ahk-repl: --lease given twice", ["ahk-repl", "--lease", "a", "--lease", "b", URL], { mock: EVAL_OK, stdin: "x\n", back: "an option given twice is an array" });
for (const [what, reply] of [
  ["stdout and stderr with their line ends", { json: { ok: true, stdout: "a\nb\n", stderr: "warn\n" } }],
  ["stdout and stderr without", { json: { ok: true, stdout: "a\r\nb", stderr: "warn" } }],
  ["a failure with stderr", { status: 500, json: { ok: false, stdout: "", stderr: "boom", exitCode: 1 } }],
  ["a failure without stderr", { json: { ok: false, stdout: "out", stderr: "", exitCode: 3 } }],
  ["a failure without an exit code", { json: { ok: false } }],
  ["a failure with a null exit code", { json: { ok: false, exitCode: null } }],
  ["an exit code that is a fraction", { json: { ok: false, exitCode: 0.5 } }],
  ["ok that is not false", { json: { ok: 0, exitCode: 3 } }],
  ["nothing to say", { json: {} }],
  ["the token is not masked here", { json: { ok: true, stdout: `Bearer ${FAKE}` } }],
  ["half a surrogate pair", { body: '{"stdout":"a\\ud800b","stderr":"\\udc00\\ud83d\\ude00"}' }],
  ["text that is not JSON", { status: 500, body: "oops" }],
  ["a 401", UNAUTHORIZED],
  ["an empty body", { body: "" }],
  ["204", { status: 204 }],
  ["205", { raw: "HTTP/1.1 205 Reset Content\r\n\r\n" }],
  ["spaces only", { body: " \n" }],
  ["a byte order mark", { body: '\ufeff{"stdout":"x"}' }],
  ["null", { body: "null" }],
  ["a number", { body: "5" }],
  ["a string", { body: '"stdout"' }],
  ["a list", { body: '[{"stdout":"x"}]' }],
  ["stdout that is a number", { json: { stdout: 5, stderr: "never shown" } }],
  ["stderr that is a list", { json: { ok: false, stdout: "shown", stderr: ["a"] } }],
  ["a body cut short", { raw: 'HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\n{"stdout":"x"}' }],
  ["chunked", { chunks: ['{"stdout":', '"x"}'] }],
  ["no length", { close: true, body: '{"stdout":"x"}' }],
]) {
  repl(`an answer: ${what}`, "MsgBox 1\n", evals(reply), { env: { WINRPC_TOKEN: FAKE } });
}
// bun 1.4.0 says it without \"ECONNRESET: \" in front; 1.4.5 and 1.5.0 as the binary.
repl("the connection closed without an answer", "MsgBox 1\n", evals({ drop: true }));
repl("FORCE_COLOR and an older server", "MsgBox 1\nMsgBox 2\n", evals({ json: { stdout: "x" }, headers: [["X-Winrpc-Version", "0.0.1"], ["X-Winrpc-Protocol", "0"]] }), { env: { FORCE_COLOR: "1" }, back: COLOUR_ON_WINDOWS });
repl("localhost", "MsgBox 1\n", EVAL_OK);
cases[cases.length - 1].args = ["ahk-repl", "http://localhost:MOCKPORT"];
add("ahk-repl: standard output a terminal", ["ahk-repl", URL], { mock: EVAL_OK, stdin: "MsgBox 1\n", tty: "stdout", skip: NO_TTY_ON_WINDOWS, back: "readline echoes and edits" });
add("ahk-repl: standard error a terminal", ["ahk-repl", URL], { mock: EVAL_OK, stdin: "MsgBox 1\n", tty: "stderr", skip: NO_TTY_ON_WINDOWS });
add("ahk-repl: no server", ["ahk-repl", "http://127.0.0.1:9"], { stdin: "MsgBox 1\n", back: REFUSED });
add("ahk-repl: no server and nothing to send", ["ahk-repl", "http://127.0.0.1:9"], { stdin: "", back: REFUSED });
add("ahk-repl: a proxy", ["ahk-repl", URL], { mock: EVAL_OK, stdin: "x\n", env: { https_proxy: "http://127.0.0.1:9" }, back: "fetch may go through a proxy" });
add("ahk-repl: an https URL", ["ahk-repl", "https://127.0.0.1:9"], { stdin: "", back: "no TLS in the binary" });

// ═══════════════════════════ yargs's reading of the command line ═══════════════════════════
//
// No line here may be one that yargs takes for `serve` or `tray` without an
// error: that would start a server on every address of the machine, or the
// tray. (Hence no line with `--` in front, which bun or yargs may drop.)
// rs/src/testdata/cli.json holds what yargs makes of some 10,000 command
// lines, and cargo test replays them; here, that what is printed is the same.

for (const [what, args, back] of [
  ["serve with an unknown option", ["serve", "--bogus"]],
  ["tray with an unknown option", ["tray", "--bogus"]],
  ["an unknown option alone", ["--bogus"]],
  ["two unknown options and a word", ["--bogus", "--other=1", "word"]],
  ["an unknown option in camel case", ["lock", "--some-thing", "1"]],
  ["unknown short options", ["lock", "-abc"]],
  ["an unknown command", ["frobnicate"]],
  ["an empty word", ["lock", "show", "x", ""]],
  ["lock with an unknown action", ["lock", "frob"]],
  ["lock with an action in upper case", ["lock", "SHOW"]],
  ["lock with an unknown option", ["lock", "--bogus", "1"]],
  ["lock --url without a value", ["lock", "--url"]],
  ["lock --url twice", ["lock", "--url", "http://127.0.0.1:9", "--url", "http://127.0.0.1:9"], "an option given twice is an array"],
  ["lock with three positionals", ["lock", "show", "a", "b"]],
  ["lock --ttl that is not a number", ["lock", "--ttl", "abc"]],
  ["lock -- show", ["lock", "--", "show"]],
  ["lock --no-url", ["lock", "--no-url"], "--no-url is false, not text"],
  ["an option that chokes yargs", ["lock", "--to-string"], "yargs throws a TypeError"],
  ["an option beyond ASCII", ["lock", "--\u00fcrl", "x"], "camel case beyond ASCII is not imitated"],
  ["ahk-repl with two URLs", ["ahk-repl", "http://127.0.0.1:9", "http://127.0.0.1:9"]],
  ["ahk-repl --url, a positional by its name", ["ahk-repl", "--url", "nope"]],
  // The binary runs `upgrade` itself only as `upgrade [--check] [--to
  // <version>]`, which asks npm, so no case runs that.
  ["upgrade --help", ["upgrade", "--help"]],
  ["upgrade with an unknown option", ["upgrade", "--chek"]],
  ["upgrade with a positional", ["upgrade", "1.2.3"]],
]) {
  add(`yargs: ${what}`, args, { back, stdin: "" });
}
add("yargs: a usage error in German", ["lock", "frob"], { env: { LANG: "de_DE.UTF-8" }, back: "yargs speaks German" });
add("yargs: a usage error, the token masked", ["lock", FAKE], { env: { WINRPC_TOKEN: FAKE } });

// ═══════════════════════════ the .env files bun loads ═══════════════════════════
//
// WINRPC_URL set to text without a scheme is printed back by every client
// command (`error: invalid URL: <the text>`), which shows the value bun read.

const bunEnv = (name, files, o = {}) => add(`bun env: ${name}`, ["lock"], { ...o, files: { ...files, ...(o.files || {}) } });
bunEnv("WINRPC_URL in .env", { ".env": "WINRPC_URL=from-env-file\n" });
bunEnv("in .env.local", { ".env.local": "WINRPC_URL=from-local\n" });
bunEnv("in .env.development", { ".env.development": "WINRPC_URL=from-development\n" });
bunEnv("in .env.development.local", { ".env.development.local": "WINRPC_URL=from-development-local\n" });
bunEnv(".env.production is not read", { ".env.production": "WINRPC_URL=from-production\n" });
bunEnv(".env.test is not read", { ".env.test": "WINRPC_URL=from-test\n" });
const FOUR = { ".env": "WINRPC_URL=from-env-file\n", ".env.development": "WINRPC_URL=from-development\n", ".env.local": "WINRPC_URL=from-local\n", ".env.development.local": "WINRPC_URL=from-development-local\n" };
bunEnv(".env.development.local wins", FOUR);
bunEnv(".env.local wins over .env.development and .env", { ".env": FOUR[".env"], ".env.development": FOUR[".env.development"], ".env.local": FOUR[".env.local"] });
bunEnv(".env.development wins over .env", { ".env": FOUR[".env"], ".env.development": FOUR[".env.development"] });
bunEnv("the real environment wins", FOUR, { env: { WINRPC_URL: "from-the-environment" } });
bunEnv("a variable set to nothing in the real environment stays so", FOUR, { env: { WINRPC_URL: "" } });
bunEnv("--url wins over the files", FOUR, {});
cases[cases.length - 1].args.push("--url", "from-the-flag");
bunEnv("files in the parent directory are not read", {}, { setup: ["echo WINRPC_URL=from-parent > ../.env.local"] });
bunEnv("the token and the URL from .env.local", { ".env.local": `WINRPC_URL=${URL}\nWINRPC_TOKEN=${FAKE}\n` }, { mock: ok(LEASED) });
bunEnv("the URL with its token from .env.local, as the banner says", { ".env.local": `WINRPC_URL=${TOKEN_URL}\n` }, { mock: ok(UNLOCKED) });
bunEnv("WINRPC_LEASE from .env", { ".env": "WINRPC_LEASE=0123456789abcdef0123456789abcdef\n", ".env.local": `WINRPC_URL=${TOKEN_URL}\n` }, { mock: ok(LEASED) });
bunEnv("WINRPC_TOKEN from .env masks the token in what is printed", { ".env": `WINRPC_TOKEN=${FAKE}\n` }, { mock: lockAnswer({ status: 410, body: `no lease for ${FAKE}` }), twice: true });
cases[cases.length - 1].args.push("--url", URL);
for (const [what, line, back] of [
  ["a bare value", "WINRPC_URL=dir/keys.txt"],
  ["spaces around a bare value", "WINRPC_URL= \t dir/k \t "],
  ["a bare value with a space inside", "WINRPC_URL=my url"],
  ["a comment after a bare value", "WINRPC_URL=dir/k # the url"],
  ["a # glued to a bare value", "WINRPC_URL=dir/k#not-part"],
  ["an empty value", "WINRPC_URL="],
  ["only a comment as value", "WINRPC_URL= # nothing"],
  ["double quotes", 'WINRPC_URL="my url/k #1"'],
  ["double quotes, padded inside", 'WINRPC_URL=" k "'],
  ["double quotes and a comment", 'WINRPC_URL="k" # c'],
  ["double quotes and a glued comment", 'WINRPC_URL="k"#c'],
  ["a single quote inside double quotes", 'WINRPC_URL="it\'s"'],
  ["a backtick inside double quotes", 'WINRPC_URL="a`b"'],
  ["single quotes", "WINRPC_URL='my url/k #1'"],
  ["double quotes inside single quotes", "WINRPC_URL='{\"a\":1}'"],
  ["a backtick inside single quotes", "WINRPC_URL='a`b'"],
  ["empty double quotes", 'WINRPC_URL=""'],
  ["empty single quotes", "WINRPC_URL=''"],
  ["an equals sign in the value", "WINRPC_URL=a=b"],
  ["a backslash in a bare value", "WINRPC_URL=a\\b"],
  ["letters beyond ASCII", "WINRPC_URL=clés→鍵"],
  ["a tab before the quote", 'WINRPC_URL=\t"k"'],
  ["the same name twice: the last wins", "WINRPC_URL=k1\nT_OTHER=1\nWINRPC_URL=k2"],
  ["a $ in a bare value", "WINRPC_URL=a$b", "bun expands $b"],
  ["a $ at the end", "WINRPC_URL=cost$", "a $ is where bun starts to expand"],
  ["${…} in double quotes", 'WINRPC_URL="${HOME}/k"', "bun expands ${HOME}"],
  ["a $ in single quotes", "WINRPC_URL='a$b'", "bun expands even in single quotes"],
  ["an escape in double quotes", 'WINRPC_URL="a\\nb"', "bun unescapes \\n"],
  ["a backslash in single quotes", "WINRPC_URL='a\\nb'", "backslashes in quotes are not imitated"],
  ["a value over two lines", 'WINRPC_URL="a\nb"', "values over several lines are not imitated"],
  ["no closing quote", 'WINRPC_URL="a', "an open quote is not imitated"],
  ["backticks", "WINRPC_URL=`k`", "backtick quoting is not imitated"],
  ["a quote inside a bare value", "WINRPC_URL=it's", "quotes inside a bare value are not imitated"],
  ["text after the closing quote", 'WINRPC_URL="a"b', "text after a closing quote is not imitated"],
  ["a quote in the comment", "WINRPC_URL=k # it's", "quotes in a comment are not imitated"],
  ["a tab inside a bare value", "WINRPC_URL=a\tb", "control characters in a value are not imitated"],
  ["export", "export WINRPC_URL=k", "export is not imitated"],
  ["an indented line", "  WINRPC_URL=k", "indentation is not imitated"],
  ["a space before the equals sign", "WINRPC_URL =k", "spaces before = are not imitated"],
  ["a line without an equals sign", "WINRPC_URL", "a line without = is not imitated"],
  ["a name with a dot", "A.B=1\nWINRPC_URL=k", "names with . or - are not imitated"],
  ["a byte order mark", "﻿WINRPC_URL=k", "a byte order mark is not imitated"],
  ["a lone carriage return", "A=1\rWINRPC_URL=k", "a lone carriage return is not imitated"],
  ["a variable for bun", "BUN_CONFIG_VERBOSE_FETCH=1\nWINRPC_URL=k", "variables that steer bun are not imitated"],
  ["a proxy in the file", "HTTP_PROXY=http://127.0.0.1:9\nWINRPC_URL=k", "variables that steer fetch are not imitated"],
  ["LANG in the file", "LANG=de_DE.UTF-8\nWINRPC_URL=k", "variables that steer yargs are not imitated"],
]) {
  bunEnv(what, { ".env.development": `# comment\n\n${line}\nT_AFTER=1\n` }, back ? { back } : {});
  if (!back) bunEnv(`${what}, CRLF`, { ".env.development": `# comment\r\n\r\n${line}\r\nT_AFTER=1\r\n` });
}
bunEnv("no newline at the end", { ".env.development": "WINRPC_URL=k" });
bunEnv("an empty file", { ".env.development": "" });
bunEnv("comments and blank lines only", { ".env.development": "# a\n\n   \n\t\n#b" });
bunEnv("a file that is not UTF-8", { ".env.development": "WINRPC_URL=k\n" }, { setup: ["printf 'A=\\377\\n' >> .env.development"], back: "a .env file that is not UTF-8 is not imitated" });
bunEnv("a .env that is a directory", {}, { setup: ["mkdir .env.development"], back: "a .env that is not a file is not imitated" });
bunEnv("a .env that is a symlink is read", { elsewhere: "WINRPC_URL=from-link\n" }, { setup: ["ln -s elsewhere .env.development"], skip: { win32: "Git Bash's ln copies the file instead of linking it" } });

// On Windows a variable's name is one in any letter case; elsewhere these are two.
add("lock: winrpc_url in lower case", ["lock"], { env: { winrpc_url: "lower-case-name" } });
add("bun env: winrpc_url in lower case in .env.local", ["lock"], { files: { ".env.local": "winrpc_url=lower-case-name\n" } });


// ═══════════════════════════ what bun gets out through a pipe ═══════════════════════════
//
// bun does not always wait for a pipe: what there is no room for when the
// program ends is lost (rs/src/room.rs). On Linux that is every write; on
// macOS and Windows the lease-held line of a 423 (process.stderr.write and
// process.exit). The binary answers only where all of it certainly fits,
// and hands the rest back, after its GET. These cases give the command a
// real pipe, empty or already full, that is read only once the command has
// ended (rs/parity/with-mock.mjs "pipe"), so that what bun loses does not
// depend on how fast the reader is.
const late = (stream, fill = 0) => ({ pipe: { stream, fill } });
const FULL = 65536;
// A JSON string that the client prints as exactly `bytes` bytes ("0…0" and
// a newline). Digits, because the redaction's regular expression takes
// time that grows with the square of a run of letters (both sides: 4 s for
// 70,000 of them on a busy machine).
const printedAs = (bytes) => ({ status: 200, json: `<0*${bytes - 3}>` });
const LINUX_LOSES = { linux: "bun on Linux loses what the pipe has no room for" };
const RAW = "process.stderr.write, then process.exit, loses what the pipe has no room for; its room is known on Linux only";
const RAW_LOSES = { darwin: RAW, win32: RAW };
add("room: 70,000 bytes of JSON into a pipe read late", ["lock", "--url", URL], { mock: { ...lockAnswer(printedAs(70000)), ...late("stdout") }, back: LINUX_LOSES, twice: true });
add("room: 65,536 bytes of JSON into a pipe read late", ["lock", "--url", URL], { mock: { ...lockAnswer(printedAs(65536)), ...late("stdout") } });
add("room: JSON into a full pipe read late", ["lock", "--url", URL], { mock: { ...ok(LEASED), ...late("stdout", FULL) }, back: LINUX_LOSES, twice: true });
add("room: JSON into a pipe with 1,000 bytes waiting", ["lock", "--url", URL], { mock: { ...ok(LEASED), ...late("stdout", 1000) } });
add("room: --help into a full pipe read late", ["--help"], { mock: late("stdout", FULL), back: LINUX_LOSES });
add("room: --help into a pipe read late", ["lock", "--help"], { mock: late("stdout") });
add("room: a refusal into a full pipe read late", ["lock"], { mock: late("stderr", FULL), back: LINUX_LOSES });
add("room: a refusal into a pipe read late", ["lock", "--url", "nope"], { mock: late("stderr") });
add("room: a 410 of 70,000 bytes into a pipe read late", ["lock", "--url", URL], { mock: { ...lockAnswer({ status: 410, body: "<1*70000>" }), ...late("stderr") }, back: LINUX_LOSES, twice: true });
add("room: a 410 into a pipe read late", ["lock", "--url", URL], { mock: { ...lockAnswer({ status: 410, json: GONE }), ...late("stderr") }, twice: true });
add("room: the notice of an older server and a 410 into a pipe read late", ["lock", "--url", URL], {
  mock: { ...lockAnswer(says("0.0.1", "1", { status: 410, json: GONE })), ...late("stderr") },
  twice: true,
  normalize: THE_ADDRESS,
});
add("room: a 423 into a pipe read late", ["lock", "--url", URL], { mock: { ...lockAnswer({ status: 423, json: HELD }), ...late("stderr") }, back: RAW_LOSES, twice: true });
add("room: a 423 of 70,000 bytes into a pipe read late", ["lock", "--url", URL], { mock: { ...lockAnswer({ status: 423, json: { ...HELD, holder: "<2*70000>" } }), ...late("stderr") }, back: "process.stderr.write, then process.exit, loses what the pipe has no room for", twice: true });
add("room: a 423 into a full pipe read late", ["lock", "--url", URL], { mock: { ...lockAnswer({ status: 423, json: HELD }), ...late("stderr", FULL) }, back: "process.stderr.write, then process.exit, loses what the pipe has no room for", twice: true });
// The stand-in's own pipes are Unix sockets on Linux (node makes them so),
// whose room is taken to be 32 KiB at most.
add("room: 32,000 bytes of JSON through the stand-in", ["lock", "--url", URL], { mock: lockAnswer(printedAs(32000)) });
add("room: 40,000 bytes of JSON through the stand-in", ["lock", "--url", URL], { mock: lockAnswer(printedAs(40000)), back: { linux: "the room of a Unix socket is taken to be 32 KiB at most" }, twice: true });
add("room: a 423 through the stand-in", ["lock", "--url", URL], { mock: lockAnswer({ status: 423, json: HELD }), back: RAW_LOSES, twice: true });
add("room: 200,000 bytes of JSON into a regular file", ["lock", "--url", URL], { mock: inFiles(lockAnswer(printedAs(200000))) });
add("room: a 423 of 70,000 bytes into a regular file", ["lock", "--url", URL], { mock: inFiles(lockAnswer({ status: 423, json: { ...HELD, holder: "<2*70000>" } })) });

// ═══════════════════════════ the verifier's cases ═══════════════════════════
//
// Written by the independent verification of the port (2026-11-28), and
// kept as it wrote them, but for: the 423s and one very large answer print
// into regular files (see `room: …`), and the two servers on ::1 and
// 127.0.0.1 are the stand-in's own ("listen": "both") on a free port.

const verify = (name, args, o = {}) => add(`verify: ${name}`, args, o);
for (const p of ["/a@b/", "/a:b/", "/a;b=c/", "/!$&'()*+,/", "/~u/", "/.a/", "/a./", "/..a/", "/x/y@z:w"]) {
  verify(`lock: the path ${p}`, ["lock", "--url", `${URL}${p}`], { mock: { routes: {} }, twice: true });
}
const raw = (name, text, o = {}) => verify(`lock: ${name}`, ["lock", "--url", URL], { mock: lockAnswer({ raw: text }), twice: true, ...o });
raw("Content-Length with leading zeros", "HTTP/1.1 200 OK\r\nContent-Length: 0002\r\n\r\n{}");
raw("a body longer than its Content-Length", "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}garbage");
raw("charset=iso-8859-1 on a UTF-8 body", "HTTP/1.1 200 OK\r\nContent-Type: application/json; charset=iso-8859-1\r\nContent-Length: 12\r\n\r\n{\"a\":\"\u00e9\u00e9\"}");
raw("Transfer-Encoding: Chunked with an upper-case size", "HTTP/1.1 200 OK\r\nTransfer-Encoding: Chunked\r\n\r\n000A\r\n{\"a\":1234}\r\n0\r\n\r\n");
raw("headers without a space, with _, given twice", "HTTP/1.1 200 OK\r\nContent-Length:2\r\nX_Y: 1\r\nContent-Type: a\r\nContent-Type: b\r\n\r\n{}");
raw("a 299 of its own", "HTTP/1.1 299 Whatever\r\nContent-Length: 7\r\n\r\n{\"a\":1}");
raw("204 with Content-Length 0", "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
raw("205 without a length", "HTTP/1.1 205 Reset Content\r\n\r\n");
raw("HTTP/1.0 keep-alive with a length", "HTTP/1.0 200 OK\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\n{}");
raw("404 with the reason OK", "HTTP/1.1 404 OK\r\nContent-Length: 3\r\n\r\nabc");
raw("a body of CR LF only", "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n\r\n");
raw("a 401 with Basic and a CRLF body", "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"winrpc\"\r\nContent-Length: 9\r\n\r\nline\r\nend");
verify("lock: the token in a reason phrase is masked", ["lock", "--url", URL], { mock: lockAnswer({ status: 503, reason: `Down ${FAKE}`, body: "x" }), env: { WINRPC_TOKEN: FAKE }, twice: true });

// Answers no winrpc server gives, but a server in front of one may. All of
// them are read by the binary for a GET and, where it cannot ask again, for
// lock acquire and ahk-repl.
const ANSWER = '{"ok":true,"stdout":"hi","lease":"abc"}';
const HEX = ANSWER.length.toString(16);
const said = (head, body = `Content-Length: ${ANSWER.length}\r\n\r\n${ANSWER}`) => `${head}${body}`;
const chunked = (rest) => `HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n${HEX}${rest}`;
for (const [what, text] of [
  ["no reason phrase", said("HTTP/1.1 200\r\n")],
  ["an empty reason phrase", said("HTTP/1.1 200 \r\n")],
  ["a 500 without a reason phrase", said("HTTP/1.1 500\r\n")],
  ["a 500 with an empty reason phrase", said("HTTP/1.1 500 \r\n")],
  ["a reason phrase with odd spaces and letters", said("HTTP/1.1 500  Zwei  \u00e9 \r\n")],
  ["100 Continue first", said("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\n")],
  ["103 Early Hints first, twice, with headers", said("HTTP/1.1 103 Early Hints\r\nLink: </x>\r\nX-Winrpc-Protocol: 0\r\n\r\n".repeat(2) + "HTTP/1.1 200 OK\r\n")],
  ["a header beyond ASCII", said("HTTP/1.1 200 OK\r\nVia: caf\u00e9 \u9375\r\n")],
  ["Content-Length given twice", said(`HTTP/1.1 200 OK\r\nContent-Length: ${ANSWER.length}\r\n`)],
  ["Content-Encoding: identity", said("HTTP/1.1 200 OK\r\nContent-Encoding: identity\r\n")],
  ["chunk extensions", chunked(`;a="b c"\r\n${ANSWER}\r\n0;z\r\n\r\n`)],
  ["trailers", chunked(`\r\n${ANSWER}\r\n0\r\nX-Winrpc-Protocol: 0\r\nB: c\r\n\r\n`)],
  ["no line end after the last chunk", chunked(`\r\n${ANSWER}\r\n0\r\n`)],
  ["chunks and a Content-Length", chunked(`\r\n${ANSWER}\r\n0\r\n\r\n`).replace("\r\n", "\r\nContent-Length: 3\r\n")],
  ["lines that end in LF alone", said("HTTP/1.1 200 OK\r\n").replaceAll("\r\n", "\n")],
  ["half a surrogate pair", `HTTP/1.1 200 OK\r\n\r\n{"stdout":"a\\ud800b","\\udc00":1}`],
  ["half a surrogate pair in a 423", `HTTP/1.1 423 Locked\r\n\r\n{"holder":"a\\ud800b"}`],
]) {
  add(`an odd answer: ${what}, lock`, ["lock", "--url", URL], { mock: inFiles(lockAnswer({ raw: text })) });
  add(`an odd answer: ${what}, lock acquire`, ["lock", "acquire", "--owner", "x", "--url", URL], { mock: inFiles(post("/lock/acquire", { raw: text })) });
  add(`an odd answer: ${what}, ahk-repl`, ["ahk-repl", URL], { mock: inFiles(evals({ raw: text })), stdin: "MsgBox 1\n" });
}

const body = (name, text, o = {}) => {
  const { status = 200, files = status === 423, ...rest } = o;
  const mock = lockAnswer({ status, body: text });
  verify(`lock: ${name}`, ["lock", "--url", URL], { mock: files ? inFiles(mock) : mock, twice: true, ...rest });
};
body("numbers in every spelling", "[1E2,-0.0,0e5,100e-2,1e-400,-1e-400,0.1e1,123e0,5e15,9007199254740991,-9007199254740992,1E+2,2e-0]");
body("escaped keys that are one key", '{"\\u0061":1,"a":2,"\\u0000":"\\u0000\\u2028\\u2029\\ud83d\\ude00","\\\\":"\\/"}');
// Printed, this is 125,001 bytes: through a pipe more than certainly fits.
body("nesting 250 deep", `${"[".repeat(250)}${"]".repeat(250)}`, { files: true });
body("an object of 2000 keys in reverse index order", `{${Array.from({ length: 2000 }, (_, i) => `"${1999 - i}":${i}`).join(",")},"x":1}`);
body("423: -0, 0.0 and 1E2", '{"holder":-0,"label":"0.0","expires_at":1E2}', { status: 423 });
body("423: a key twice, -0.0, nested arrays", '{"holder":"a","holder":"b","label":-0.0,"expires_at":[[],[[]],null,true]}', { status: 423 });
body("423: %s, a NUL and valueOf", '{"holder":"%s %d\\u0000x","label":{"valueOf":1},"expires_at":""}', { status: 423 });
body("423: a string", '"held"', { status: 423 });
body("423: a number", "5", { status: 423 });
body("423: toString beside the holder", '{"toString":1,"holder":"x"}', { status: 423 });
body("423: infinities", '{"label":1e400,"holder":-1e400}', { status: 423 });
body("423: a fraction", '{"holder":1e-7}', { status: 423 });
body("423: toString deep inside goes back", '{"holder":[[{"toString":1}]]}', { status: 423, back: "String() throws, and yargs reports it" });

verify("lock: overlapping secrets of the token and the URL", ["lock", "--url", URL], {
  mock: ok({ a: "x fake-aaaabbbbcccc y fake-aaaabbbb z http://fake-aaaabbbbcccc@h \u00e9://u@h a://u\u00a0v@h" }),
  env: { WINRPC_TOKEN: "fake-aaaabbbb", WINRPC_URL: "http://fake-aaaabbbbcccc@127.0.0.1:9" },
});
verify("lock: two secrets of the same length", ["lock", "--url", URL], { mock: ok({ a: "ab12345678ab 12345678ab ab12345678" }), env: { WINRPC_TOKEN: "12345678ab", WINRPC_URL: "http://ab12345678@127.0.0.1:9" } });
verify("lock: an invalid URL holding a URL with a user", ["lock", "--url", "bad url http://tok@x"], { env: { WINRPC_URL: "http://user:password@127.0.0.1:9" } });
verify("lock: a token padded with tabs and newlines is masked in the error", ["lock", "--url", "12345678"], { env: { WINRPC_TOKEN: "\t  12345678\n" } });

verify("lock: acquire after its options, an invalid URL", ["lock", "--url=notaurl", "--owner=me", "acquire"]);
verify("lock: renew after --wait, no lease", ["lock", "--wait", "5", "--url", URL, "renew"]);
verify("lock: release with the lease toString, an invalid URL", ["lock", "release", "toString", "--url", "notaurl"]);
verify("lock: renew 0, an invalid URL", ["lock", "renew", "0", "--url", "notaurl"]);
verify("lock: acquire --owner 0, an invalid URL", ["lock", "acquire", "--owner", "0", "--url", "notaurl"]);
verify("lock: show with a fractional --ttl", ["lock", "show", "--ttl", "0.5", "--url", URL], { mock: ok(UNLOCKED) });
verify("lock: --label= before an invalid URL", ["lock", "--label=", "--url", "notaurl"]);
verify("lock: --label=-x before an invalid URL", ["lock", "--label=-x", "--url", "notaurl"]);
verify("ahk-repl: --lease= before an invalid URL", ["ahk-repl", "--lease=x", "notaurl"], { stdin: "MsgBox 1\n" });
verify("ahk-repl: a URL that yargs could read as a number", ["ahk-repl", "1e3"], { stdin: "" });
verify("ahk-repl: a URL that is __proto__", ["ahk-repl", "__proto__"], { stdin: "" });

for (const [what, env, back] of [
  ["LANG=en_US@euro", { LANG: "en_US@euro" }],
  ["LANG=en_GB:de", { LANG: "en_GB:de" }],
  ["LC_ALL=C.UTF-8 over LANG=de", { LC_ALL: "C.UTF-8", LANG: "de_DE.UTF-8" }],
  ["LANG=en_US over LANGUAGE=de", { LANG: "en_US.UTF-8", LANGUAGE: "de" }],
  ["COLUMNS=40", { COLUMNS: "40" }],
  ["TERM=dumb and NO_COLOR", { TERM: "dumb", NO_COLOR: "1" }],
  ["JSC_useJIT=0", { JSC_useJIT: "0" }],
  ["LANG=EN_us goes back", { LANG: "EN_us" }, "a locale spelling not compared"],
  ["PORT=012371", { PORT: "012371" }],
  // The home directory is USERPROFILE on Windows, which the runner sets.
  ["HOME unset goes back", { HOME: null }, { linux: "no home directory", darwin: "no home directory" }],
]) {
  // python (the runner's terminal.py) cannot start under LANG=EN_us on
  // macOS: that case keeps pipes in a --tty run.
  verify(`help: --help with ${what}`, ["--help"], { env, back, tty: what.startsWith("LANG=EN_us") ? false : undefined });
}
verify("help: ahk-repl --help, WINRPC_URL=0 is set", ["ahk-repl", "--help"], { env: { WINRPC_URL: "0" } });
verify("help: serve --help, HOST=0.0.0.0 from .env.local", ["serve", "--help"], { files: { ".env.local": "HOST=0.0.0.0\nPORT=12371\n" } });

verify("bun: a tsconfig.json with jsx react", ["lock"], { files: { "tsconfig.json": '{"compilerOptions": {"jsx": "react", "target": "ES2022"}}\n' } });
verify("bun: a package.json with a BOM in the parent", ["lock"], { setup: ["printf '\\357\\273\\277{}' > ../package.json"], back: "a package.json in a shape not compared with bun" });
verify("bun env: a dangling .env link goes back", ["lock"], { setup: ["ln -s nowhere .env"], back: "a .env that is not a file", skip: { win32: "Git Bash's ln copies the file instead of linking it" } });
verify("bun env: CRLF and a value with spaces inside quotes and a comment", ["lock"], { files: { ".env": "# c\r\nWINRPC_URL='a  b # c'  # d\r\nWINRPC_TOKEN=\"  long-token-x  \"\r\n" } });

verify("ahk-repl: no URL, stdin a terminal", ["ahk-repl"], { tty: "stdin", skip: NO_TTY_ON_WINDOWS });
verify("lock: an invalid URL, stdin a terminal", ["lock", "--url", "notaurl"], { tty: "stdin", skip: NO_TTY_ON_WINDOWS });
verify("help: lock --help, stdin a terminal", ["lock", "--help"], { tty: "stdin", skip: NO_TTY_ON_WINDOWS });

verify("lock: localhost, servers on both ::1 and 127.0.0.1", ["lock", "--url", "http://localhost:MOCKPORT"], { mock: BOTH, back: LOCALHOST_ON_LINUX });

const json = `${JSON.stringify({ env: { WINRPC_PARITY_LOG: "<ROOT>/requests.log" }, cases }, null, 2)}\n`;
if (process.argv.includes("--check")) {
  const committed = fs.existsSync(out) ? fs.readFileSync(out, "utf8") : "";
  if (committed !== json) {
    console.error("rs/parity.json is not what rs/parity.gen.mjs writes: run node rs/parity.gen.mjs");
    process.exit(1);
  }
  console.error(`rs/parity.json: ${cases.length} cases, as rs/parity.gen.mjs writes them`);
} else {
  fs.writeFileSync(out, json);
  console.error(`rs/parity.json: ${cases.length} cases`);
}
