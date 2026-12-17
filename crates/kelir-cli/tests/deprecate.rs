//! `kelir deprecate`, and what `publish` takes out of use when asked.

mod common;

use std::fs;
use std::process::Command;

use common::{World, edit, ours, text, types_name_only_live};
use kelir_stub::{Fault, State};
use serde_json::{Value, json};

const PUBLISH: [&str; 4] = ["publish", "--env", "dev", "--auto-approve"];

fn run(w: &World, args: &[&str]) -> (i32, String) {
    let out = w.run(args);
    (
        out.status.code().unwrap(),
        text(&out.stdout) + &text(&out.stderr),
    )
}

fn ok(w: &World, args: &[&str]) -> String {
    let (code, said) = run(w, args);
    assert_eq!(code, 0, "{args:?}\n{said}");
    said
}

fn deprecate(w: &World, kind: &str, key: &str) -> (i32, String) {
    run(
        w,
        &["deprecate", kind, key, "--env", "dev", "--auto-approve"],
    )
}

fn with(args: &[&'static str], more: &[&'static str]) -> Vec<&'static str> {
    [args, more].concat()
}

fn statuses(rows: &[Value]) -> Vec<String> {
    rows.iter()
        .map(|r| r["status"].as_str().unwrap().to_string())
        .collect()
}

fn writes(w: &World) -> usize {
    w.stub.state.lock().unwrap().writes
}

fn world() -> World {
    let mut s = ours();
    s.form_deprecation = true;
    let w = World::new(s);
    w.adopt();
    w
}

/// Nothing goes while something in use names it; and what goes, goes whole.
#[test]
fn one_definition_at_a_time_from_the_top_down() {
    let w = world();
    for (kind, key, by) in [
        ("workflow", "pr_approval", "document-type/PR"),
        ("form", "purchase_requisition", "document-type/PR"),
        ("list", "my_requisitions", "document-type/PR"),
    ] {
        let (code, said) = deprecate(&w, kind, key);
        assert_eq!(code, 4, "{said}");
        assert!(
            said.contains(&format!("KS-PLAN-235  {kind} {key}  still in use: {by}")),
            "{said}"
        );
    }
    assert_eq!(writes(&w), 0);

    let (code, said) = deprecate(&w, "document-type", "PR");
    assert_eq!(code, 0, "{said}");
    assert!(said.contains("Deprecated with 1 change on dev."), "{said}");
    assert!(
        said.contains("plugin.json still lists document-type/PR"),
        "{said}"
    );
    {
        let s = w.stub.state.lock().unwrap();
        let t = &s.document_types[0];
        assert_eq!(t["status"], "DEPRECATED");
        assert_eq!(t["formId"], "f-5", "nothing else of it changes");
        assert_eq!(t["workflows"][0]["workflowDefinitionId"], "w-1");
    }

    // Its menu still opens the list.
    let (code, said) = deprecate(&w, "list", "my_requisitions");
    assert_eq!(code, 4);
    assert!(said.contains("menu/procurement_my_requisitions names it"));
    for (kind, key) in [
        ("menu", "procurement_my_requisitions"),
        ("list", "my_requisitions"),
        ("workflow", "pr_approval"),
        ("form", "purchase_requisition"),
    ] {
        let (code, said) = deprecate(&w, kind, key);
        assert_eq!(code, 0, "{said}");
        assert_eq!(
            said.contains(
                "warning: document-type/PR still routes to it, \
                 and its documents not yet submitted could not be any more"
            ),
            kind == "workflow",
            "{said}"
        );
    }
    {
        let s = w.stub.state.lock().unwrap();
        assert_eq!(s.menus[2]["isEnabled"], false);
        assert_eq!(s.lists[0]["status"], "DEPRECATED");
        assert_eq!(statuses(&s.workflows), ["DEPRECATED"]);
        assert_eq!(statuses(&s.forms), ["DEPRECATED", "DEPRECATED"]);
    }
    let before = writes(&w);
    let (code, said) = deprecate(&w, "form", "purchase_requisition");
    assert_eq!(code, 0);
    assert!(said.contains("Nothing to deprecate on dev."), "{said}");
    assert_eq!(writes(&w), before);
}

