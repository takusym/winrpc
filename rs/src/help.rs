//! What yargs answers for src/index.ts before a command runs: the help
//! pages, the usage errors and the version, through `console.log` and
//! `console.error` and so through the redaction of src/redact.ts.
//!
//! The pages are the generated ones (rs/src/cli_table.rs), for an empty
//! environment and 80 columns. What changes them, and is taken here:
//!
//! - HOST and PORT, the defaults of `--host` and `--port`: put in their
//!   place, which holds up to 32 characters without the page changing its
//!   columns; a HOST longer than that or not printable ASCII goes back;
//! - WINRPC_URL: `ahk-repl`'s page says whether it is set (not empty);
//! - a terminal as standard output: yargs wraps at its width, and at 80
//!   where it is wider. A narrower one goes back, and so does one on Windows
//!   (not compared).
//!
//! And only in English: the first of LC_ALL, LC_MESSAGES, LANG and LANGUAGE
//! that is set and not empty, cut at the first `.` or `:`, is `C`, `POSIX`,
//! `en` or `en_<anything>` (y18n then reads en.json, or no file at all), or
//! none is set (yargs takes en_US).

use std::path::{Path, PathBuf};

use crate::client::Out;
use crate::js;
use crate::json::{self, Fail, Json};
use crate::machine::{Env, Machine};
use crate::{Answer, HandBack};

const COLUMNS: u16 = 80;
/// The widest HOST that was compared.
const MAX_HOST: usize = 32;

/// Whether yargs's strings are its English ones (see the module's comment).
fn english(env: &Env) -> bool {
    let chosen = ["LC_ALL", "LC_MESSAGES", "LANG", "LANGUAGE"].iter().find_map(|name| env.truthy(name));
    let Some(locale) = chosen else { return true };
    let locale = locale.split(['.', ':']).next().unwrap_or("");
    matches!(locale, "C" | "POSIX" | "en") || locale.starts_with("en_")
}

/// The columns of the terminal that is standard output.
#[cfg(unix)]
fn columns() -> Option<u16> {
    let mut size = libc::winsize { ws_row: 0, ws_col: 0, ws_xpixel: 0, ws_ypixel: 0 };
    // SAFETY: TIOCGWINSZ writes one winsize into the struct it is given.
    let asked = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut size) };
    (asked == 0).then_some(size.ws_col)
}

#[cfg(not(unix))]
fn columns() -> Option<u16> {
    None
}

/// `line`, whose right end is `was`, with `now` there instead, still ending
/// in the same column.
fn right_aligned(page: &str, was: &str, now: &str) -> Result<String, HandBack> {
    let mut lines: Vec<String> = Vec::new();
    for line in page.split('\n') {
        lines.push(match line.strip_suffix(was) {
            None => line.to_string(),
            Some(before) => {
                let label = before.trim_end();
                let gap = line.len().checked_sub(label.len() + now.len()).filter(|gap| *gap >= 2).ok_or(HandBack)?;
                format!("{label}{}{now}", " ".repeat(gap))
            }
        });
    }
    Ok(lines.join("\n"))
}

/// The page as yargs writes it in this environment.
fn page_in(page: &str, env: &Env) -> Result<String, HandBack> {
    let mut page = page.to_string();
    const HOST: &str = "[string] [default: \"0.0.0.0\"]";
    if let Some(host) = env.get("HOST").filter(|_| page.contains(HOST)) {
        if host.len() > MAX_HOST || !host.bytes().all(|b| (0x21..0x7f).contains(&b)) {
            return Err(HandBack);
        }
        page = right_aligned(&page, HOST, &format!("[string] [default: \"{host}\"]"))?;
    }
    if let Some(port) = env.get("PORT") {
        let port = js::num_to_string(js::parse_int(&port));
        page = right_aligned(&page, "[number] [default: 12371]", &format!("[number] [default: {port}]"))?;
    }
    if env.truthy("WINRPC_URL").is_some() {
        page = page.replace("$WINRPC_URL, unset)  ", "$WINRPC_URL, set)    ");
    }
    Ok(page)
}

fn page_here(page: &str, machine: &Machine) -> Result<String, HandBack> {
    if !english(&machine.env) {
        return Err(HandBack);
    }
    if machine.stdout_tty && columns().is_none_or(|columns| columns < COLUMNS) {
        return Err(HandBack);
    }
    page_in(page, &machine.env)
}

pub fn answer(page: &str, machine: &Machine) -> Result<Answer, HandBack> {
    let page = page_here(page, machine)?;
    let mut out = Out::new(machine)?;
    out.log(&page);
    Ok(out.exit(0))
}

