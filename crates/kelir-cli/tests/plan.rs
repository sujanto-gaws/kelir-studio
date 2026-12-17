//! `kelir plan` end to end: the `kelir` binary against the stub Kelir.

mod common;

use std::fs;

use common::{World, text};
use kelir_stub::State;
use serde_json::json;

/// The fixture as the signed-in account (`u-1`) published it, its document
/// type on the latest form, and no draft.
fn ours() -> State {
    let mut s = State::fixture();
    s.forms.retain(|f| f["status"] != "DRAFT");
    for row in s.forms.iter_mut().chain(&mut s.workflows) {
        row["publishedBy"] = json!("u-1");
    }
    s.document_types[0]["formId"] = json!("f-5");
    s
}

fn edit(w: &World, path: &str, from: &str, to: &str) {
    let before = w.file(path);
    assert!(before.contains(from), "{path} holds {from}");
    fs::write(w.app.path().join(path), before.replace(from, to)).unwrap();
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
