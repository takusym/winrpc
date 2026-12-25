//! The requests a ported command makes: `GET` and `POST` over plain
//! HTTP/1.1, as bun's `fetch` makes them for src/index.ts, with what it reads
//! of the answer.
//!
//! In two steps, because they are not alike. `connect` finds the server, and
//! hands back whenever there is anything about that it does not do as bun
//! does for certain: nothing has been sent, so the JavaScript can still do
//! it all. `ask` sends the request and reads the answer. After a GET, which
//! only reads, the caller may still hand back, and the server is asked
//! again; after a POST it may not. So `ask` says what went wrong (`Broken`),
//! and the caller of a POST reports it.
//!
//! `connect` takes an http URL whose host is
//!
//! - a canonical IPv4 address;
//! - `localhost`. bun 1.4.1 and later (oven-sh/bun#38818) try ::1 first and
//!   then 127.0.0.1 on every system, whatever the hosts file says. bun 1.4.0
//!   on Linux asks getaddrinfo with AI_ADDRCONFIG, for which glibc counts no
//!   loopback address: on a machine whose only IPv6 address is ::1 it goes to
//!   127.0.0.1 alone, and elsewhere to ::1 first. All of them reach
//!   127.0.0.1 when nothing listens on ::1, and that is what is taken on
//!   Linux: ::1 is tried, and only when it refuses 127.0.0.1 is asked; when
//!   it accepts, the connection is dropped unused and the JavaScript goes
//!   where its bun goes. (`winrpc serve` listens on 0.0.0.0, so not on ::1.)
//!   On macOS and Windows ::1 is asked when it accepts. The hosts file has to
//!   be one that a system comes with (see `localhost`).
//!
//! It goes back for https, a proxy in the environment (the caller's
//! `Machine::proxy_set`), any other host, and a connection that fails or
//! takes more than 30 s: bun names that in words of its own, which changed
//! between its versions.
//!
//! `ask` does not follow a redirect, does not decompress (it asks for
//! nothing but sends no Accept-Encoding, so a server that keeps to HTTP
//! sends none), and takes for an answer only what bun certainly reads the
//! same: `Broken::Odd` is
//!
//! - a status line other than `HTTP/1.x <3 digits> <reason>`, a 101, a 3xx
//!   or a status beyond 599, a control character in the reason phrase;
//! - a header line that is not `name: value` or has a control character, a
//!   Content-Encoding other than `identity`, a Transfer-Encoding other than
//!   `chunked`, a Content-Length that is not a number or two that differ, a
//!   chunk size that is not plain hex.
//!
//! What a server or a proxy may say otherwise and bun reads, this reads too
//! (the `an odd answer: …` cases): no reason phrase, 1xx answers before the
//! one that counts, bytes beyond ASCII, lines of the head that end in LF
//! alone, a Transfer-Encoding beside a Content-Length (which then does not
//! count), chunk extensions, trailers, and an answer that ends after its
//! last chunk.
//!
//! No answer at all is certain too: a connection closed before one is
//! `Broken::Closed` (bun: ECONNRESET), and five minutes without a byte
//! `Broken::TimedOut` (bun: code 23), as measured with bun 1.4.0, 1.4.5 and
//! 1.5.0.

use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream};
use std::time::Duration;

use crate::url::Url;
use crate::HandBack;

pub struct Response {
    pub status: u16,
    /// `res.statusText`: the reason phrase as sent.
    pub reason: String,
    /// Every header line, in order: the name in lower case, the value
    /// without the spaces and tabs around it, as `res.headers` holds them.
    pub headers: Vec<(String, String)>,
    /// What came after the head. A body that broke off is told apart from no
    /// answer: the TypeScript has read the head by then, and acts on it.
    pub body: Result<Vec<u8>, Broken>,
}

/// What became of a request that was sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Broken {
    /// Closed before any answer.
    Closed,
    /// Nothing came for as long as bun waits.
    TimedOut,
    /// The head of an answer, and then not all of its body.
    CutShort,
    /// An answer this reader does not take for what bun reads; what it is.
    Odd(&'static str),
}

/// How long a connection may take.
pub const CONNECT: Duration = Duration::from_secs(30);
/// How long bun's fetch waits for the next byte.
pub const IDLE: Duration = Duration::from_secs(300);
const MAX_HEAD: usize = 64 * 1024;

