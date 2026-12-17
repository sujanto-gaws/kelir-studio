//! The server over real sockets, with requests a browser would not let a page
//! write (Studio UI §3; ADR-0002 §5).

use std::fs;
use std::io::{Read, Write};
use std::net::{IpAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::process::Command;

use serde_json::{Value, json};
use studio_core::workspace::{self, InitOptions};
use tokio::sync::oneshot;

const API: &str = "/_studio/api/v1";

struct World {
    app: tempfile::TempDir,
    port: u16,
    token: String,
    stop: Option<oneshot::Sender<()>>,
    server: Option<std::thread::JoinHandle<studio_core::Result<()>>>,
}

struct Answer {
    status: u16,
    head: String,
    body: String,
}

impl Answer {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or_else(|e| panic!("{e}: {}", self.body))
    }

    fn refused(&self, status: u16, code: &str) {
        assert_eq!(self.status, status, "{}", self.body);
        assert_eq!(self.json()["code"], code);
        assert_eq!(self.json()["schema"], "kelir-studio/error@1");
    }
}

fn form(title: &str) -> String {
    json!({ "formKey": "leave", "title": title, "definition": { "formId": "leave", "version": "2.0.1",
            "components": [{ "id": "a", "role": "data", "type": "textfield", "key": "a", "label": "A",
                             "validation": { "type": "string" } }] } })
    .to_string()
}

