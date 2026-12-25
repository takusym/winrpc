//! `winrpc ahk-repl` with many lines, against a stand-in on 127.0.0.1 that
//! takes one line at a time, as a winrpc server runs one script at a time
//! (rs/src/client.rs, `Answers` and `Sender`): every line is sent once and in
//! order, and what is printed is what was answered, in that order, however
//! busy the machine is. Whether bun prints the same is in rs/parity.json;
//! under a hard limit of open files it does not, it reports the lines it has
//! no socket for as failed.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How the stand-in answers.
#[derive(Clone, Copy, Default)]
struct Stand {
    /// Before each answer.
    delay: Duration,
    /// The line that is answered 423.
    held: Option<usize>,
    /// How many times the line stands in its answer.
    times: usize,
    /// Every answer in pieces of this many bytes.
    pieces: Option<usize>,
}

struct Server {
    url: String,
    ended: Arc<AtomicBool>,
    thread: JoinHandle<Vec<String>>,
}

impl Server {
    fn start(stand: Stand) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let ended = Arc::new(AtomicBool::new(false));
        let over = ended.clone();
        let thread = thread::spawn(move || {
            let mut got = Vec::new();
            loop {
                let (stream, _) = listener.accept().unwrap();
                if over.load(Relaxed) {
                    return got;
                }
                // A client that has ended on a 423 leaves its connections.
                let _ = answer(stream, stand, &mut got);
            }
        });
        Server { url, ended, thread }
    }

    /// The scripts it was sent, once the client has ended.
    fn scripts(self) -> Vec<String> {
        self.ended.store(true, Relaxed);
        let _ = TcpStream::connect(self.url.strip_prefix("http://").unwrap());
        self.thread.join().unwrap()
    }
}

/// The script of one request; `None` for the connection that only asks
/// whether a server is there.
fn script(stream: &mut TcpStream) -> std::io::Result<Option<String>> {
    let (mut request, mut buffer) = (String::new(), [0_u8; 4096]);
    while !request.ends_with(';') {
        match stream.read(&mut buffer)? {
            0 => return Ok(None),
            n => request.push_str(&String::from_utf8_lossy(&buffer[..n])),
        }
    }
    Ok(Some(request.rsplit("\r\n\r\n").next().unwrap().to_string()))
}