/// The hosts file, `None` where there is none.
fn hosts_file() -> Result<Option<String>, HandBack> {
    let path = if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").ok_or(HandBack)?;
        std::path::Path::new(&root).join("System32").join("drivers").join("etc").join("hosts")
    } else {
        std::path::PathBuf::from("/etc/hosts")
    };
    match std::fs::read(&path) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| HandBack),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(HandBack),
    }
}

/// Whether the hosts file says of `localhost` what the system's own does:
/// on Linux 127.0.0.1, with or without ::1; on macOS both; on Windows
/// nothing (its resolver answers for localhost itself).
fn localhost(hosts: &Option<String>) -> bool {
    let mut named: Vec<&str> = Vec::new();
    for line in hosts.as_deref().unwrap_or("").lines() {
        let line = line.split('#').next().unwrap_or("");
        let mut words = line.split_ascii_whitespace();
        let Some(address) = words.next() else { continue };
        if words.any(|name| name.eq_ignore_ascii_case("localhost")) && !named.contains(&address) {
            named.push(address);
        }
    }
    if cfg!(windows) {
        return named.is_empty();
    }
    let both = named.len() == 2 && named.contains(&"127.0.0.1") && named.contains(&"::1");
    both || (cfg!(target_os = "linux") && named == ["127.0.0.1"])
}

fn open(ip: IpAddr, port: u16) -> std::io::Result<TcpStream> {
    TcpStream::connect_timeout(&SocketAddr::new(ip, port), CONNECT)
}

/// A connection to the server the URL names, or the hand-back.
pub fn connect(url: &Url) -> Result<TcpStream, HandBack> {
    if url.scheme != "http" {
        return Err(HandBack);
    }
    let port = url.port_or_default();
    let ip = if url.host == "localhost" {
        if !localhost(&hosts_file()?) {
            return Err(HandBack);
        }
        match open(IpAddr::V6(Ipv6Addr::LOCALHOST), port) {
            Ok(_) if cfg!(target_os = "linux") => return Err(HandBack),
            Ok(stream) => return Ok(stream),
            Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => return Err(HandBack),
            Err(_) => IpAddr::V4(Ipv4Addr::LOCALHOST),
        }
    } else {
        IpAddr::V4(url.host.parse::<Ipv4Addr>().map_err(|_| HandBack)?)
    };
    open(ip, port).map_err(|_| HandBack)
}

/// Sends one request on a new connection and reads its answer. `body` is
/// what a POST carries, a GET has none.
pub fn ask(stream: &mut TcpStream, url: &Url, target: &str, headers: &[(&str, String)], body: Option<&str>) -> Result<Response, Broken> {
    send(stream, url, target, headers, body);
    receive(stream)
}

pub fn send(stream: &mut TcpStream, url: &Url, target: &str, headers: &[(&str, String)], body: Option<&str>) {
    let host = match url.port {
        Some(port) => format!("{}:{port}", url.host),
        None => url.host.clone(),
    };
    let method = if body.is_some() { "POST" } else { "GET" };
    let mut request = format!("{method} {target} HTTP/1.1\r\nHost: {host}\r\n");
    for (name, value) in headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("Accept: */*\r\nConnection: close\r\n");
    if let Some(body) = body {
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    request.push_str(body.unwrap_or(""));
    let _ = stream.set_write_timeout(Some(IDLE));
    // A server may answer and close before it has read all of a request: what
    // it said, or that it said nothing, shows when the answer is read.
    let _ = stream.write_all(request.as_bytes());
}

pub fn receive(stream: &mut TcpStream) -> Result<Response, Broken> {
    let _ = stream.set_read_timeout(Some(IDLE));
    read_response(stream)
}

/// An answer as far as it has come. A stream that would block is asked again
/// later (`read`), from where this got to.
#[derive(Default)]
pub struct Answer {
    buffer: Vec<u8>,
    at: usize,
    ended: bool,
    /// Whether the head, or something of it, has begun after the 1xx answers.
    begun: bool,
    head: Option<Head>,
    /// The chunks so far.
    body: Vec<u8>,
}

impl Answer {
    /// Reads on, up to the end of the answer or until `stream` would block:
    /// `Broken::TimedOut`, after which this can be called again.
    pub fn read(&mut self, stream: &mut dyn Read) -> Result<Response, Broken> {
        let mut reader = Reader { stream, got: self };
        let head = match reader.got.head.take() {
            Some(head) => head,
            None => match read_head(&mut reader) {
                Ok(head) => head,
                Err(Broken::TimedOut) => {
                    // The head is short: it is read from its start again.
                    (self.at, self.begun) = (0, false);
                    return Err(Broken::TimedOut);
                }
                Err(Broken::CutShort) => return Err(Broken::Odd("an answer that breaks off in its headers")),
                Err(broken) => return Err(broken),
            },
        };
        match read_body(&mut reader, &head) {
            Err(Broken::TimedOut) => {
                self.head = Some(head);
                Err(Broken::TimedOut)
            }
            body => Ok(head.with(body)),
        }
    }

    /// What there is once nothing more is waited for.
    pub fn give_up(self) -> Result<Response, Broken> {
        self.head.map(|head| head.with(Err(Broken::TimedOut))).ok_or(Broken::TimedOut)
    }
}

struct Reader<'a> {
    stream: &'a mut dyn Read,
    got: &'a mut Answer,
}

