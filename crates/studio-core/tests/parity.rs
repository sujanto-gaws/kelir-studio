//! Parity (plan §6 criterion 2, System Design §15.3): for the rules that need
//! no tenant, `kelir validate` and Kelir give the same verdict, with the same
//! codes at the same places.
//!
//! `testdata/parity/cases.json` holds each definition with what Kelir answered
//! when it was recorded. `the_cli_agrees_with_kelirs_recorded_answers` needs no
//! server. `the_cli_agrees_with_a_running_kelir` asks a real one, and
//! `scripts/parity.sh` starts it. What is left out is in
//! `testdata/parity/excluded.md`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use reqwest::{Client, StatusCode};
use serde_json::{Map, Value, json};
use studio_core::kelir_rules;
use studio_core::model::Kind;

/// Refusals that need the tenant, which an offline check cannot give.
const TENANT_CODES: [&str; 2] = ["ROLE_NOT_LIVE", "DEPARTMENT_NOT_LIVE"];

/// Where, and Kelir's code.
type Refused = BTreeSet<(String, String)>;

fn corpus() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/parity/cases.json")
}

fn cases() -> Vec<Value> {
    serde_json::from_slice(&std::fs::read(corpus()).unwrap()).unwrap()
}

fn kind_of(case: &Value) -> Kind {
    Kind::from_name(case["kind"].as_str().unwrap()).unwrap()
}

/// The file a case stands for. A form's or a workflow's case holds the
/// `definition`; a document type's holds the whole file (KARF §5.3).
fn body_of(case: &Value) -> Map<String, Value> {
    match kind_of(case) {
        Kind::DocumentType => case["definition"].as_object().expect("a file").clone(),
        _ => Map::from_iter([("definition".to_string(), case["definition"].clone())]),
    }
}

fn cli(case: &Value) -> Refused {
    kelir_rules::check(kind_of(case), &body_of(case))
        .into_iter()
        .map(|r| (r.pointer, r.code))
        .collect()
}

#[test]
fn the_cli_agrees_with_kelirs_recorded_answers() {
    let cases = cases();
    for case in &cases {
        let recorded: Refused = case["refused"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let s = |name: &str| r[name].as_str().unwrap().to_string();
                (s("pointer"), s("code"))
            })
            .collect();
        assert_eq!(cli(case), recorded, "{}: {}", case["id"], case["note"]);
    }
    // A corpus of one verdict would prove nothing.
    for kind in ["form", "workflow", "document-type"] {
        for accepted in [true, false] {
            assert!(
                cases.iter().any(|c| c["kind"] == kind
                    && c["refused"].as_array().unwrap().is_empty() == accepted),
                "no {kind} case with accepted = {accepted}"
            );
        }
    }
}

/// A tenant of a real Kelir.
struct Kelir {
    http: Client,
    base: String,
    token: String,
    /// A live workflow for a document type's bindings to name.
    bound: tokio::sync::OnceCell<String>,
}

impl Kelir {
    async fn login() -> Kelir {
        let var = |name: &str| {
            std::env::var(name)
                .unwrap_or_else(|_| panic!("{name} is not set; run scripts/parity.sh"))
        };
        let base = format!("{}/api/v1", var("KELIR_PARITY_URL"));
        let http = Client::new();
        let answer: Value = http
            .post(format!("{base}/auth/login"))
            .json(&json!({ "username": var("KELIR_PARITY_USERNAME"),
                           "password": var("KELIR_PARITY_PASSWORD") }))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let token = answer["data"]["accessToken"]
            .as_str()
            .unwrap_or_else(|| panic!("login was refused: {answer}"))
            .to_string();
        Kelir {
            http,
            base,
            token,
            bound: tokio::sync::OnceCell::new(),
        }
    }

    async fn post(&self, path: &str, body: &Value) -> (StatusCode, Value) {
        self.send(reqwest::Method::POST, path, body).await
    }

    async fn send(&self, method: reqwest::Method, path: &str, body: &Value) -> (StatusCode, Value) {
        let answer = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await
            .unwrap();
        let status = answer.status();
        (status, answer.json().await.unwrap_or(Value::Null))
    }

