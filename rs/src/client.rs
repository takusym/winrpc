//! The client side of src/index.ts: `resolveClient`, `postJson` (`winrpc
//! lock` and `lock acquire|renew|release`) and `ahkRepl`.
//!
//! `lock show` only reads: whatever is not certain, before its GET or after,
//! goes back to the JavaScript, which then asks again.
//!
//! The others change something, so a hand-back after the request would do it
//! twice. All that can go back is decided before (`Ready::check`, and the
//! connection of `http::connect`): a proxy, a header fetch would change, a
//! server that is not there, colours that are not known, standard output or
//! error without room for a short answer. Then the request is sent, and this
//! client is the one that reports, in the TypeScript's words for
//!
//! - every answer `lock show` reads for certain;
//! - a connection closed without an answer, and five minutes without one.
//!
//! What a server of winrpc never answers (a redirect, a compressed or broken
//! body, a reply that is hardly HTTP) has no words the two could share: bun
//! follows, unpacks or throws, and its report of an error is a code frame of
//! this package's source. There this client says what it got, that the
//! request may have been carried out, and that WINRPC_NO_NATIVE=1 leaves it
//! to the JavaScript, and exits with 1 (`unread`).
//!
//! `ahk-repl` runs here when neither standard input nor standard output is a
//! terminal (there it is a prompt with line editing, the JavaScript's). As in the TypeScript every
//! line is sent as soon as it is read, without waiting for the answer to the
//! one before, and the answers are printed in the order they arrive: one
//! thread waits for all of them at once, in the order the system says they
//! are ready (epoll, kqueue, and a completion port on Windows, as bun does).
//! bun has at most 256 requests under way at a time, and so has this, or as
//! many as the system gives it sockets for: a line then waits for an answer
//! to an earlier one, and none is left out (`Sender`).

use std::collections::{BTreeMap, VecDeque};
use std::io::{IsTerminal, Read};
use std::net::{SocketAddr, TcpStream};
use std::sync::mpsc::{channel, sync_channel, Receiver, TryRecvError};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

use mio::{Events, Interest, Poll, Registry, Token, Waker};

use crate::args::{Action, AhkRepl, Lock};
use crate::http::{self, Broken, Response};
use crate::js;
use crate::json::{self, Fail, Json};
use crate::machine::Machine;
use crate::peer;
use crate::redact;
use crate::room::{self, Kind, Stream, Write};
use crate::url::{self, Url};
use crate::{js_fallback, Answer, HandBack};

/// What the TypeScript prints, as it prints it: `console.log` and
/// `console.error` through the redaction of src/redact.ts, and
/// `process.stderr.write` as it is.
pub struct Out<'a> {
    machine: &'a Machine,
    secrets: Vec<String>,
    answer: Answer,
}