impl Reader<'_> {
    /// Reads more; false at the end of the stream.
    fn fill(&mut self) -> Result<bool, Broken> {
        if self.got.ended {
            return Ok(false);
        }
        let mut chunk = [0u8; 16 * 1024];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    self.got.ended = true;
                    return Ok(false);
                }
                Ok(n) => {
                    self.got.buffer.extend_from_slice(&chunk[..n]);
                    return Ok(true);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) if matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => return Err(Broken::TimedOut),
                // Reset: closed, as far as bun tells.
                Err(_) => {
                    self.got.ended = true;
                    return Ok(false);
                }
            }
        }
    }

    /// The next `n` bytes.
    fn take(&mut self, n: usize) -> Result<Vec<u8>, Broken> {
        while self.got.buffer.len() - self.got.at < n {
            if !self.fill()? {
                return Err(Broken::CutShort);
            }
        }
        let out = self.got.buffer[self.got.at..self.got.at + n].to_vec();
        self.got.at += n;
        Ok(out)
    }

    /// The next line, without its CRLF: of the chunks.
    fn line(&mut self) -> Result<Vec<u8>, Broken> {
        self.up_to(b"\r\n")
    }

    /// The next line of the head, without its CRLF or LF.
    fn head_line(&mut self) -> Result<Vec<u8>, Broken> {
        let mut line = self.up_to(b"\n")?;
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        Ok(line)
    }

    /// Everything before the next `end`, which is passed over.
    fn up_to(&mut self, end: &[u8]) -> Result<Vec<u8>, Broken> {
        loop {
            if let Some(at) = self.got.buffer[self.got.at..].windows(end.len()).position(|w| w == end) {
                let out = self.got.buffer[self.got.at..self.got.at + at].to_vec();
                self.got.at += at + end.len();
                return Ok(out);
            }
            if self.got.buffer.len() - self.got.at > MAX_HEAD {
                return Err(Broken::Odd("a line of more than 64 KiB"));
            }
            if !self.fill()? {
                return Err(if self.got.at == self.got.buffer.len() && !self.got.begun { Broken::Closed } else { Broken::CutShort });
            }
        }
    }

    fn rest(&mut self) -> Result<Vec<u8>, Broken> {
        while self.fill()? {}
        let out = self.got.buffer[self.got.at..].to_vec();
        self.got.at = self.got.buffer.len();
        Ok(out)
    }
}

/// Without control characters; what is beyond ASCII may stand there.
fn printable(bytes: &[u8]) -> bool {
    bytes.iter().all(|&b| (b >= 0x20 && b != 0x7f) || b == b'\t')
}

fn token_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)
}

pub fn read_response(stream: &mut dyn Read) -> Result<Response, Broken> {
    let mut answer = Answer::default();
    match answer.read(stream) {
        Err(Broken::TimedOut) => answer.give_up(),
        read => read,
    }
}

struct Head {
    status: u16,
    reason: String,
    headers: Vec<(String, String)>,
    length: Option<usize>,
    chunked: bool,
}

impl Head {
    fn with(self, body: Result<Vec<u8>, Broken>) -> Response {
        Response { status: self.status, reason: self.reason, headers: self.headers, body }
    }
}

/// The status, and the reason phrase as `res.statusText` has it.
fn status_line(line: &[u8]) -> Option<(u16, String)> {
    let rest = line.strip_prefix(b"HTTP/1.")?;
    let [b'0'..=b'9', b' ', code @ ..] = rest else { return None };
    let (code, reason) = code.split_at_checked(3)?;
    if !code.iter().all(u8::is_ascii_digit) || !(reason.is_empty() || reason[0] == b' ') || !printable(reason) {
        return None;
    }
    let code = std::str::from_utf8(code).ok()?.parse().ok()?;
    Some((code, String::from_utf8_lossy(reason).trim_start_matches(' ').to_string()))
}

