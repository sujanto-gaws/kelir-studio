//! Phase 1's read path end to end: the `kelir` binary against the stub Kelir.

mod common;

use std::fs;
use std::process::Command;

use common::{World, kelir, text};
use kelir_stub::State;
use serde_json::{Value, json};

#[test]
fn adopting_a_document_type_writes_its_app_by_key() {
    let w = World::new(State::fixture());
    let out = w.adopt();
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("pulled 6 definitions from dev (Kelir 1.0.2, tenant ACME)\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("  + forms/purchase_requisition.json"),
        "{stdout}"
    );
    assert!(stdout.contains("r5 PUBLISHED"), "{stdout}");
    assert!(stdout.contains(
        "note: document-types/pr.json: pins form purchase_requisition r4; latest live is r5"
    ));

    assert_eq!(
        w.file("document-types/pr.json"),
        r#"{
  "category": "PROCUREMENT",
  "defaultSecurityLevel": "INTERNAL",
  "formKey": "purchase_requisition",
  "listKey": "my_requisitions",
  "name": "Purchase Requisition",
  "numberingRule": {
    "gapPolicy": "GAPLESS",
    "ruleTemplate": "PR-{year}-{sequence}",
    "sequencePadding": 4,
    "sequenceScope": "YEAR"
  },
  "status": "ACTIVE",
  "typeCode": "PR",
  "workflows": [
    {
      "priority": 1,
      "workflowKey": "pr_approval"
    }
  ]
}
"#
    );
    // The form is the latest live revision, its definition as Kelir orders it.
    let form = w.file("forms/purchase_requisition.json");
    assert!(form.starts_with(
        "{\n  \"definition\": {\n    \"title\": \"Purchase Requisition\",\n    \"formId\""
    ));
    assert!(form.contains("\"label\": \"Items\""));
    assert_eq!(
        w.json_file("menus/procurement_my_requisitions.json"),
        json!({ "isEnabled": true, "label": "My requisitions", "menuKey": "procurement_my_requisitions",
                "parentMenuKey": "procurement", "routePath": "/lists/my_requisitions", "sortOrder": 0 })
    );
    let manifest = w.json_file("plugin.json");
    assert_eq!(
        manifest["definitions"],
        json!({ "documentTypes": ["PR"], "forms": ["purchase_requisition"], "lists": ["my_requisitions"],
                "menus": ["procurement", "procurement_my_requisitions"], "workflows": ["pr_approval"] })
    );
    assert_eq!(
        manifest["externals"],
        json!([{ "key": "home", "kind": "menu" }]),
        "a CORE parent is external"
    );
    let stub = w.stub.state.lock().unwrap();
    assert_eq!(
        stub.calls("GET forms/{id}"),
        1,
        "bodies are read by id, once each"
    );
}

