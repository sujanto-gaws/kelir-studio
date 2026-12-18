//! The server over real sockets, with requests a browser would not let a page
//! write (Studio UI §3; ADR-0002 §5).

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, TcpStream, UdpSocket};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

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
                let server = studio_server::bind(&root, Default::default()).await?;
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
        self.send("POST", path, body)
    }

    fn put(&self, path: &str, body: Value) -> Answer {
        self.send("PUT", path, &body.to_string())
    }

    fn delete(&self, path: &str, body: Value) -> Answer {
        self.send("DELETE", path, &body.to_string())
    }

    fn file(&self, path: &str) -> String {
        fs::read_to_string(self.root().join(path)).unwrap()
    }

    /// A definition as a page has it: its body and digest.
    fn open(&self, path: &str) -> (Value, Value) {
        let d = self.get(&format!("/definitions/{path}")).json();
        (d["body"].clone(), d["digest"].clone())
    }

    fn listen(&self) -> Events {
        let mut stream = TcpStream::connect(("127.0.0.1", self.port)).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        let (host, token) = (self.host(), &self.token);
        write!(
            stream,
            "GET {API}/events?token={token} HTTP/1.1\r\n{host}\r\n\r\n"
        )
        .unwrap();
        let mut events = Events(BufReader::new(stream));
        let hello = events.next().expect("hello");
        assert_eq!(hello.0, "hello");
        assert!(hello.1["serverId"].is_string());
        events
    }

    fn send(&self, method: &str, path: &str, body: &str) -> Answer {
        self.raw(
            &format!("{method} {API}{path}"),
            &[
                &self.host(),
                &self.bearer(),
                "Content-Type: application/json",
            ],
            body,
        )
    }
}

struct Events(BufReader<TcpStream>);