const HEADER: Broken = Broken::Odd("one of its headers");

/// The next header line, `None` at the empty line after the last one.
fn header(reader: &mut Reader<'_>) -> Result<Option<(String, String)>, Broken> {
    let line = reader.head_line()?;
    if line.is_empty() {
        return Ok(None);
    }
    if !printable(&line) {
        return Err(HEADER);
    }
    let colon = line.iter().position(|&b| b == b':').ok_or(HEADER)?;
    let (name, value) = (&line[..colon], &line[colon + 1..]);
    if name.is_empty() || !name.iter().all(|&b| token_byte(b)) {
        return Err(HEADER);
    }
    let value = String::from_utf8_lossy(value);
    Ok(Some((String::from_utf8_lossy(name).to_ascii_lowercase(), value.trim_matches([' ', '\t']).to_string())))
}

fn read_head(reader: &mut Reader<'_>) -> Result<Head, Broken> {
    const STATUS: Broken = Broken::Odd("its status line");
    let (status, reason) = loop {
        let line = reader.head_line()?;
        reader.got.begun = true;
        let (status, reason) = status_line(&line).ok_or(STATUS)?;
        match status {
            200..=299 | 400..=599 => break (status, reason),
            300..=399 => return Err(Broken::Odd("a redirect")),
            100 | 102..=199 => {
                while header(reader)?.is_some() {}
                reader.got.begun = false;
            }
            _ => return Err(STATUS),
        }
    };
    let mut length: Option<usize> = None;
    let mut chunked = false;
    let mut transfer_encoding = false;
    let mut headers = Vec::new();
    while let Some((name, value)) = header(reader)? {
        match name.as_str() {
            "content-length" => {
                if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) || value.len() > 15 {
                    return Err(HEADER);
                }
                let n = value.parse().map_err(|_| HEADER)?;
                if length.is_some_and(|given| given != n) {
                    return Err(HEADER);
                }
                length = Some(n);
            }
            "transfer-encoding" => {
                if transfer_encoding || !value.eq_ignore_ascii_case("chunked") {
                    return Err(HEADER);
                }
                transfer_encoding = true;
                chunked = true;
            }
            "content-encoding" if !value.is_empty() && !value.eq_ignore_ascii_case("identity") => return Err(Broken::Odd("a Content-Encoding")),
            _ => {}
        }
        headers.push((name, value));
    }
    // bun reads no body for these; one that comes all the same is odd.
    if (status == 204 || status == 205) && (length.is_some_and(|n| n > 0) || chunked) {
        return Err(HEADER);
    }
    Ok(Head { status, reason, headers, length, chunked })
}

fn read_body(reader: &mut Reader<'_>, head: &Head) -> Result<Vec<u8>, Broken> {
    if head.status == 204 || head.status == 205 {
        Ok(Vec::new())
    } else if head.chunked {
        loop {
            let start = reader.got.at;
            match chunk(reader) {
                Ok(Some(chunk)) => reader.got.body.extend(chunk),
                Ok(None) => return Ok(std::mem::take(&mut reader.got.body)),
                Err(broken) => {
                    reader.got.at = start;
                    return Err(broken);
                }
            }
        }
    } else if let Some(n) = head.length {
        reader.take(n)
    } else {
        reader.rest()
    }
}