impl World {
    fn new() -> World {
        let app = tempfile::tempdir().unwrap();
        let root = app.path().join("app");
        workspace::init(
            &root,
            &InitOptions {
                plugin_id: "demo".into(),
                name: None,
                publisher: Some("GAWS".into()),
                category: "FEATURE".into(),
                force: false,
            },
        )
        .unwrap();
        fs::write(root.join("forms/leave.json"), form("Leave")).unwrap();
        let mut manifest = workspace::App::open(&root).unwrap().manifest();
        manifest["definitions"] = json!({ "forms": ["leave"] });
        fs::write(root.join("plugin.json"), manifest.to_string()).unwrap();
        workspace::fmt(&root, false, None).unwrap();
        fs::write(app.path().join("secret.json"), r#"{"formKey":"secret"}"#).unwrap();

        let (stop, stopped) = oneshot::channel::<()>();
        let (ready, started) = std::sync::mpsc::channel();
        let server = std::thread::spawn(move || {
            tokio::runtime::Runtime::new().unwrap().block_on(async {
                let server = studio_server::bind(&root, None).await?;
                ready.send((server.port(), server.url())).unwrap();
                server
                    .run(async {
                        let _ = stopped.await;
                    })
                    .await
            })
        });
        let (port, url) = started.recv().unwrap();
        let token = url.split_once("#token=").unwrap().1.to_string();
        World {
            app,
            port,
            token,
            stop: Some(stop),
            server: Some(server),
        }
    }

    fn root(&self) -> std::path::PathBuf {
        self.app.path().join("app")
    }

    /// A request exactly as written, with no header added.
    fn raw(&self, line: &str, headers: &[&str], body: &str) -> Answer {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        let mut request = format!("{line} HTTP/1.1\r\nConnection: close\r\n");
        for h in headers {
            request += &format!("{h}\r\n");
        }
        if !body.is_empty() {
            request += &format!("Content-Length: {}\r\n", body.len());
        }
        request += "\r\n";
        request += body;
        // The server may refuse, and close, before all of it is sent.
        let _ = stream.write_all(request.as_bytes());
        let mut answer = Vec::new();
        let _ = stream.read_to_end(&mut answer);
        let answer = String::from_utf8(answer).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").expect("an answer");
        Answer {
            status: head.split(' ').nth(1).unwrap().parse().unwrap(),
            head: head.to_lowercase(),
            body: body.to_string(),
        }
    }

    fn host(&self) -> String {
        format!("Host: 127.0.0.1:{}", self.port)
    }

    fn bearer(&self) -> String {
        format!("Authorization: Bearer {}", self.token)
    }

    fn get(&self, path: &str) -> Answer {
        self.raw(
            &format!("GET {API}{path}"),
            &[&self.host(), &self.bearer()],
            "",
        )
    }

    fn post(&self, path: &str, body: &str) -> Answer {
        self.raw(
            &format!("POST {API}{path}"),
            &[
                &self.host(),
                &self.bearer(),
                "Content-Type: application/json",
            ],
            body,
        )
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.stop.take().unwrap().send(());
        let ended = self.server.take().unwrap().join();
        if !std::thread::panicking() {
            ended.unwrap().expect("the server stops cleanly");
        }
    }
}

#[test]
fn s1_it_listens_on_loopback_only() {
    let w = World::new();
    assert!(TcpStream::connect(("127.0.0.1", w.port)).is_ok());
    // This machine's own address on its network, if it has one. Connecting a
    // UDP socket sends nothing.
    let udp = UdpSocket::bind("0.0.0.0:0").unwrap();
    if udp.connect("192.0.2.1:9").is_ok() {
        let mine: IpAddr = udp.local_addr().unwrap().ip();
        if !mine.is_loopback() {
            assert!(TcpStream::connect((mine, w.port)).is_err(), "{mine}");
        }
    }
}

#[test]
fn s2_a_foreign_host_is_refused() {
    let w = World::new();
    let bearer = w.bearer();
    let port = w.port;
    for host in [
        format!("Host: evil.example:{port}"),
        format!("Host: 127.0.0.1.evil.example:{port}"),
        format!("Host: 127.0.0.1:{}", port.wrapping_add(1)),
        "Host: 127.0.0.1".to_string(),
        "Host:".to_string(),
    ] {
        for path in ["/", "/_studio/api/v1/app"] {
            w.raw(&format!("GET {path}"), &[&host, &bearer], "")
                .refused(421, "KS-SRV-703");
        }
    }
    // Two hosts, and one in the request line.
    let evil = format!("Host: evil.example:{port}");
    let two = w.raw("GET /", &[&w.host(), &evil], "");
    assert!(matches!(two.status, 400 | 421), "{}", two.status);
    w.raw(
        &format!("GET http://evil.example:{port}/"),
        &[&w.host()],
        "",
    )
    .refused(421, "KS-SRV-703");
    for host in ["localhost", "LOCALHOST", "[::1]"] {
        let own = format!("Host: {host}:{port}");
        assert_eq!(w.raw("GET /", &[&own], "").status, 200, "{host}");
    }
}

#[test]
fn s3_a_foreign_origin_is_refused_and_no_cors_header_is_sent() {
    let w = World::new();
    let (host, bearer) = (w.host(), w.bearer());
    for origin in [
        "http://evil.example".to_string(),
        "null".to_string(),
        "http://127.0.0.1".to_string(),
        format!("https://127.0.0.1:{}", w.port),
        format!("http://127.0.0.1:{}.evil.example", w.port),
    ] {
        let origin = format!("Origin: {origin}");
        for line in ["GET /_studio/api/v1/app", "OPTIONS /_studio/api/v1/app"] {
            let a = w.raw(line, &[&host, &bearer, &origin], "");
            a.refused(403, "KS-SRV-704");
            assert!(!a.head.contains("access-control"), "{}", a.head);
        }
    }
    let own = format!("Origin: http://127.0.0.1:{}", w.port);
    let a = w.raw("GET /_studio/api/v1/app", &[&host, &bearer, &own], "");
    assert_eq!(a.status, 200);
    assert!(!a.head.contains("access-control"));
}

#[test]
fn s4_the_api_needs_the_token() {
    let w = World::new();
    let host = w.host();
    let other = World::new();
    for headers in [
        vec![],
        vec!["Authorization: Bearer ".to_string()],
        vec![format!("Authorization: Basic {}", w.token)],
        vec![format!("Authorization: Bearer {}x", w.token)],
        vec![format!("Authorization: Bearer {}", &w.token[1..])],
        vec![other.bearer()],
        vec![w.bearer(), w.bearer()],
    ] {
        let mut all = vec![host.as_str()];
        all.extend(headers.iter().map(String::as_str));
        // Also where there is no route, which would tell them apart.
        for path in [
            "/_studio/api/v1/app",
            "/_studio/api/v1/nothing",
            "/_studio/x",
        ] {
            w.raw(&format!("GET {path}"), &all, "")
                .refused(401, "KS-SRV-705");
        }
    }
    // Not in the query either.
    let line = format!("GET {API}/app?token={}", w.token);
    w.raw(&line, &[&host], "").refused(401, "KS-SRV-705");
    assert_eq!(w.token.len(), 43, "256 bits");
    assert!(!w.raw("GET /", &[&host], "").body.contains(&w.token));
}

#[test]
fn s5_s7_what_a_request_may_carry() {
    let w = World::new();
    let (host, bearer) = (w.host(), w.bearer());
    let line = format!("POST {API}/validate");
    for kind in [
        "X: y",
        "Content-Type: text/plain",
        "Content-Type: application/x-www-form-urlencoded",
        "Content-Type: application/jsonp",
    ] {
        w.raw(&line, &[&host, &bearer, kind], "{}")
            .refused(415, "KS-SRV-706");
    }
    let utf8 = "Content-Type: application/json; charset=utf-8";
    assert_eq!(w.raw(&line, &[&host, &bearer, utf8], "{}").status, 200);

    let big = format!("{{\"x\":\"{}\"}}", "a".repeat(2 * 1024 * 1024));
    w.post("/validate", &big).refused(413, "KS-SRV-707");
    for body in ["{", "[]", r#"{"only":{}}"#, r#"{"only":[{"kind":"x"}]}"#] {
        w.post("/validate", body).refused(400, "KS-SRV-708");
    }
}

#[test]
fn s6_nothing_outside_the_app_is_read() {
    let w = World::new();
    for key in [
        "..%2F..%2Fsecret",
        "%2Fetc%2Fpasswd",
        "..",
        "a%5C..%5Cb",
        "a%00",
    ] {
        let a = w.get(&format!("/definitions/form/{key}"));
        a.refused(403, "KS-SRV-701");
    }
    w.get("/definitions/plugin/x").refused(404, "KS-SRV-702");
    w.get("/definitions/form/none").refused(404, "KS-SRV-702");
}

#[cfg(unix)]
#[test]
fn s6_a_link_out_of_the_app_is_not_followed() {
    use std::os::unix::fs::symlink;

    let w = World::new();
    let secret = w.app.path().join("secret.json");
    symlink(&secret, w.root().join("forms/secret.json")).unwrap();
    w.get("/definitions/form/secret").refused(403, "KS-SRV-701");
    // A folder, and what is in it.
    fs::create_dir(w.app.path().join("other")).unwrap();
    fs::copy(&secret, w.app.path().join("other/x.json")).unwrap();
    fs::remove_dir(w.root().join("lists")).unwrap();
    symlink(w.app.path().join("other"), w.root().join("lists")).unwrap();
    w.get("/definitions/list/x").refused(403, "KS-SRV-701");

    let list = w.get("/definitions").json();
    let keys: Vec<&str> = list
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["leave", "secret"], "{list}");
    assert_eq!(list[1]["error"]["code"], "KS-SRV-701");
    let report = w.post("/validate", "").body;
    assert!(report.contains("leads out of the app"), "{report}");
}

