//! Tokens for pipelines (FR-ENV-005, NFR-SEC-003): where one is read from, how
//! a refused one is told, and that it is shown nowhere.

mod common;

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use common::{World, text};
use kelir_stub::TEST_TOKEN;
use serde_json::Value;

/// A token as Kelir issues one to a service account, which the stub takes.
const SERVICE: &str = "kelir_sat_0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn world() -> World {
    let mut state = kelir_stub::ours();
    state.access_tokens.insert(SERVICE.into());
    World::new(state)
}

/// Runs `kelir` with these variables and this standard input, and nothing else
/// that could sign it in.
fn kelir(dir: &Path, args: &[&str], vars: &[(&str, &str)], stdin: Option<&str>) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kelir"));
    cmd.current_dir(dir).args(args);
    for var in [
        "KELIR_ENV",
        "KELIR_ROOT",
        "KELIR_FORMAT",
        "KELIR_TOKEN",
        "KELIR_TOKEN_DEV",
        "KELIR_USERNAME",
        "KELIR_PASSWORD",
        "CI",
    ] {
        cmd.env_remove(var);
    }
    cmd.envs(vars.iter().copied())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("the kelir binary runs");
    if let Some(input) = stdin {
        // A command that never reads it has closed the pipe.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    }
    child.wait_with_output().unwrap()
}

fn all(out: &Output) -> String {
    format!("{}{}", text(&out.stdout), text(&out.stderr))
}

#[test]
fn a_token_on_standard_input_comes_before_every_variable() {
    let w = world();
    let out = kelir(
        w.app.path(),
        &["--token-stdin", "whoami", "--env", "dev"],
        &[("KELIR_TOKEN_DEV", "wrong"), ("KELIR_TOKEN", "wrong")],
        Some(&format!("{SERVICE}\n")),
    );
    assert_eq!(out.status.code(), Some(0), "{}", all(&out));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("user andi (a service account's token, via --token-stdin)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\ntoken  expires within a year"),
        "{stdout}"
    );

    // Without the flag, standard input is not read and the variable is used.
    let out = kelir(
        w.app.path(),
        &["whoami", "--env", "dev"],
        &[("KELIR_TOKEN_DEV", "wrong")],
        Some(SERVICE),
    );
    assert_eq!(out.status.code(), Some(5), "{}", all(&out));
}

#[test]
fn standard_input_without_a_token_is_refused_before_any_call() {
    let w = world();
    for (args, input) in [
        (&["--token-stdin", "whoami", "--env", "dev"][..], "  \n"),
        (&["--token-stdin", "login", "--env", "dev"][..], SERVICE),
        (&["--token-stdin", "logout", "--env", "dev"][..], SERVICE),
        (&["--token-stdin", "studio"][..], SERVICE),
    ] {
        let out = kelir(w.app.path(), args, &[], Some(input));
        assert_eq!(out.status.code(), Some(1), "{args:?}: {}", all(&out));
        assert!(text(&out.stderr).contains("KS-USAGE-017"), "{}", all(&out));
    }
    assert!(
        w.stub
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .all(|r| !r.contains("/auth/"))
    );
}

#[test]
fn nothing_is_asked_when_standard_input_held_the_token() {
    let w = world();
    w.adopt();
    let envs = w.file("kelir.envs.json").replace(
        r#""tenant": "ACME""#,
        r#""protected": true, "tenant": "ACME""#,
    );
    assert!(envs.contains("protected"));
    fs::write(w.app.path().join("kelir.envs.json"), envs).unwrap();
    common::relabel_the_form(&w);
    // Standard input held the token, so the question cannot be put: the
    // command asks for `--auto-approve` and writes nothing.
    let out = kelir(
        w.app.path(),
        &["--token-stdin", "apply", "--env", "dev"],
        &[],
        Some(&format!("{SERVICE}\n")),
    );
    assert_eq!(out.status.code(), Some(1), "{}", all(&out));
    assert!(
        text(&out.stderr).contains("--auto-approve"),
        "{}",
        all(&out)
    );
    let state = w.stub.state.lock().unwrap();
    assert!(state.requests.iter().all(|r| r.starts_with("GET ")));
}

