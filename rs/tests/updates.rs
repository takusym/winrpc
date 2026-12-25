//! Updates (README "Updates") of the binary, against a registry of our own
//! on 127.0.0.1 that knows a newer winrpc, 9.9.9: `winrpc upgrade --check`,
//! which the binary answers by starting updates.mjs with node or bun, and
//! the check a native command starts in the background. A global install is
//! laid out in a temporary directory as bun lays one out; nothing is
//! installed. Where neither node nor bun is on PATH, the tests that need one
//! say so and pass.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_winrpc");
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The repository, which is the package root of a checkout.
fn checkout() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().expect("rs/ is in the repository").to_path_buf()
}

/// Whether node or bun is on PATH, where update_check looks for them.
fn runtime_on_path() -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let ext = if cfg!(windows) { ".exe" } else { "" };
    std::env::split_paths(&path).any(|dir| ["node", "bun"].iter().any(|name| dir.join(format!("{name}{ext}")).is_file()))
}

/// A registry that answers `latest` with 9.9.9, and any other version with itself.
fn registry() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port on 127.0.0.1");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut request = String::new();
            let _ = reader.read_line(&mut request);
            let mut header = String::new();
            while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
                header.clear();
            }
            let path = request.split(' ').nth(1).unwrap_or("");
            let (status, body) = match path.strip_prefix("/winrpc/") {
                Some("latest") => ("200 OK", r#"{"version":"9.9.9"}"#.to_string()),
                Some(version) => ("200 OK", format!(r#"{{"version":"{version}"}}"#)),
                None => ("404 Not Found", "{}".to_string()),
            };
            let _ = write!(
                &stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    format!("http://127.0.0.1:{port}/")
}

/// An empty directory of the test's own, in the system's temporary one. On
/// GitHub's Windows runners that is a short (8.3) path, `C:\Users\RUNNER~1\…`,
/// where the binary and updates.mjs have to name a copy alike all the same
/// (see a_command_starts_the_check_in_the_background).
fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("winrpc-updates-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a temporary directory");
    dir
}

/// A global install as bun lays it out: <dir>/install/global/node_modules/winrpc.
fn bun_global_install(dir: &Path) -> PathBuf {
    let root = dir.join("install").join("global").join("node_modules").join("winrpc");
    std::fs::create_dir_all(&root).expect("the package directory");
    for file in ["package.json", "updates.mjs"] {
        std::fs::copy(checkout().join(file), root.join(file)).expect("a file of the package");
    }
    root
}

/// The binary as a user's shell starts it, updates on, with its package at
/// `root`, the cache in `cache` and our registry.
fn winrpc(args: &[&str], root: &Path, cache: &Path, registry: &str) -> Command {
    let mut command = Command::new(BIN);
    command
        .args(args)
        .env("WINRPC_PACKAGE_ROOT", root)
        .env("XDG_CACHE_HOME", cache)
        .env("LOCALAPPDATA", cache)
        .env("npm_config_registry", registry)
        .env("NPM_CONFIG_REGISTRY", registry);
    for name in [
        "CI", "CONTINUOUS_INTEGRATION", "GITHUB_ACTIONS", "GITLAB_CI", "BUILDKITE", "TF_BUILD", "JENKINS_URL", "NODE_ENV",
        "NO_UPDATE_NOTIFIER", "WINRPC_UPDATES", "WINRPC_NO_UPDATE_NOTIFIER", "WINRPC_NO_NATIVE", "WINRPC_URL", "WINRPC_TOKEN",
        "SUDO_USER",
    ] {
        command.env_remove(name);
    }
    command
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).replace("\r\n", "\n")
}

/// The state files in `cache`, of any copy (`update-check-<copy id>.txt`).
fn state_files(cache: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(cache.join("winrpc")) else { return Vec::new() };
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("update-check")))
        .collect()
}

/// The state a test's one copy left (each test has a cache of its own): all
/// of its state files, should there be more than one.
fn state(cache: &Path) -> String {
    state_files(cache)
        .iter()
        .filter(|path| path.extension().is_some_and(|ext| ext == "txt"))
        .filter_map(|path| std::fs::read_to_string(path).ok())
        .collect::<Vec<_>>()
        .join("\n")
}