impl<'a> Out<'a> {
    pub fn new(machine: &'a Machine) -> Result<Out<'a>, HandBack> {
        Ok(Out { machine, secrets: redact::known(&machine.env)?, answer: Answer::default() })
    }

    fn push(&mut self, stream: Stream, kind: Kind, bytes: Vec<u8>) {
        self.answer.writes.push(Write { stream, kind, bytes });
    }

    /// `console.log(text)`
    pub fn log(&mut self, text: &str) {
        let line = format!("{}\n", redact::redact(text, &self.secrets));
        self.push(Stream::Out, Kind::Console, line.into_bytes());
    }

    /// `console.error(text)`, in the colour bun gives it.
    pub fn error(&mut self, text: &str) -> Result<(), HandBack> {
        let text = redact::redact(text, &self.secrets);
        let line = if self.machine.red()? { format!("\x1b[0m\x1b[31m{text}\x1b[0m\n") } else { format!("{text}\n") };
        self.push(Stream::Err, Kind::Console, line.into_bytes());
        Ok(())
    }

    /// `console.error()`: bun writes the line end of a call without arguments
    /// to standard output, and without colour.
    pub fn error_nothing(&mut self) {
        self.push(Stream::Out, Kind::Console, b"\n".to_vec());
    }

    /// `process.stderr.write(text)`, which the TypeScript follows with
    /// `process.exit`.
    fn write_stderr(&mut self, text: &str) {
        self.push(Stream::Err, Kind::Raw, text.as_bytes().to_vec());
    }

    pub fn exit(mut self, code: i32) -> Answer {
        self.answer.code = code;
        self.answer
    }

    /// `console.error(text); process.exit(code)`
    fn fail(mut self, text: &str, code: i32) -> Result<Answer, HandBack> {
        self.error(text)?;
        Ok(self.exit(code))
    }
}

struct Client {
    url: Url,
    headers: Vec<(&'static str, String)>,
    /// This client's version, as rs/src/peer.rs gives it.
    own: Option<String>,
}

/// `resolveClient(target, lease)`: the client, or the answer of a refusal.
fn resolve<'a>(target: Option<&str>, lease: Option<&str>, out: Out<'a>) -> Result<Result<(Client, Out<'a>), Answer>, HandBack> {
    let env = &out.machine.env;
    let raw = match target {
        Some(target) => Some(target.to_string()),
        None => env.get("WINRPC_URL"),
    };
    let Some(raw) = raw.filter(|raw| !raw.is_empty()) else {
        return out.fail("error: provide <url> / --url or set WINRPC_URL", 2).map(Err);
    };
    let url = match url::parse(&raw) {
        Ok(url) => url,
        Err(url::Parsed::Invalid) => return out.fail(&format!("error: invalid URL: {}", redact::redact_url(&raw)), 2).map(Err),
        Err(url::Parsed::Unsure) => return Err(HandBack),
    };
    let token = if url.username.is_empty() { env.truthy("WINRPC_TOKEN") } else { Some(url.username.clone()) };
    let mut headers = Vec::new();
    if let Some(token) = token {
        headers.push(("authorization", format!("Bearer {token}")));
    }
    let lease = match lease {
        Some(lease) => Some(lease.to_string()),
        None => env.truthy("WINRPC_LEASE"),
    };
    if let Some(lease) = lease.filter(|lease| !lease.is_empty()) {
        headers.push(("x-winrpc-lease", lease));
    }
    let own = peer::own_version(&js_fallback::package_root().ok_or(HandBack)?)?;
    headers.extend(peer::client_headers(own.as_deref()));
    Ok(Ok((Client { url, headers, own }, out)))
}

pub fn lock(args: &Lock, machine: &Machine) -> Result<Answer, HandBack> {
    let out = Out::new(machine)?;
    let (client, out) = match resolve(args.url.as_deref(), None, out)? {
        Ok(resolved) => resolved,
        Err(answer) => return Ok(answer),
    };
    // `Number(seconds) * 1000`, left out where it is undefined.
    let milliseconds = |name: &str, seconds: Option<f64>| seconds.map(|seconds| (name.to_string(), json::finite(seconds * 1000.0)));
    let string = |name: &str, value: &str| (name.to_string(), json::stringify_str(value));
    match args.action {
        Action::Show => ask(&client, "/lock", None, out),
        Action::Acquire => {
            let Some(owner) = args.owner.as_deref().filter(|owner| !owner.is_empty()) else {
                return out.fail("error: lock acquire needs --owner", 2);
            };
            let mut members = vec![string("owner", owner)];
            members.extend(args.label.as_deref().map(|label| string("label", label)));
            members.extend(milliseconds("ttl_ms", args.ttl));
            members.extend(milliseconds("wait_ms", args.wait));
            ask(&client, "/lock/acquire", Some(object(&members)), out)
        }
        Action::Renew | Action::Release => {
            let lease = args.lease.clone().or_else(|| machine.env.get("WINRPC_LEASE"));
            let Some(lease) = lease.filter(|lease| !lease.is_empty()) else {
                return out.fail(&format!("error: lock {} needs the lease id (argument or $WINRPC_LEASE)", args.action.name()), 2);
            };
            let mut members = vec![string("lease", &lease)];
            if args.action == Action::Renew {
                members.extend(milliseconds("ttl_ms", args.ttl));
            }
            ask(&client, &format!("/lock/{}", args.action.name()), Some(object(&members)), out)
        }
    }
}

/// `JSON.stringify` of an object whose values are JSON already.
fn object(members: &[(String, String)]) -> String {
    let members: Vec<String> = members.iter().map(|(name, value)| format!("{}:{value}", json::stringify_str(name))).collect();
    format!("{{{}}}", members.join(","))
}

/// A header value bun's `fetch` sends as it is: printable ASCII, no space at
/// either end (`fetch` would trim it), nothing it would refuse.
fn plain_header(value: &str) -> bool {
    value.bytes().all(|b| (0x20..0x7f).contains(&b)) && !value.starts_with(' ') && !value.ends_with(' ')
}

/// `c.base`: the URL without user and password, and without a last `/`.
fn base(url: &Url) -> String {
    let shown = url.without_credentials();
    shown.strip_suffix('/').map(str::to_string).unwrap_or(shown)
}

/// `${base}${path}` without scheme and host.
fn target(client: &Client, path: &str) -> String {
    format!("{}{path}", client.url.path.strip_suffix('/').unwrap_or(&client.url.path))
}

/// What a request that must not be made twice needs to be known beforehand:
/// everything after it that would hand back.
fn check(client: &Client, machine: &Machine) -> Result<(), HandBack> {
    if machine.proxy_set() || !client.headers.iter().all(|(_, value)| plain_header(value)) {
        return Err(HandBack);
    }
    Ok(())
}

/// The room for a short answer on both streams: more than a winrpc server
/// answers a lock request with. Of a longer one bun may lose the end where
/// nobody reads in time (rs/src/room.rs); this client writes all of it.
fn room_for_a_short_answer() -> Result<(), HandBack> {
    let short = |stream| Write { stream, kind: Kind::Console, bytes: vec![b' '; 4096] };
    room::certain(&[short(Stream::Out), short(Stream::Err)]).then_some(()).ok_or(HandBack)
}

/// `postJson(c, path, body)`
fn ask(client: &Client, path: &str, body: Option<String>, mut out: Out<'_>) -> Result<Answer, HandBack> {
    check(client, out.machine)?;
    // Whatever the answer: a failure goes through console.error.
    let changes = body.is_some();
    let mut headers = client.headers.clone();
    if changes {
        out.machine.red()?;
        room_for_a_short_answer()?;
        headers.push(("content-type", "application/json".into()));
    }
    let mut stream = http::connect(&client.url)?;
    if changes {
        out.answer.sent = true;
        js_fallback::commit();
    }
    let response = match http::ask(&mut stream, &client.url, &target(client, path), &headers, body.as_deref()) {
        Ok(response) => response,
        Err(broken) => {
            // `e?.code` of what fetch throws.
            let code = match broken {
                Broken::Closed => "ECONNRESET",
                Broken::TimedOut => "23",
                Broken::CutShort | Broken::Odd(_) if !changes => return Err(HandBack),
                Broken::CutShort => return unread(out, path, "an answer that breaks off", None),
                Broken::Odd(what) => return unread(out, path, what, None),
            };
            return out.fail(&format!("error: cannot reach winrpc at {} ({path}): {code}", base(&client.url)), 1);
        }
    };
    // `notePeer(c, res)`, before anything else is printed.
    if let Some(notice) = notice(client, &response) {
        out.error(&notice)?;
    }
    let bytes = match response.body {
        Ok(bytes) => bytes,
        Err(_) if !changes => return Err(HandBack),
        Err(Broken::Odd(what)) => return unread(out, path, what, None),
        Err(_) => return unread(out, path, "an answer that breaks off", None),
    };
    let text = decode(&bytes);
    // `let data = {}; try { data = JSON.parse(txt) } catch {}`. Of a 423 only
    // text is written, of anything else JSON.
    let parsed = if response.status == 423 { json::parse_to_write(&text) } else { json::parse_keeping_halves(&text) };
    let data = match parsed {
        Ok(value) => value,
        Err(Fail::Invalid) => Json::Obj(Vec::new()),
        Err(Fail::Unsure) if !changes => return Err(HandBack),
        Err(Fail::Unsure) => return unread(out, path, "an answer beyond its JSON reader", Some(&text)),
    };
    if response.status == 423 {
        return match lease_held(&data) {
            Ok(line) => {
                out.write_stderr(&line);
                Ok(out.exit(EXIT_LEASE_HELD))
            }
            Err(_) if !changes => Err(HandBack),
            Err(_) => unread(out, path, "a 423 with values that are no text", Some(&text)),
        };
    }
    if !(200..300).contains(&response.status) {
        out.error(&format!("HTTP {} {} on {path}", response.status, response.reason))?;
        out.error(&text)?;
        return Ok(out.exit(1));
    }
    match json::stringify_js(&data) {
        Ok(shown) => out.log(&shown),
        Err(_) if !changes => return Err(HandBack),
        Err(_) => return unread(out, path, "an answer beyond its JSON reader", Some(&text)),
    }
    Ok(out.exit(0))
}

/// `res.text()`: UTF-8, without a byte order mark in front.
fn decode(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

fn notice(client: &Client, response: &Response) -> Option<String> {
    peer::notice(&base(&client.url), &peer::peer_of(&response.headers), client.own.as_deref())
}

/// After a request that may have changed something: an answer this client
/// does not read as the JavaScript does (see the module's comment).
fn unread(mut out: Out<'_>, path: &str, what: &str, text: Option<&str>) -> Result<Answer, HandBack> {
    out.error(&format!(
        "error: winrpc sent the request ({path}) and got something its native client does not read: {what}. The server may have carried it out: `winrpc lock` shows the lock. WINRPC_NO_NATIVE=1 leaves requests to the JavaScript client."
    ))?;
    if let Some(text) = text {
        out.error(text)?;
    }
    Ok(out.exit(1))
}

const EXIT_LEASE_HELD: i32 = 75;

/// `printLeaseHeld(data)`
fn lease_held(data: &Json) -> Result<String, Fail> {
    let or_question = |value: Option<&Json>| match value {
        None | Some(Json::Null) => Ok("?".to_string()),
        Some(value) => value.to_js_string(),
    };
    let holder = or_question(data.get("holder"))?;
    let label = match data.get("label") {
        Some(label) if label.truthy()? => format!(" ({})", label.to_js_string()?),
        _ => String::new(),
    };
    let expires = or_question(data.get("expires_at"))?;
    Ok(format!("ui lease held by {holder}{label} until {expires}; retry after it, or pass --lease\n"))
}

// ─────────────────────────────── ahk-repl ───────────────────────────────

/// bun's fetch has this many requests under way at a time, and queues more.
const MAX_REQUESTS: usize = 256;

/// One answer, as the main thread prints it.
#[derive(Debug, Default, PartialEq)]
struct Said {
    /// `notePeer`, printed for the first answer that has one.
    notice: Option<String>,
    stdout: Option<String>,
    stderr: Option<String>,
    exit: Option<i32>,
}

pub fn ahk_repl(args: &AhkRepl, machine: &Machine) -> Result<Answer, HandBack> {
    let out = Out::new(machine)?;
    let (client, mut out) = match resolve(args.url.as_deref(), args.lease.as_deref(), out)? {
        Ok(resolved) => resolved,
        Err(answer) => return Ok(answer),
    };
    // Without a terminal as standard input `terminal:` is undefined, and
    // readline takes a terminal as standard output for one: it echoes.
    if std::io::stdin().is_terminal() || machine.stdout_tty || !stdin::readable() {
        return Err(HandBack);
    }
    check(&client, machine)?;
    machine.red()?;
    room_for_a_short_answer()?;
    stdin::more_descriptors();
    let (mut answers, tell) = Answers::new().map_err(|_| HandBack)?;
    // Whether the server is there, before a line is taken from standard input.
    let address = http::connect(&client.url)?.peer_addr().map_err(|_| HandBack)?;
    let client = Arc::new(client);
    let (reader, sender) = start(std::io::stdin(), Sender::new(client.clone(), address, &answers, tell).map_err(|_| HandBack)?)?;
    out.answer.sent = true;
    js_fallback::commit();

    // Until standard input has ended and every answer is in.
    let mut noted = false;
    let mut code = 0;
    while let Some(said) = answers.next(&client) {
        if let Some(notice) = said.notice.filter(|_| !noted) {
            noted = true;
            out.error(&notice)?;
            for write in out.answer.writes.drain(..) {
                let _ = room::print(Stream::Err, &write.bytes);
            }
        }
        // `process.stdout.write` and `process.stderr.write`: when the reader
        // has gone away the lines are sent all the same, and at the end bun
        // reports the first failed write (in a code frame of this package's
        // source) and exits with 1.
        for (stream, text) in [(Stream::Out, said.stdout), (Stream::Err, said.stderr)] {
            let Some(text) = text else { continue };
            if let (Err(err), 0) = (room::print(stream, text.as_bytes()), code) {
                code = 1;
                let _ = room::print(Stream::Err, format!("error: cannot write the output of ahk-repl: {err}\n").as_bytes());
            }
        }
        if let Some(code) = said.exit {
            return Ok(out.exit(code));
        }
    }
    // The reader has ended if the sender has, unless that was by a bug.
    let ended = match sender.join().and_then(|()| reader.join()) {
        Ok(Ok(())) => return Ok(out.exit(code)),
        Ok(Err(err)) => format!("cannot read standard input: {err}"),
        Err(_) => "winrpc stopped reading standard input: a bug in its native client. WINRPC_NO_NATIVE=1 leaves ahk-repl to the JavaScript client.".to_string(),
    };
    let _ = room::print(Stream::Err, format!("error: {ended}\n").as_bytes());
    Ok(out.exit(1))
}

type Threads = (thread::JoinHandle<std::io::Result<()>>, thread::JoinHandle<()>);

/// Starts the two threads beside the one that prints: one waits on standard
/// input, so an answer that ends the program does not wait for the next
/// line, and one sends, so that a connection that takes its time holds up no
/// answer. The one that reads comes last: without it nothing has been read.
fn start(mut input: impl Read + Send + 'static, mut sender: Sender) -> Result<Threads, HandBack> {
    // As many lines as bun can have under way wait here; it holds the others
    // in memory, this leaves them in the pipe.
    let (line, lines_read) = sync_channel::<(Instant, String)>(MAX_REQUESTS);
    let sender = thread::Builder::new()
        .spawn(move || lines_read.iter().for_each(|(read, script)| sender.send(read, &script)))
        .map_err(|_| HandBack)?;
    let reader = thread::Builder::new()
        .spawn(move || {
            lines(&mut input, &mut |script| {
                let _ = line.send((Instant::now(), script.to_string()));
            })
        })
        .map_err(|_| HandBack)?;
    Ok((reader, sender))
}

/// The requests under way.
struct Counts {
    under_way: usize,
    ended: u64,
    /// Since when each of the slots that are free has been.
    free: VecDeque<Instant>,
}

struct UnderWay {
    counts: Mutex<Counts>,
    one_ended: Condvar,
}

impl UnderWay {
    fn new() -> Arc<UnderWay> {
        let free = VecDeque::from([Instant::now(); MAX_REQUESTS]);
        Arc::new(UnderWay { counts: Mutex::new(Counts { under_way: 0, ended: 0, free }), one_ended: Condvar::new() })
    }

    fn counts(&self) -> MutexGuard<'_, Counts> {
        self.counts.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn wait<'a>(&self, counts: MutexGuard<'a, Counts>) -> MutexGuard<'a, Counts> {
        self.one_ended.wait(counts).unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// One more, once there are fewer than bun has at most, and since when
    /// there have been.
    fn begin(self: &Arc<Self>) -> (Slot, Instant) {
        let mut counts = self.counts();
        loop {
            if let Some(since) = counts.free.pop_front() {
                counts.under_way += 1;
                return (Slot(self.clone()), since);
            }
            counts = self.wait(counts);
        }
    }

    /// Waits until one has ended since `ended` was counted; false when the
    /// one that waits is the only one there is.
    fn another_ended(&self, ended: u64) -> bool {
        let mut counts = self.counts();
        while counts.ended == ended {
            if counts.under_way <= 1 {
                return false;
            }
            counts = self.wait(counts);
        }
        true
    }
}

/// One request under way, until this is dropped.
struct Slot(Arc<UnderWay>);

impl Drop for Slot {
    fn drop(&mut self) {
        let mut counts = self.0.counts();
        counts.under_way -= 1;
        counts.ended += 1;
        counts.free.push_back(Instant::now());
        drop(counts);
        self.0.one_ended.notify_all();
    }
}

/// What the sending thread tells the printing one.
enum Told {
    /// A line was sent; its answer is waited for under this number.
    Sent(Token, Request),
    /// A line that was not, or whose answer cannot be waited for.
    Failed(Said),
}

struct Request {
    // Closed before the slot is given back: the next may need its descriptor.
    stream: mio::net::TcpStream,
    _slot: Slot,
    answer: http::Answer,
    /// When something last came of the answer.
    heard: Instant,
}

/// What there is to do, in the order the system named it.
enum Ready {
    /// The sender has something to tell.
    Told,
    /// Something of this answer has come. This many of those right behind it
    /// may have come before it (`Answers::ask_again`).
    Read(Token, usize),
    /// This was read, and has its place here.
    Say(Said),
}

/// The side that waits for the answers.
struct Answers {
    poll: Poll,
    ready: VecDeque<Ready>,
    waker: Arc<Waker>,
    told: Receiver<Told>,
    /// What was sent and not answered, in the order it was sent.
    waiting: BTreeMap<Token, Request>,
    /// The first number the sender has not told of.
    unknown: usize,
    /// What there is to print, in this order.
    say: VecDeque<Said>,
    /// Standard input has ended and every line has been sent.
    all_sent: bool,
}

/// The `Token` of the waker; the lines have the numbers from 0.
const WAKE: Token = Token(usize::MAX);

impl Answers {
    /// With what the one `Sender` tells it by.
    fn new() -> std::io::Result<(Answers, mpsc::Sender<Told>)> {
        let poll = Poll::new()?;
        let waker = Arc::new(Waker::new(poll.registry(), WAKE)?);
        let (tell, told) = channel();
        Ok((Answers { poll, ready: VecDeque::new(), waker, told, waiting: BTreeMap::new(), unknown: 0, say: VecDeque::new(), all_sent: false }, tell))
    }

