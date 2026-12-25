// Written by rs/cli.gen.mjs from the yargs chain of src/index.ts. Do not edit.

use crate::yargs::{Command, Level, Lit};

/// The program's own level first, then every command's, in the order of `COMMANDS`.
pub const LEVELS: &[Level] = &[
    Level {
        name: "",
        keys: &["version", "help"],
        boolean: &["version", "help"],
        string: &[],
        number: &[],
        defaults: &[],
        choices: &[],
        page: PAGE_PROGRAM,
    },
    Level {
        name: "serve",
        keys: &["version", "help", "host", "port"],
        boolean: &["version", "help"],
        string: &["host"],
        number: &["port"],
        defaults: &[("host", Lit::Str("0.0.0.0")), ("port", Lit::Num(12371.0))],
        choices: &[],
        page: PAGE_SERVE,
    },
    Level {
        name: "ahk-repl",
        keys: &["version", "help", "url", "lease"],
        boolean: &["version", "help"],
        string: &["url", "lease"],
        number: &[],
        defaults: &[],
        choices: &[],
        page: PAGE_AHK_REPL,
    },
    Level {
        name: "lock",
        keys: &["version", "help", "action", "lease", "url", "owner", "label", "ttl", "wait"],
        boolean: &["version", "help"],
        string: &["action", "lease", "url", "owner", "label"],
        number: &["ttl", "wait"],
        defaults: &[("action", Lit::Str("show"))],
        choices: &[("action", &["show", "acquire", "renew", "release"])],
        page: PAGE_LOCK,
    },
    Level {
        name: "tray",
        keys: &["version", "help", "port"],
        boolean: &["version", "help"],
        string: &[],
        number: &["port"],
        defaults: &[("port", Lit::Num(12371.0))],
        choices: &[],
        page: PAGE_TRAY,
    },
    Level {
        name: "upgrade",
        keys: &["version", "help", "check", "to"],
        boolean: &["version", "help", "check"],
        string: &["to"],
        number: &[],
        defaults: &[],
        choices: &[],
        page: PAGE_UPGRADE,
    },
];

pub const COMMANDS: &[Command] = &[
    Command { name: "serve", positionals: &[], is_default: true },
    Command { name: "ahk-repl", positionals: &["url"], is_default: false },
    Command { name: "lock", positionals: &["action", "lease"], is_default: false },
    Command { name: "tray", positionals: &[], is_default: false },
    Command { name: "upgrade", positionals: &[], is_default: false },
];

pub const PAGE_PROGRAM: &str = r#"winrpc

Start the winrpc server

Commands:
  winrpc serve                  Start the winrpc server                [default]
  winrpc ahk-repl [url]         Pipe stdin lines to a target winrpc server as
                                AHK commands, print responses inline
  winrpc lock [action] [lease]  UI lock / lease: show (default), or acquire |
                                renew | release a lease that holds the UI across
                                steps (JSON)
  winrpc tray                   Show a system-tray icon tracking this host's
                                winrpc server
  winrpc upgrade                Install the latest winrpc with the package
                                manager that installed it

Options:
  --version  Show version number                                       [boolean]
  --help     Show help                                                 [boolean]
  --host                                           [string] [default: "0.0.0.0"]
  --port                                               [number] [default: 12371]"#;

pub const PAGE_SERVE: &str = r#"winrpc serve

Start the winrpc server

Options:
  --version  Show version number                                       [boolean]
  --help     Show help                                                 [boolean]
  --host                                           [string] [default: "0.0.0.0"]
  --port                                               [number] [default: 12371]"#;

pub const PAGE_AHK_REPL: &str = r#"winrpc ahk-repl [url]

Pipe stdin lines to a target winrpc server as AHK commands, print responses
inline

Positionals:
  url  Target winrpc URL (default $WINRPC_URL, unset)                   [string]

Options:
  --version  Show version number                                       [boolean]
  --help     Show help                                                 [boolean]
  --lease    UI lease id from `winrpc lock acquire` (default $WINRPC_LEASE)
                                                                        [string]"#;

pub const PAGE_LOCK: &str = r#"winrpc lock [action] [lease]

UI lock / lease: show (default), or acquire | renew | release a lease that holds
the UI across steps (JSON)

Positionals:
  action
     [string] [choices: "show", "acquire", "renew", "release"] [default: "show"]
  lease   lease id for renew/release (default $WINRPC_LEASE)            [string]

Options:
  --version  Show version number                                       [boolean]
  --help     Show help                                                 [boolean]
  --url      Target winrpc URL (default $WINRPC_URL)                    [string]
  --owner    acquire: who holds it (tool / flow name)                   [string]
  --label    acquire: what the flow does                                [string]
  --ttl      acquire/renew: seconds (capped at 600)                     [number]
  --wait     acquire: seconds to wait for a running request (max 60, default 30)
                                                                        [number]"#;

pub const PAGE_TRAY: &str = r#"winrpc tray

Show a system-tray icon tracking this host's winrpc server

Options:
  --version  Show version number                                       [boolean]
  --help     Show help                                                 [boolean]
  --port                                               [number] [default: 12371]"#;

pub const PAGE_UPGRADE: &str = r#"winrpc upgrade

Install the latest winrpc with the package manager that installed it

Options:
  --version  Show version number                                       [boolean]
  --help     Show help                                                 [boolean]
  --check    Only say whether a newer version exists                   [boolean]
  --to       Install this version or dist-tag instead of latest         [string]"#;

pub const PAGE_DEFAULT: &str = r#"winrpc serve

Start the winrpc server

Commands:
  winrpc serve                  Start the winrpc server                [default]
  winrpc ahk-repl [url]         Pipe stdin lines to a target winrpc server as
                                AHK commands, print responses inline
  winrpc lock [action] [lease]  UI lock / lease: show (default), or acquire |
                                renew | release a lease that holds the UI across
                                steps (JSON)
  winrpc tray                   Show a system-tray icon tracking this host's
                                winrpc server
  winrpc upgrade                Install the latest winrpc with the package
                                manager that installed it

Options:
  --version  Show version number                                       [boolean]
  --help     Show help                                                 [boolean]
  --host                                           [string] [default: "0.0.0.0"]
  --port                                               [number] [default: 12371]"#;
