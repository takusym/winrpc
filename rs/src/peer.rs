//! Versions between a winrpc server and its clients, as src/peer.ts has
//! them: what the client sends of itself (`clientHeaders`), what a server's
//! answer says of it (`peerOf`), and the notice of a server older than this
//! client or on another protocol (`serverNotice`), in the same words.
//!
//! The version is the one in the package.json of the package the binary
//! belongs to, as the JavaScript reads it, so that both give the same
//! (the release workflow stamps the binary and package.json alike). A
//! checkout's has `+checkout` added, and is never called older.

use std::cmp::Ordering;
use std::path::Path;

use crate::json::{self, Fail, Json};
use crate::HandBack;

/// `PROTOCOL`
pub const PROTOCOL: u32 = 1;
pub const VERSION_HEADER: &str = "x-winrpc-version";
pub const PROTOCOL_HEADER: &str = "x-winrpc-protocol";

const CHECKOUT: &str = "+checkout";

/// `plainVersion`: `^[0-9A-Za-z.+-]{1,64}$`.
fn plain(version: &str) -> bool {
    (1..=64).contains(&version.len()) && version.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'-'))
}

/// `ownVersion()` for the package at `root`: `versionAt(root)` (the
/// `version` of its package.json, through `JSON.parse`), `+checkout` added
/// when `root` is not inside a node_modules. `HandBack` where `JSON.parse`
/// would not be imitated for sure.
pub fn own_version(root: &Path) -> Result<Option<String>, HandBack> {
    let Ok(bytes) = std::fs::read(root.join("package.json")) else { return Ok(None) };
    // readFileSync(…, "utf8") puts U+FFFD for what is not UTF-8: not imitated.
    let text = String::from_utf8(bytes).map_err(|_| HandBack)?;
    let version = match json::parse_js(&text) {
        Ok(value) => match value.get("version") {
            Some(Json::Str(version)) if plain(version) => version.clone(),
            _ => return Ok(None),
        },
        Err(Fail::Invalid) => return Ok(None),
        Err(Fail::Unsure) => return Err(HandBack),
    };
    Ok(Some(if installed_copy(root) { version } else { format!("{version}{CHECKOUT}") }))
}

/// `installedCopy(root)` of updates.mjs: inside some node_modules.
fn installed_copy(root: &Path) -> bool {
    let real = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    real.to_string_lossy().replace('\\', "/").to_ascii_lowercase().contains("/node_modules/")
}

/// `clientHeaders(own)`
pub fn client_headers(own: Option<&str>) -> Vec<(&'static str, String)> {
    let mut headers = Vec::new();
    if let Some(own) = own {
        headers.push((VERSION_HEADER, own.to_string()));
    }
    headers.push((PROTOCOL_HEADER, PROTOCOL.to_string()));
    headers
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub version: Option<String>,
    pub protocol: Option<u32>,
}

/// `peerOf(res.headers)`, from the header lines as http.rs reads them (names
/// in lower case, values trimmed). fetch joins a header given more than once
/// with `, `, which is never plain: such a header says nothing.
pub fn peer_of(headers: &[(String, String)]) -> Peer {
    let one = |name: &str| {
        let mut values = headers.iter().filter(|(n, _)| n == name).map(|(_, value)| value.as_str());
        match (values.next(), values.next()) {
            (Some(value), None) => Some(value),
            _ => None,
        }
    };
    let protocol = one(PROTOCOL_HEADER).filter(|p| (1..=9).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    Peer { version: one(VERSION_HEADER).filter(|v| plain(v)).map(str::to_string), protocol: protocol.and_then(|p| p.parse().ok()) }
}

fn from_checkout(version: Option<&str>) -> bool {
    version.is_some_and(|version| version.ends_with(CHECKOUT))
}

/// `isOlder(peer, own)`
pub fn is_older(peer: Option<&str>, own: Option<&str>) -> bool {
    match (peer, own) {
        (Some(peer), Some(own)) => !from_checkout(Some(peer)) && compare_versions(peer, own) == Ordering::Less,
        _ => false,
    }
}

fn speaks(protocol: u32, version: Option<&str>) -> String {
    match version {
        Some(version) => format!("protocol {protocol} (winrpc {version})"),
        None => format!("protocol {protocol}"),
    }
}

/// `serverNotice(url, server, own)`
pub fn notice(url: &str, server: &Peer, own: Option<&str>) -> Option<String> {
    let version = server.version.as_deref();
    if let Some(protocol) = server.protocol.filter(|&protocol| protocol != PROTOCOL) {
        let both = format!("The winrpc server at {url} speaks {}; this client speaks {}.", speaks(protocol, version), speaks(PROTOCOL, own));
        if protocol < PROTOCOL {
            let how = if from_checkout(version) { "pull its checkout" } else { "`winrpc upgrade` on that machine" };
            return Some(format!("{both} Update the server: {how}, then restart `winrpc serve`."));
        }
        let how = if from_checkout(own) { "pull this checkout" } else { "`winrpc upgrade` here" };
        return Some(format!("{both} Update this client: {how}."));
    }
    if is_older(version, own) {
        let (version, own) = (version.unwrap_or_default(), own.unwrap_or_default());
        return Some(format!(
            "The winrpc server at {url} runs winrpc {version}, older than this client ({own}). Update the server: `winrpc upgrade` on that machine, then restart `winrpc serve`."
        ));
    }
    None
}

// ─── versions, as updates.mjs compares them (and rs/src/update_check.rs) ──

struct Version<'v> {
    core: Vec<&'v str>,
    pre: Vec<&'v str>,
}