    /// The next answer, in the order they arrive; `None` after the last one.
    fn next(&mut self, client: &Client) -> Option<Said> {
        loop {
            if let Some(said) = self.say.pop_front() {
                return Some(said);
            }
            if self.all_sent && self.waiting.is_empty() && self.ready.is_empty() {
                return None;
            }
            self.wait(client);
        }
    }

    /// Waits until something arrives, and takes all that has.
    fn wait(&mut self, client: &Client) {
        let idle = self.waiting.values().map(|request| request.heard + http::IDLE).min();
        let left = idle.map(|at| at.saturating_duration_since(Instant::now()));
        let arrived = self.arrived(if self.ready.is_empty() { left } else { Some(Duration::ZERO) });
        self.ready.extend(arrived);
        // `read` may add to these: what is known is printed in between.
        while self.say.len() < MAX_REQUESTS {
            let Some(ready) = self.ready.pop_front() else { break };
            match ready {
                Ready::Told => while self.hear(false) {},
                Ready::Say(said) => self.say.push_back(said),
                Ready::Read(token, doubt) => {
                    // The sender tells of a line right after it has asked
                    // for this event.
                    while token.0 >= self.unknown && self.hear(true) {}
                    self.read(token, doubt, client);
                }
            }
        }
        if !self.ready.is_empty() {
            return;
        }
        let now = Instant::now();
        let silent: Vec<Token> = self.waiting.iter().filter(|(_, request)| request.heard + http::IDLE <= now).map(|(&token, _)| token).collect();
        for token in silent {
            if let Some(request) = self.forget(token) {
                self.say.push_back(reply(client, request.answer.give_up()));
            }
        }
    }