/// The older live revision must not come back while the newest is going.
#[test]
fn revisions_go_oldest_first() {
    let w = world();
    {
        let mut s = w.stub.state.lock().unwrap();
        s.document_types.clear();
        s.fault = Some((2, Fault::Before));
    }
    let (code, said) = deprecate(&w, "form", "purchase_requisition");
    assert_eq!(code, 4);
    assert!(said.contains("Stopped on dev; 1 change made."), "{said}");
    assert!(said.contains("Run the same command to carry on"), "{said}");
    {
        let mut s = w.stub.state.lock().unwrap();
        assert_eq!(statuses(&s.forms), ["DEPRECATED", "PUBLISHED"]);
        s.fault = None;
    }
    assert_eq!(deprecate(&w, "form", "purchase_requisition").0, 0);
    assert_eq!(writes(&w), 2);
}

#[test]
fn what_it_will_not_deprecate() {
    let w = world();
    let refused = |kind: &str, key: &str, code: i32, why: &str| {
        let (got, said) = deprecate(&w, kind, key);
        assert_eq!(got, code, "{said}");
        assert!(said.contains(why), "{said}");
        assert_eq!(writes(&w), 0);
    };
    refused("menu", "home", 1, "external to this app");
    refused(
        "form",
        "no_such",
        4,
        "KS-PLAN-234]: form/no_such is not in the tenant",
    );
    refused("button", "x", 1, "one of form, workflow");

    w.stub.state.lock().unwrap().document_types.clear();
    w.stub.state.lock().unwrap().form_deprecation = false;
    refused(
        "form",
        "purchase_requisition",
        4,
        "this Kelir cannot deprecate a form",
    );
    w.stub.state.lock().unwrap().workflows[0]["publishedBy"] = json!("u-other");
    refused("workflow", "pr_approval", 4, "pass --adopt");
    w.stub.state.lock().unwrap().workflows[0]["publishedBy"] = json!("u-1");
    w.stub
        .state
        .lock()
        .unwrap()
        .permissions
        .retain(|p| p != "workflow:definition:deprecate");
    refused(
        "workflow",
        "pr_approval",
        4,
        "does not hold `workflow:definition:deprecate`",
    );
    let (code, said) = run(&w, &["deprecate", "menu", "procurement", "--env", "dev"]);
    assert_eq!(code, 1);
    assert!(said.contains("cannot ask here"), "{said}");

    // A menu of Kelir's own, which this app does not declare.
    let mut manifest = w.json_file("plugin.json");
    manifest.as_object_mut().unwrap().remove("externals");
    fs::write(w.app.path().join("plugin.json"), manifest.to_string()).unwrap();
    refused("menu", "home", 4, "KS-PLAN-204");
}

fn git(w: &World, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(w.app.path())
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
}

fn commit(w: &World) {
    git(w, &["add", "-A"]);
    git(w, &["commit", "-qm", "x"]);
}

fn manifest(w: &World, change: impl Fn(&mut Value)) {
    let mut m = w.json_file("plugin.json");
    change(&mut m);
    fs::write(w.app.path().join("plugin.json"), m.to_string()).unwrap();
}

/// An app that has dropped its document type, list, workflow and their menu,
/// in a tenant where the same account publishes other apps too.
fn dropped() -> World {
    let w = world();
    {
        let mut s = w.stub.state.lock().unwrap();
        let mut other = s.workflows[0].clone();
        other["id"] = json!("w-other");
        other["workflowKey"] = json!("another_apps");
        s.workflows.push(other);
    }
    git(&w, &["init", "-q"]);
    // A template's manifest is another app's past.
    let own = w.file("plugin.json");
    manifest(&w, |m| {
        m["pluginId"] = json!("template");
        m["definitions"]["workflows"] = json!(["another_apps"]);
    });
    commit(&w);
    fs::write(w.app.path().join("plugin.json"), own).unwrap();
    commit(&w);
    manifest(&w, |m| {
        m["definitions"] = json!({ "forms": ["purchase_requisition"], "menus": ["procurement"] });
    });
    for f in [
        "document-types/pr.json",
        "lists/my_requisitions.json",
        "workflows/pr_approval.json",
        "menus/procurement_my_requisitions.json",
    ] {
        fs::remove_file(w.app.path().join(f)).unwrap();
    }
    w
}

