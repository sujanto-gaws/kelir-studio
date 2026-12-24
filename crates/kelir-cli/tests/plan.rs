//! `kelir plan` end to end: the `kelir` binary against the stub Kelir.

mod common;

use std::fs;

use common::{World, edit, ours, relabel_the_form, text};
use serde_json::{Value, json};

/// Who may submit, in the fixture's workflow.
fn submitter(w: &World, rule: &str) {
    edit(
        w,
        "workflows/pr_approval.json",
        "\"allowedBy\": \"OWNER\"",
        &format!("\"allowedBy\": {rule}"),
    );
}

/// Every problem the published schema has with a plan.
fn schema_errors(plan: &Value) -> Vec<String> {
    let schema: Value = serde_json::from_str(include_str!("../../../schema/plan-1.json")).unwrap();
    jsonschema::validator_for(&schema)
        .expect("plan-1.json is a JSON Schema")
        .iter_errors(plan)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect()
}

fn definitions(w: &World) -> (Vec<Value>, Vec<Value>) {
    let s = w.stub.state.lock().unwrap();
    (s.forms.clone(), s.workflows.clone())
}

#[test]
fn a_pulled_app_plans_nothing() {
    let w = World::new(ours());
    w.adopt();
    let out = w.run(&["plan", "--env", "dev", "--detailed-exitcode"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "Plan for purchase-requisition 0.1.0 → dev (Kelir 1.0.2, tenant ACME)\n\n\
         no change: form purchase_requisition, workflow pr_approval, document-type PR, \
         list my_requisitions, menus ×2\n\n\
         0 to stage, 0 to go live, 0 blocked.\n"
    );
}

#[test]
fn an_edited_form_is_drafted_published_and_rebound() {
    let w = World::new(ours());
    w.adopt();
    edit(
        &w,
        "forms/purchase_requisition.json",
        "\"label\": \"Items\"",
        "\"label\": \"Goods\"",
    );
    let out = w.run(&["plan", "--env", "dev"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        "Plan for purchase-requisition 0.1.0 → dev (Kelir 1.0.2, tenant ACME)\n\n\
         apply (drafts, invisible to users)\n   \
         1  revise        form purchase_requisition  r5 PUBLISHED → new draft\n        \
         ~ /definition/components/1/label  \"Items\" → \"Goods\"\n\n\
         publish (go live)\n   \
         2  go-live       form purchase_requisition  r5 → the draft of step 1 goes live\n   \
         3  rebind        document-type PR           form purchase_requisition → its latest live revision\n\n\
         no change: workflow pr_approval, list my_requisitions, menus ×2\n\n\
         1 to stage, 2 to go live, 0 blocked.\n"
    );
    let out = w.run(&["plan", "--env", "dev", "--detailed-exitcode"]);
    assert_eq!(out.status.code(), Some(10));
}

#[test]
fn an_empty_tenant_gets_everything_in_dependency_order() {
    let w = World::new(ours());
    w.adopt();
    {
        let mut s = w.stub.state.lock().unwrap();
        s.forms.clear();
        s.workflows.clear();
        s.lists.clear();
        s.document_types.clear();
        s.numbering.clear();
        s.menus.retain(|m| m["source"] == "CORE");
    }
    let out = w.run(&["plan", "--env", "dev"]);
    let stdout = text(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{stdout}{}", text(&out.stderr));
    let steps: Vec<String> = stdout
        .lines()
        .filter(|l| l.starts_with("   ") && !l.starts_with("     "))
        .map(|l| l.split_whitespace().take(4).collect::<Vec<_>>().join(" "))
        .collect();
    assert_eq!(
        steps,
        [
            "1 create form purchase_requisition",
            "2 create workflow pr_approval",
            "3 go-live form purchase_requisition",
            "4 go-live workflow pr_approval",
            "5 create list my_requisitions",
            "6 create document-type PR",
            "7 numbering document-type PR",
            "8 create menu procurement",
            "9 create menu procurement_my_requisitions",
        ]
    );
}

#[test]
fn another_accounts_form_is_blocked_until_adopted() {
    let mut s = ours();
    for f in &mut s.forms {
        f["publishedBy"] = json!("u-9");
    }
    let w = World::new(s);
    w.adopt();
    edit(
        &w,
        "forms/purchase_requisition.json",
        "\"label\": \"Items\"",
        "\"label\": \"Goods\"",
    );
    let out = w.run(&["plan", "--env", "dev"]);
    assert_eq!(out.status.code(), Some(4));
    let stdout = text(&out.stdout);
    assert!(
        stdout.contains("KS-PLAN-201  form purchase_requisition  key in use: r5 is live"),
        "{stdout}"
    );
    assert!(stdout.contains("hint: pass --adopt"), "{stdout}");

    let out = w.run(&["plan", "--env", "dev", "--adopt"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));

    // An older revision of ours makes it the app's: now it has drifted.
    w.stub.state.lock().unwrap().forms[0]["publishedBy"] = json!("u-1");
    let out = w.run(&["plan", "--env", "dev"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        text(&out.stdout).contains("warning: form/purchase_requisition: someone else published"),
        "{}",
        text(&out.stdout)
    );
    edit(
        &w,
        "kelir.envs.json",
        "\"tenant\": \"ACME\"",
        "\"account\": \"andi\",\n      \"tenant\": \"ACME\"",
    );
    let out = w.run(&["plan", "--env", "dev"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(text(&out.stdout).contains("KS-PLAN-202"));
}

#[test]
fn an_invalid_app_is_refused_before_kelir_is_called() {
    let w = World::new(ours());
    w.adopt();
    edit(
        &w,
        "forms/purchase_requisition.json",
        "\"formId\": \"purchase_requisition\"",
        "\"formId\": \"other\"",
    );
    w.stub.state.lock().unwrap().calls.clear();
    let out = w.run(&["plan", "--env", "dev"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out.stdout).contains("error[KS-VAL-101]"));
    assert!(w.stub.state.lock().unwrap().calls.is_empty());
}

#[test]
fn a_selector_must_name_one_of_the_apps_definitions() {
    let w = World::new(ours());
    w.adopt();
    let out = w.run(&["plan", "--env", "dev", "--only", "menu/home"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(text(&out.stderr).contains("KS-USAGE-009"));
    let out = w.run(&["plan", "--env", "dev", "--only", "list/my_requisitions"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).contains("no change: list my_requisitions\n"));
}

#[test]
fn a_saved_plan_follows_its_schema_and_carries_no_body_or_token() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    edit(
        &w,
        "document-types/pr.json",
        "\"name\": \"Purchase Requisition\"",
        "\"name\": \"Requisition\"",
    );
    let out = w.run(&["plan", "--env", "dev", "--out", "plan.json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).ends_with("Saved to plan.json.\n"));
    let plan = w.json_file("plan.json");
    assert_eq!(schema_errors(&plan), Vec::<String>::new());

    let apply = &plan["phases"]["apply"];
    assert_eq!(apply.as_array().unwrap().len(), 1);
    assert_eq!(apply[0]["action"], "revise");
    assert_eq!(apply[0]["pin"]["id"], "f-5");
    let publish = &plan["phases"]["publish"];
    assert_eq!(publish[0]["action"], "go-live");
    assert_eq!(publish[0]["after"], json!([1]));
    assert!(publish[0].get("pin").is_none(), "its draft does not exist");
    assert_eq!(publish[0]["desiredDigest"], apply[0]["desiredDigest"]);
    assert_eq!(publish[1]["action"], "update");
    assert_eq!(
        publish[1]["pin"]["workflows"][0]["workflowDefinitionId"],
        "w-1"
    );
    assert_eq!(plan["target"]["account"], "andi");
    assert_eq!(plan["target"]["tenant"], "ACME");
    assert_eq!(plan["summary"]["no-op"], 4);

    let raw = w.file("plan.json");
    for never in [
        kelir_stub::TEST_TOKEN,
        "\"definition\"",
        "\"components\"",
        "What do you need?",
    ] {
        assert!(!raw.contains(never), "the plan holds {never}");
    }

    // The same plan on stdout, but for the time it was made.
    let out = w.run(&["plan", "--env", "dev", "--format", "json"]);
    let mut printed: Value = serde_json::from_slice(&out.stdout).unwrap();
    printed["createdAt"] = plan["createdAt"].clone();
    assert_eq!(printed, plan);
}

#[test]
fn the_workspace_digest_follows_content_and_not_layout() {
    let w = World::new(ours());
    w.adopt();
    let digest = || {
        let out = w.run(&["plan", "--env", "dev", "--format", "json"]);
        let plan: Value = serde_json::from_slice(&out.stdout).expect("a plan");
        plan["workspaceDigest"].clone()
    };
    let before = digest();
    let path = "lists/my_requisitions.json";
    let compact = w.json_file(path).to_string();
    fs::write(w.app.path().join(path), compact).unwrap();
    assert_eq!(digest(), before);
    relabel_the_form(&w);
    assert_ne!(digest(), before);
}

/// A pipeline plans with a token that only reads, and applies with another.
#[test]
fn a_reader_plans_for_another_to_apply_and_the_one_who_applies_is_checked() {
    let mut s = ours();
    let writes: Vec<String> = s
        .permissions
        .iter()
        .filter(|p| !p.ends_with(":read"))
        .cloned()
        .collect();
    s.permissions.retain(|p| p.ends_with(":read"));
    let w = World::new(s);
    w.adopt();
    relabel_the_form(&w);
    // As it is: what the reader may not write blocks the plan.
    assert_eq!(w.run(&["plan", "--env", "dev"]).status.code(), Some(4));

    let out = w.run(&[
        "plan",
        "--env",
        "dev",
        "--skip-grant-check",
        "--detailed-exitcode",
        "--out",
        "plan.json",
    ]);
    assert_eq!(out.status.code(), Some(10), "{}", text(&out.stdout));
    let plan = w.json_file("plan.json");
    assert_eq!(plan["blocked"], json!([]));
    assert_eq!(plan["phases"]["apply"][0]["action"], "revise");
    let warned = plan["warnings"].to_string();
    assert!(
        warned.contains(
            "andi planned this and cannot write it: it lacks `document-type:update`, \
             `rad:form:create`, `rad:form:publish`."
        ) && warned.contains("The account that applies is checked when it does"),
        "{warned}"
    );

    // The same reader cannot apply or publish the plan it made.
    let before = w.stub.state.lock().unwrap().writes;
    for command in ["apply", "publish"] {
        let refused = w.run(&[command, "plan.json", "--auto-approve"]);
        assert_eq!(refused.status.code(), Some(4), "{command}");
        assert!(
            text(&refused.stdout).contains("KS-PLAN-220"),
            "{command}: {}",
            text(&refused.stdout)
        );
    }
    assert_eq!(w.stub.state.lock().unwrap().writes, before);

    // One who holds the grants can.
    w.stub.state.lock().unwrap().permissions.extend(writes);
    let applied = w.run(&["apply", "plan.json", "--auto-approve"]);
    assert_eq!(applied.status.code(), Some(0), "{}", text(&applied.stderr));
    // And a plan that has nothing the reader lacks says nothing of it.
    let s = ours();
    let w = World::new(s);
    w.adopt();
    relabel_the_form(&w);
    let out = w.run(&["plan", "--env", "dev", "--skip-grant-check"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(!text(&out.stdout).contains("cannot write it"));
}

/// Kelir #1182: `/auth/me` tells an API token when it expires.
#[test]
fn a_plan_warns_of_a_token_about_to_expire_and_of_nothing_kelir_did_not_say() {
    for (told, warned) in [
        (None, false),
        (Some(Value::Null), false),
        (Some(json!("2999-01-01T00:00:00Z")), false),
        (Some(json!("2000-01-01T00:00:00Z")), true),
    ] {
        let mut s = ours();
        s.token_expires_at = told.clone();
        let w = World::new(s);
        w.adopt();
        relabel_the_form(&w);
        let out = w.run(&["plan", "--env", "dev", "--out", "plan.json"]);
        assert_eq!(out.status.code(), Some(0), "{told:?}");
        let warnings = w.json_file("plan.json")["warnings"].to_string();
        assert_eq!(
            warnings.contains("the token of andi expires 2000-01-01T00:00:00Z (already past)"),
            warned,
            "{told:?}: {warnings}"
        );
        assert_eq!(warnings.contains("expires"), warned, "{told:?}: {warnings}");
        assert_eq!(
            text(&out.stdout).contains("the token of andi expires"),
            warned,
            "{told:?}"
        );
    }
}

#[test]
fn a_blocked_plan_is_still_saved_and_exits_4() {
    let mut s = ours();
    s.permissions.retain(|p| p != "rad:form:create");
    let w = World::new(s);
    w.adopt();
    relabel_the_form(&w);
    let out = w.run(&["plan", "--env", "dev", "--out", "plan.json"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(
        text(&out.stdout).contains(
            "KS-PLAN-220  form purchase_requisition  \
             andi does not hold `rad:form:create`, which revise needs"
        ),
        "{}",
        text(&out.stdout)
    );
    let plan = w.json_file("plan.json");
    assert_eq!(schema_errors(&plan), Vec::<String>::new());
    assert_eq!(plan["blocked"][0]["code"], "KS-PLAN-220");
    assert_eq!(plan["phases"]["apply"], json!([]));
    assert_eq!(plan["phases"]["publish"], json!([]), "no rebind either");
}

#[test]
fn a_workflow_names_only_what_the_tenant_has() {
    const ID: &str = "0198c0de-0000-7000-8000-000000000001";
    let user = format!("\"USER:{ID}\"");
    let cases = [
        ("\"ROLE:BUYER\"", "KS-PLAN-221", "/allowedBy"),
        (
            r#"{ "assigneeType": "DEPARTMENT_ROLE", "departmentScope": "PROC", "roleCode": "BUYER" }"#,
            "KS-PLAN-226",
            "/allowedBy/departmentScope",
        ),
        (user.as_str(), "KS-PLAN-222", "/allowedBy"),
        ("\"USER:andi\"", "KS-PLAN-222", "/allowedBy"),
    ];
    for (rule, code, at) in cases {
        let w = World::new(ours());
        w.adopt();
        submitter(&w, rule);
        let out = w.run(&["plan", "--env", "dev", "--format", "json"]);
        assert_eq!(out.status.code(), Some(4), "{rule}: {}", text(&out.stdout));
        let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
        let blocked = plan["blocked"].as_array().unwrap();
        let of = blocked.iter().find(|b| b["code"] == code);
        let pointer = format!("/definition/transitions/0{at}");
        assert_eq!(
            of.map(|b| &b["pointer"]),
            Some(&json!(pointer)),
            "{rule}: {blocked:?}"
        );
        assert_eq!(schema_errors(&plan), Vec::<String>::new());

        {
            let mut s = w.stub.state.lock().unwrap();
            s.roles = vec!["BUYER".into()];
            s.departments = vec!["PROC".into()];
            s.user_ids = vec![ID.into()];
        }
        let out = w.run(&["plan", "--env", "dev"]);
        let expected = if rule == "\"USER:andi\"" { 4 } else { 0 };
        assert_eq!(out.status.code(), Some(expected), "{rule}");
    }
}

#[test]
fn a_check_the_account_may_not_make_is_a_warning() {
    let mut s = ours();
    s.permissions.retain(|p| !p.starts_with("identity:"));
    let w = World::new(s);
    w.adopt();
    submitter(&w, "\"ROLE:BUYER\"");
    let out = w.run(&["plan", "--env", "dev"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert!(text(&out.stdout).contains(
        "warning: workflow roles are not checked: andi does not hold `identity:role:read`"
    ));
    assert_eq!(w.stub.state.lock().unwrap().calls("GET /identity/roles"), 0);
}

/// `v1.0.0` ignores `?dryRun=true` and would store the write.
#[test]
fn verify_sends_nothing_to_a_kelir_without_a_dry_run() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    let before = definitions(&w);
    let out = w.run(&["plan", "--env", "dev", "--verify"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(
        text(&out.stderr).contains("KS-PLAN-231"),
        "{}",
        text(&out.stderr)
    );
    let s = w.stub.state.lock().unwrap();
    assert!(
        !s.calls.keys().any(|c| c.contains("(dry)")),
        "{:?}",
        s.calls
    );
    drop(s);
    assert_eq!(definitions(&w), before);
}

fn verifying() -> World {
    let mut s = ours();
    s.dry_run = true;
    s.dry_run_documented = true;
    let w = World::new(s);
    w.adopt();
    w
}

/// `--verify` sends writes, and a reader may make none: with
/// `--skip-grant-check` they are not sent, and the plan says so.
#[test]
fn a_reader_who_verifies_is_not_refused_by_the_dry_run() {
    let mut s = ours();
    s.dry_run = true;
    s.dry_run_documented = true;
    s.permissions.retain(|p| p.ends_with(":read"));
    let w = World::new(s);
    w.adopt();
    relabel_the_form(&w);
    let out = w.run(&[
        "plan",
        "--env",
        "dev",
        "--skip-grant-check",
        "--verify",
        "--detailed-exitcode",
        "--out",
        "plan.json",
    ]);
    assert_eq!(out.status.code(), Some(10), "{}", text(&out.stderr));
    assert_eq!(w.stub.state.lock().unwrap().calls("revise forms (dry)"), 0);
    let warned = w.json_file("plan.json")["warnings"].to_string();
    assert!(
        warned.contains(
            "--verify did not ask Kelir about form purchase_requisition: andi may not write there"
        ),
        "{warned}"
    );
}

#[test]
fn verify_asks_kelir_about_each_write_and_stores_nothing() {
    let w = verifying();
    relabel_the_form(&w);
    let before = definitions(&w);
    let out = w.run(&["plan", "--env", "dev", "--verify"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert_eq!(definitions(&w), before);
    assert_eq!(w.stub.state.lock().unwrap().calls("revise forms (dry)"), 1);

    // A draft of this workspace's own is updated, and a new key created.
    {
        let mut s = w.stub.state.lock().unwrap();
        let mut draft = s.forms[1].clone();
        draft["id"] = json!("f-6");
        draft["revision"] = json!(6);
        draft["status"] = json!("DRAFT");
        draft["title"] = json!("Theirs");
        s.forms.push(draft);
        s.workflows.clear();
        s.document_types.clear();
    }
    let before = definitions(&w);
    let out = w.run(&["plan", "--env", "dev", "--verify", "--replace-drafts"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    assert_eq!(definitions(&w), before);
    let s = w.stub.state.lock().unwrap();
    assert_eq!(s.calls("update forms (dry)"), 1);
    assert_eq!(s.calls("create workflows (dry)"), 1);
}

#[test]
fn what_kelir_would_refuse_is_blocked_with_its_own_code() {
    // Saved, but not published.
    let w = verifying();
    w.stub
        .state
        .lock()
        .unwrap()
        .permissions
        .retain(|p| p != "identity:role:read");
    submitter(&w, "\"ROLE:BUYER\"");
    let out = w.run(&["plan", "--env", "dev", "--verify"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(
        text(&out.stdout).contains(
            "KS-PLAN-232  workflow pr_approval  Kelir would refuse to publish it: \
             `BUYER` is not a live role (ROLE_NOT_LIVE) \
             at workflows/pr_approval.json#/definition/transitions/0/allowedBy"
        ),
        "{}",
        text(&out.stdout)
    );

    // Not saved at all.
    let w = verifying();
    relabel_the_form(&w);
    w.stub.state.lock().unwrap().refuse_saves = Some(json!([
        { "path": "definition.components.1.label", "rule": "r", "code": "NEW_RULE", "message": "no" } ]));
    let out = w.run(&["plan", "--env", "dev", "--verify", "--format", "json"]);
    assert_eq!(out.status.code(), Some(4));
    let plan: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(plan["blocked"][0]["kelirCode"], "NEW_RULE");
    assert_eq!(
        plan["blocked"][0]["pointer"],
        "/definition/components/1/label"
    );
    assert_eq!(schema_errors(&plan), Vec::<String>::new());

    // A key whose revisions were all deleted.
    let w = verifying();
    {
        let mut s = w.stub.state.lock().unwrap();
        s.workflows.clear();
        s.document_types.clear();
        s.retired_keys = vec!["pr_approval".into()];
    }
    let out = w.run(&["plan", "--env", "dev", "--verify"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(text(&out.stdout).contains("Kelir does not reuse a key"));
}

#[test]
fn a_target_that_stores_a_dry_run_stops_the_plan() {
    let w = verifying();
    relabel_the_form(&w);
    w.stub.state.lock().unwrap().dry_run = false;
    let out = w.run(&["plan", "--env", "dev", "--verify"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(
        text(&out.stderr).contains("dev stored a dry run of form/purchase_requisition"),
        "{}",
        text(&out.stderr)
    );
}

/// Kelir's `jsonb` keeps no member order, so an authored one never comes back.
#[test]
fn member_order_alone_is_not_a_change() {
    let w = World::new(ours());
    w.adopt();
    let path = "forms/purchase_requisition.json";
    let pulled = w.file(path);
    let mut form = w.json_file(path);
    let item = &mut form["definition"]["components"][1]["components"][0];
    let mut authored = serde_json::Map::new();
    for name in ["label", "id", "key", "role", "type", "validation"] {
        authored.insert(name.into(), item[name].clone());
    }
    *item = Value::Object(authored);
    let bytes = studio_core::canonical::to_bytes(Some(studio_core::model::Kind::Form), &form);
    fs::write(w.app.path().join(path), &bytes).unwrap();
    assert_ne!(w.file(path), pulled, "the file is laid out its own way");

    let out = w.run(&["plan", "--env", "dev", "--detailed-exitcode"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let out = w.run(&["diff", "--env", "dev", "--exit-code"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    w.adopt();
    assert_eq!(
        w.file(path).as_bytes(),
        bytes,
        "pull keeps the file's order"
    );

    // A real change still shows, and alone.
    w.stub.state.lock().unwrap().forms[1]["definition"]["components"][1]["label"] = json!("Goods");
    let out = w.run(&["diff", "--env", "dev", "--unified"]);
    let changed = text(&out.stdout)
        .lines()
        .filter(|l| l.starts_with("    +") || l.starts_with("    -"))
        .count();
    assert_eq!(
        changed,
        4,
        "two headers and one line: {}",
        text(&out.stdout)
    );
}

/// One person drafts and another account publishes: the app's forms are the
/// ones the environment's account published.
#[test]
fn the_environments_account_owns_the_app_whoever_plans() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    let account = |name: &str| {
        let mut envs = w.json_file("kelir.envs.json");
        envs["environments"]["dev"]["account"] = json!(name);
        fs::write(w.app.path().join("kelir.envs.json"), envs.to_string()).unwrap();
    };
    let publisher = |id: &str| {
        let mut s = w.stub.state.lock().unwrap();
        for f in &mut s.forms {
            f["publishedBy"] = json!(id);
        }
    };
    let plan = || {
        let out = w.run(&["plan", "--env", "dev"]);
        (out.status.code(), text(&out.stdout))
    };
    w.stub.state.lock().unwrap().user_ids = vec!["u-ci-old".into(), "u-ci".into()];
    account("ci");

    publisher("u-ci");
    let (code, said) = plan();
    assert_eq!(code, Some(0), "{said}");
    assert!(!said.contains("warning"), "{said}");

    // What andi published is not ci's.
    publisher("u-1");
    let (code, said) = plan();
    assert_eq!(code, Some(4));
    assert!(
        said.contains("ci has published no revision of it"),
        "{said}"
    );

    // Drift is checked against ci too.
    publisher("u-ci");
    w.stub.state.lock().unwrap().forms[1]["publishedBy"] = json!("u-other");
    let (code, said) = plan();
    assert_eq!(code, Some(4));
    assert!(said.contains("KS-PLAN-202"), "{said}");

    // Where ci cannot be looked up, the signed-in account stands in.
    publisher("u-1");
    w.stub.state.lock().unwrap().user_ids.pop();
    let (code, said) = plan();
    assert_eq!(code, Some(0));
    assert!(said.contains("the environment names ci, which is no user there: ownership goes by andi, and drift is not checked"), "{said}");
    w.stub
        .state
        .lock()
        .unwrap()
        .permissions
        .retain(|p| p != "identity:user:read");
    let (code, said) = plan();
    assert_eq!(code, Some(0));
    assert!(
        said.contains("andi does not hold `identity:user:read` to look it up"),
        "{said}"
    );
}

#[test]
fn a_plan_in_markdown_is_one_comment_with_the_same_exit_codes() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    let out = w.run(&[
        "plan",
        "--env",
        "dev",
        "--format",
        "markdown",
        "--detailed-exitcode",
        "--out",
        "plan.json",
    ]);
    assert_eq!(out.status.code(), Some(10), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines[0], "<!-- kelir-plan env=dev -->");
    assert_eq!(
        lines[1],
        "### Kelir plan: ` purchase-requisition ` ` 0.1.0 ` → ` dev `"
    );
    assert_eq!(
        lines[3],
        "**1 to stage, 2 to go live, 0 blocked.** Kelir ` 1.0.2 `, tenant ` ACME `."
    );
    assert!(
        stdout.contains("| 1 | revise | ` form purchase_requisition ` |"),
        "{stdout}"
    );
    assert!(stdout.contains("<details><summary>Changes ("), "{stdout}");
    // The plan file is the same whatever the format on screen.
    assert!(schema_errors(&w.json_file("plan.json")).is_empty());
    assert!(!stdout.contains("Saved to"), "{stdout}");

    // A blocked plan is still a comment, and still exits 4.
    w.stub
        .state
        .lock()
        .unwrap()
        .permissions
        .retain(|p| p != "rad:form:create");
    let out = w.run(&["plan", "--env", "dev", "--format", "markdown"]);
    assert_eq!(out.status.code(), Some(4), "{}", text(&out.stderr));
    let stdout = text(&out.stdout);
    assert!(stdout.contains("**Blocked: nothing is applied"), "{stdout}");
    assert!(
        stdout.contains("| ` KS-PLAN-220 ` | ` form purchase_requisition ` |"),
        "{stdout}"
    );
}

#[test]
fn markdown_is_for_plan_alone() {
    let w = World::new(ours());
    w.adopt();
    for args in [
        &["validate", "--format", "markdown"][..],
        &["diff", "--env", "dev", "--format", "markdown"],
        &[
            "apply",
            "--env",
            "dev",
            "--auto-approve",
            "--format",
            "markdown",
        ],
    ] {
        let before = w.stub.state.lock().unwrap().requests.len();
        let out = w.run(args);
        assert_eq!(out.status.code(), Some(1), "{args:?}");
        assert!(text(&out.stderr).contains("KS-USAGE-018"), "{args:?}");
        assert_eq!(w.stub.state.lock().unwrap().requests.len(), before);
    }
}
