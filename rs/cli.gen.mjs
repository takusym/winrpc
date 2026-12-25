#!/usr/bin/env bun
// What yargs makes of the command line of src/index.ts, for the Rust port of
// it (rs/src/yargs.rs):
//
//   bun rs/cli.gen.mjs [--check]
//
// writes rs/src/cli_table.rs, the table that reader works from (every
// command's options, positionals, defaults and choices as yargs holds them,
// and the --help page of each), and rs/src/testdata/cli.json, some thousands
// of command lines with what yargs did with each, which `cargo test`
// replays against the port. `--check` fails instead when a committed file is
// not what this writes; rs/parity/proof.sh runs that.
//
// The chain is not copied here: it is cut out of src/index.ts, from `await
// yargs(` to `.parse()`, and runs with the yargs the package has installed.
// Only what it calls is replaced (its handlers never run), and `process`,
// which has no HOST, PORT or WINRPC_URL. A command or an option added to
// src/index.ts, or a yargs that writes another page, changes the files.

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const TABLE = path.join(here, "src", "cli_table.rs");
const CORPUS = path.join(here, "src", "testdata", "cli.json");
// The page depends on these (rs/src/help.rs says how).
for (const name of ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE", "YARGS_DISABLE_WRAP"]) delete process.env[name];

const source = fs.readFileSync(path.join(here, "..", "src", "index.ts"), "utf8");
const from = source.indexOf("await yargs(hideBin(process.argv))");
const to = source.indexOf(".parse();", from);
if (from < 0 || to < 0) throw new Error("src/index.ts: no yargs chain found");
const chain = new Bun.Transpiler({ loader: "ts", target: "bun" }).transformSync(`export const chain = ${source.slice(from + "await ".length, to)};`).replace("export const chain =", "return").replaceAll("import.meta", "({})");
const { default: realYargs } = await import(path.join(here, "..", "node_modules", "yargs", "index.mjs"));

class Exit extends Error {}
class Ran extends Error {}
const DEFAULT = /^(\$0|\*)/;
const nameOf = (command) => [command].flat().map((c) => c.split(" ")[0]).find((c) => !DEFAULT.test(c)) ?? "$0";

/** The state yargs holds for a command (or "", the program) once its builder has run. */
const levels = new Map();
function snapshot(name, y) {
  if (levels.has(name)) return;
  const o = y.getOptions();
  const commands = y.getInternalMethods().getCommandInstance();
  for (const k of ["count", "normalize", "skipValidation", "configObjects", "hiddenOptions", "array"]) if (o[k].length) throw new Error(`${name}: ${k} is not ported`);
  for (const k of ["narg", "config", "coerce", "deprecatedOptions", "defaultDescription", "demandedOptions", "demandedCommands"])
    if (Object.keys(o[k] ?? {}).length) throw new Error(`${name}: ${k} is not ported`);
  // A positional is given an empty list of aliases.
  if (Object.values(o.alias).some((aliases) => aliases.length)) throw new Error(`${name}: aliases are not ported`);
  if (!y.getStrict() || y.getStrictCommands() || y.getStrictOptions()) throw new Error(`${name}: not .strict()`);
  levels.set(name, {
    keys: Object.keys(o.key),
    boolean: [...o.boolean],
    string: [...o.string],
    number: [...o.number],
    defaults: Object.entries(o.default),
    choices: Object.entries(o.choices),
    commands: Object.entries(commands.handlers).map(([key, h]) => {
      if (h.demanded.length || h.optional.some((p) => p.variadic || p.cmd.length !== 1) || h.deprecated || h.middlewares.length) throw new Error(`${key}: a command string that is not ported`);
      return { key, optional: h.optional.map((p) => p.cmd[0]), isDefault: commands.defaultCommand === h };
    }),
  });
  if (Object.keys(commands.aliasMap).length) throw new Error(`${name}: command aliases are not ported`);
}

/** What yargs does with one command line. */
function run(args) {
  const events = [];
  const yargs = (argv) => {
    const y = realYargs(argv);
    const command = y.command.bind(y);
    y.command = (cmd, text, builder, _handler, ...rest) => {
      if (rest.length) throw new Error("command middlewares are not ported");
      const name = nameOf(cmd);
      return command(cmd, text, (yy, ...more) => {
        // yargs also runs the default command's builder on the program's own
        // level, for its page: only a level without commands is the command's.
        const own = Object.keys(yy.getInternalMethods().getCommandInstance().handlers).length === 0;
        const built = builder(yy, ...more);
        if (own) snapshot(name, built);
        return built;
      }, (given) => {
        events.push(["run", name, given]);
        throw new Ran();
      });
    };
    return y;
  };
  const real = { exit: process.exit, log: console.log, error: console.error };
  process.exit = (code) => {
    events.push(["exit", code]);
    throw new Exit();
  };
  console.log = (...text) => events.push(["log", ...text]);
  console.error = (...text) => events.push(["error", ...text]);
  let crashed = false;
  try {
    const never = () => { throw new Error("a handler ran"); };
    const names = ["yargs", "hideBin", "process", "serve", "ahkRepl", "resolveClient", "postJson"];
    const y = new Function(...names, chain)(yargs, (argv) => argv.slice(2), { argv: ["bun", "src/index.ts", ...args], env: {}, exit: never }, never, never, never, never);
    if (!levels.has("")) snapshot("", y);
    y.parse();
  } catch (error) {
    if (!(error instanceof Exit) && !(error instanceof Ran)) crashed = true;
  } finally {
    process.exit = real.exit;
    console.log = real.log;
    console.error = real.error;
  }
  const kinds = events.map((e) => e[0]).join(" ");
  if (crashed) return { crash: true };
  if (kinds === "run") return { run: events[0][1], argv: events[0][2] };
  if (kinds === "log exit" && events[1][1] === 0) return events[0][1].includes("Options:") ? { help: events[0][1] } : { version: true };
  // usage.fail: the page, an empty line, the message.
  if (kinds === "error error error exit" && events[1].length === 1 && events[3][1] === 1) return { fail: events[2][1], page: events[0][1] };
  throw new Error(`${JSON.stringify(args)}: yargs did something new: ${JSON.stringify(events)}`);
}

// ─── the pages ───

run(["--zz"]);
const names = levels.get("").commands.map((c) => c.key);
const pages = new Map([["", run(["--help"]).help]]);
for (const name of names) {
  pages.set(name, run([name, "--help"]).help);
  if (run([name, "--zz"]).page !== pages.get(name)) throw new Error(`${name}: a usage error shows another page than --help`);
}
// The default command, when it was not named, is shown with the program's
// commands under its own usage line.
pages.set("$0", run(["--zz"]).page);
if (levels.size !== names.length + 1) throw new Error(`levels not reached: ${[...levels.keys()]}`);
const pageName = (text) => {
  for (const [name, page] of pages) if (page === text) return name;
  throw new Error(`a page that is no command's:\n${text}`);
};

// ─── the command lines ───

const lines = [];
const add = (...args) => lines.push(args);
const VALUES = ["x", "http://127.0.0.1:9", "0", "1", "5", "-5", "1.5", "010", "0x10", "1e3", "1E3", "abc", "", " ", "true", "false", "help", "-", "--", "---", "9007199254740993", "Infinity", "NaN", "'q'", "\"q\"", "'", "a.b", "a=b", "=", "é", "\u{1f600}", "-1.5e3", ".5", "-.5", "5.", "show", "acquire", "constructor"];
const FLAGS = ["--url", "--owner", "--label", "--ttl", "--wait", "--lease", "--host", "--port", "--check", "--to", "--help", "--version", "--action", "--bogus", "--foo-bar", "--fooBar", "--no-url", "--no-check", "--no-help", "--no-version", "--no-", "--url.x", "--ttl.x", "--a.b", "--__proto__", "--constructor", "--to-string", "--toString", "-h", "-v", "-u", "-abc", "-n5", "-u=x", "-a.b", "-x-", "--u", "--ur", "--", "-", "---", "----", "--=x", "--5", "--$0", "--_", "--h\u00e9", "-\u00e9", "--Url", "--URL", "--é-x"];
const WORDS = [...names, "show", "acquire", "renew", "release", "help", "frob", "upgrades", "SERVE", "lock ", "$0", "", "toString", "0123456789abcdef0123456789abcdef"];
add();
for (const word of WORDS) {
  add(word);
  for (const flag of FLAGS) {
    add(word, flag);
    add(flag, word);
    if (names.includes(word)) {
      for (const value of ["x", "1", "", "-1", "true", "help"]) add(word, flag, value);
      add(word, `${flag}=x`);
      add(word, `${flag}=`);
      add(word, `${flag}=7`);
      add(word, flag, "x", flag, "y");
    }
  }
  for (const other of WORDS) add(word, other);
}
for (const flag of FLAGS) add(flag);
for (const value of VALUES) {
  add(value);
  for (const flag of ["--url", "--ttl", "--wait", "--owner"]) {
    add("lock", flag, value);
    add("lock", `${flag}=${value}`);
    add("lock", "acquire", flag, value, "--label", value);
  }
  add("lock", value);
  add("lock", "show", value);
  add("lock", "renew", value);
  add("ahk-repl", value);
  add("ahk-repl", "--lease", value);
  add("ahk-repl", `--lease=${value}`, "u");
  add("upgrade", "--to", value);
  add("upgrade", "--check", value);
  add("upgrade", `--check=${value}`);
  add("tray", "--port", value);
  add("serve", `--port=${value}`);
  add("--port", value);
}
for (const extra of [["lock", "show", "a", "b"], ["lock", "renew", "a", "b", "c", "d"], ["ahk-repl", "a", "b"], ["lock", "--", "show"], ["lock", "--", "help"], ["lock", "help", "--url", "x"], ["lock", "--url", "x", "--url", "y"], ["lock", "--ttl", "1", "--ttl", "1"], ["lock", "--bogus", "1", "--more", "2", "frob"], ["lock", "frob", "--bogus"], ["lock", "--action", "acquire"], ["lock", "renew", "--lease", "x"], ["lock", "renew", "a", "--lease", "b"], ["--help", "--version"], ["--version", "--help"], ["lock", "--version", "--bogus"], ["serve", "lock"], ["lock", "lock"], ["lock", "serve"], ["frob", "lock"], ["--port", "1", "lock"], ["--url", "x", "lock"], ["--host", "lock"], ["--bogus", "lock", "acquire"], ["--check", "lock"], ["--check", "upgrade"], ["--to", "upgrade", "x"]]) add(...extra);
// Longer ones, drawn from the same words by a generator of its own (the same
// lines every time).
let seed = 20261225;
const pick = (list) => {
  seed = (Math.imul(seed, 1103515245) + 12345) >>> 0;
  return list[(seed >>> 8) % list.length];
};
for (let n = 0; n < 5000; n++) {
  const args = pick([true, true, true, false]) ? [pick(names)] : [];
  const more = pick([1, 2, 2, 3, 3, 4, 5]);
  for (let i = 0; i < more; i++) {
    const kind = pick(["flag", "flag", "flag", "value", "word", "joined"]);
    args.push(kind === "flag" ? pick(FLAGS) : kind === "value" ? pick(VALUES) : kind === "word" ? pick(WORDS) : `${pick(FLAGS)}=${pick(VALUES)}`);
  }
  add(...args);
}

/** A value as JSON, with what JSON has no word for named. */
const tagged = (v) => {
  if (v === undefined) return { $: "undefined" };
  if (typeof v === "number" && (!Number.isFinite(v) || Object.is(v, -0))) return { $: Object.is(v, -0) ? "-0" : String(v) };
  if (Array.isArray(v)) return v.map(tagged);
  if (v && typeof v === "object") return { $: "object" };
  return v;
};
const seen = new Set();
const corpus = [];
for (const args of lines) {
  const key = JSON.stringify(args);
  if (seen.has(key)) continue;
  seen.add(key);
  const did = run(args);
  if (did.help !== undefined) corpus.push([args, "help", pageName(did.help)]);
  else if (did.version) corpus.push([args, "version"]);
  else if (did.crash) corpus.push([args, "crash"]);
  else if (did.fail !== undefined) corpus.push([args, "fail", pageName(did.page), did.fail]);
  else {
    const known = Object.create(null);
    const level = levels.get(did.run);
    for (const k of level.keys) if (Object.hasOwn(did.argv, k) && k !== "help" && k !== "version") known[k] = tagged(did.argv[k]);
    corpus.push([args, "run", did.run, known]);
  }
}

// ─── the files ───

const lit = (text) => {
  if (!/^[\x20-\x7e\n]*$/.test(text)) throw new Error(`not plain text: ${text}`);
  return JSON.stringify(text);
};
const list = (items) => `&[${items.map(lit).join(", ")}]`;
const value = (v) => {
  if (typeof v === "string") return `Lit::Str(${lit(v)})`;
  if (typeof v === "number") return `Lit::Num(${Number.isInteger(v) ? `${v}.0` : v})`;
  throw new Error(`a default that is not ported: ${v}`);
};
let table = `// Written by rs/cli.gen.mjs from the yargs chain of src/index.ts. Do not edit.

use crate::yargs::{Command, Level, Lit};

`;
const constant = (name) => (name === "" ? "PROGRAM" : name === "$0" ? "DEFAULT" : name.replaceAll("-", "_").toUpperCase());
const all = ["", ...names];
table += `/// The program's own level first, then every command's, in the order of \`COMMANDS\`.\npub const LEVELS: &[Level] = &[\n`;
for (const name of all) {
  const l = levels.get(name);
  if (name !== "" && l.commands.length) throw new Error(`${name}: subcommands are not ported`);
  table += `    Level {\n        name: ${lit(name)},\n        keys: ${list(l.keys)},\n        boolean: ${list(l.boolean)},\n        string: ${list(l.string)},\n        number: ${list(l.number)},\n`;
  table += `        defaults: &[${l.defaults.map(([k, v]) => `(${lit(k)}, ${value(v)})`).join(", ")}],\n        choices: &[${l.choices.map(([k, v]) => `(${lit(k)}, ${list(v)})`).join(", ")}],\n`;
  table += `        page: PAGE_${constant(name)},\n    },\n`;
}
table += "];\n\npub const COMMANDS: &[Command] = &[\n";
for (const c of levels.get("").commands) table += `    Command { name: ${lit(c.key)}, positionals: ${list(c.optional)}, is_default: ${c.isDefault} },\n`;
table += "];\n";
for (const [name, page] of pages) {
  if (/"#/.test(page)) throw new Error("a page that ends a raw string");
  if (!/^[\x20-\x7e\n]*$/.test(page)) throw new Error("a page that is not plain ASCII");
  table += `\npub const PAGE_${constant(name)}: &str = r#"${page}"#;\n`;
}
const json = `[\n${corpus.map((line) => JSON.stringify(line)).join(",\n")}\n]\n`;

let bad = false;
for (const [file, text] of [[TABLE, table], [CORPUS, json]]) {
  const shown = path.relative(path.join(here, ".."), file).replaceAll("\\", "/");
  if (!process.argv.includes("--check")) fs.writeFileSync(file, text);
  else if (!fs.existsSync(file) || fs.readFileSync(file, "utf8") !== text) {
    console.error(`${shown} is not what rs/cli.gen.mjs writes with bun ${Bun.version}: run bun rs/cli.gen.mjs`);
    bad = true;
  }
}
const counts = {};
for (const [, kind] of corpus) counts[kind] = (counts[kind] ?? 0) + 1;
console.error(`rs/src/testdata/cli.json: ${corpus.length} command lines, ${JSON.stringify(counts)}`);
process.exit(bad ? 1 : 0);