    /// What has become ready, in the order the system says it did.
    fn arrived(&mut self, wait: Option<Duration>) -> Vec<Ready> {
        let mut events = Events::with_capacity(2 * MAX_REQUESTS);
        // The one error there is besides an interruption is a poll that is
        // not one.
        match self.poll.poll(&mut events, wait) {
            Err(err) if err.kind() != std::io::ErrorKind::Interrupted => panic!("cannot wait for answers: {err}"),
            _ => {}
        }
        events.iter().map(|event| if event.token() == WAKE { Ready::Told } else { Ready::Read(event.token(), 0) }).collect()
    }

    /// Takes the next word of the sender, if there is one (or there will be).
    fn hear(&mut self, wait: bool) -> bool {
        let told = if wait { self.told.recv().map_err(|_| TryRecvError::Disconnected) } else { self.told.try_recv() };
        match told {
            Ok(Told::Sent(token, request)) => {
                self.unknown = token.0 + 1;
                self.waiting.insert(token, request);
            }
            Ok(Told::Failed(said)) => self.say.push_back(said),
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => {
                self.all_sent = true;
                return false;
            }
        }
        true
    }

    /// Reads what there is of one answer, and has it said when that is all.
    fn read(&mut self, token: Token, doubt: usize, client: &Client) {
        if cfg!(windows) {
            // What is here by now came before anything the read does not find.
            let arrived = self.arrived(Some(Duration::ZERO));
            self.ready.extend(arrived);
        }
        match self.read_on(token) {
            Some(read) => {
                let said = reply(client, read);
                // One that ends the program does not pass those in doubt:
                // they would be lost.
                let behind = if said.exit.is_some() { doubt } else { 0 };
                self.ready.insert(behind, Ready::Say(said));
            }
            None if cfg!(windows) => self.ask_again(token),
            None => {}
        }
    }