#[test]
fn what_the_manifest_no_longer_lists_goes_when_asked() {
    let w = dropped();
    let said = ok(&w, &PUBLISH);
    assert!(
        said.contains("no longer in plugin.json and still live: ")
            && said.contains("workflow/pr_approval")
            && !said.contains("another_apps"),
        "{said}"
    );
    assert_eq!(writes(&w), 0, "never unasked");

    w.stub.state.lock().unwrap().after_write = Some(Box::new(|s, _| types_name_only_live(s)));
    let said = ok(&w, &with(&PUBLISH, &["--deprecate-removed"]));
    assert!(said.contains("3 to deprecate"), "{said}");
    // Documents of the type that are not submitted yet still need it.
    assert!(
        said.contains("workflow/pr_approval stays: document-type/PR still routes to it"),
        "{said}"
    );
    {
        let s = w.stub.state.lock().unwrap();
        assert_eq!(s.document_types[0]["status"], "DEPRECATED");
        assert_eq!(s.lists[0]["status"], "DEPRECATED");
        assert_eq!(statuses(&s.workflows), ["ACTIVE", "ACTIVE"]);
        assert_eq!(s.menus[2]["isEnabled"], false);
        assert_eq!(s.menus[1]["isEnabled"], true);
        assert_eq!(statuses(&s.forms), ["PUBLISHED", "PUBLISHED"]);
    }
    let said = ok(&w, &with(&PUBLISH, &["--deprecate-removed"]));
    assert!(said.ends_with("Nothing to publish on dev.\n"), "{said}");
    assert_eq!(writes(&w), 3);

    // With no type left that routes to it, it goes.
    w.stub.state.lock().unwrap().document_types.clear();
    ok(&w, &with(&PUBLISH, &["--deprecate-removed"]));
    assert_eq!(
        statuses(&w.stub.state.lock().unwrap().workflows),
        ["DEPRECATED", "ACTIVE"]
    );
}

#[test]
fn a_removed_definition_others_use_stays() {
    let w = dropped();
    {
        let mut s = w.stub.state.lock().unwrap();
        let mut other = s.document_types[0].clone();
        other["id"] = json!("t-other");
        other["typeCode"] = json!("OTHER");
        other["listId"] = Value::Null;
        s.document_types.push(other);
    }
    let said = ok(&w, &with(&PUBLISH, &["--deprecate-removed"]));
    assert!(
        said.contains("workflow/pr_approval stays: still in use: document-type/OTHER names it"),
        "{said}"
    );
    types_name_only_live(&w.stub.state.lock().unwrap());

    // Declared external, it is no longer this app's to say anything about.
    manifest(&w, |m| {
        let x = json!({ "kind": "workflow", "key": "pr_approval" });
        m["externals"].as_array_mut().unwrap().push(x);
    });
    let said = ok(&w, &with(&PUBLISH, &["--deprecate-removed"]));
    assert!(!said.contains("pr_approval stays"), "{said}");

    fs::rename(w.app.path().join(".git"), w.app.path().join("not-git")).unwrap();
    let said = ok(&w, &with(&PUBLISH, &["--deprecate-removed"]));
    assert!(said.contains("found no git history"), "{said}");
}

/// The app's workflow has a newer draft; its type and another app's name v1.
fn newer_workflow(shared: bool) -> World {
    let w = world();
    if shared {
        let mut s = w.stub.state.lock().unwrap();
        let mut other = s.document_types[0].clone();
        other["id"] = json!("t-other");
        other["typeCode"] = json!("OTHER");
        s.document_types.push(other);
    }
    edit(
        &w,
        "workflows/pr_approval.json",
        "\n  \"name\": \"PR approval\"",
        "\n  \"name\": \"Approval\"",
    );
    ok(&w, &["apply", "--env", "dev", "--auto-approve"]);
    w
}

