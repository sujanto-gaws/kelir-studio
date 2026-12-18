//! `kelir studio` as a process.

mod common;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};

use common::*;
use kelir_stub::State;
use serde_json::{Value, json};

/// `kelir studio` over an app, spoken to as its page would.
struct Studio {
    child: Child,
    address: String,
    token: String,
}

impl Studio {
    fn start(w: &World, vars: &[(&str, &str)], args: &[&str]) -> Studio {
        let mut command = Command::new(env!("CARGO_BIN_EXE_kelir"));
        command
            .current_dir(w.app.path())
            .args(["studio", "--format", "json"])
            .args(args)
            .stdout(Stdio::piped());
        for var in ["KELIR_ENV", "KELIR_ROOT", "KELIR_TOKEN", "KELIR_TOKEN_DEV"] {
            command.env_remove(var);
        }
        let mut child = command.envs(vars.iter().copied()).spawn().unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let said: Value = serde_json::from_str(&line).unwrap();
        let link = said["url"].as_str().unwrap();
        let (address, token) = link
            .strip_prefix("http://")
            .and_then(|u| u.split_once("/#token="))
            .unwrap();
        Studio {
            child,
            address: address.into(),
            token: token.into(),
        }
    }

    fn get(&self, path: &str) -> (u16, Value) {
        let mut stream = TcpStream::connect(&self.address).unwrap();
        write!(
            stream,
            "GET /_studio/api/v1{path} HTTP/1.1\r\nHost: {}\r\n\
             Authorization: Bearer {}\r\nConnection: close\r\n\r\n",
            self.address, self.token
        )
        .unwrap();
        let mut answer = String::new();
        stream.read_to_string(&mut answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let status = head.split(' ').nth(1).unwrap().parse().unwrap();
        (
            status,
            serde_json::from_str(body).unwrap_or_else(|e| panic!("{e}: {answer}")),
        )
    }
}

impl Drop for Studio {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn requests(w: &World) -> Vec<String> {
    w.stub.state.lock().unwrap().requests.clone()
}

/// S9. The stub writes down every request, also those it does not know.
#[test]
fn it_reads_an_environment_and_sends_nothing_but_get() {
    let mut state = ours();
    state.roles = vec!["ROLE-BUYER".into(), "ROLE-ADMIN".into()];
    let w = World::new(state);
    w.adopt();
    let form = w.file("forms/purchase_requisition.json");
    let edited = form.replacen("\"title\": \"", "\"title\": \"New ", 1);
    std::fs::write(
        w.app.path().join("forms/purchase_requisition.json"),
        &edited,
    )
    .unwrap();
    let cli = w.run(&["plan", "--env", "dev", "--format", "json"]);
    let mut cli: Value = serde_json::from_slice(&cli.stdout).unwrap();
    w.stub.state.lock().unwrap().requests.clear();

    let studio = Studio::start(
        &w,
        &[("KELIR_TOKEN", kelir_stub::TEST_TOKEN)],
        &["--env", "dev"],
    );
    assert_eq!(studio.get("/app").1["env"], "dev");
    assert!(
        requests(&w).is_empty(),
        "starting and opening call no Kelir"
    );

    let (status, me) = studio.get("/envs/dev/whoami");
    assert_eq!((status, &me["username"]), (200, &json!("andi")), "{me}");

    let (status, d) = studio.get("/envs/dev/diff/form/purchase_requisition");
    assert_eq!((status, &d["state"]), (200, &json!("differs")), "{d}");
    assert_eq!(d["remote"], json!(form), "as a pull would write it");
    let (_, d) = studio.get("/envs/dev/diff/workflow/pr_approval");
    assert_eq!(d["state"], "same");
    assert_eq!(studio.get("/envs/dev/diff/form/none").1["state"], "neither");

    let (status, mut plan) = studio.get("/envs/dev/plan");
    assert_eq!(status, 200, "{plan}");
    for plan in [&mut cli, &mut plan] {
        plan["createdAt"] = json!(null);
    }
    assert_eq!(plan, cli, "the plan `kelir plan` makes");
    assert_eq!(plan["phases"]["apply"][0]["action"], "revise");

    let (_, roles) = studio.get("/envs/dev/roles?search=buy");
    assert_eq!(roles, json!([{ "roleCode": "ROLE-BUYER", "name": "" }]));

    let sent = requests(&w);
    assert!(sent.len() > 10, "{sent:?}");
    assert!(sent.iter().all(|r| r.starts_with("GET ")), "{sent:?}");
}

#[test]
fn it_signs_in_once_and_again_when_the_sign_in_ran_out() {
    let w = World::new(ours());
    let vars = [("KELIR_USERNAME", "andi"), ("KELIR_PASSWORD", "secret")];
    let studio = Studio::start(&w, &vars, &[]);
    let posts = || {
        let sent = requests(&w);
        sent.into_iter()
            .filter(|r| !r.starts_with("GET "))
            .collect::<Vec<_>>()
    };
    for _ in 0..3 {
        let (status, me) = studio.get("/envs/dev/whoami");
        assert_eq!(status, 200, "{me}");
        assert!(!me.to_string().contains("secret"));
    }
    assert_eq!(posts(), ["POST /api/v1/auth/login"]);
    w.stub.state.lock().unwrap().access_tokens.clear();
    assert_eq!(studio.get("/envs/dev/whoami").0, 200);
    assert_eq!(posts().len(), 2);
}

#[test]
fn what_keeps_it_from_an_environment_is_told() {
    let w = World::new(ours());
    let studio = Studio::start(&w, &[("KELIR_TOKEN", "expired")], &[]);
    assert_eq!(studio.get("/app").1["env"], Value::Null);
    let refused = |path: &str, status: u16, code: &str| {
        let (got, e) = studio.get(path);
        assert_eq!((got, &e["code"]), (status, &json!(code)), "{path}: {e}");
    };
    refused("/envs/dev/whoami", 401, "KS-AUTH-502");
    refused("/envs/prod/whoami", 404, "KS-ENV-004");
    refused("/envs/dev/diff/form/..%2Fx", 403, "KS-SRV-701");
    refused("/envs/dev/diff/thing/x", 404, "KS-SRV-702");
    let before = requests(&w).len();
    std::fs::write(w.app.path().join("forms/broken.json"), "{").unwrap();
    refused("/envs/dev/plan", 422, "KS-USAGE-015");
    assert_eq!(requests(&w).len(), before, "nothing asked for a faulty app");

    let out = w.run(&["studio", "--env", "prod"]);
    assert!(text(&out.stderr).contains("KS-ENV-004"));
}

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
        json!(["leave_approval", "other"])
    );
    let out = w.run(&["new", "workflow", "other"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("KS-USAGE-013"));
}

#[test]
fn rename_moves_the_file_and_tells_what_publishing_does() {
    let w = World::new(State::fixture());
    assert!(w.run(&["new", "workflow", "leave"]).status.success());
    let out = w.run(&["rename", "workflow", "leave", "time_off", "--dry-run"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).starts_with("would rename workflow/leave to time_off"));
    assert!(w.file("workflows/leave.json").contains("\"leave\""));

    let out = w.run(&[
        "--format", "json", "rename", "workflow", "leave", "time_off",
    ]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let told: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(
        told["changed"],
        json!([
            "plugin.json",
            "workflows/leave.json",
            "workflows/time_off.json"
        ])
    );
    assert_eq!(
        w.json_file("workflows/time_off.json")["definition"]["workflowKey"],
        "time_off"
    );
    assert!(w.run(&["validate", "--strict"]).status.success());

    let out = w.run(&["rename", "workflow", "leave", "other"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("KS-USAGE-014"));
    // Without a terminal or a network: it asks and sends nothing.
    assert!(w.stub.state.lock().unwrap().calls.is_empty());
}