/// The head and the body of an answer: a 423, or 200 with this output.
fn reply(held: bool, stdout: &str) -> (String, String) {
    let (status, body) = if held {
        ("423 Locked", r#"{"holder":"flow-a","expires_at":"later"}"#.to_string())
    } else {
        ("200 OK", format!(r#"{{"stdout":"{stdout}"}}"#))
    };
    (format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n", body.len()), body)
}

fn answer(mut stream: TcpStream, stand: Stand, got: &mut Vec<String>) -> std::io::Result<()> {
    let Some(script) = script(&mut stream)? else { return Ok(()) };
    let number = got.len();
    got.push(script.clone());
    thread::sleep(stand.delay);
    let (head, body) = reply(stand.held == Some(number), &script.repeat(stand.times.max(1)));
    if let Some(size) = stand.pieces {
        stream.set_nodelay(true)?;
        for piece in (head + &body).as_bytes().chunks(size) {
            stream.write_all(piece)?;
            thread::yield_now();
        }
        return Ok(());
    }
    if number.is_multiple_of(3) {
        // In pieces: what has begun first is still whole first.
        stream.set_nodelay(true)?;
        for piece in [&head[..9], &head[9..], &body[..5], &body[5..]] {
            stream.write_all(piece.as_bytes())?;
            thread::yield_now();
        }
        return Ok(());
    }
    stream.write_all((head + &body).as_bytes())
}

fn sends(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("Send {n};")).collect()
}

/// What is printed for these answers.
fn printed(scripts: &[String]) -> String {
    scripts.iter().map(|script| format!("{script}\n")).collect()
}

/// `winrpc ahk-repl <url>`, `behind` a command that starts it if there is one.
fn ahk_repl(url: &str, behind: &[&str], home: &Path) -> Command {
    let mut words = behind.to_vec();
    words.extend([env!("CARGO_BIN_EXE_winrpc"), "ahk-repl", url]);
    std::fs::create_dir_all(home).unwrap();
    let mut command = Command::new(words[0]);
    command.args(&words[1..]).env_clear();
    // Windows makes no socket without the first of them.
    for name in ["SystemRoot", "PATH", "TEMP", "TMP"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("CI", "1")
        // Would say on standard error that the JavaScript answered.
        .env("RUSTIFY_HANDBACK_TRACE", "1")
        .env("WINRPC_PACKAGE_ROOT", Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap())
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
}

struct Home(std::path::PathBuf);

impl Home {
    fn new(name: &str) -> Home {
        Home(std::env::temp_dir().join(format!("winrpc-ahk-repl-{}-{name}", std::process::id())))
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Pipes the scripts through it.
fn run(url: &str, behind: &[&str], home: &Home, scripts: &[String]) -> Output {
    let mut child = ahk_repl(url, behind, &home.0).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let input = scripts.join("\n");
    // It may end before it has read all of them.
    let writer = thread::spawn(move || drop(stdin.write_all(input.as_bytes())));
    let output = child.wait_with_output().unwrap();
    writer.join().unwrap();
    output
}

fn check(output: &Output, code: i32, stdout: &str, stderr: &str) {
    assert_eq!(String::from_utf8_lossy(&output.stderr), stderr);
    // The first line that is not where it belongs says more than all.
    let printed = String::from_utf8_lossy(&output.stdout);
    let differs = printed.lines().zip(stdout.lines()).enumerate().find(|(_, (is, should))| is != should);
    assert_eq!(differs, None);
    assert_eq!((printed.len(), output.status.code()), (stdout.len(), Some(code)));
}

/// Keeps the processors busy until it is dropped, for one test at a time:
/// the parity cases run beside these and have their time limits.
struct Load {
    over: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    _one: MutexGuard<'static, ()>,
}

static ONE_LOAD: Mutex<()> = Mutex::new(());

impl Load {
    fn new() -> Load {
        let _one = ONE_LOAD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let over = Arc::new(AtomicBool::new(false));
        let threads = thread::available_parallelism().map_or(2, |n| n.get()).min(8);
        let spin = |over: Arc<AtomicBool>| move || while !over.load(Relaxed) { std::hint::spin_loop() };
        let threads = (0..threads).map(|_| thread::spawn(spin(over.clone()))).collect();
        Load { over, threads, _one }
    }
}

impl Drop for Load {
    fn drop(&mut self) {
        self.over.store(true, Relaxed);
        self.threads.drain(..).for_each(|thread| thread.join().unwrap());
    }
}

const HELD: &str = "ui lease held by flow-a until later; retry after it, or pass --lease\n";

#[test]
fn answers_are_printed_in_the_order_they_arrive() {
    let _load = Load::new();
    let home = Home::new("order");
    for (delay, lines, times) in [(0, 600, 3), (1, 300, 1), (5, 200, 1), (20, 100, 1)] {
        for _ in 0..times {
            let server = Server::start(Stand { delay: Duration::from_millis(delay), ..Stand::default() });
            let scripts = sends(lines);
            let output = run(&server.url, &[], &home, &scripts);
            // On macOS and Windows this also overruns the stand-in's queue of
            // connections, where the system turns them away.
            assert_eq!(server.scripts(), scripts, "sent, with {delay} ms");
            check(&output, 0, &printed(&scripts), "");
        }
    }
}

#[test]
fn answers_in_pieces_are_printed_in_the_order_they_arrive() {
    let _load = Load::new();
    let home = Home::new("pieces");
    for _ in 0..3 {
        let server = Server::start(Stand { pieces: Some(25), ..Stand::default() });
        // No more than its queue of connections holds: Windows takes two
        // seconds to turn one away, and this is not about that.
        let scripts = sends(120);
        let output = run(&server.url, &[], &home, &scripts);
        assert_eq!(server.scripts(), scripts);
        check(&output, 0, &printed(&scripts), "");
    }
}

/// Not in the order of the lines: the first answer begins, the second one
/// comes whole, and then the rest of the first.
#[test]
fn an_answer_that_is_whole_first_is_printed_first() {
    let home = Home::new("whole-first");
    let scripts = sends(2);
    for held in [false, true] {
        for gap in [0, 50, 200, 2000].map(Duration::from_micros) {
            for _ in 0..3 {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                let url = format!("http://{}", listener.local_addr().unwrap());
                let server = thread::spawn(move || {
                    let mut asked = Vec::new();
                    while asked.len() < 2 {
                        let (mut stream, _) = listener.accept().unwrap();
                        stream.set_nodelay(true).unwrap();
                        if let Some(script) = script(&mut stream).unwrap() {
                            asked.push((stream, script));
                        }
                    }
                    let [(first, a), (second, b)] = &mut asked[..] else { unreachable!() };
                    let answer = |held, script: &str| {
                        let (head, body) = reply(held, script);
                        (head + &body).into_bytes()
                    };
                    let (a, b) = (answer(held, a), answer(false, b));
                    first.write_all(&a[..20]).unwrap();
                    thread::sleep(Duration::from_millis(100));
                    second.write_all(&b).unwrap();
                    if !gap.is_zero() {
                        thread::sleep(gap);
                    }
                    first.write_all(&a[20..]).unwrap();
                });
                let output = run(&url, &[], &home, &scripts);
                server.join().unwrap();
                let said = String::from_utf8_lossy(&output.stdout).into_owned();
                let (code, stdout, stderr) = if held { (75, "Send 1;\n", HELD) } else { (0, "Send 1;\nSend 0;\n", "") };
                assert_eq!(said, stdout, "423: {held}, {gap:?} between them");
                check(&output, code, stdout, stderr);
            }
        }
    }
}

#[test]
fn a_423_does_not_overtake_the_answers_before_it() {
    let _load = Load::new();
    let home = Home::new("held");
    for (delay, times) in [(0, 10), (1, 4), (5, 2), (20, 1)] {
        for _ in 0..times {
            let server = Server::start(Stand { delay: Duration::from_millis(delay), held: Some(50), ..Stand::default() });
            let scripts = sends(100);
            let output = run(&server.url, &[], &home, &scripts);
            // What was on its way when it ended may still have arrived.
            let got = server.scripts();
            assert_eq!(got, scripts[..got.len()], "sent, with {delay} ms");
            check(&output, 75, &printed(&scripts[..50]), HELD);
        }
    }
}

#[cfg(unix)]
#[test]
fn no_line_is_left_out_under_a_hard_limit_of_open_files() {
    let home = Home::new("limit");
    let server = Server::start(Stand::default());
    let scripts = sends(400);
    let output = run(&server.url, &["sh", "-c", "ulimit -n 40 && exec \"$@\"", "sh"], &home, &scripts);
    assert_eq!(server.scripts(), scripts);
    check(&output, 0, &printed(&scripts), "");
}

/// A pipe whose ends are both non-blocking, as node makes them: (read, write).
#[cfg(unix)]
fn non_blocking_pipe() -> (std::fs::File, std::fs::File) {
    use std::os::fd::FromRawFd;
    let mut ends = [0; 2];
    // SAFETY: pipe fills two descriptors, which the files then own.
    unsafe {
        assert_eq!(libc::pipe(ends.as_mut_ptr()), 0);
        for end in ends {
            // Not for the other children of this process.
            assert_eq!(libc::fcntl(end, libc::F_SETFD, libc::FD_CLOEXEC), 0);
            assert_eq!(libc::fcntl(end, libc::F_SETFL, libc::O_NONBLOCK), 0);
        }
        (std::fs::File::from_raw_fd(ends[0]), std::fs::File::from_raw_fd(ends[1]))
    }
}

#[cfg(unix)]
#[test]
fn standard_input_and_output_that_do_not_block() {
    let home = Home::new("non-blocking");
    // More than a pipe holds, and a reader that is late.
    let server = Server::start(Stand { times: 1000, ..Stand::default() });
    let (stdin, mut lines) = non_blocking_pipe();
    let (mut out, stdout) = non_blocking_pipe();
    // The `Command` holds the child's ends: it goes before they are read.
    let child = ahk_repl(&server.url, &[], &home.0).stdin(stdin).stdout(stdout).spawn().unwrap();
    let scripts = sends(60);
    for part in scripts.chunks(20) {
        // Empty for a while each time, the first time from the start.
        thread::sleep(Duration::from_millis(200));
        lines.write_all((part.join("\n") + "\n").as_bytes()).unwrap();
    }
    drop(lines);
    thread::sleep(Duration::from_millis(500));
    let (mut printed, mut buffer) = (Vec::new(), [0_u8; 65536]);
    loop {
        match out.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => printed.extend_from_slice(&buffer[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(1)),
            Err(err) => panic!("{err}"),
        }
    }
    let output = Output { stdout: printed, ..child.wait_with_output().unwrap() };
    assert_eq!(server.scripts(), scripts);
    let expected: String = scripts.iter().map(|script| script.repeat(1000) + "\n").collect();
    check(&output, 0, &expected, "");
}
