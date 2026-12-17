//! `kelir studio` as a process.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Command, Stdio};

use common::*;
use kelir_stub::State;
use serde_json::Value;

#[test]
fn it_prints_a_link_serves_the_app_and_never_calls_kelir() {
    let w = World::new(State::fixture());
    let mut child = Command::new(env!("CARGO_BIN_EXE_kelir"))
        .current_dir(w.app.path())
        .args(["studio", "--format", "json"])
        .env_remove("KELIR_ROOT")
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let said: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(said["schema"], "kelir-studio/studio@1");
    let url = said["url"].as_str().unwrap();
    let (address, token) = url
        .strip_prefix("http://")
        .and_then(|u| u.split_once("/#token="))
        .unwrap();

    let mut stream = TcpStream::connect(address).unwrap();
    write!(
        stream,
        "GET /_studio/api/v1/app HTTP/1.1\r\nHost: {address}\r\n\
         Authorization: Bearer {token}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains("purchase-requisition"), "{answer}");
    assert!(answer.contains(r#""name":"dev""#), "{answer}");

    // A port in use is named, not waited for.
    let port = address.rsplit(':').next().unwrap();
    let out = w.run(&["studio", "--port", port]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("KS-USAGE-012"));

    #[cfg(unix)]
    {
        let id = child.id().to_string();
        assert!(
            Command::new("kill")
                .args(["-INT", &id])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(child.wait().unwrap().code(), Some(0));
    }
    #[cfg(not(unix))]
    {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert!(w.stub.state.lock().unwrap().calls.is_empty());
}

#[test]
fn new_adds_a_valid_definition_and_lists_it() {
    let w = World::new(State::fixture());
    let out = w.run(&["new", "workflow", "leave_approval"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "created workflows/leave_approval.json (added to plugin.json)\n"
    );
    let out = w.run(&[
        "new",
        "workflow",
        "other",
        "--from",
        "workflow/leave_approval",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(w.run(&["validate", "--strict"]).status.success());
    assert_eq!(
        w.json_file("plugin.json")["definitions"]["workflows"],
        serde_json::json!(["leave_approval", "other"])
    );
    let out = w.run(&["new", "workflow", "other"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("KS-USAGE-013"));
}
