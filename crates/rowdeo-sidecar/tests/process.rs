//! The real binary, over real pipes.

use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

fn run(input: &str, close_stdin: bool) -> (Option<i32>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rowdeo-sidecar"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(input.as_bytes()).unwrap();
    // Closed now, or kept open: the process must then exit by itself.
    let stdin = (!close_stdin).then_some(stdin);
    let mut output = String::new();
    child
        .stdout
        .take()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    let code = child.wait().unwrap().code();
    drop(stdin);
    (code, output)
}

#[test]
fn exits_on_shutdown() {
    let shutdown = "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"shutdown\"}\n";
    let (code, output) = run(shutdown, false);
    assert_eq!(code, Some(0));
    assert_eq!(output, "{\"id\":1,\"jsonrpc\":\"2.0\",\"result\":null}\n");
}

#[test]
fn exits_when_stdin_closes() {
    assert_eq!(run("", true), (Some(0), String::new()));
}
