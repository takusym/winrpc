//! What the binary does with a command line, once yargs.rs has read it as
//! yargs does.
//!
//! The commands get their options as src/index.ts's handlers get them in
//! `argv`, as long as each is one value of the kind it was declared with. An
//! option given twice (an array), as `--no-url` (false) or as `--url.x`
//! (an object) is something the handlers were not written for, and what they
//! make of it goes back to them.
//!
//! `serve` (and no command at all, which is `serve`) and `tray` go to the
//! JavaScript, and so does a command line with `--` in front of everything,
//! which bun may take for itself.

use crate::yargs::{self, Obj, Outcome, V};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Show,
    Acquire,
    Renew,
    Release,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Show => "show",
            Action::Acquire => "acquire",
            Action::Renew => "renew",
            Action::Release => "release",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lock {
    pub action: Action,
    pub lease: Option<String>,
    pub url: Option<String>,
    pub owner: Option<String>,
    pub label: Option<String>,
    pub ttl: Option<f64>,
    pub wait: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AhkRepl {
    pub url: Option<String>,
    pub lease: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Invocation {
    /// `--help`: the page.
    Help(&'static str),
    Version,
    /// A usage error.
    Usage { page: &'static str, message: String },
    Lock(Lock),
    AhkRepl(AhkRepl),
}

pub fn recognise(argv: &[String]) -> Option<Invocation> {
    if argv.first().is_some_and(|word| word == "--") {
        return None;
    }
    match yargs::parse(argv) {
        Outcome::Help(page) => Some(Invocation::Help(page)),
        Outcome::Version => Some(Invocation::Version),
        Outcome::Fail { page, message } => Some(Invocation::Usage { page, message }),
        Outcome::Run { command: "lock", argv } => lock(&argv).map(Invocation::Lock),
        Outcome::Run { command: "ahk-repl", argv } => Some(Invocation::AhkRepl(AhkRepl { url: text(&argv, "url")?, lease: text(&argv, "lease")? })),
        Outcome::Run { .. } | Outcome::HandBack => None,
    }
}

/// `argv[name]` of a string option: its one value, or `Some(None)` when it is
/// undefined.
fn text(argv: &Obj, name: &str) -> Option<Option<String>> {
    match argv.get(name) {
        None | Some(V::Undef) => Some(None),
        Some(V::Str(text)) => Some(Some(text.clone())),
        Some(_) => None,
    }
}

/// `argv[name]` of a number option, likewise.
fn number(argv: &Obj, name: &str) -> Option<Option<f64>> {
    match argv.get(name) {
        None | Some(V::Undef) => Some(None),
        Some(V::Num(n)) => Some(Some(*n)),
        Some(_) => None,
    }
}

fn lock(argv: &Obj) -> Option<Lock> {
    let action = match text(argv, "action")?.as_deref() {
        Some("show") => Action::Show,
        Some("acquire") => Action::Acquire,
        Some("renew") => Action::Renew,
        Some("release") => Action::Release,
        _ => return None,
    };
    Some(Lock {
        action,
        lease: text(argv, "lease")?,
        url: text(argv, "url")?,
        owner: text(argv, "owner")?,
        label: text(argv, "label")?,
        ttl: number(argv, "ttl")?,
        wait: number(argv, "wait")?,
    })
}

/// A value yargs takes as it is.
fn plain_value(value: &str) -> bool {
    !value.is_empty() && !value.starts_with('-') && value != "help"
}

/// `upgrade [--check] [--to <version>]` as yargs reads it, each option at
/// most once and the version plain: the words after `upgrade`, which main.rs
/// hands to update_check::upgrade before anything else. Anything else
/// (`--help`, an option it does not have, a positional, `help`) is `None`
/// and goes to yargs, which prints the help or says what is wrong, rather
/// than an install starting.
pub fn upgrade(argv: &[String]) -> Option<&[String]> {
    let (first, rest) = argv.split_first()?;
    if first != "upgrade" {
        return None;
    }
    let (mut check, mut to) = (false, false);
    let mut i = 0;
    while i < rest.len() {
        let word = rest[i].as_str();
        if word == "--check" && !check {
            check = true;
        } else if word == "--to" && !to && rest.get(i + 1).is_some_and(|value| plain_value(value)) {
            to = true;
            i += 1;
        } else if !to && word.strip_prefix("--to=").is_some_and(plain_value) {
            to = true;
        } else {
            return None;
        }
        i += 1;
    }
    Some(rest)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(line: &str) -> Option<Invocation> {
        let argv: Vec<String> = line.split(' ').filter(|w| !w.is_empty()).map(String::from).collect();
        recognise(&argv)
    }

    #[test]
    fn what_goes_where() {
        for line in ["", "serve", "--port 1", "tray", "serve --host h", "-- lock", "lock --url a --url b", "lock --no-url", "lock --url.x 1", "lock --ttl 1 --ttl 1", "upgrade"] {
            assert_eq!(read(line), None, "{line}");
        }
        for line in ["--help", "lock help", "frob --help"] {
            assert!(matches!(read(line), Some(Invocation::Help(_))), "{line}");
        }
        assert_eq!(read("--version"), Some(Invocation::Version));
        assert!(matches!(read("frob"), Some(Invocation::Usage { .. })));
        let plain = Lock { action: Action::Show, lease: None, url: None, owner: None, label: None, ttl: None, wait: None };
        assert_eq!(read("lock"), Some(Invocation::Lock(plain.clone())));
        assert_eq!(read("lock --url=u renew 1 --ttl 1.5"), Some(Invocation::Lock(Lock { action: Action::Renew, url: Some("u".into()), lease: Some("1".into()), ttl: Some(1.5), ..plain })));
        assert_eq!(read("ahk-repl --lease=l u"), Some(Invocation::AhkRepl(AhkRepl { url: Some("u".into()), lease: Some("l".into()) })));
    }

    #[test]
    fn upgrade_lines() {
        let of = |line: &str| {
            let argv: Vec<String> = line.split(' ').filter(|w| !w.is_empty()).map(String::from).collect();
            upgrade(&argv).map(|rest| rest.join(" "))
        };
        for (line, rest) in [
            ("upgrade", ""),
            ("upgrade --check", "--check"),
            ("upgrade --to 1.2.3 --check", "--to 1.2.3 --check"),
            ("upgrade --check --to=beta", "--check --to=beta"),
        ] {
            assert_eq!(of(line).as_deref(), Some(rest), "{line}");
        }
        for line in [
            "upgrade --help", "upgrade help", "upgrade --chek", "upgrade 1.2.3", "upgrade --to", "upgrade --to --check", "upgrade --to=",
            "upgrade --to -1", "upgrade --to help", "upgrade --check --check", "upgrade --to a --to=b", "upgrade --check true", "upgrade -h",
            "upgrade --version", "--help", "lock", "",
        ] {
            assert_eq!(of(line), None, "{line}");
        }
    }
}