    /// Asks for the rest of an answer. epoll and kqueue name it by themselves
    /// when it comes; on Windows the system has to be asked, which `mio` does
    /// at the next poll, and a later answer that came in between would be
    /// named first. So that is done at once. If the rest was already there,
    /// nobody can tell whether the answers named before it came before it:
    /// the one that began first goes first then, as from a server that runs
    /// one script at a time.
    fn ask_again(&mut self, token: Token) {
        // Twice: the first poll may only take back what was asked before.
        let mut arrived = self.arrived(Some(Duration::ZERO));
        arrived.extend(self.arrived(Some(Duration::ZERO)));
        if let Some(at) = arrived.iter().position(|ready| matches!(ready, Ready::Read(of, _) if *of == token)) {
            arrived.remove(at);
            arrived.insert(0, Ready::Read(token, at));
        }
        self.ready.extend(arrived);
    }

    fn read_on(&mut self, token: Token) -> Option<Result<Response, Broken>> {
        let request = self.waiting.get_mut(&token)?;
        request.heard = Instant::now();
        match request.answer.read(&mut request.stream) {
            Err(Broken::TimedOut) => None,
            read => {
                self.forget(token);
                Some(read)
            }
        }
    }

    fn forget(&mut self, token: Token) -> Option<Request> {
        let mut request = self.waiting.remove(&token)?;
        let _ = self.poll.registry().deregister(&mut request.stream);
        Some(request)
    }
}

/// Whether the system had no socket left for this process (or at all).
fn no_socket_left(err: &std::io::Error) -> bool {
    #[cfg(unix)]
    const CODES: [i32; 3] = [libc::EMFILE, libc::ENFILE, libc::ENOBUFS];
    // WSAEMFILE, WSAENOBUFS
    #[cfg(windows)]
    const CODES: [i32; 2] = [10024, 10055];
    err.raw_os_error().is_some_and(|code| CODES.contains(&code))
}

/// Whether nothing is wrong but that there are too many at once: no socket
/// left here, or no room in the server's queue of connections, which macOS
/// and Windows say as if nobody listened (Linux says nothing, and the system
/// asks again). When a request before it has ended there may be.
fn too_many(err: &std::io::Error) -> bool {
    no_socket_left(err) || (!cfg!(target_os = "linux") && err.kind() == std::io::ErrorKind::ConnectionRefused)
}

/// Sends the lines in their order, each on a connection of its own that is
/// opened once the one before has been. No line is left out for want of a
/// socket or of room at the server (`too_many`): it waits until a request
/// before it has ended. (bun raises its limit of open files too; where the
/// limit stays low, it reports the lines it has no socket for as failed, and
/// so it does with those a server has no room for.)
///
/// bun opens the connections side by side, so where the server cannot be
/// reached all the lines it has under way fail at once. `Patience` has them
/// fail together here too, though they are tried in turn.
struct Sender {
    client: Arc<Client>,
    headers: Vec<(&'static str, String)>,
    address: SocketAddr,
    under_way: Arc<UnderWay>,
    patience: Patience,
    registry: Registry,
    next: usize,
    // Dropped before the waker is told, for which see `Drop`.
    tell: Option<mpsc::Sender<Told>>,
    waker: Arc<Waker>,
}

/// The end of the lines, or of this thread.
impl Drop for Sender {
    fn drop(&mut self) {
        self.tell = None;
        let _ = self.waker.wake();
    }
}

impl Sender {
    fn new(client: Arc<Client>, address: SocketAddr, answers: &Answers, tell: mpsc::Sender<Told>) -> std::io::Result<Sender> {
        let mut headers = client.headers.clone();
        headers.push(("content-type", "text/plain".into()));
        let (registry, waker) = (answers.poll.registry().try_clone()?, answers.waker.clone());
        Ok(Sender { client, headers, address, under_way: UnderWay::new(), patience: Patience::new(http::CONNECT), registry, next: 0, tell: Some(tell), waker })
    }

    fn send(&mut self, read: Instant, script: &str) {
        let (slot, free) = self.under_way.begin();
        let told = match self.connect(read.max(free)) {
            Ok(mut stream) => {
                http::send(&mut stream, &self.client.url, &target(&self.client, "/ahk-eval"), &self.headers, Some(script));
                self.wait_for(stream, slot)
            }
            Err(err) => Told::Failed(not_connected(&err)),
        };
        if let Some(tell) = &self.tell {
            let _ = tell.send(told);
        }
        let _ = self.waker.wake();
    }

    /// A connection for a line that bun would have opened one for at `from`.
    fn connect(&mut self, from: Instant) -> std::io::Result<TcpStream> {
        loop {
            let ended = self.under_way.counts().ended;
            let limit = self.patience.left(from, Instant::now())?;
            let begun = Instant::now();
            match TcpStream::connect_timeout(&self.address, limit) {
                Err(err) if too_many(&err) && self.under_way.another_ended(ended) => self.patience.renew(),
                Ok(stream) => {
                    self.patience.renew();
                    return Ok(stream);
                }
                Err(err) => {
                    self.patience.failed(&err, begun, Instant::now());
                    return Err(err);
                }
            }
        }
    }