/// The next chunk, `None` at the last one: whatever follows that (trailers,
/// an empty line, nothing) says nothing that is used.
fn chunk(reader: &mut Reader<'_>) -> Result<Option<Vec<u8>>, Broken> {
    const CHUNK: Broken = Broken::Odd("its chunks");
    let line = reader.line()?;
    let (size, extension) = line.split_at(line.iter().position(|&b| b == b';').unwrap_or(line.len()));
    if size.is_empty() || size.len() > 16 || !size.iter().all(u8::is_ascii_hexdigit) || !printable(extension) {
        return Err(CHUNK);
    }
    let size = usize::from_str_radix(std::str::from_utf8(size).map_err(|_| CHUNK)?, 16).map_err(|_| CHUNK)?;
    if size == 0 {
        return Ok(None);
    }
    let chunk = reader.take(size)?;
    if !reader.line()?.is_empty() {
        return Err(CHUNK);
    }
    Ok(Some(chunk))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hosts_file_a_system_comes_with() {
        let plain = |text: &str| localhost(&Some(text.to_string()));
        let linux = "127.0.0.1\tlocalhost\n::1\tlocalhost ip6-localhost ip6-loopback\n";
        let macos = "##\n# localhost is used to configure the loopback interface\n127.0.0.1\tlocalhost\n255.255.255.255\tbroadcasthost\n::1             localhost\n";
        let windows = "# localhost name resolution is handled within DNS itself.\n#\t127.0.0.1       localhost\n#\t::1             localhost\n127.0.0.1 webcode.localhost\n";
        let on = |systems: &[&str]| systems.contains(&std::env::consts::OS);
        assert_eq!(plain(linux), on(&["linux", "macos"]));
        assert_eq!(plain(macos), on(&["linux", "macos"]));
        assert_eq!(plain("127.0.0.1 localhost # x\n"), on(&["linux"]));
        assert_eq!(plain(windows), on(&["windows"]));
        assert_eq!(localhost(&None), on(&["windows"]));
        for text in ["127.0.1.1 localhost\n127.0.0.1 localhost\n", "::1 localhost\n", "127.0.0.1 localhost\n::1 localhost\nfe80::1%lo0 localhost\n", "10.0.0.1 LocalHost\n"] {
            assert!(!plain(text), "{text:?}");
        }
    }

    #[test]
    fn what_broke() {
        let broken = |raw: &str| read_response(&mut raw.as_bytes()).err();
        assert_eq!(broken(""), Some(Broken::Closed));
        assert_eq!(broken("HTTP/1.1 302 Found\r\nLocation: /x\r\n\r\n"), Some(Broken::Odd("a redirect")));
        assert!(matches!(broken("HTTP/1.1 200 OK\r\nA: b"), Some(Broken::Odd(_))));
        let cut = read_response(&mut &b"HTTP/1.1 423 Locked\r\nContent-Length: 5\r\n\r\nab"[..]).unwrap();
        assert_eq!((cut.status, cut.body), (423, Err(Broken::CutShort)));
    }

    fn read(raw: &str) -> Result<(u16, String, String), Broken> {
        let mut bytes = raw.as_bytes();
        let r = read_response(&mut bytes)?;
        Ok((r.status, r.reason, String::from_utf8(r.body?).unwrap()))
    }

    /// Gives `1` bytes at a time, and would block before each.
    struct Trickle<'a>(&'a [u8], usize, bool);
    impl Read for Trickle<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            self.2 = !self.2;
            if self.2 {
                return Err(ErrorKind::WouldBlock.into());
            }
            let n = self.1.min(self.0.len()).min(into.len());
            into[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn an_answer_in_pieces_is_the_answer_in_one() {
        for raw in [
            "HTTP/1.1 200 OK\r\nA: b\r\nContent-Length: 5\r\n\r\nabcde",
            "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x\r\nabc\r\n2\r\nde\r\n0\r\n\r\n",
            "HTTP/1.1 200 OK\n\nabcde",
            "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabcde",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nab",
            "HTTP/1.1 100 Continue\r\n\r\n",
            "HTTP/1.1 200 OK\r\nA",
            "",
        ] {
            let whole = read_response(&mut raw.as_bytes());
            for size in [1, 2, 3, 7, 1000] {
                let (mut answer, mut stream) = (Answer::default(), Trickle(raw.as_bytes(), size, false));
                let read = loop {
                    match answer.read(&mut stream) {
                        Err(Broken::TimedOut) => continue,
                        read => break read,
                    }
                };
                let of = |read: &Result<Response, Broken>| read.as_ref().map(|r| (r.status, r.headers.clone(), r.body.clone())).map_err(|broken| *broken);
                assert_eq!(of(&read), of(&whole), "{raw:?} by {size}");
            }
        }
        // Nothing more comes: with its head, and before that.
        let given_up = |raw: &str| {
            let (mut answer, mut stream) = (Answer::default(), Trickle(raw.as_bytes(), 1000, false));
            assert_eq!((answer.read(&mut stream).err(), answer.read(&mut stream).err()), (Some(Broken::TimedOut), Some(Broken::TimedOut)));
            answer.give_up().map(|r| (r.status, r.body))
        };
        assert_eq!(given_up("HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nab"), Ok((200, Err(Broken::TimedOut))));
        assert_eq!(given_up("HTTP/1.1 200 OK\r\n"), Err(Broken::TimedOut));
    }

    #[test]
    fn plain_answers() {
        assert_eq!(read("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}"), Ok((200, "OK".into(), "{}".into())));
        assert_eq!(read("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}extra"), Ok((200, "OK".into(), "{}".into())));
        assert_eq!(read("HTTP/1.1 410 Gone Away\r\ncontent-type: text/plain\r\n\r\nbye"), Ok((410, "Gone Away".into(), "bye".into())));
        assert_eq!(read("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n"), Ok((200, "OK".into(), "{\"a\":1}".into())));
        assert_eq!(read("HTTP/1.0 204 No Content\r\n\r\n"), Ok((204, "No Content".into(), "".into())));
    }

    #[test]
    fn odd_answers_that_bun_reads() {
        let of = |head: &str| read(&format!("{head}\r\nContent-Length: 2\r\n\r\n{{}}")).map(|(status, reason, _)| (status, reason));
        for (head, status, reason) in [
            ("HTTP/1.1 200", 200, ""), ("HTTP/1.1 500 ", 500, ""), ("HTTP/1.1 500  Two  Sp ", 500, "Two  Sp "), ("HTTP/1.2 200 OK", 200, "OK"), ("HTTP/1.1 400 \u{e9}\tx", 400, "\u{e9}\tx"),
            ("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early\r\nA: b\r\n\r\nHTTP/1.1 200 OK", 200, "OK"), ("HTTP/1.1 200 OK\nX: \u{e9}", 200, "OK"),
            ("HTTP/1.1 200 OK\r\nContent-Length: 02", 200, "OK"), ("HTTP/1.1 200 OK\r\nContent-Encoding: Identity\r\nContent-Encoding:", 200, "OK"),
        ] {
            assert_eq!(of(head), Ok((status, reason.to_string())), "{head:?}");
        }
        let chunked = |rest: &str| read(&format!("HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n{rest}")).map(|(_, _, body)| body);
        for rest in ["\r\n3;a=\"b c\"\r\nabc\r\n0;z\r\n\r\n", "\r\n3\r\nabc\r\n0\r\nX: 1\r\n\r\n", "\r\n3\r\nabc\r\n0\r\n", "Content-Length: 99\r\n\r\n00000000003\r\nabc\r\n0\r\n\r\n"] {
            assert_eq!(chunked(rest), Ok("abc".into()), "{rest:?}");
        }
        assert_eq!(read("HTTP/1.1 100 Continue\r\n\r\n"), Err(Broken::Closed));
    }

    #[test]
    fn the_headers() {
        let mut bytes = &b"HTTP/1.1 200 OK\r\nX-Winrpc-Version: \t0.2.0 \r\nx-winrpc-protocol:1\r\nX-Winrpc-Version:\r\nContent-Length: 2\r\n\r\n{}"[..];
        let headers = read_response(&mut bytes).map(|r| r.headers).unwrap();
        let expected = [("x-winrpc-version", "0.2.0"), ("x-winrpc-protocol", "1"), ("x-winrpc-version", ""), ("content-length", "2")];
        assert_eq!(headers, expected.map(|(n, v)| (n.to_string(), v.to_string())));
    }

    #[test]
    fn what_goes_back() {
        for raw in [
            "", "HTTP/1.1 200 OK\r\n", "HTTP/2 200 OK\r\n\r\n", "HTTP/1.1 200OK\r\n\r\n", "HTTP/1.1 20\r\n\r\n", "HTTP/1.1  200 OK\r\n\r\n", "\r\nHTTP/1.1 200 OK\r\n\r\n",
            "HTTP/1.1 200 a\u{1}b\r\n\r\n", "HTTP/1.1 200 a\rb\r\n\r\n", "HTTP/1.1 200 OK\r\nA: b\u{7f}\r\n\r\n", "HTTP/1.1 200 OK\r\nA: b\rc\r\n\r\n", "HTTP/1.1 302 Found\r\nLocation: /x\r\n\r\n",
            "HTTP/1.1 101 Switching\r\n\r\n", "HTTP/1.1 600 Odd\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\n", "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nab",
            "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab", "HTTP/1.1 200 OK\r\nContent-Encoding: identity\r\nContent-Encoding: br\r\n\r\n", "HTTP/1.1 200 OK\r\nBad Header: x\r\n\r\n", "HTTP/1.1 200 OK\r\n folded\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n", "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3 \r\nabc\r\n0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0", "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabcd\r\n0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\nabc\r\n0\r\n\r\n", "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 101 Switching\r\n\r\n",
            "HTTP/1.1 100 Continue\r\nno header\r\n\r\nHTTP/1.1 200 OK\r\n\r\n",
        ] {
            assert!(read(raw).is_err(), "{raw:?}");
        }
    }
}