/// `1.2.3`, `v1.2.3`, `1.2.3-beta.4`, `1.2.3+build`; None for anything else.
fn parse_version(v: &str) -> Option<Version<'_>> {
    let ident = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = match v.split_once('+') {
        Some((head, build)) if ident(build) => head,
        Some(_) => return None,
        None => v,
    };
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) if ident(pre) => (core, Some(pre)),
        Some(_) => return None,
        None => (v, None),
    };
    let core: Vec<&str> = core.split('.').collect();
    if core.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    Some(Version { core, pre: pre.map(|p| p.split('.').collect()).unwrap_or_default() })
}

fn compare_digits(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// `compareVersions(a, b)`: Greater when `a` is newer, Equal when they are
/// equal or either cannot be read.
fn compare_versions(a: &str, b: &str) -> Ordering {
    use Ordering::*;
    let (Some(x), Some(y)) = (parse_version(a), parse_version(b)) else {
        return Equal;
    };
    for i in 0..x.core.len().max(y.core.len()) {
        let c = compare_digits(x.core.get(i).copied().unwrap_or("0"), y.core.get(i).copied().unwrap_or("0"));
        if c != Equal {
            return c;
        }
    }
    match (x.pre.is_empty(), y.pre.is_empty()) {
        (true, true) => return Equal,
        (true, false) => return Greater,
        (false, true) => return Less,
        _ => {}
    }
    for i in 0..x.pre.len().max(y.pre.len()) {
        let (Some(p), Some(q)) = (x.pre.get(i), y.pre.get(i)) else {
            return if x.pre.len() < y.pre.len() { Less } else { Greater };
        };
        let pn = !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
        let qn = !q.is_empty() && q.chars().all(|c| c.is_ascii_digit());
        let c = match (pn, qn) {
            (true, true) => compare_digits(p, q),
            (true, false) => Less,
            (false, true) => Greater,
            _ => p.cmp(q),
        };
        if c != Equal {
            return c;
        }
    }
    Equal
}

#[cfg(test)]
mod tests {
    use super::*;

    fn peer(version: Option<&str>, protocol: Option<u32>) -> Peer {
        Peer { version: version.map(str::to_string), protocol }
    }

    fn headers(lines: &[(&str, &str)]) -> Vec<(String, String)> {
        lines.iter().map(|(n, v)| (n.to_string(), v.to_string())).collect()
    }

    const URL: &str = "http://winbox:12371";
    const UPGRADE_THERE: &str = "Update the server: `winrpc upgrade` on that machine, then restart `winrpc serve`.";

    #[test]
    fn what_an_answer_says_of_the_server() {
        assert_eq!(peer_of(&headers(&[("x-winrpc-version", "0.2.0"), ("x-winrpc-protocol", "1")])), peer(Some("0.2.0"), Some(1)));
        assert_eq!(peer_of(&headers(&[])), peer(None, None));
        assert_eq!(peer_of(&headers(&[("x-winrpc-protocol", "007")])), peer(None, Some(7)));
        for protocol in ["", "1.0", "-1", "one", "1234567890", "1, 1", " 1"] {
            assert_eq!(peer_of(&headers(&[("x-winrpc-protocol", protocol)])).protocol, None, "{protocol:?}");
        }
        for version in ["", "0.1.0 beta", "0.1.0,0.2.0", "\u{e9}", &"1".repeat(65)] {
            assert_eq!(peer_of(&headers(&[("x-winrpc-version", version)])).version, None, "{version:?}");
        }
        assert_eq!(peer_of(&headers(&[("x-winrpc-version", &"1".repeat(64))])).version, Some("1".repeat(64)));
        // Given twice: fetch joins them with ", ".
        assert_eq!(peer_of(&headers(&[("x-winrpc-version", "0.1.0"), ("x-winrpc-version", "0.1.0")])).version, None);
        assert_eq!(peer_of(&headers(&[("x-winrpc-protocol", "1"), ("x-winrpc-protocol", "1")])).protocol, None);
    }

    #[test]
    fn the_headers_a_client_sends() {
        assert_eq!(client_headers(Some("0.2.0")), vec![("x-winrpc-version", "0.2.0".to_string()), ("x-winrpc-protocol", "1".to_string())]);
        assert_eq!(client_headers(None), vec![("x-winrpc-protocol", "1".to_string())]);
    }

    #[test]
    fn older_by_version() {
        assert!(is_older(Some("0.1.0"), Some("0.2.0")));
        assert!(is_older(Some("0.2.0-beta.1"), Some("0.2.0")));
        assert!(is_older(Some("0.1.9"), Some("0.2.0+checkout")));
        assert!(!is_older(Some("0.2.0"), Some("0.2.0")));
        assert!(!is_older(Some("0.3.0"), Some("0.2.0")));
        assert!(!is_older(Some("0.1.0+checkout"), Some("0.2.0")));
        assert!(!is_older(Some("abc"), Some("0.2.0")));
        assert!(!is_older(None, Some("0.2.0")));
        assert!(!is_older(Some("0.1.0"), None));
    }

    #[test]
    fn the_notices() {
        assert_eq!(notice(URL, &peer(None, None), Some("0.2.0")), None);
        assert_eq!(notice(URL, &peer(Some("0.2.0"), Some(1)), Some("0.2.0")), None);
        assert_eq!(notice(URL, &peer(Some("0.3.0"), Some(1)), Some("0.2.0")), None);
        assert_eq!(notice(URL, &peer(Some("0.1.0+checkout"), Some(1)), Some("0.2.0")), None);
        assert_eq!(notice(URL, &peer(Some("0.1.0"), Some(1)), Some("0.2.0")), Some(format!("The winrpc server at {URL} runs winrpc 0.1.0, older than this client (0.2.0). {UPGRADE_THERE}")));
        assert_eq!(notice(URL, &peer(Some("0.1.0"), None), Some("0.2.0")), Some(format!("The winrpc server at {URL} runs winrpc 0.1.0, older than this client (0.2.0). {UPGRADE_THERE}")));
        assert_eq!(
            notice(URL, &peer(Some("0.1.0"), Some(0)), Some("0.2.0")),
            Some(format!("The winrpc server at {URL} speaks protocol 0 (winrpc 0.1.0); this client speaks protocol 1 (winrpc 0.2.0). {UPGRADE_THERE}"))
        );
        assert_eq!(
            notice(URL, &peer(Some("0.1.0+checkout"), Some(0)), None),
            Some(format!("The winrpc server at {URL} speaks protocol 0 (winrpc 0.1.0+checkout); this client speaks protocol 1. Update the server: pull its checkout, then restart `winrpc serve`."))
        );
        assert_eq!(
            notice(URL, &peer(None, Some(2)), Some("0.2.0")),
            Some(format!("The winrpc server at {URL} speaks protocol 2; this client speaks protocol 1 (winrpc 0.2.0). Update this client: `winrpc upgrade` here."))
        );
        assert_eq!(
            notice(URL, &peer(Some("0.9.0"), Some(2)), Some("0.2.0+checkout")),
            Some(format!("The winrpc server at {URL} speaks protocol 2 (winrpc 0.9.0); this client speaks protocol 1 (winrpc 0.2.0+checkout). Update this client: pull this checkout."))
        );
    }

    fn package(dir: &Path, json: &[u8]) -> std::path::PathBuf {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("package.json"), json).unwrap();
        dir.to_path_buf()
    }

    #[test]
    fn this_copys_version() {
        let tmp = std::env::temp_dir().join(format!("winrpc-peer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let checkout = package(&tmp.join("checkout"), br#"{"name":"winrpc","version":"0.2.0"}"#);
        assert_eq!(own_version(&checkout), Ok(Some("0.2.0+checkout".into())));
        let installed = package(&tmp.join("g").join("node_modules").join("winrpc"), br#"{"version":"0.1.0","version":"0.2.0"}"#);
        assert_eq!(own_version(&installed), Ok(Some("0.2.0".into())));
        for (name, json) in [("none", &br#"{"name":"winrpc"}"#[..]), ("number", br#"{"version":2}"#), ("spaces", br#"{"version":"0.2.0 beta"}"#), ("broken", b"{"), ("array", b"[]"), ("bom", "\u{feff}{\"version\":\"1.0.0\"}".as_bytes())] {
            assert_eq!(own_version(&package(&tmp.join(name), json)), Ok(None), "{name}");
        }
        assert_eq!(own_version(&tmp.join("missing")), Ok(None));
        assert_eq!(own_version(&package(&tmp.join("latin1"), b"{\"version\":\"1.0.0\",\"d\":\"\xe9\"}")), Err(HandBack));
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