fn wait_for(what: &str, ok: impl Fn() -> bool, seen: impl Fn() -> String) {
    let end = Instant::now() + Duration::from_secs(20);
    while !ok() {
        assert!(Instant::now() < end, "timed out waiting for {what}; {}", seen());
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn upgrade_check_from_a_checkout_leaves_it_alone() {
    if !runtime_on_path() {
        eprintln!("skipped: neither node nor bun is on PATH");
        return;
    }
    let dir = temp_dir("checkout");
    let out = winrpc(&["upgrade", "--check"], &checkout(), &dir, &registry()).output().expect("the binary runs");
    assert_eq!(
        text(&out.stdout),
        format!("winrpc 9.9.9 is available (this is {VERSION}).\nUpdate it where it was installed (a checkout).\n"),
        "stderr: {}",
        text(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn upgrade_check_names_the_command_of_a_global_install() {
    if !runtime_on_path() {
        eprintln!("skipped: neither node nor bun is on PATH");
        return;
    }
    let dir = temp_dir("global");
    let root = bun_global_install(&dir);
    let out = winrpc(&["upgrade", "--check"], &root, &dir.join("cache"), &registry()).output().expect("the binary runs");
    assert_eq!(
        text(&out.stdout),
        format!("winrpc 9.9.9 is available (this is {VERSION}).\nUpdate: bun add -g winrpc@latest\n"),
        "stderr: {}",
        text(&out.stderr)
    );
    assert_eq!(out.status.code(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_command_starts_the_check_in_the_background() {
    if !runtime_on_path() {
        eprintln!("skipped: neither node nor bun is on PATH");
        return;
    }
    let dir = temp_dir("background");
    let cache = dir.join("cache");
    let root = bun_global_install(&dir);
    // `lock` without a URL: the binary says so itself, and sends nothing.
    let out = winrpc(&["lock"], &root, &cache, &registry()).output().expect("the binary runs");
    assert!(!text(&out.stderr).contains("9.9.9"), "no notice off a terminal: {}", text(&out.stderr));
    wait_for("the background check", || state(&cache).contains("latest=9.9.9"), || {
        format!("state files: {:?}, state: {}", state_files(&cache), state(&cache))
    });
    assert!(state(&cache).contains("command=bun add -g winrpc@latest"), "{}", state(&cache));
    // The binary (which marked the check as started) and updates.mjs (which
    // made it) keep the state of this copy in one file, on Windows from a
    // short (8.3) path too.
    let txt = |path: &PathBuf| path.extension().is_some_and(|ext| ext == "txt");
    assert_eq!(state_files(&cache).iter().filter(|path| txt(path)).count(), 1, "{:?}", state_files(&cache));
    let _ = std::fs::remove_dir_all(&dir);
}

/// npm's global layout: <prefix>/lib/node_modules/winrpc with its JavaScript
/// (src/, and this checkout's node_modules), its command in <prefix>/bin,
/// and an npm first on PATH that only writes down its arguments, so that an
/// install shows instead of happening.
#[cfg(unix)]
struct NpmInstall {
    dir: PathBuf,
    root: PathBuf,
    log: PathBuf,
    path: std::ffi::OsString,
}

#[cfg(unix)]
fn npm_install(name: &str) -> NpmInstall {
    use std::os::unix::fs::{symlink, PermissionsExt};
    fn copy_dir(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).expect("a directory of the package");
        for entry in std::fs::read_dir(from).expect("a directory of the checkout").flatten() {
            let path = entry.path();
            if path.is_dir() {
                copy_dir(&path, &to.join(entry.file_name()));
            } else {
                std::fs::copy(&path, to.join(entry.file_name())).expect("a file of the package");
            }
        }
    }
    let dir = temp_dir(name);
    let root = dir.join("lib").join("node_modules").join("winrpc");
    copy_dir(&checkout().join("src"), &root.join("src"));
    for file in ["package.json", "updates.mjs"] {
        std::fs::copy(checkout().join(file), root.join(file)).expect("a file of the package");
    }
    symlink(checkout().join("node_modules"), root.join("node_modules")).expect("node_modules");
    std::fs::create_dir_all(dir.join("bin")).expect("the bin directory");
    symlink(root.join("src").join("index.ts"), dir.join("bin").join("winrpc")).expect("the command");
    let fakes = dir.join("fakes");
    std::fs::create_dir_all(&fakes).expect("a directory for the stand-in");
    let log = dir.join("npm-was-asked");
    let npm = fakes.join("npm");
    std::fs::write(&npm, format!("#!/bin/sh\necho \"$@\" >> '{}'\n", log.display())).expect("the stand-in npm");
    std::fs::set_permissions(&npm, std::fs::Permissions::from_mode(0o755)).expect("an executable stand-in");
    let rest = std::env::var_os("PATH").unwrap_or_default();
    let path = std::env::join_paths(std::iter::once(fakes).chain(std::env::split_paths(&rest))).expect("PATH");
    NpmInstall { dir, root, log, path }
}

/// `upgrade --help` is a help page, not an upgrade. It is run only where the
/// JavaScript could answer it too (bun and the checkout's dependencies).
#[cfg(unix)]
#[test]
fn upgrade_help_prints_the_usage_and_installs_nothing() {
    let bun = std::env::var_os("PATH").is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("bun").is_file()));
    if !bun || !checkout().join("node_modules").join("yargs").is_dir() {
        eprintln!("skipped: needs bun on PATH and `bun install` in the checkout");
        return;
    }
    let npm = npm_install("help");
    let out = winrpc(&["upgrade", "--help"], &npm.root, &npm.dir.join("cache"), &registry()).env("PATH", &npm.path).output().expect("the binary runs");
    assert!(text(&out.stdout).contains("winrpc upgrade"), "stdout: {} stderr: {}", text(&out.stdout), text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(&out.stderr));
    assert!(!npm.log.exists(), "npm was asked: {}", std::fs::read_to_string(&npm.log).unwrap_or_default());
    let _ = std::fs::remove_dir_all(&npm.dir);
}

/// What the test above would see if `--help` installed.
#[cfg(unix)]
#[test]
fn upgrade_installs_with_the_package_manager_that_installed_it() {
    if !runtime_on_path() {
        eprintln!("skipped: neither node nor bun is on PATH");
        return;
    }
    let npm = npm_install("install");
    let out = winrpc(&["upgrade"], &npm.root, &npm.dir.join("cache"), &registry()).env("PATH", &npm.path).output().expect("the binary runs");
    assert!(text(&out.stderr).contains("Running: npm install -g winrpc@latest"), "stderr: {}", text(&out.stderr));
    assert_eq!(out.status.code(), Some(0), "stderr: {}", text(&out.stderr));
    assert_eq!(std::fs::read_to_string(&npm.log).unwrap_or_default(), "install -g winrpc@latest\n");
    let _ = std::fs::remove_dir_all(&npm.dir);
}

#[test]
fn in_ci_nothing_is_checked_or_written() {
    nothing_is_checked_or_written("ci", ("CI", "true"));
}

#[test]
fn under_sudo_nothing_is_checked_or_written() {
    nothing_is_checked_or_written("sudo", ("SUDO_USER", "someone"));
}

/// A native command from a global install, with `switch` set: no check, no state file of any copy.
fn nothing_is_checked_or_written(name: &str, switch: (&str, &str)) {
    let dir = temp_dir(name);
    let cache = dir.join("cache");
    let root = bun_global_install(&dir);
    let out = winrpc(&["lock"], &root, &cache, &registry()).env(switch.0, switch.1).output().expect("the binary runs");
    assert!(!text(&out.stderr).contains("9.9.9"), "{}", text(&out.stderr));
    std::thread::sleep(Duration::from_secs(1));
    assert!(state_files(&cache).is_empty(), "with {}={}: {:?}", switch.0, switch.1, state_files(&cache));
    let _ = std::fs::remove_dir_all(&dir);
}