    fn wait_for(&mut self, stream: TcpStream, slot: Slot) -> Told {
        let token = Token(self.next);
        self.next += 1;
        let waiting = stream.set_nonblocking(true).and_then(|()| {
            let mut stream = mio::net::TcpStream::from_std(stream);
            self.registry.register(&mut stream, token, Interest::READABLE)?;
            Ok(stream)
        });
        match waiting {
            Ok(stream) => Told::Sent(token, Request { stream, _slot: slot, answer: http::Answer::default(), heard: Instant::now() }),
            Err(err) => Told::Failed(failed_to_read(&format!("an answer it cannot wait for ({err})"), None)),
        }
    }
}

/// How long the server is given to take a connection: `http::CONNECT` from
/// when bun would have asked for it, which is when the line was read and
/// there was a slot for it, or from when the lines before it last got on (a
/// connection was made, or a request ended that it had to wait for).
struct Patience {
    limit: Duration,
    since: Instant,
    /// When the last attempt failed and how, if it took longer than
    /// `AT_ONCE`.
    down: Option<(Instant, std::io::ErrorKind, Option<i32>)>,
}

/// A connection refused as fast as this is simply asked for again.
const AT_ONCE: Duration = Duration::from_millis(100);

impl Patience {
    fn new(limit: Duration) -> Patience {
        Patience { limit, since: Instant::now(), down: None }
    }

    fn renew(&mut self) {
        *self = Patience::new(self.limit);
    }

    /// How long a line of `from` may still take, or how it has failed.
    fn left(&self, from: Instant, now: Instant) -> std::io::Result<Duration> {
        let from = from.max(self.since);
        // Unless an attempt has just failed, every line gets one.
        let Some((until, kind, code)) = self.down else { return Ok(self.limit) };
        // Not a time-out, which every line has for itself: no route, no such
        // machine, refused after several attempts of the system's with no
        // request under way. bun would have been trying this line at the
        // same time.
        if kind != std::io::ErrorKind::TimedOut && from <= until {
            return Err(code.map_or_else(|| kind.into(), std::io::Error::from_raw_os_error));
        }
        let left = self.limit.saturating_sub(now.saturating_duration_since(from));
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        Ok(left)
    }

    fn failed(&mut self, err: &std::io::Error, begun: Instant, now: Instant) {
        self.down = (now - begun > AT_ONCE).then(|| (now, err.kind(), err.raw_os_error()));
    }
}

#[cfg(unix)]
mod stdin {
    /// Whether standard input can be read at all. A directory, or a file
    /// open for writing only, cannot: what bun makes of those (an error
    /// report, or waiting for ever) is left to it.
    pub fn readable() -> bool {
        // SAFETY: plain queries of the descriptor, `stat` is a local.
        unsafe {
            let flags = libc::fcntl(0, libc::F_GETFL);
            let mut stat: libc::stat = std::mem::zeroed();
            flags != -1 && flags & libc::O_ACCMODE != libc::O_WRONLY && libc::fstat(0, &mut stat) == 0 && stat.st_mode & libc::S_IFMT != libc::S_IFDIR
        }
    }

    /// Waits until a non-blocking standard input has something, or has ended.
    pub fn wait() -> std::io::Result<()> {
        crate::room::wait_for(0, libc::POLLIN)
    }

    /// Raises the limit of open files, as bun does, to more than
    /// `MAX_REQUESTS` need or as far as it goes (256 is common on macOS).
    pub fn more_descriptors() {
        const ENOUGH: libc::rlim_t = 1024;
        // SAFETY: both calls take a pointer to a local.
        unsafe {
            let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) == 0 && limit.rlim_cur < ENOUGH {
                limit.rlim_cur = ENOUGH.min(limit.rlim_max);
                libc::setrlimit(libc::RLIMIT_NOFILE, &limit);
            }
        }
    }
}

#[cfg(not(unix))]
mod stdin {
    pub fn readable() -> bool {
        true
    }

    /// No read of standard input says so here; not to spin if one did.
    pub fn wait() -> std::io::Result<()> {
        std::thread::sleep(std::time::Duration::from_millis(10));
        Ok(())
    }

    /// Windows has no such limit for sockets.
    pub fn more_descriptors() {}
}

/// The lines of `input` as node's readline cuts them (\n, \r\n, \r, U+2028
/// and U+2029; the last one without an end too), each `line.trim()`, but for
/// the empty ones, which `ahk-repl` skips. Each as soon as its end is read.
/// When reading fails, a line without its end is not taken.
fn lines(input: &mut dyn Read, take: &mut dyn FnMut(&str)) -> std::io::Result<()> {
    let mut line: Vec<u8> = Vec::new();
    let mut end = |line: &mut Vec<u8>| {
        let text = String::from_utf8_lossy(line);
        let script = js::trim(&text);
        if !script.is_empty() {
            take(script);
        }
        line.clear();
    };
    let mut buffer = [0_u8; 16384];
    loop {
        let n = match input.read(&mut buffer) {
            Ok(n) => n,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            // Non-blocking: whoever else has it open may have made it so.
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                stdin::wait()?;
                continue;
            }
            Err(err) => return Err(err),
        };
        if n == 0 {
            end(&mut line);
            return Ok(());
        }
        for &byte in &buffer[..n] {
            line.push(byte);
            if byte == b'\n' || byte == b'\r' {
                line.pop();
                end(&mut line);
            } else if line.ends_with("\u{2028}".as_bytes()) || line.ends_with("\u{2029}".as_bytes()) {
                line.truncate(line.len() - 3);
                end(&mut line);
            }
        }
    }
}

/// What bun 1.4.5 and 1.5.0 say of a connection that was not made. (1.4.0
/// says it without the code in front.)
fn not_connected(err: &std::io::Error) -> Said {
    use std::io::ErrorKind::{ConnectionRefused, HostUnreachable, NetworkUnreachable, TimedOut};
    const UNABLE: &str = "Unable to connect. Is the computer able to access the url?";
    match err.kind() {
        ConnectionRefused => failed(&format!("ECONNREFUSED: {UNABLE}")),
        TimedOut => failed(&format!("ETIMEDOUT: {UNABLE}")),
        HostUnreachable => failed(&format!("EHOSTUNREACH: {UNABLE}")),
        NetworkUnreachable => failed("ENETUNREACH: Was there a typo in the url or port?"),
        _ => failed(&format!("cannot connect: {err}")),
    }
}