#[test]
fn a_token_is_taken_without_the_line_break_after_it() {
    let w = world();
    let padded = format!("  {SERVICE}\r\n");
    let out = kelir(
        w.app.path(),
        &["whoami", "--env", "dev", "--format", "json"],
        &[("KELIR_TOKEN_DEV", &padded)],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", all(&out));
    let me: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(me["credential"]["kind"], "service-token");
    assert_eq!(me["credential"]["from"], "KELIR_TOKEN_DEV");
    assert_eq!(me["lacks"]["apply"], serde_json::json!([]));

    // A variable that is set and blank is no token, so the next one is used.
    let out = kelir(
        w.app.path(),
        &["whoami", "--env", "dev", "--format", "json"],
        &[("KELIR_TOKEN_DEV", " \n"), ("KELIR_TOKEN", TEST_TOKEN)],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", all(&out));
    let me: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        me["credential"],
        serde_json::json!({ "kind": "token", "from": "KELIR_TOKEN" })
    );
}

#[test]
fn a_token_with_a_break_inside_is_refused_and_not_shown() {
    let w = world();
    let broken = format!("{}\n{}", &SERVICE[..30], &SERVICE[30..]);
    for (args, vars, input) in [
        (
            &["whoami", "--env", "dev"][..],
            vec![("KELIR_TOKEN", broken.as_str())],
            None,
        ),
        (
            &["--token-stdin", "whoami", "--env", "dev"][..],
            vec![],
            Some(broken.as_str()),
        ),
    ] {
        let out = kelir(w.app.path(), args, &vars, input);
        assert_eq!(out.status.code(), Some(5), "{}", all(&out));
        let shown = all(&out);
        assert!(shown.contains("KS-AUTH-509"), "{shown}");
        assert!(
            !shown.contains(&SERVICE[..30]) && !shown.contains(&SERVICE[30..]),
            "{shown}"
        );
    }
    assert!(
        w.stub
            .state
            .lock()
            .unwrap()
            .requests
            .iter()
            .all(|r| !r.contains("/auth/"))
    );
}

#[test]
fn a_refused_token_is_told_as_one_to_replace_not_as_a_login() {
    let w = world();
    let revoked = SERVICE.replace("0123", "9999");
    let out = kelir(
        w.app.path(),
        &["plan", "--env", "dev"],
        &[("KELIR_TOKEN_DEV", &revoked)],
        None,
    );
    assert_eq!(out.status.code(), Some(5), "{}", all(&out));
    let stderr = text(&out.stderr);
    assert!(
        stderr.contains("error[KS-AUTH-502]: dev refused the token from KELIR_TOKEN_DEV"),
        "{stderr}"
    );
    assert!(stderr.contains("expired or revoked"), "{stderr}");
    assert!(!stderr.contains("kelir login"), "{stderr}");
    assert!(!all(&out).contains(&revoked));
}

#[test]
fn whoami_says_what_the_token_cannot_do() {
    let mut state = kelir_stub::ours();
    state.access_tokens.insert(SERVICE.into());
    state.permissions.retain(|p| {
        p != "rad:menu:update" && p != "workflow:definition:publish" && p != "rad:list:read"
    });
    let w = World::new(state);
    let out = kelir(
        w.app.path(),
        &["whoami", "--env", "dev"],
        &[("KELIR_TOKEN", SERVICE)],
        None,
    );
    assert_eq!(out.status.code(), Some(0), "{}", all(&out));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("\nmissing  rad:list:read  (pull and diff need them)"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\napply lacks  rad:menu:update\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\npublish lacks  workflow:definition:publish\n"),
        "{stdout}"
    );
}

/// NFR-SEC-003: every file under `dir`, with what the commands printed.
fn everything(dir: &Path, into: &mut Vec<u8>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            everything(&path, into);
        } else {
            into.extend(fs::read(&path).unwrap());
        }
    }
}

