#![cfg(windows)]

use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn worker_replies_in_order_after_a_malformed_request_and_exits_on_eof() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_winrpc"))
        .arg("__capture-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "invalid").unwrap();
    // An impossible process name exercises lookup without capturing the desktop.
    writeln!(input, r#"{{"dest":"unused.png","process":"invalid/name"}}"#).unwrap();
    drop(input);

    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    let mut lines = stdout.lines();
    assert_eq!(lines.next(), Some("winrpc-capture/1"));
    for error in ["bad-capture-request", "process-not-found"] {
        let reply: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
        assert_eq!(reply, serde_json::json!({ "ok": false, "error": error }));
    }
    assert_eq!(lines.next(), None);
}