/// What is said of the answer to one line.
fn reply(client: &Client, read: Result<Response, Broken>) -> Said {
    match read {
        Ok(response) => {
            let notice = notice(client, &response);
            Said { notice, ..said(&response) }
        }
        // Likewise: 1.4.0 has no `ECONNRESET: ` in front.
        Err(Broken::Closed) => failed("ECONNRESET: The socket connection was closed unexpectedly. For more information, pass `verbose: true` in the second argument to fetch()"),
        Err(Broken::TimedOut) => failed("The operation timed out."),
        Err(Broken::CutShort) => failed_to_read("an answer that breaks off", None),
        Err(Broken::Odd(what)) => failed_to_read(what, None),
    }
}

/// ``process.stderr.write(`[request failed] ${message}\n`)``
fn failed(message: &str) -> Said {
    Said { stderr: Some(format!("[request failed] {message}\n")), ..Said::default() }
}

/// See `unread`: an answer the two clients could not read alike.
fn failed_to_read(what: &str, text: Option<&str>) -> Said {
    let mut said = failed(&format!("winrpc's native client does not read this: {what}. The line may have run. WINRPC_NO_NATIVE=1 leaves ahk-repl to the JavaScript client."));
    if let (Some(stderr), Some(text)) = (&mut said.stderr, text) {
        stderr.push_str(text);
        stderr.push('\n');
    }
    said
}