/// A usage error: `console.error(page); console.error();
/// console.error(message); process.exit(1)`. (The empty line between them
/// comes out on standard output: `Out::error_nothing`.)
pub fn usage(page: &str, message: &str, machine: &Machine) -> Result<Answer, HandBack> {
    let page = page_here(page, machine)?;
    let mut out = Out::new(machine)?;
    out.error(&page)?;
    out.error_nothing();
    out.error(message)?;
    Ok(out.exit(1))
}

/// `--version`: the version of the first package.json in or above the
/// directory that holds the node_modules yargs itself was loaded from (its
/// `kPkgUp`). For an installed winrpc with its dependencies inside it that is
/// winrpc's own; with yargs beside winrpc, as bun and npm install a global
/// package, it is that of the directory around both, which has none, and
/// yargs says `unknown`.
///
/// A package whose yargs is nowhere gives its own version: the JavaScript
/// could not start at all.
pub fn version(machine: &Machine) -> Result<Answer, HandBack> {
    let root = crate::js_fallback::package_root().ok_or(HandBack)?;
    let version = match yargs_directory(&root)? {
        Some(yargs) => {
            let text = yargs.to_str().ok_or(HandBack)?;
            let above = &text[..text.rfind("node_modules").ok_or(HandBack)?];
            // yargs takes a directory with a dot in its name for a file, and
            // starts beside it.
            let above = Path::new(above);
            let start = if above.extension().is_some() { above.parent().ok_or(HandBack)? } else { above };
            version_above(start)?
        }
        None => version_in(&root.join("package.json"))?,
    };
    let mut out = Out::new(machine)?;
    out.log(&version.unwrap_or_else(|| "unknown".into()));
    Ok(out.exit(0))
}

/// Where bun loads yargs from for src/index.ts, links resolved.
fn yargs_directory(root: &Path) -> Result<Option<PathBuf>, HandBack> {
    // bun resolves links in the path of the program it starts, too.
    let real = std::fs::canonicalize(root).map_err(|_| HandBack)?;
    for directory in real.join("src").ancestors() {
        if directory.file_name().is_some_and(|name| name == "node_modules") {
            continue;
        }
        let found = directory.join("node_modules").join("yargs");
        if found.join("package.json").is_file() {
            return std::fs::canonicalize(found).map(Some).map_err(|_| HandBack);
        }
    }
    Ok(None)
}

fn version_above(directory: &Path) -> Result<Option<String>, HandBack> {
    for directory in directory.ancestors() {
        let file = directory.join("package.json");
        if std::fs::symlink_metadata(&file).is_ok() {
            return version_in(&file);
        }
    }
    Ok(None)
}

/// `JSON.parse(readFileSync(file, "utf8")).version || "unknown"`, where
/// `None` is unknown; and unknown too when that throws.
fn version_in(file: &Path) -> Result<Option<String>, HandBack> {
    let text = String::from_utf8(std::fs::read(file).map_err(|_| HandBack)?).map_err(|_| HandBack)?;
    match json::parse_js(&text) {
        Ok(package) => match package.get("version") {
            None | Some(Json::Null) => Ok(None),
            Some(Json::Str(version)) => Ok(Some(version.clone()).filter(|version| !version.is_empty())),
            Some(_) => Err(HandBack),
        },
        Err(Fail::Invalid) => Ok(None),
        Err(Fail::Unsure) => Err(HandBack),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli_table::{PAGE_AHK_REPL, PAGE_SERVE};

    #[test]
    fn the_defaults_of_the_environment() {
        let last = |vars: &[(&str, &str)]| page_in(PAGE_SERVE, &Env::with(vars)).map(|page| page.lines().rev().take(2).map(String::from).collect::<Vec<_>>());
        assert_eq!(page_in(PAGE_SERVE, &Env::with(&[])).unwrap(), PAGE_SERVE);
        let lines = last(&[("HOST", "::"), ("PORT", " 0x10z")]).unwrap();
        assert_eq!(lines[1], format!("  --host{}[string] [default: \"::\"]", " ".repeat(48)));
        assert_eq!(lines[0], format!("  --port{}[number] [default: 16]", " ".repeat(50)));
        assert!(last(&[("PORT", "x")]).unwrap()[0].ends_with(" [number] [default: NaN]"));
        assert!(last(&[("HOST", &"h".repeat(33))]).is_err());
        assert!(last(&[("HOST", "a b")]).is_err());
        let ahk = page_in(PAGE_AHK_REPL, &Env::with(&[("WINRPC_URL", "x")])).unwrap();
        assert!(ahk.contains("$WINRPC_URL, set)                     [string]"));
        assert_eq!(ahk.len(), PAGE_AHK_REPL.len());
    }
}