impl Events {
    /// The next event, or `None` when the server ended the stream.
    fn next(&mut self) -> Option<(String, Value)> {
        let mut name = None;
        loop {
            let mut line = String::new();
            if self.0.read_line(&mut line).expect("an event in time") == 0 {
                return None;
            }
            if let Some(n) = line.strip_prefix("event: ") {
                name = Some(n.trim().to_string());
            } else if let Some(data) = line.strip_prefix("data: ") {
                return Some((name?, serde_json::from_str(data).unwrap()));
            }
        }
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
    assert_eq!(one["text"].as_str().unwrap().as_bytes(), bytes);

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

#[test]
fn a_save_is_canonical_keeps_the_files_order_and_tells_what_is_wrong() {
    let w = World::new();
    let (mut body, digest) = w.open("form/leave");
    let before = w.file("forms/leave.json");
    // As a page may send it: members in another order, one label changed.
    let component = body["definition"]["components"][0].clone();
    body["definition"]["components"][0] = json!({
        "validation": component["validation"], "label": "Reason", "key": "a",
        "type": "textfield", "role": "data", "id": "a"
    });
    let a = w.put(
        "/definitions/form/leave",
        json!({ "body": body, "baseDigest": digest }),
    );
    assert_eq!(a.status, 200, "{}", a.body);
    assert_eq!(a.json()["validation"]["ok"], true);
    assert_eq!(
        w.file("forms/leave.json"),
        before.replace("\"label\": \"A\"", "\"label\": \"Reason\""),
        "one line changed"
    );
    let (_, now) = w.open("form/leave");
    assert_eq!(a.json()["digest"], now, "the next save starts from this");

    // FR-UI-008: a definition with an error is saved, and the error told.
    body["definition"]["formId"] = json!("other");
    let a = w.put(
        "/definitions/form/leave",
        json!({ "body": body, "baseDigest": now }),
    );
    assert_eq!(a.status, 200);
    assert_eq!(
        a.json()["validation"]["violations"][0]["code"],
        "KS-VAL-101"
    );
    assert!(w.file("forms/leave.json").contains("\"other\""));
}

#[test]
fn a_save_over_someone_elses_change_is_refused() {
    let w = World::new();
    let (body, digest) = w.open("form/leave");
    let theirs = form("Theirs");
    fs::write(w.root().join("forms/leave.json"), &theirs).unwrap();

    let save = json!({ "body": body, "baseDigest": digest });
    let a = w.put("/definitions/form/leave", save.clone());
    a.refused(409, "KS-SRV-709");
    assert_eq!(a.json()["current"]["body"]["title"], "Theirs");
    assert_eq!(w.file("forms/leave.json"), theirs, "nothing written");
    w.delete("/definitions/form/leave", json!({ "baseDigest": digest }))
        .refused(409, "KS-SRV-709");

    // Having seen it, the page may overwrite it.
    let seen = a.json()["current"]["digest"].clone();
    let save = json!({ "body": body, "baseDigest": seen });
    assert_eq!(w.put("/definitions/form/leave", save).status, 200);

    fs::remove_file(w.root().join("forms/leave.json")).unwrap();
    let save = json!({ "body": body, "baseDigest": digest });
    let a = w.put("/definitions/form/leave", save);
    a.refused(409, "KS-SRV-709");
    assert_eq!(a.json()["current"], Value::Null);
    assert!(!w.root().join("forms/leave.json").exists());

    for request in [
        json!({ "body": body }),
        json!({ "baseDigest": digest }),
        json!({ "body": [], "baseDigest": digest }),
    ] {
        w.put("/definitions/form/leave", request)
            .refused(400, "KS-SRV-708");
    }
    w.delete("/definitions/form/leave", json!({}))
        .refused(400, "KS-SRV-708");
}

#[test]
fn of_saves_made_at_once_from_the_same_version_one_wins() {
    let w = World::new();
    let (body, digest) = w.open("form/leave");
    let saves: Vec<(u16, Value)> = std::thread::scope(|s| {
        let all: Vec<_> = (0..8)
            .map(|i| {
                let mut body = body.clone();
                body["title"] = json!(format!("Tab {i}"));
                let (w, digest) = (&w, &digest);
                s.spawn(move || {
                    let request = json!({ "body": body, "baseDigest": digest });
                    let a = w.put("/definitions/form/leave", request);
                    (a.status, body["title"].clone())
                })
            })
            .collect();
        all.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let won: Vec<_> = saves.iter().filter(|(status, _)| *status == 200).collect();
    assert_eq!(won.len(), 1, "{saves:?}");
    assert_eq!(w.open("form/leave").0["title"], won[0].1);
}

#[test]
fn it_creates_copies_and_deletes_with_the_manifest_in_step() {
    let w = World::new();
    let a = w.post("/definitions", r#"{"kind":"workflow","key":"approval"}"#);
    assert_eq!(a.status, 201, "{}", a.body);
    assert_eq!(a.json()["path"], "workflows/approval.json");
    let copy = r#"{"kind":"form","key":"holiday","from":{"kind":"form","key":"leave"}}"#;
    assert_eq!(
        w.post("/definitions", copy).json()["body"]["definition"]["formId"],
        "holiday"
    );
    let listed = w.get("/app").json()["manifest"]["definitions"].clone();
    assert_eq!(
        listed,
        json!({ "forms": ["holiday", "leave"], "workflows": ["approval"] })
    );
    assert_eq!(w.post("/validate", "").json()["violations"], json!([]));

    w.post("/definitions", copy).refused(409, "KS-USAGE-013");
    w.post(
        "/definitions",
        r#"{"kind":"form","key":"x","from":{"kind":"form","key":"none"}}"#,
    )
    .refused(404, "KS-USAGE-014");

    let (_, digest) = w.open("form/leave");
    let a = w.delete("/definitions/form/leave", json!({ "baseDigest": digest }));
    assert_eq!((a.status, a.body.as_str()), (204, ""));
    assert!(!w.root().join("forms/leave.json").exists());
    // One whose file is already gone can still be taken off the manifest.
    fs::remove_file(w.root().join("forms/holiday.json")).unwrap();
    let a = w.delete("/definitions/form/holiday", json!({ "baseDigest": null }));
    assert_eq!(a.status, 204);
    assert_eq!(
        w.get("/app").json()["manifest"]["definitions"],
        json!({ "workflows": ["approval"] })
    );
}

#[test]
fn it_renames_with_the_manifest_in_step() {
    let w = World::new();
    w.post("/definitions", r#"{"kind":"form","key":"other"}"#);
    let a = w.post(
        "/definitions/form/leave/rename",
        r#"{"newKey":"absence","tab":"t"}"#,
    );
    assert_eq!(a.status, 200, "{}", a.body);
    assert_eq!(
        a.json(),
        json!({ "kind": "form", "key": "absence", "path": "forms/absence.json",
                "changed": ["forms/absence.json", "forms/leave.json", "plugin.json"] })
    );
    assert_eq!(w.open("form/absence").0["definition"]["formId"], "absence");
    assert_eq!(
        w.get("/app").json()["manifest"]["definitions"],
        json!({ "forms": ["absence", "other"] })
    );
    let rename = "/definitions/form/absence/rename";
    w.post(rename, r#"{"newKey":"other"}"#)
        .refused(409, "KS-USAGE-013");
    w.post("/definitions/form/leave/rename", r#"{"newKey":"x"}"#)
        .refused(404, "KS-USAGE-014");
    w.post(rename, r#"{"newKey":"../x"}"#)
        .refused(403, "KS-SRV-701");
    w.post(rename, "{}").refused(400, "KS-SRV-708");
    w.post(rename, r#"{"newKey":"absence"}"#)
        .refused(422, "KS-USAGE-016");
}

#[test]
fn the_manifest_is_saved_but_for_its_definitions() {
    let w = World::new();
    let app = w.get("/app").json();
    let mut manifest = app["manifest"].clone();
    manifest["version"] = json!("0.2.0");
    manifest["definitions"] = json!({ "forms": ["leave", "ghost"] });
    let save = json!({ "body": manifest, "baseDigest": app["manifestDigest"] });
    let a = w.put("/manifest", save.clone());
    assert_eq!(a.status, 200, "{}", a.body);
    let now = w.get("/app").json();
    assert_eq!(now["manifestDigest"], a.json()["digest"]);
    assert_eq!(now["manifest"]["version"], "0.2.0");
    assert_eq!(
        now["manifest"]["definitions"],
        json!({ "forms": ["leave"] })
    );
    let a = w.put("/manifest", save);
    a.refused(409, "KS-SRV-709");
    assert_eq!(a.json()["current"]["body"]["version"], "0.2.0");
}

#[test]
fn s4_s5_writes_and_the_feed_are_guarded_too() {
    let w = World::new();
    let before = w.file("forms/leave.json");
    let (host, bearer) = (w.host(), w.bearer());
    let json = "Content-Type: application/json";
    for (method, path) in [
        ("PUT", "/definitions/form/leave"),
        ("DELETE", "/definitions/form/leave"),
        ("POST", "/definitions"),
        ("POST", "/definitions/form/leave/rename"),
        ("PUT", "/manifest"),
    ] {
        let line = format!("{method} {API}{path}");
        w.raw(&line, &[&host, json], "{}")
            .refused(401, "KS-SRV-705");
        w.raw(&line, &[&host, &bearer], "{}")
            .refused(415, "KS-SRV-706");
        let evil = "Origin: http://evil.example";
        w.raw(&line, &[&host, &bearer, json, evil], "{}")
            .refused(403, "KS-SRV-704");
    }
    assert_eq!(w.file("forms/leave.json"), before);

    // The feed takes the token in its address, and only there.
    let line = format!("GET {API}/events");
    w.raw(&line, &[&host, &bearer], "")
        .refused(401, "KS-SRV-705");
    for query in [
        "token=".to_string(),
        format!("token={}x", w.token),
        format!("x=1&token={}", w.token),
    ] {
        w.raw(&format!("{line}?{query}"), &[&host], "")
            .refused(401, "KS-SRV-705");
    }
}

#[test]
fn s6_nothing_outside_the_app_is_written() {
    let w = World::new();
    let secret = w.app.path().join("secret.json");
    let before = fs::read_to_string(&secret).unwrap();
    let digest = studio_core::canonical::digest(before.as_bytes());
    let up = "/definitions/form/..%2F..%2Fsecret";
    let save = json!({ "body": {}, "baseDigest": digest });
    w.put(up, save.clone()).refused(403, "KS-SRV-701");
    w.delete(up, json!({ "baseDigest": digest }))
        .refused(403, "KS-SRV-701");
    for body in [
        r#"{"kind":"form","key":"../../new"}"#,
        r#"{"kind":"form","key":"x","from":{"kind":"form","key":"../../secret"}}"#,
    ] {
        w.post("/definitions", body).refused(403, "KS-SRV-701");
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&secret, w.root().join("forms/secret.json")).unwrap();
        w.put("/definitions/form/secret", save)
            .refused(403, "KS-SRV-701");
        // A folder that is a link, and a link that leads nowhere yet.
        fs::create_dir(w.app.path().join("other")).unwrap();
        fs::remove_dir(w.root().join("lists")).unwrap();
        symlink(w.app.path().join("other"), w.root().join("lists")).unwrap();
        symlink(
            w.app.path().join("later.json"),
            w.root().join("menus/m.json"),
        )
        .unwrap();
        // A file that would be rewritten, as it names what is renamed.
        let w2 = World::new();
        w2.post("/definitions", r#"{"kind":"document-type","key":"LEAVE"}"#);
        let pr = w2.root().join("document-types/leave.json");
        let mut body: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&pr).unwrap()).unwrap();
        body["formKey"] = json!("leave");
        let outside = w2.app.path().join("outside.json");
        fs::write(&outside, body.to_string()).unwrap();
        fs::remove_file(&pr).unwrap();
        symlink(&outside, &pr).unwrap();
        w2.post("/definitions/form/leave/rename", r#"{"newKey":"absence"}"#)
            .refused(403, "KS-SRV-701");
        assert_eq!(fs::read_to_string(&outside).unwrap(), body.to_string());
        assert!(w2.root().join("forms/leave.json").exists());
        for (kind, key) in [("list", "x"), ("menu", "m")] {
            let body = json!({ "kind": kind, "key": key }).to_string();
            w.post("/definitions", &body).refused(403, "KS-SRV-701");
        }
        assert_eq!(fs::read_dir(w.app.path().join("other")).unwrap().count(), 0);
        // The manifest itself.
        let outside = w.app.path().join("plugin.json");
        fs::rename(w.root().join("plugin.json"), &outside).unwrap();
        symlink(&outside, w.root().join("plugin.json")).unwrap();
        w.post("/definitions", r#"{"kind":"form","key":"new"}"#)
            .refused(422, "KS-SRV-701");
        assert_eq!(w.get("/app").json()["manifest"], Value::Null);
    }
    assert_eq!(fs::read_to_string(&secret).unwrap(), before);
    assert!(!w.app.path().join("new.json").exists());
}

#[test]
fn the_feed_tells_outside_changes_from_the_studios_own() {
    let w = World::new();
    let repo = w.app.path();
    git(repo, &["init", "-q", "-b", "work"]);
    git(repo, &["add", "."]);
    git(repo, &["commit", "-qm", "x"]);
    let (body, digest) = w.open("form/leave");
    let mut one = w.listen();
    let mut two = w.listen();

    let mut edited = body.clone();
    edited["title"] = json!("Mine");
    let save = json!({ "body": edited, "baseDigest": digest, "tab": "t1" });
    let saved = w.put("/definitions/form/leave", save).json();
    for events in [&mut one, &mut two] {
        assert_eq!(
            events.next().unwrap(),
            (
                "file-changed".into(),
                json!({ "kind": "form", "key": "leave", "digest": saved["digest"],
                        "origin": "studio", "writer": "t1" })
            )
        );
    }

    fs::write(w.root().join("forms/leave.json"), form("Outside")).unwrap();
    let (name, data) = one.next().unwrap();
    assert_eq!(name, "file-changed");
    assert_eq!(data["origin"], "external");
    assert_eq!(data.get("writer"), None);
    assert_eq!(data["digest"], w.open("form/leave").1);

    fs::write(
        w.root().join("document-types/pr.json"),
        r#"{"typeCode":"PR"}"#,
    )
    .unwrap();
    assert_eq!(
        one.next().unwrap(),
        (
            "file-added".into(),
            json!({ "kind": "document-type", "key": "PR" })
        )
    );
    // An outside change that a save comes upon is not taken for the saving
    // tab's, which would ignore it.
    let (body, digest) = w.open("form/leave");
    fs::write(
        w.root().join("document-types/pr.json"),
        r#"{"typeCode":"PR","name":"Theirs"}"#,
    )
    .unwrap();
    let save = json!({ "body": body, "baseDigest": digest, "tab": "t1" });
    assert_eq!(w.put("/definitions/form/leave", save).status, 200);
    let told = [one.next().unwrap().1, one.next().unwrap().1];
    let who = |key: &str| &told.iter().find(|d| d["key"] == key).unwrap()["origin"];
    assert_eq!(
        (who("PR"), who("leave")),
        (&json!("external"), &json!("studio"))
    );

    fs::write(w.root().join("document-types/pr.json"), "{").unwrap();
    let (name, data) = one.next().unwrap();
    assert_eq!(
        (name.as_str(), &data["key"]),
        ("file-changed", &json!("PR"))
    );
    let (name, data) = one.next().unwrap();
    assert_eq!(name, "invalid-file");
    assert_eq!(data["path"], "document-types/pr.json");
    fs::remove_file(w.root().join("document-types/pr.json")).unwrap();
    assert_eq!(
        one.next().unwrap(),
        (
            "file-removed".into(),
            json!({ "kind": "document-type", "key": "PR" })
        )
    );

    let new = r#"{"kind":"list","key":"mine"}"#;
    assert_eq!(w.post("/definitions", new).status, 201);
    let mut names = [one.next().unwrap().0, one.next().unwrap().0];
    names.sort();
    assert_eq!(names, ["file-added", "manifest-changed"]);

    git(repo, &["checkout", "-qb", "other"]);
    let (name, data) = one.next().unwrap();
    assert_eq!(name, "git-changed");
    assert_eq!(data, json!({ "branch": "other", "dirty": true }));

    // A page still listening does not keep the server from stopping.
    drop(w);
    assert_eq!(one.next(), None);
}

#[test]
fn text_is_saved_with_the_numbers_it_holds() {
    let w = World::new();
    let one = w.get("/definitions/form/leave").json();
    let text = one["text"].as_str().unwrap();
    // More than a browser's numbers can tell apart.
    let edited = text.replace(
        "\"label\": \"A\"",
        "\"label\": \"A\", \"max\": 9007199254740993",
    );
    let save = json!({ "text": edited, "baseDigest": one["digest"] });
    let a = w.put("/definitions/form/leave", save).json();
    assert_eq!(a["text"], json!(w.file("forms/leave.json")), "{a}");
    assert!(w.file("forms/leave.json").contains("9007199254740993"));

    let before = w.file("forms/leave.json");
    for text in ["{", "[]", ""] {
        let save = json!({ "text": text, "baseDigest": a["digest"] });
        w.put("/definitions/form/leave", save)
            .refused(422, "KS-WSP-010");
    }
    assert_eq!(w.file("forms/leave.json"), before);
    let check = json!({ "kind": "form", "key": "leave", "text": "{}" }).to_string();
    assert_eq!(w.post("/validate/body", &check).json()["ok"], false);
}

#[test]
fn a_code_is_exchanged_for_the_token_by_a_page_of_ours_only() {
    let w = World::new();
    let (host, json) = (w.host(), "Content-Type: application/json");
    let line = format!("POST {API}/session");
    for body in ["{}", r#"{"code":""}"#, r#"{"code":"guess"}"#] {
        w.raw(&line, &[&host, json], body)
            .refused(401, "KS-SRV-705");
    }
    w.raw(&line, &[&host], "{}").refused(415, "KS-SRV-706");
    let evil = "Origin: http://evil.example";
    w.raw(&line, &[&host, json, evil], "{}")
        .refused(403, "KS-SRV-704");
}

#[cfg(feature = "ui")]
#[test]
fn the_pages_need_no_token_and_lead_nowhere_else() {
    let w = World::new();
    let host = w.host();
    let page = w.raw("GET /", &[&host], "");
    assert_eq!(page.status, 200);
    assert!(page.head.contains("content-type: text/html"));
    assert!(page.head.contains("cache-control: no-store"));
    let script = page.body.split('"').find(|s| s.ends_with(".js")).unwrap();
    let a = w.raw(&format!("GET {script}"), &[&host], "");
    assert_eq!(a.status, 200);
    assert!(a.head.contains("immutable"), "{}", a.head);
    assert!(a.head.contains("content-security-policy"));
    for path in [
        "/assets/none.js",
        "/assets/../index.html",
        "/assets/..%2F..%2Fpackage.json",
        "/.vite/manifest.json",
    ] {
        w.raw(&format!("GET {path}"), &[&host], "")
            .refused(404, "KS-SRV-702");
    }
}