/// What `ahkRepl` prints of an answer.
fn said(response: &Response) -> Said {
    // `await res.json().catch(async () => ({ stderr: await res.text() }))`:
    // the body has been read by then, and `text()` throws.
    const USED: &str = "Body already used";
    let bytes = match &response.body {
        Ok(bytes) => bytes,
        Err(Broken::Odd(what)) => return failed_to_read(what, None),
        Err(_) => return failed(USED),
    };
    let text = decode(bytes);
    let data = match json::parse_to_write(&text) {
        Ok(data) => data,
        // Answers without a body by their status: `json()` throws, and
        // `text()` is empty. (bun 1.4.5 and 1.5.0; in 1.4.0 `json()` is null
        // here as well. A winrpc server gives no such answer.)
        _ if matches!(response.status, 204 | 205) => return Said::default(),
        // A body that is there and empty is null to bun.
        Err(Fail::Invalid) if bytes.is_empty() => Json::Null,
        Err(Fail::Invalid) => return failed(USED),
        Err(Fail::Unsure) => return failed_to_read("an answer beyond its JSON reader", Some(&text)),
    };
    if response.status == 423 {
        return match lease_held(&data) {
            Ok(line) => Said { stderr: Some(line), exit: Some(EXIT_LEASE_HELD), ..Said::default() },
            Err(_) => failed_to_read("a 423 with values that are no text", Some(&text)),
        };
    }
    if data == Json::Null {
        return failed("null is not an object (evaluating 'data.stdout')");
    }
    let mut said = Said::default();
    let mut stderr = String::new();
    for name in ["stdout", "stderr"] {
        let line = match data.get(name) {
            Some(Json::Str(text)) if !text.is_empty() => format!("{text}{}", if text.ends_with('\n') { "" } else { "\n" }),
            Some(value) if value.get("endsWith").is_some() => return Said { stdout: said.stdout, ..failed_to_read("an output that is an object", Some(&text)) },
            Some(value) if value.truthy().unwrap_or(true) => {
                let at = format!("data.{name}.endsWith");
                stderr.push_str(&format!("[request failed] {at} is not a function. (In '{at}(`\n`)', '{at}' is undefined)\n"));
                said.stderr = Some(stderr);
                return said;
            }
            _ => continue,
        };
        match name {
            "stdout" => said.stdout = Some(line),
            _ => stderr.push_str(&line),
        }
    }
    if data.get("ok") == Some(&Json::Bool(false)) && stderr.is_empty() {
        let code = match data.get("exitCode") {
            None | Some(Json::Null) => Ok("?".to_string()),
            Some(code) => code.to_js_string(),
        };
        match code {
            Ok(code) => stderr.push_str(&format!("[exit {code}]\n")),
            Err(_) => return Said { stdout: said.stdout, ..failed_to_read("an exit code that is no text", Some(&text)) },
        }
    }
    said.stderr = Some(stderr).filter(|text| !text.is_empty());
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(text: &str) -> Result<String, Fail> {
        lease_held(&json::parse_js(text).unwrap_or(Json::Obj(Vec::new())))
    }

    #[test]
    fn the_base_url() {
        for (raw, shown) in [("http://tok@127.0.0.1:12371/", "http://127.0.0.1:12371"), ("HTTP://LOCALHOST:80/a/b/", "http://localhost/a/b"), ("http://h/x", "http://h/x")] {
            assert_eq!(base(&url::parse(raw).unwrap()), shown, "{raw}");
        }
    }

    #[test]
    fn the_lease_held_line() {
        let tail = "; retry after it, or pass --lease\n";
        assert_eq!(held(r#"{"holder":"flow-a","label":"x","expires_at":"2026-01-01T00:00:00.000Z"}"#), Ok(format!("ui lease held by flow-a (x) until 2026-01-01T00:00:00.000Z{tail}")));
        assert_eq!(held("{}"), Ok(format!("ui lease held by ? until ?{tail}")));
        assert_eq!(held("not json"), Ok(format!("ui lease held by ? until ?{tail}")));
        assert_eq!(held("[1]"), Ok(format!("ui lease held by ? until ?{tail}")));
        assert_eq!(held(r#"{"holder":null,"label":"","expires_at":0}"#), Ok(format!("ui lease held by ? until 0{tail}")));
        assert_eq!(held(r#"{"holder":{},"label":[],"expires_at":[1,[2]]}"#), Ok(format!("ui lease held by [object Object] () until 1,2{tail}")));
        assert_eq!(held(r#"{"holder":{"toString":"x"}}"#), Err(Fail::Unsure));
    }

    #[test]
    fn the_lines_of_a_pipe() {
        /// Gives a few bytes at a time.
        struct Slow<'a>(&'a [u8], usize);
        impl Read for Slow<'_> {
            fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
                let n = self.1.min(self.0.len()).min(into.len());
                into[..n].copy_from_slice(&self.0[..n]);
                self.0 = &self.0[n..];
                Ok(n)
            }
        }
        let input = "\u{feff} a b \r\n\n\t\nc\rd\u{2028}é\u{2029}\u{a0}x\u{85}\n".as_bytes();
        let input = [input, b"\xffy\xe2\x80\nlast"].concat();
        for size in [1, 2, 3, 7, 1000] {
            let mut found = Vec::new();
            lines(&mut Slow(&input, size), &mut |line| found.push(line.to_string())).unwrap();
            assert_eq!(found, ["a b", "c", "d", "é", "x\u{85}", "\u{fffd}y\u{fffd}", "last"], "{size}");
        }
    }

    /// 30 s for each line from when bun would have begun with it, so for all
    /// the lines of a batch together, and other failures shared.
    #[test]
    fn how_long_a_line_may_take() {
        use std::io::ErrorKind::{ConnectionRefused, HostUnreachable, TimedOut};
        let patience = Patience::new(Duration::from_secs(30));
        let at = |seconds: f64| patience.since + Duration::from_secs_f64(seconds);
        let left = |patience: &Patience, from: f64, now: f64| patience.left(at(from), at(now)).map(|left| left.as_secs_f64().round()).map_err(|err| err.kind());
        let failed = |kind: std::io::ErrorKind, begun: f64, now: f64| {
            let mut after = Patience { ..patience };
            after.failed(&kind.into(), at(begun), at(now));
            after
        };
        assert_eq!(left(&patience, 0.0, 0.0), Ok(30.0));
        // Nothing has failed: however long it had to wait for its turn.
        assert_eq!(left(&patience, 0.0, 99.0), Ok(30.0));
        let timed_out = failed(TimedOut, 0.0, 30.0);
        assert_eq!([0.0, 20.0, 31.0].map(|from| left(&timed_out, from, 31.0)), [Err(TimedOut), Ok(19.0), Ok(30.0)]);
        // The lines before it were getting on until `since`.
        let early = patience.since - Duration::from_secs(9);
        assert_eq!(timed_out.left(early, at(20.0)).unwrap(), Duration::from_secs(10));
        let no_such_host = failed(HostUnreachable, 0.0, 3.0);
        assert_eq!([0.0, 2.0, 3.5].map(|from| left(&no_such_host, from, 4.0)), [Err(HostUnreachable), Err(HostUnreachable), Ok(30.0)]);
        assert_eq!(left(&failed(ConnectionRefused, 0.0, 0.01), 0.0, 0.02), Ok(30.0));
    }

    /// A server whose queue of connections is full, as Linux has it: no
    /// answer to a connection, as from a host that has gone to sleep.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_server_that_goes_away_fails_the_lines_together() {
        use std::os::fd::AsRawFd;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // SAFETY: the descriptor is the listener's.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
        let address = listener.local_addr().unwrap();
        let mut queue = Vec::new();
        while let Ok(stream) = TcpStream::connect_timeout(&address, Duration::from_millis(300)) {
            queue.push(stream);
        }
        let client = Arc::new(Client { url: url::parse(&format!("http://{address}")).unwrap(), headers: Vec::new(), own: None });
        let (mut answers, tell) = Answers::new().unwrap();
        let mut sender = Sender::new(client.clone(), address, &answers, tell).unwrap();
        sender.patience = Patience::new(Duration::from_millis(500));
        let begun = Instant::now();
        // 256 and then the rest, as many as bun has under way.
        let lines: Vec<u8> = (0..300).flat_map(|n| format!("Send {n};\n").into_bytes()).collect();
        let (reader, sender) = start(std::io::Cursor::new(lines), sender).unwrap_or_else(|_| panic!("handed back"));
        let mut said = Vec::new();
        while let Some(one) = answers.next(&client) {
            said.push(one.stderr);
        }
        sender.join().unwrap();
        reader.join().unwrap().unwrap();
        assert_eq!(said, vec![Some("[request failed] ETIMEDOUT: Unable to connect. Is the computer able to access the url?\n".to_string()); 300]);
        // Not 300 times half a second.
        assert!(begun.elapsed() < Duration::from_secs(15), "{:?}", begun.elapsed());
    }

    #[test]
    fn standard_input_that_cannot_be_read() {
        /// Two lines, half of a third, and then an error.
        struct Fails(bool);
        impl Read for Fails {
            fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
                if std::mem::replace(&mut self.0, true) {
                    return Err(std::io::Error::other("no more"));
                }
                into[..10].copy_from_slice(b"a;\nb;\ncut;");
                Ok(10)
            }
        }
        let mut found = Vec::new();
        let ended = lines(&mut Fails(false), &mut |line| found.push(line.to_string()));
        assert_eq!((ended.unwrap_err().to_string().as_str(), found), ("no more", vec!["a;".to_string(), "b;".to_string()]));
    }

    #[test]
    fn what_an_answer_says() {
        let of = |status: u16, body: &str| said(&Response { status, reason: "x".into(), headers: Vec::new(), body: Ok(body.as_bytes().to_vec()) });
        let says = |stdout: Option<&str>, stderr: Option<&str>| Said { stdout: stdout.map(String::from), stderr: stderr.map(String::from), ..Said::default() };
        assert_eq!(of(200, r#"{"ok":true,"stdout":"a","stderr":"b\n"}"#), says(Some("a\n"), Some("b\n")));
        assert_eq!(of(200, r#"{"ok":false,"stdout":"","exitCode":2}"#), says(None, Some("[exit 2]\n")));
        assert_eq!(of(200, r#"{"ok":false,"stdout":"\ud800"}"#), says(Some("\u{fffd}\n"), Some("[exit ?]\n")));
        assert_eq!(of(500, "oops"), says(None, Some("[request failed] Body already used\n")));
        assert_eq!(of(200, "[1]"), says(None, None));
        assert_eq!(of(423, "{}").exit, Some(75));
    }
}