    /// The pointers and codes of a 422's details, each path under `prefix`.
    fn details(
        key: &str,
        case: &Value,
        prefix: &str,
        status: StatusCode,
        answer: &Value,
    ) -> Refused {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{key}: {answer}");
        let details = answer["error"]["details"]
            .as_array()
            .unwrap_or_else(|| panic!("{key}: no details in {answer}"));
        assert!(!details.is_empty(), "{key}: {answer}");
        details
            .iter()
            .map(|d| {
                let path = format!("{prefix}{}", d["path"].as_str().unwrap());
                (
                    kelir_rules::pointer_of(&body_of(case), &path),
                    d["code"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    /// The id of a live workflow, made once from the corpus's first accepted one.
    async fn bound_workflow(&self) -> &str {
        self.bound
            .get_or_init(|| async {
                let cases = cases();
                let flow = cases
                    .iter()
                    .find(|c| {
                        c["kind"] == "workflow" && c["refused"].as_array().unwrap().is_empty()
                    })
                    .expect("an accepted workflow");
                let request = json!({ "workflowKey": "parity_bound", "name": "bound",
                                      "definition": flow["definition"] });
                let (status, answer) = self.post("/workflow/definitions", &request).await;
                assert_eq!(status, StatusCode::CREATED, "{answer}");
                let id = answer["data"]["id"].as_str().expect("an id").to_string();
                let path = format!("/workflow/definitions/{id}/publication");
                let (status, answer) = self.post(&path, &json!({})).await;
                assert!(status.is_success(), "{answer}");
                id
            })
            .await
    }

    /// What Kelir refuses of a document type's file: when the type is created,
    /// or, if it was, when its numbering rule is set. Kelir takes them in two
    /// requests, so a case is wrong in one of the two.
    async fn refuses_type(&self, key: &str, case: &Value) -> Refused {
        let file = body_of(case);
        let mut request = file.clone();
        let rule = request.remove("numberingRule");
        if let Some(Value::Array(bindings)) = request.get_mut("workflows") {
            let id = self.bound_workflow().await;
            for binding in bindings {
                let binding = binding.as_object_mut().expect("a binding");
                binding.remove("workflowKey");
                binding.insert("workflowDefinitionId".into(), json!(id));
            }
        }
        let (status, answer) = self.post("/document-types", &Value::Object(request)).await;
        if status != StatusCode::CREATED {
            return Self::details(key, case, "", status, &answer);
        }
        let Some(rule) = rule else {
            return Refused::new();
        };
        let id = answer["data"]["id"].as_str().expect("an id");
        let path = format!("/document-types/{id}/numbering-rule");
        let (status, answer) = self.send(reqwest::Method::PUT, &path, &rule).await;
        if status.is_success() {
            return Refused::new();
        }
        Self::details(key, case, "numberingRule.", status, &answer)
    }

    /// What Kelir refuses: at save, or at publish if it saved.
    async fn refuses(&self, key: &str, case: &Value) -> Refused {
        if kind_of(case) == Kind::DocumentType {
            return self.refuses_type(key, case).await;
        }
        let definition = &case["definition"];
        let (create, publish) = match kind_of(case) {
            Kind::Form => ("/rad/forms", "publish"),
            _ => ("/workflow/definitions", "publication"),
        };
        let request = match kind_of(case) {
            Kind::Form => json!({ "formKey": key, "title": key, "definition": definition }),
            _ => json!({ "workflowKey": key, "name": key, "definition": definition }),
        };
        let (mut status, mut answer) = self.post(create, &request).await;
        if status == StatusCode::CREATED {
            let id = answer["data"]["id"].as_str().expect("an id").to_string();
            (status, answer) = self
                .post(&format!("{create}/{id}/{publish}"), &json!({}))
                .await;
        }
        if status.is_success() {
            assert_ne!(key, "wf_dead_role", "Kelir published a role nobody has");
            return Refused::new();
        }
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{key}: {answer}");
        let details = answer["error"]["details"]
            .as_array()
            .unwrap_or_else(|| panic!("{key}: no details in {answer}"));
        assert!(!details.is_empty(), "{key}: {answer}");
        if key == "wf_dead_role" {
            // The filter below hides what this case is for.
            assert!(details.iter().any(|d| d["code"] == "ROLE_NOT_LIVE"));
        }
        details
            .iter()
            .map(|d| {
                (
                    kelir_rules::pointer_of(&body_of(case), d["path"].as_str().unwrap()),
                    d["code"].as_str().unwrap().to_string(),
                )
            })
            .filter(|(_, code)| !TENANT_CODES.contains(&code.as_str()))
            .collect()
    }
}

/// With `KELIR_PARITY_RECORD=1` it rewrites the recorded answers instead of
/// comparing the CLI with them. `KELIR_PARITY_FORMS` names Kelir's own
/// `parity/forms.json`, every form of which joins the run.
#[tokio::test]
#[ignore = "needs a running Kelir: scripts/parity.sh"]
async fn the_cli_agrees_with_a_running_kelir() {
    let kelir = Kelir::login().await;
    let mut cases = cases();
    let mut differ = Vec::new();

    for case in &mut cases {
        let key = case["id"].as_str().unwrap().to_string();
        let answered = kelir.refuses(&key, case).await;
        let ours = cli(case);
        if ours != answered {
            differ.push(format!("{key}\n  cli   {ours:?}\n  kelir {answered:?}"));
        }
        case["refused"] = answered
            .into_iter()
            .map(|(pointer, code)| json!({ "pointer": pointer, "code": code }))
            .collect();
    }
    let mut count = cases.len();
    if let Ok(path) = std::env::var("KELIR_PARITY_FORMS") {
        let forms: Vec<Value> = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert!(!forms.is_empty());
        for form in forms {
            let key = format!("kelir_{}", form["id"].as_str().unwrap().replace('-', "_"));
            let case = json!({ "kind": "form", "definition": form["definition"] });
            let (ours, answered) = (cli(&case), kelir.refuses(&key, &case).await);
            if ours != answered {
                differ.push(format!("{key}\n  cli   {ours:?}\n  kelir {answered:?}"));
            }
            count += 1;
        }
    }

    assert!(differ.is_empty(), "{}", differ.join("\n"));
    if std::env::var("KELIR_PARITY_RECORD").is_ok_and(|v| v == "1") {
        let mut text = serde_json::to_string_pretty(&cases).unwrap();
        text.push('\n');
        std::fs::write(corpus(), text).unwrap();
    } else {
        assert_eq!(
            cases,
            self::cases(),
            "the recorded answers are out of date; run scripts/parity.sh --record"
        );
    }
    println!("{count} definitions, the same verdict from both");
}