#[test]
fn s8_every_answer_carries_the_security_headers() {
    let w = World::new();
    let refused = w.raw("GET /", &["Host: evil.example"], "");
    for a in [
        w.raw("GET /", &[&w.host()], ""),
        w.get("/app"),
        w.get("/nothing"),
        refused,
    ] {
        for header in [
            "content-security-policy: default-src 'self';",
            "frame-ancestors 'none'",
            "x-content-type-options: nosniff",
            "referrer-policy: no-referrer",
            "cache-control: no-store",
        ] {
            assert!(a.head.contains(header), "{header} in {}", a.head);
        }
    }
}

#[test]
fn it_lists_and_reads_the_apps_files() {
    let w = World::new();
    fs::write(w.root().join("menus/broken.json"), "{ not json").unwrap();
    fs::write(
        w.root().join("document-types/pr.json"),
        r#"{"typeCode":"PR","name":"Requisition"}"#,
    )
    .unwrap();

    let app = w.get("/app").json();
    assert_eq!(app["manifest"]["pluginId"], "demo");
    assert_eq!(app["karfVersion"], studio_core::KARF_VERSION);
    assert_eq!(app["envs"], json!([]));

    let list = w.get("/definitions").json();
    let row = |i: usize| {
        let d = &list[i];
        (d["kind"].clone(), d["key"].clone(), d["title"].clone())
    };
    assert_eq!(row(0), (json!("form"), json!("leave"), json!("Leave")));
    assert_eq!(
        row(1),
        (json!("document-type"), json!("PR"), json!("Requisition"))
    );
    assert_eq!(row(2), (json!("menu"), json!("broken"), Value::Null));
    assert_eq!(list[2]["error"]["code"], "KS-WSP-010");

    let one = w.get("/definitions/document-type/PR").json();
    assert_eq!(one["body"]["name"], "Requisition");
    assert_eq!(one["path"], "document-types/pr.json");
    let bytes = fs::read(w.root().join("document-types/pr.json")).unwrap();
    assert_eq!(
        one["digest"],
        json!(studio_core::canonical::digest(&bytes)),
        "of the bytes on disk"
    );
    let broken = w.get("/definitions/menu/broken").json();
    assert_eq!(broken["body"], Value::Null);
    assert_eq!(broken["text"], "{ not json");

    // One the manifest lists, whose file is gone.
    fs::remove_file(w.root().join("forms/leave.json")).unwrap();
    let list = w.get("/definitions").json();
    assert_eq!(list[0]["digest"], Value::Null);
    assert_eq!(list[0]["error"]["code"], "KS-WSP-007");
}