#[test]
fn superseded_workflow_revisions_go_after_their_types_have_moved() {
    let flags = with(&PUBLISH, &["--deprecate-superseded"]);
    let w = newer_workflow(false);
    w.stub.state.lock().unwrap().after_write = Some(Box::new(|s, _| types_name_only_live(s)));
    ok(&w, &flags);
    assert_eq!(
        statuses(&w.stub.state.lock().unwrap().workflows),
        ["DEPRECATED", "ACTIVE"]
    );
    let end = writes(&w);
    assert!(ok(&w, &flags).ends_with("Nothing to publish on dev.\n"));
    assert_eq!(writes(&w), end);

    // Cut short at each write, the next run still ends there.
    for at in 1..=end - 1 {
        for fault in [Fault::Before, Fault::After] {
            let w = newer_workflow(false);
            w.stub.state.lock().unwrap().fault = Some((1 + at, fault));
            assert_eq!(run(&w, &flags).0, 4);
            types_name_only_live(&w.stub.state.lock().unwrap());
            w.stub.state.lock().unwrap().fault = None;
            ok(&w, &flags);
            assert_eq!(
                statuses(&w.stub.state.lock().unwrap().workflows),
                ["DEPRECATED", "ACTIVE"]
            );
            assert_eq!(writes(&w), end);
        }
    }
}

#[test]
fn a_superseded_revision_another_app_uses_stays() {
    let flags = with(&PUBLISH, &["--deprecate-superseded"]);
    let w = newer_workflow(true);
    let said = ok(&w, &flags);
    assert!(
        said.contains(
            "workflow/pr_approval v1 stays: document-type/OTHER, which this plan does not change, names it"
        ),
        "{said}"
    );
    types_name_only_live(&w.stub.state.lock().unwrap());

    // Someone binds it only after the plan was made.
    let w = newer_workflow(false);
    w.stub.state.lock().unwrap().after_write = Some(Box::new(|s: &mut State, n| {
        if n == 3 {
            let mut other = s.document_types[0].clone();
            other["id"] = json!("t-other");
            other["typeCode"] = json!("OTHER");
            other["workflows"][0]["workflowDefinitionId"] = json!("w-1");
            s.document_types.push(other);
        }
    }));
    let (code, said) = run(&w, &flags);
    assert_eq!(code, 3, "{said}");
    assert!(
        said.contains("document-type/OTHER now names workflow/pr_approval, so it stays"),
        "{said}"
    );
    types_name_only_live(&w.stub.state.lock().unwrap());
}

#[test]
fn a_saved_plan_carries_its_deprecations() {
    let w = world();
    edit(
        &w,
        "workflows/pr_approval.json",
        "\n  \"name\": \"PR approval\"",
        "\n  \"name\": \"Approval\"",
    );
    ok(
        &w,
        &[
            "plan",
            "--env",
            "dev",
            "--deprecate-superseded",
            "--out",
            "plan.json",
        ],
    );
    let plan = w.json_file("plan.json");
    let last = plan["phases"]["publish"]
        .as_array()
        .unwrap()
        .last()
        .unwrap();
    assert_eq!(last["action"], "deprecate");
    assert_eq!(last["superseded"], true);
    let schema: Value = serde_json::from_str(include_str!("../../../schema/plan-1.json")).unwrap();
    let valid = jsonschema::validator_for(&schema).unwrap();
    let errors: Vec<String> = valid.iter_errors(&plan).map(|e| e.to_string()).collect();
    assert!(errors.is_empty(), "{errors:?}");

    ok(&w, &["apply", "plan.json", "--auto-approve"]);
    ok(&w, &["publish", "plan.json", "--auto-approve"]);
    assert_eq!(
        statuses(&w.stub.state.lock().unwrap().workflows),
        ["DEPRECATED", "ACTIVE"]
    );
}
