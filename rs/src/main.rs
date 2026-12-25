//! winrpc — Rust entry point.
//!
//! Installed from npm, this binary is the command users run. A command runs
//! here once it has been ported and the parity cases (rs/parity.json) show
//! it behaves like the TypeScript; everything else is handed back to the
//! JavaScript the package still ships, src/index.ts, so nothing changes for
//! users.
//!
//! Native: everything yargs answers itself (rs/src/yargs.rs,
//! rs/src/help.rs: the help pages, `--version`, the usage errors), and the
//! client commands against a server at an http URL (rs/src/client.rs):
//! `lock` with its four actions, and `ahk-repl` from and into anything but a
//! terminal, on the systems `machine::platform_is_proven` names. Each
//! works out whether it can answer before anything is printed, sent or read
//! from standard input, and declines (`HandBack`) if not, as does an answer
//! bun would not get out whole for want of room in a pipe (rs/src/room.rs).
//! `serve`, `tray`, https, `ahk-repl` at a terminal and whatever the modules
//! above are not sure of go to the JavaScript.

mod args;
mod cli_table;
mod client;
mod dotenv;
#[cfg(any(windows, test))]
mod downscale;
mod help;
mod http;
mod js_fallback;
mod js;
mod json;
mod machine;
mod peer;
mod redact;
mod room;
// Copied from a template: `poll` (for a process that runs for days) is
// winrpc's JavaScript's job, so it is not used here.
#[allow(dead_code)]
mod update_check;
#[cfg(windows)]
mod screenshot;
mod url;
#[cfg(test)]
mod vectors;
mod yargs;

/// The package's JavaScript entry, relative to the package root.
const JS_ENTRY: &str = "src/index.ts";

/// `WINRPC_NO_NATIVE=1` hands every command back to the JavaScript: the way
/// out for a user if a ported command misbehaves.
fn native() -> bool {
    std::env::var_os("WINRPC_NO_NATIVE").is_none()
}

/// "Not mine": the invocation has to go to the JavaScript. Only ever
/// returned before the first output and before any request that changes
/// something.
pub use js_fallback::HandBack;

/// Everything a ported command prints, worked out before any of it is:
/// the TypeScript's writes, in its order, and the exit code. (`ahk-repl`
/// prints as the answers come in, and leaves only its exit code.)
#[derive(Debug, Default)]
pub struct Answer {
    /// A request that may have changed something was made: there is no way
    /// back to the JavaScript.
    pub sent: bool,
    pub writes: Vec<room::Write>,
    pub code: i32,
}

/// Updates (README "Updates"): what update_check needs to know of winrpc.
fn updates_config() -> update_check::Config<'static> {
    update_check::Config {
        tool: "winrpc",
        package: "winrpc",
        current: env!("CARGO_PKG_VERSION"),
        root: js_fallback::package_root(),
        level: update_check::Level::Notify,
        interval: update_check::DAY,
    }
}

fn main() {
    #[cfg(windows)]
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "__capture-worker") {
        if let Err(error) = screenshot::run() {
            eprintln!("Capture worker: {error}");
            std::process::exit(1);
        }
        return;
    }

    // Arguments that are not valid UTF-8 are for the JavaScript to deal with.
    let args: Option<Vec<String>> = std::env::args_os().skip(1).map(|arg| arg.into_string().ok()).collect();
    // A check for a newer winrpc at most once a day, in the background, and
    // its notice after a native command's output. A command handed back to
    // the JavaScript gets the notice from there. Not for `upgrade`, which
    // checks for itself, and whose install must not meet one a background
    // check would start.
    let config = updates_config();
    let updates = (!args.as_deref().is_some_and(update_check::is_upgrade)).then(|| update_check::start(&config));
    if let (Some(args), true) = (&args, native()) {
        if let Some(rest) = args::upgrade(args) {
            std::process::exit(update_check::upgrade(&config, rest));
        }
        // A panic before anything has been printed is a hand-back too: a bug
        // in a ported command must not cost the user their command.
        if let Some(answer) = js_fallback::attempt(|| answer(args)) {
            finish(answer, updates);
        }
    }
    drop(args);
    #[cfg(windows)]
    if native() && std::env::var_os("WINRPC_CAPTURE_EXE").is_none() {
        if let Ok(exe) = std::env::current_exe() {
            std::env::set_var("WINRPC_CAPTURE_EXE", exe);
        }
    }
    js_fallback::run(JS_ENTRY)
}

fn answer(args: &[String]) -> Result<Answer, HandBack> {
    if !machine::platform_is_proven() {
        return Err(HandBack);
    }
    let invocation = args::recognise(args).ok_or(HandBack)?;
    let machine = machine::Machine::read()?;
    let answer = match invocation {
        args::Invocation::Help(page) => help::answer(page, &machine),
        args::Invocation::Version => help::version(&machine),
        args::Invocation::Usage { page, message } => help::usage(page, &message, &machine),
        args::Invocation::Lock(lock) => client::lock(&lock, &machine),
        args::Invocation::AhkRepl(repl) => client::ahk_repl(&repl, &machine),
    }?;
    // bun loses what a pipe has no room for (rs/src/room.rs): where that
    // may happen, the JavaScript answers, and loses the same.
    if !answer.sent && !room::certain(&answer.writes) {
        return Err(HandBack);
    }
    Ok(answer)
}

/// Prints and exits, with the update notice (if any) after the answer. A
/// reader that has gone away is not an error, as it is not for bun.
fn finish(answer: Answer, updates: Option<update_check::Updates>) -> ! {
    for write in &answer.writes {
        let _ = room::print(write.stream, &write.bytes);
    }
    if let Some(updates) = updates {
        updates.finish();
    }
    std::process::exit(answer.code)
}