#[test]
fn the_token_is_in_no_output_and_no_file() {
    let w = world();
    let mut seen = Vec::new();
    let mut run = |args: &[&str], stdin: Option<&str>, vars: &[(&str, &str)]| {
        let out = kelir(w.app.path(), args, vars, stdin);
        seen.extend(all(&out).into_bytes());
        out
    };
    let var = [("KELIR_TOKEN_DEV", SERVICE)];
    let out = run(
        &["pull", "--env", "dev", "--from-document-type", "PR"],
        None,
        &var,
    );
    assert_eq!(out.status.code(), Some(0));
    common::relabel_the_form(&w);
    for args in [
        &["whoami", "--env", "dev", "--format", "json"][..],
        &[
            "plan",
            "--env",
            "dev",
            "--out",
            "plan.json",
            "--format",
            "json",
        ],
        &["apply", "plan.json", "--env", "dev", "--auto-approve"],
        &[
            "publish",
            "--env",
            "dev",
            "--auto-approve",
            "--format",
            "json",
        ],
        &["diff", "--env", "dev"],
    ] {
        let out = run(args, None, &var);
        assert_eq!(out.status.code(), Some(0), "{args:?}: {}", all(&out));
    }
    let piped = ["--token-stdin", "plan", "--env", "dev"];
    assert_eq!(run(&piped, Some(SERVICE), &[]).status.code(), Some(0));
    // A grant that is missing, and a Kelir that is not there.
    common::edit(&w, "lists/my_requisitions.json", "My requisitions", "Mine");
    w.stub.state.lock().unwrap().permissions.clear();
    run(&["plan", "--env", "dev"], None, &var);
    let envs = w
        .file("kelir.envs.json")
        .replace(&w.stub.url, "http://127.0.0.1:9");
    fs::write(w.app.path().join("kelir.envs.json"), envs).unwrap();
    run(&["plan", "--env", "dev"], None, &var);

    everything(w.app.path(), &mut seen);
    let seen = String::from_utf8_lossy(&seen);
    assert!(
        seen.contains("cannot publish this") && seen.contains("KS-NET-60"),
        "the failures were seen: {seen}"
    );
    // Neither whole nor by its secret half.
    assert!(!seen.contains(SERVICE) && !seen.contains(&SERVICE[10..]));
}

/// Kelir #1182: `tokenExpiresAt`, a time for an API token and `null` for a
/// person. A Kelir without the member leaves the expiry unknown.
#[test]
fn whoami_tells_when_the_token_expires_where_kelir_says() {
    let whoami = |told: Option<Value>| {
        let mut state = kelir_stub::ours();
        state.access_tokens.insert(SERVICE.into());
        state.token_expires_at = told;
        let w = World::new(state);
        let run = |format: &str| {
            let out = kelir(
                w.app.path(),
                &["whoami", "--env", "dev", "--format", format],
                &[("KELIR_TOKEN_DEV", SERVICE)],
                None,
            );
            assert_eq!(out.status.code(), Some(0), "{}", all(&out));
            text(&out.stdout)
        };
        let said: Value = serde_json::from_str(&run("json")).unwrap();
        (run("text"), said)
    };

    let (shown, said) = whoami(Some(serde_json::json!("2999-01-01T07:00:00+07:00")));
    assert!(
        shown.contains("\ntoken  expires 2999-01-01T00:00:00Z (in "),
        "{shown}"
    );
    assert!(!shown.contains("does not tell"), "{shown}");
    assert_eq!(said["tokenExpiresAt"], "2999-01-01T00:00:00Z");

    let (shown, said) = whoami(Some(Value::Null));
    assert!(!shown.contains("\ntoken  "), "{shown}");
    assert!(said.as_object().unwrap().contains_key("tokenExpiresAt"));
    assert_eq!(said["tokenExpiresAt"], Value::Null);

    // Kelir 1.1.0 and before: unknown, which is not "never".
    let (shown, said) = whoami(None);
    assert!(
        shown.contains("\ntoken  expires within a year of its issue; this Kelir does not tell"),
        "{shown}"
    );
    assert!(!said.as_object().unwrap().contains_key("tokenExpiresAt"));
}