#[test]
fn an_app_that_does_not_load_is_still_served() {
    let w = World::new();
    fs::write(w.root().join("plugin.json"), "{").unwrap();
    let app = w.get("/app");
    assert_eq!(app.status, 200);
    assert_eq!(app.json()["manifest"], Value::Null);
    assert_eq!(app.json()["error"]["code"], "KS-WSP-010");
    assert_eq!(w.get("/definitions").json()[0]["key"], "leave");
    assert_eq!(w.post("/validate", "{}").json()["ok"], false);
    let body = json!({ "kind": "form", "key": "leave", "body": {} }).to_string();
    assert_eq!(w.post("/validate/body", &body).json()["ok"], false);
}

#[test]
fn it_validates_the_app_and_a_body_not_saved() {
    let w = World::new();
    assert_eq!(w.post("/validate", "{}").json()["ok"], true);

    let mut body: Value = serde_json::from_str(&form("Leave")).unwrap();
    body["definition"]["components"][0]["calculate"] = json!({ "launch": [1] });
    let request = json!({ "kind": "form", "key": "leave", "body": body });
    let report = w.post("/validate/body", &request.to_string()).json();
    assert_eq!(report["schema"], "kelir-studio/validate@1");
    assert_eq!(
        report["violations"][0]["pointer"], "/definition/components/0/calculate",
        "{report}"
    );
    // Not the file it is for.
    body["formKey"] = json!("other");
    let request = json!({ "kind": "form", "key": "leave", "body": body });
    let report = w.post("/validate/body", &request.to_string()).json();
    assert!(report.to_string().contains("KS-WSP-004"), "{report}");
    // Nothing was saved.
    assert_eq!(w.post("/validate", "{}").json()["ok"], true);

    fs::write(w.root().join("lists/l.json"), "{").unwrap();
    let only = r#"{"only":[{"kind":"form","key":"leave"}]}"#;
    assert_eq!(w.post("/validate", only).json()["ok"], true);
    assert_eq!(w.post("/validate", "{}").json()["ok"], false);
}

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
}

#[test]
fn it_shows_what_git_says_of_an_app_below_the_repositorys_root() {
    let w = World::new();
    assert_eq!(w.get("/app").json()["gitBranch"], Value::Null);
    assert_eq!(w.get("/definitions").json()[0]["gitStatus"], Value::Null);

    let repo = w.app.path();
    git(repo, &["init", "-q", "-b", "work"]);
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "x"]);
    let app = w.get("/app").json();
    assert_eq!(
        (app["gitBranch"].clone(), app["gitDirty"].clone()),
        (json!("work"), json!(false))
    );
    let status = |i: usize| w.get("/definitions").json()[i]["gitStatus"].clone();
    assert_eq!(status(0), "clean");

    fs::write(w.root().join("forms/leave.json"), form("Holiday")).unwrap();
    fs::write(w.root().join("forms/new é.json"), "{}").unwrap();
    fs::write(w.root().join("forms/new.json"), r#"{"formKey":"new"}"#).unwrap();
    assert_eq!(
        (status(0), status(1)),
        (json!("modified"), json!("untracked"))
    );
    git(repo, &["add", "."]);
    assert_eq!(status(1), "added");
    assert_eq!(w.get("/app").json()["gitDirty"], true);
}