#[test]
fn a_second_pull_with_no_remote_change_writes_nothing() {
    let w = World::new(State::fixture());
    w.adopt();
    let before: Vec<String> = [
        "plugin.json",
        "forms/purchase_requisition.json",
        "document-types/pr.json",
    ]
    .iter()
    .map(|p| w.file(p))
    .collect();
    let out = w.run(&["pull", "--env", "dev", "--format", "json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["schema"], "kelir-studio/pull-report@1");
    assert_eq!(report["manifestChanged"], false);
    for d in report["definitions"].as_array().unwrap() {
        assert_eq!(d["outcome"], "unchanged", "{d}");
    }
    let after: Vec<String> = [
        "plugin.json",
        "forms/purchase_requisition.json",
        "document-types/pr.json",
    ]
    .iter()
    .map(|p| w.file(p))
    .collect();
    assert_eq!(before, after);
}

/// KARF §5: a file may hold `$schema`, an editor's hint. It is the file's own.
#[test]
fn a_pull_keeps_the_schema_hint_a_file_holds() {
    let w = World::new(State::fixture());
    w.adopt();
    let files = ["forms/purchase_requisition.json", "document-types/pr.json"];
    for file in files {
        let hinted = w.file(file).replacen(
            "{\n",
            "{\n  \"$schema\": \"https://example.invalid/hint.json\",\n",
            1,
        );
        std::fs::write(w.app.path().join(file), hinted).unwrap();
    }
    assert!(w.run(&["fmt"]).status.success());
    let before: Vec<String> = files.iter().map(|p| w.file(p)).collect();
    assert!(before.iter().all(|f| f.contains("\"$schema\"")));

    let out = w.run(&["pull", "--env", "dev", "--format", "json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    for d in report["definitions"].as_array().unwrap() {
        assert_eq!(d["outcome"], "unchanged", "{d}");
    }
    let after: Vec<String> = files.iter().map(|p| w.file(p)).collect();
    assert_eq!(before, after);

    // And where the tenant did change, the hint stays with what is written.
    w.stub.state.lock().unwrap().document_types[0]["name"] = json!("Requisition");
    assert!(w.run(&["pull", "--env", "dev"]).status.success());
    let pulled = w.file("document-types/pr.json");
    assert!(
        pulled.contains("\"Requisition\"") && pulled.contains("\"$schema\""),
        "{pulled}"
    );
}

#[test]
fn diff_is_clean_after_a_pull_and_names_a_local_change() {
    let w = World::new(State::fixture());
    w.adopt();
    let out = w.run(&["diff", "--env", "dev", "--exit-code"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(
        stdout
            .lines()
            .any(|l| l == "= forms/purchase_requisition.json"),
        "{stdout}"
    );
    let note = stdout
        .lines()
        .find(|l| l.starts_with("! forms/purchase_requisition.json"))
        .expect(&stdout);
    assert!(note.ends_with("  draft r6 is newer than live r5"), "{note}");

    let path = w.app.path().join("forms/purchase_requisition.json");
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("\"Items\"", "\"Line items\"");
    fs::write(&path, edited).unwrap();
    let out = w.run(&["diff", "--env", "dev", "--exit-code"]);
    assert_eq!(out.status.code(), Some(10));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("~ forms/purchase_requisition.json"),
        "{stdout}"
    );
    assert!(stdout.contains("(remote r5 PUBLISHED)"), "{stdout}");
    assert!(
        stdout.contains("~ /definition/components/1/label  \"Items\" → \"Line items\""),
        "{stdout}"
    );

    let out = w.run(&[
        "diff",
        "--env",
        "dev",
        "--only",
        "form/purchase_requisition",
        "--unified",
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(0), "--exit-code was not given");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["schema"], "kelir-studio/diff@1");
    assert_eq!(report["hasChanges"], true);
    let def = &report["definitions"][0];
    assert_eq!(def["state"], "differs");
    assert_eq!(def["changes"][0]["op"], "replace");
    let unified = def["unified"].as_str().unwrap();
    assert!(unified.starts_with(
        "--- remote/forms/purchase_requisition.json\n+++ local/forms/purchase_requisition.json\n"
    ));
    assert!(
        unified
            .lines()
            .any(|l| l.starts_with('+') && l.ends_with("\"label\": \"Line items\",")),
        "{unified}"
    );
    assert!(
        unified
            .lines()
            .any(|l| l.starts_with('-') && l.ends_with("\"label\": \"Items\",")),
        "{unified}"
    );
}

#[test]
fn diff_marks_a_file_that_is_not_remote() {
    let w = World::new(State::fixture());
    w.adopt();
    w.stub
        .state
        .lock()
        .unwrap()
        .menus
        .retain(|m| m["menuKey"] != "procurement_my_requisitions");
    let out = w.run(&["diff", "--env", "dev"]);
    assert!(
        text(&out.stdout).contains("+ menus/procurement_my_requisitions.json"),
        "{}",
        text(&out.stdout)
    );
}

#[test]
fn prune_deletes_a_file_whose_definition_is_gone_and_otherwise_keeps_it() {
    let w = World::new(State::fixture());
    w.adopt();
    w.stub
        .state
        .lock()
        .unwrap()
        .menus
        .retain(|m| m["menuKey"] != "procurement_my_requisitions");
    let out = w.run(&["pull", "--env", "dev"]);
    assert!(out.status.success());
    assert!(
        text(&out.stdout)
            .contains("note: menus/procurement_my_requisitions.json is not live on dev; kept")
    );
    assert!(
        w.app
            .path()
            .join("menus/procurement_my_requisitions.json")
            .exists()
    );

    let out = w.run(&["pull", "--env", "dev", "--prune"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    assert!(text(&out.stdout).contains("  - menus/procurement_my_requisitions.json"));
    assert!(
        !w.app
            .path()
            .join("menus/procurement_my_requisitions.json")
            .exists()
    );
    assert_eq!(
        w.json_file("plugin.json")["definitions"]["menus"],
        json!(["procurement"])
    );
}

/// A manifest is read from a repository that may be anybody's, and files are
/// removed by the keys it lists.
#[test]
fn a_key_that_is_a_path_out_of_the_app_is_refused_before_anything_is_removed() {
    let w = World::new(State::fixture());
    w.adopt();
    let outside = w
        .app
        .path()
        .parent()
        .unwrap()
        .join("kelir-test-outside.json");
    std::fs::write(&outside, "{}").unwrap();
    let mut manifest = w.json_file("plugin.json");
    manifest["definitions"]["menus"]
        .as_array_mut()
        .unwrap()
        .push(json!("../../kelir-test-outside"));
    std::fs::write(
        w.app.path().join("plugin.json"),
        serde_json::to_string_pretty(&manifest).unwrap(),
    )
    .unwrap();
    for command in [
        &["pull", "--env", "dev", "--prune"][..],
        &["diff", "--env", "dev"],
        &["plan", "--env", "dev"],
    ] {
        let out = w.run(command);
        assert_eq!(out.status.code(), Some(2), "{command:?}");
        assert!(
            text(&out.stderr).contains("KS-WSP-004"),
            "{command:?}: {}",
            text(&out.stderr)
        );
    }
    let kept = outside.exists();
    std::fs::remove_file(&outside).ok();
    assert!(kept, "a file outside the app was removed");
}

#[test]
fn include_drafts_takes_the_newest_revision_and_dry_run_writes_nothing() {
    let w = World::new(State::fixture());
    w.adopt();
    let before = w.file("forms/purchase_requisition.json");
    let out = w.run(&[
        "pull",
        "--env",
        "dev",
        "--only",
        "form/purchase_requisition",
        "--include-drafts",
        "--dry-run",
    ]);
    assert!(out.status.success());
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("would pull 1 definition from dev"),
        "{stdout}"
    );
    assert!(
        stdout.contains("~ forms/purchase_requisition.json  r6 DRAFT"),
        "{stdout}"
    );
    assert_eq!(w.file("forms/purchase_requisition.json"), before);

    let out = w.run(&[
        "pull",
        "--env",
        "dev",
        "--only",
        "form/purchase_requisition",
        "--include-drafts",
    ]);
    assert!(out.status.success());
    assert!(
        w.file("forms/purchase_requisition.json")
            .contains("\"label\": \"Line items\"")
    );
}

#[test]
fn a_reference_with_no_portable_key_refuses_the_whole_pull() {
    let mut state = State::fixture();
    for form in &mut state.forms {
        form["entityId"] = json!("e-1");
    }
    let w = World::new(state);
    let out = w.run(&["pull", "--env", "dev", "--from-document-type", "PR"]);
    assert_eq!(out.status.code(), Some(2));
    let stderr = text(&out.stderr);
    assert!(stderr.contains("error[KS-PULL-009]"), "{stderr}");
    assert!(
        stderr.contains("in forms/purchase_requisition.json#/entityId"),
        "{stderr}"
    );
    assert!(
        !w.app.path().join("document-types/pr.json").exists(),
        "nothing was written"
    );
    assert_eq!(w.json_file("plugin.json")["definitions"], json!({}));
}

#[test]
fn the_version_gate_refuses_kelir_outside_1x_with_exit_7() {
    for version in ["0.9.0", "2.0.0"] {
        let mut state = State::fixture();
        state.version = version.into();
        let w = World::new(state);
        let out = w.run(&["pull", "--env", "dev", "--format", "json"]);
        assert_eq!(out.status.code(), Some(7), "for {version}");
        let error: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(error["schema"], "kelir-studio/error@1");
        assert_eq!(error["code"], "KS-ENV-007");
        let stub = w.stub.state.lock().unwrap();
        assert_eq!(stub.calls("GET forms"), 0, "no call after the gate refused");
    }
}

#[test]
fn credentials_kelir_refuses_exit_5() {
    let w = World::new(State::fixture());
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_kelir"));
    let out = cmd
        .current_dir(w.app.path())
        .args(["pull", "--env", "dev"])
        .env_remove("KELIR_TOKEN")
        .env("KELIR_TOKEN_DEV", "not-a-token")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(5));
    assert!(
        text(&out.stderr).contains("error[KS-AUTH-502]"),
        "{}",
        text(&out.stderr)
    );
}

#[test]
fn usage_errors_exit_1() {
    let w = World::new(State::fixture());
    let out = w.run(&["pull"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("needs --env"));
    let out = w.run(&["pull", "--env", "dev", "--only", "widget/x"]);
    assert_eq!(out.status.code(), Some(1));
    let out = w.run(&["diff", "--env", "nowhere"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stderr).contains("known: dev"));
}

#[test]
fn whoami_names_the_user_target_and_read_grants() {
    let w = World::new(State::fixture());
    let out = w.run(&["whoami", "--env", "dev"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let first = stdout.lines().next().unwrap();
    assert!(first.starts_with("dev  http://127.0.0.1:"), "{first}");
    assert!(
        first.ends_with("tenant ACME  Kelir 1.0.2 (a1b2c3d)"),
        "{first}"
    );
    assert!(stdout.contains("user andi (via KELIR_TOKEN)"), "{stdout}");
    assert!(stdout.contains("rad:form:read"), "{stdout}");
    assert!(!stdout.contains("missing"), "{stdout}");
}

#[test]
fn a_pulled_app_validates_offline() {
    let w = World::new(State::fixture());
    w.adopt();
    // No token and no reachable Kelir: validate needs neither (FR-VAL-001).
    fs::remove_file(w.app.path().join("kelir.envs.json")).unwrap();
    let out = kelir(w.app.path(), &["validate"], false);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    let stdout = text(&out.stdout);
    assert!(
        stdout.starts_with("ok: 6 definitions checked, 0 errors, 0 warnings\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("not checked offline: role liveness"),
        "{stdout}"
    );

    let out = kelir(w.app.path(), &["validate", "--format", "json"], false);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["schema"], "kelir-studio/validate@1");
    assert_eq!(report["ok"], true);
    assert_eq!(report["counts"], json!({ "error": 0, "warning": 0 }));
    assert_eq!(
        report["deferred"],
        json!(["role liveness", "department liveness", "lookup data"])
    );
}

#[test]
fn validate_reports_errors_with_exit_2_and_strict_fails_warnings() {
    let w = World::new(State::fixture());
    w.adopt();
    let form = w.app.path().join("forms/purchase_requisition.json");
    let edited = w.file("forms/purchase_requisition.json").replace(
        "\"formId\": \"purchase_requisition\"",
        "\"formId\": \"other\"",
    );
    fs::write(&form, edited).unwrap();
    let out = w.run(&["validate"]);
    assert_eq!(out.status.code(), Some(2));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("error[KS-VAL-101]: forms/purchase_requisition.json#/definition/formId: "),
        "{stdout}"
    );
    assert!(
        stdout.contains("failed: 6 definitions checked, 1 error, 0 warnings"),
        "{stdout}"
    );

    // A path filter reports only that file.
    let out = w.run(&["validate", "lists/my_requisitions.json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));

    // A warning passes, and fails under --strict.
    fs::write(
        &form,
        w.file("forms/purchase_requisition.json").replace(
            "\"formId\": \"other\"",
            "\"formId\": \"purchase_requisition\"",
        ),
    )
    .unwrap();
    let menu = w.app.path().join("menus/procurement_my_requisitions.json");
    fs::write(
        &menu,
        w.file("menus/procurement_my_requisitions.json")
            .replace("/lists/my_requisitions", "/lists/elsewhere"),
    )
    .unwrap();
    assert_eq!(w.run(&["validate"]).status.code(), Some(0));
    let out = w.run(&["validate", "--strict"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stdout).contains("warning[KS-VAL-151]"),
        "{}",
        text(&out.stdout)
    );
}

#[test]
fn validate_names_kelirs_own_rule_code() {
    let w = World::new(State::fixture());
    w.adopt();
    let edited = w
        .file("workflows/pr_approval.json")
        .replace("\"OWNER\"", "\"nobody\"");
    fs::write(w.app.path().join("workflows/pr_approval.json"), edited).unwrap();

    let out = w.run(&["validate"]);
    assert_eq!(out.status.code(), Some(2));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains(
            "error[KS-VAL-100]: workflows/pr_approval.json#/definition/transitions/0/allowedBy: "
        ),
        "{stdout}"
    );
    assert!(stdout.contains(" (INVALID_DEFINITION)\n"), "{stdout}");

    let out = w.run(&["validate", "--format", "json"]);
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let v = &report["violations"][0];
    assert_eq!(v["code"], "KS-VAL-100");
    assert_eq!(v["kelirCode"], "INVALID_DEFINITION");
    assert_eq!(v["pointer"], "/definition/transitions/0/allowedBy");
}

#[test]
fn fmt_check_names_what_fmt_rewrites() {
    let w = World::new(State::fixture());
    w.adopt();
    let list = w.app.path().join("lists/my_requisitions.json");
    let compact: Value = serde_json::from_str(&w.file("lists/my_requisitions.json")).unwrap();
    fs::write(&list, compact.to_string()).unwrap();

    let out = w.run(&["validate"]);
    assert!(
        text(&out.stdout).contains("warning[KS-WSP-006]: lists/my_requisitions.json"),
        "{}",
        text(&out.stdout)
    );
    let out = w.run(&["fmt", "--check"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(
        text(&out.stdout),
        "would rewrite lists/my_requisitions.json\n"
    );
    let out = w.run(&["fmt"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(text(&out.stdout), "rewrote lists/my_requisitions.json\n");
    let out = w.run(&["fmt", "--check"]);
    assert_eq!(out.status.code(), Some(0));
    let out = w.run(&[
        "diff",
        "--env",
        "dev",
        "--exit-code",
        "--only",
        "list/my_requisitions",
    ]);
    assert_eq!(out.status.code(), Some(0), "fmt changed bytes, not content");
}

/// The fixture, plus a second document type sharing PR's form and workflow,
/// a list and a menu no document type brings, and a form with only a draft.
fn tenant_for_backup() -> State {
    let mut s = State::fixture();
    s.document_types.push(json!({
        "id": "t-2", "typeCode": "PO_LOCAL", "name": "Local purchase order", "description": null,
        "category": "PROCUREMENT", "formId": "f-4", "listId": null, "defaultSecurityLevel": "INTERNAL",
        "retentionPolicyId": null, "targetEntityType": null, "status": "ACTIVE",
        "workflows": [ { "workflowDefinitionId": "w-1", "conditionExpression": null, "priority": 1,
                         "validFrom": null, "validTo": null } ],
        "createdAt": "2026-12-01T00:00:00Z", "updatedAt": "2026-12-01T00:00:00Z"
    }));
    let mut archive = s.lists[0].clone();
    archive["id"] = json!("l-2");
    archive["listKey"] = json!("archive");
    archive["title"] = json!("Archive");
    s.lists.push(archive);
    let mut menu = s.menus[2].clone();
    menu["id"] = json!("m-3");
    menu["menuKey"] = json!("archive_menu");
    menu["routePath"] = json!("/lists/archive");
    s.menus.push(menu);
    let mut draft = s.forms[2].clone();
    draft["id"] = json!("f-9");
    draft["formKey"] = json!("draft_only");
    draft["revision"] = json!(1);
    draft["definition"]["formId"] = json!("draft_only");
    s.forms.push(draft);
    s
}

#[test]
fn pull_all_backs_up_a_folder_per_document_type_and_unassigned() {
    let w = World::new(tenant_for_backup());
    let out_dir = tempfile::tempdir().unwrap();
    let out = out_dir.path().join("backup");
    let out_arg = out.to_str().unwrap();

    let run = w.run(&["pull", "--env", "dev", "--all", "--out", out_arg]);
    assert_eq!(run.status.code(), Some(0), "{}", text(&run.stderr));
    let stdout = text(&run.stdout);
    assert!(
        stdout.starts_with("backed up 3 folders from dev (Kelir 1.0.2, tenant ACME) into "),
        "{stdout}"
    );
    assert!(
        stdout.contains("\n  po-local/    3 definitions, 3 new\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\n  pr/          6 definitions, 6 new\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\n  unassigned/  2 definitions, 2 new\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "note: unassigned/form/draft_only has no live revision on dev (newest r1 DRAFT)"
        ),
        "{stdout}"
    );

    // A shared form is in both folders, and each folder is an app of its own.
    assert_eq!(
        fs::read(out.join("pr/forms/purchase_requisition.json")).unwrap(),
        fs::read(out.join("po-local/forms/purchase_requisition.json")).unwrap()
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(out.join("unassigned/plugin.json")).unwrap()).unwrap();
    assert_eq!(manifest["pluginId"], "unassigned");
    assert_eq!(
        manifest["definitions"],
        json!({ "lists": ["archive"], "menus": ["archive_menu"] })
    );
    assert_eq!(
        manifest["externals"],
        json!([{ "key": "procurement", "kind": "menu" }])
    );
    let manifest: Value =
        serde_json::from_slice(&fs::read(out.join("po-local/plugin.json")).unwrap()).unwrap();
    assert_eq!(manifest["name"], "Local purchase order");
    assert_eq!(manifest["category"], "DOCUMENT_TYPE");
    for folder in ["pr", "po-local", "unassigned"] {
        let root = out.join(folder);
        let run = kelir(&root, &["validate", "--strict"], false);
        assert_eq!(
            run.status.code(),
            Some(0),
            "{folder}: {}",
            text(&run.stdout)
        );
    }

    // A second run writes nothing.
    let run = w.run(&["pull", "--env", "dev", "--all", "--out", out_arg]);
    assert_eq!(run.status.code(), Some(0));
    let stdout = text(&run.stdout);
    assert!(
        stdout.contains("\n  pr/          6 definitions\n"),
        "{stdout}"
    );
    assert!(
        !stdout.contains(" new") && !stdout.contains(" changed"),
        "{stdout}"
    );

    // A document type removed from the tenant leaves its folder, until --prune.
    w.stub
        .state
        .lock()
        .unwrap()
        .document_types
        .retain(|t| t["id"] != "t-2");
    let run = w.run(&["pull", "--env", "dev", "--all", "--out", out_arg]);
    assert_eq!(run.status.code(), Some(0));
    assert!(
        text(&run.stdout)
            .contains("  po-local/    its document type is gone; kept (--prune removes it)"),
        "{}",
        text(&run.stdout)
    );
    assert!(out.join("po-local/plugin.json").exists());
    let run = w.run(&["pull", "--env", "dev", "--all", "--out", out_arg, "--prune"]);
    assert_eq!(run.status.code(), Some(0));
    assert!(!out.join("po-local").exists());
    assert!(out.join("pr/plugin.json").exists());
}

#[test]
fn pull_all_reports_refusals_and_backs_up_the_rest() {
    let mut state = tenant_for_backup();
    // PO_LOCAL's list, and so the whole folder, is refused; so is a list in unassigned/.
    state.document_types[1]["listId"] = json!("l-3");
    let mut bound = state.lists[0].clone();
    bound["id"] = json!("l-3");
    bound["listKey"] = json!("bound_to_entity");
    bound["entityId"] = json!("e-1");
    state.lists.push(bound);
    state.lists[1]["entityId"] = json!("e-2");
    let w = World::new(state);
    let out_dir = tempfile::tempdir().unwrap();
    let out = out_dir.path().join("backup");

    let run = w.run(&[
        "pull",
        "--env",
        "dev",
        "--all",
        "--out",
        out.to_str().unwrap(),
    ]);
    assert_eq!(run.status.code(), Some(2));
    let stdout = text(&run.stdout);
    assert!(
        stdout.contains("\n  po-local/    refused; nothing written\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\n  pr/          6 definitions, 6 new\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("\n  unassigned/  1 definition, 1 new, 1 refused\n"),
        "{stdout}"
    );
    let stderr = text(&run.stderr);
    assert!(stderr.contains("error[KS-PULL-009]"), "{stderr}");
    assert!(
        stderr.contains(" in po-local/lists/bound_to_entity.json"),
        "{stderr}"
    );
    assert!(
        stderr.contains(" in unassigned/lists/archive.json"),
        "{stderr}"
    );
    assert!(!out.join("po-local").exists());
    assert!(out.join("unassigned/menus/archive_menu.json").exists());
    assert!(!out.join("unassigned/lists/archive.json").exists());
}

#[test]
fn pull_all_needs_out_and_takes_no_selector() {
    let w = World::new(State::fixture());
    let run = w.run(&["pull", "--env", "dev", "--all"]);
    assert_eq!(run.status.code(), Some(1), "{}", text(&run.stderr));
    let run = w.run(&[
        "pull", "--env", "dev", "--all", "--out", "x", "--only", "form/a",
    ]);
    assert_eq!(run.status.code(), Some(1), "{}", text(&run.stderr));
    assert!(!w.app.path().join("x").exists());
}

#[test]
fn pull_all_dry_run_writes_nothing() {
    let w = World::new(tenant_for_backup());
    let out_dir = tempfile::tempdir().unwrap();
    let out = out_dir.path().join("backup");
    let run = w.run(&[
        "pull",
        "--env",
        "dev",
        "--all",
        "--out",
        out.to_str().unwrap(),
        "--dry-run",
    ]);
    assert_eq!(run.status.code(), Some(0), "{}", text(&run.stderr));
    let stdout = text(&run.stdout);
    assert!(stdout.starts_with("would back up 3 folders"), "{stdout}");
    assert!(
        stdout.contains("\n  pr/          6 definitions, 6 new\n"),
        "{stdout}"
    );
    assert!(!out.exists());
}
