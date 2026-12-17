//! `kelir apply` end to end: the `kelir` binary against the stub Kelir.

mod common;

use std::fs;

use common::{World, edit, ours, relabel_the_form, text};
use kelir_stub::{Fault, State};
use serde_json::{Value, json};

const APPLY: [&str; 4] = ["apply", "--env", "dev", "--auto-approve"];

fn rename_the_workflow(w: &World) {
    edit(
        w,
        "workflows/pr_approval.json",
        "\n  \"name\": \"PR approval\"",
        "\n  \"name\": \"Approval\"",
    );
}

/// An app whose form and workflow both differ from what is live.
fn two_changes() -> World {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    rename_the_workflow(&w);
    w
}

fn writes(w: &World) -> usize {
    w.stub.state.lock().unwrap().writes
}

/// Everything in the tenant but drafts.
fn live(w: &World) -> Value {
    let s = w.stub.state.lock().unwrap();
    let published = |rows: &[Value]| -> Vec<Value> {
        rows.iter()
            .filter(|r| r["status"] != "DRAFT")
            .cloned()
            .collect()
    };
    json!([
        published(&s.forms),
        published(&s.workflows),
        s.lists,
        s.document_types,
        s.menus
    ])
}

fn drafts(w: &World) -> Vec<Value> {
    let s = w.stub.state.lock().unwrap();
    s.forms
        .iter()
        .chain(&s.workflows)
        .filter(|r| r["status"] == "DRAFT")
        .cloned()
        .collect()
}

fn foreign_draft(s: &mut State) {
    let mut row = s.workflows[0].clone();
    row["id"] = json!("w-theirs");
    row["version"] = json!(2);
    row["status"] = json!("DRAFT");
    row["name"] = json!("Theirs");
    s.workflows.push(row);
}

fn save_a_plan(w: &World) {
    let out = w.run(&["plan", "--env", "dev", "--out", "plan.json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
}

#[test]
fn it_stages_drafts_and_a_second_run_writes_nothing() {
    let w = two_changes();
    let before = live(&w);
    let out = w.run(&APPLY);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(
        text(&out.stdout)
            .ends_with("Staged 2 drafts on dev. Nothing is live until it is published.\n"),
        "{}",
        text(&out.stdout)
    );
    assert_eq!(
        text(&out.stderr),
        "   1  revise        form purchase_requisition  draft r6\n   \
         2  revise        workflow pr_approval  draft v2\n"
    );
    assert_eq!(live(&w), before);
    let staged = drafts(&w);
    assert_eq!(staged.len(), 2);
    assert_eq!(staged[0]["definition"]["components"][1]["label"], "Goods");
    assert_eq!(staged[1]["name"], "Approval");

    let out = w.run(&APPLY);
    assert_eq!(out.status.code(), Some(0));
    assert!(text(&out.stdout).ends_with("Nothing to stage on dev.\n"));
    assert_eq!(writes(&w), 2);
}

#[test]
fn an_empty_tenant_gets_first_revisions_and_nothing_else() {
    let w = World::new(ours());
    w.adopt();
    {
        let mut s = w.stub.state.lock().unwrap();
        s.forms.clear();
        s.workflows.clear();
        s.lists.clear();
        s.document_types.clear();
        s.menus.retain(|m| m["source"] == "CORE");
    }
    let before = live(&w);
    let out = w.run(&APPLY);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(live(&w), before);
    assert_eq!(drafts(&w).len(), 2);
    w.run(&APPLY);
    assert_eq!(writes(&w), 2);
}

/// NFR-SEC-001: stopped at any write, nothing live changes, and the next run
/// carries on without a second draft of anything.
#[test]
fn a_run_cut_short_at_any_write_changes_nothing_live_and_converges() {
    for at in 1..=2 {
        for fault in [Fault::Before, Fault::After] {
            let w = two_changes();
            let before = live(&w);
            w.stub.state.lock().unwrap().fault = Some((at, fault));
            let out = w.run(&APPLY);
            assert_eq!(out.status.code(), Some(4), "{at} {fault:?}");
            let stdout = text(&out.stdout);
            assert!(stdout.contains("Stopped on dev; nothing live has changed."));
            assert_eq!(stdout.matches("  done  ").count(), at - 1, "{stdout}");
            assert_eq!(
                stdout.matches("  not started  ").count(),
                2 - at,
                "{stdout}"
            );
            assert_eq!(live(&w), before, "{at} {fault:?}");

            w.stub.state.lock().unwrap().fault = None;
            let out = w.run(&APPLY);
            assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
            assert_eq!(live(&w), before);
            assert_eq!(drafts(&w).len(), 2, "{at} {fault:?}: one draft each");
            assert_eq!(writes(&w), 2, "{at} {fault:?}: nothing written twice");

            // Both drafts are known as this workspace's, so an edit updates them.
            edit(&w, "forms/purchase_requisition.json", "Goods", "Things");
            edit(
                &w,
                "workflows/pr_approval.json",
                "\"Approval\"",
                "\"Sign-off\"",
            );
            let out = w.run(&APPLY);
            assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
            assert_eq!(drafts(&w).len(), 2);
            assert_eq!(live(&w), before);
        }
    }
}

#[test]
fn someone_elses_draft_is_not_overwritten() {
    let w = two_changes();
    foreign_draft(&mut w.stub.state.lock().unwrap());
    let out = w.run(&APPLY);
    assert_eq!(out.status.code(), Some(4));
    assert!(text(&out.stdout).contains("KS-PLAN-203"));
    assert_eq!(writes(&w), 0, "a block anywhere writes nothing");

    let mut args = APPLY.to_vec();
    args.push("--replace-drafts");
    assert_eq!(w.run(&args).status.code(), Some(0));
    assert_eq!(drafts(&w).len(), 2);
}

#[test]
fn a_saved_plan_is_applied_as_it_is() {
    let w = two_changes();
    save_a_plan(&w);
    // The environment is the plan's own.
    let out = w.run(&["apply", "plan.json", "--auto-approve", "--format", "json"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stdout));
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(report["schema"], "kelir-studio/apply-report@1");
    assert_eq!(
        report["done"][0],
        json!({ "seq": 1, "action": "revise", "id": "forms-3", "revision": 6,
                "ref": { "kind": "form", "key": "purchase_requisition" } })
    );
    assert_eq!(report["failed"], Value::Null);
    assert_eq!(report["notStarted"], json!([]));

    // Run twice, it finds its own drafts where it expected none.
    let out = w.run(&["apply", "plan.json", "--auto-approve"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(text(&out.stderr).contains("KS-EXEC-301"));
    assert_eq!(writes(&w), 2);
}

#[test]
fn a_stale_plan_writes_nothing() {
    let w = two_changes();
    save_a_plan(&w);
    let refused = |code: &str, args: &[&str]| {
        let mut all = vec!["apply", "plan.json", "--auto-approve"];
        all.extend(args);
        let out = w.run(&all);
        assert_eq!(out.status.code(), Some(3), "{code}: {}", text(&out.stdout));
        assert!(text(&out.stderr).contains(code), "{}", text(&out.stderr));
        assert_eq!(writes(&w), 0);
    };
    // The tenant moved.
    let before = w.stub.state.lock().unwrap().forms.clone();
    w.stub.state.lock().unwrap().forms[1]["updatedAt"] = json!("2026-12-05T00:00:00Z");
    refused("KS-EXEC-301", &[]);
    w.stub.state.lock().unwrap().forms = before;

    // The plan is old.
    let plan = w.file("plan.json");
    let mut old = w.json_file("plan.json");
    old["createdAt"] = json!("2020-01-01T00:00:00Z");
    fs::write(w.app.path().join("plan.json"), old.to_string()).unwrap();
    refused("KS-EXEC-304", &[]);
    fs::write(w.app.path().join("plan.json"), plan).unwrap();

    // The target is another one, by name or by address.
    let envs = w.file("kelir.envs.json");
    let mut two: Value = w.json_file("kelir.envs.json");
    two["environments"]["other"] = two["environments"]["dev"].clone();
    two["environments"]["dev"]["tenant"] = json!("OTHER");
    fs::write(w.app.path().join("kelir.envs.json"), two.to_string()).unwrap();
    refused("KS-EXEC-303", &[]);
    refused("KS-EXEC-303", &["--env", "other"]);
    fs::write(w.app.path().join("kelir.envs.json"), envs).unwrap();

    // The files changed, even one the plan does not touch.
    edit(&w, "lists/my_requisitions.json", "My requisitions", "Mine");
    refused("KS-EXEC-302", &[]);
}

#[test]
fn a_change_made_during_the_run_stops_it_there() {
    let w = two_changes();
    w.stub.state.lock().unwrap().after_write = Some(Box::new(|s, n| {
        if n == 1 {
            foreign_draft(s);
        }
    }));
    let out = w.run(&APPLY);
    assert_eq!(out.status.code(), Some(3));
    assert!(
        text(&out.stderr).contains(
            "workflow/pr_approval changed in the tenant: \
             the plan read v1 ACTIVE, and there is now v2 DRAFT"
        ),
        "{}",
        text(&out.stderr)
    );
    assert_eq!(writes(&w), 1);
}

#[test]
fn a_draft_edited_since_the_plan_is_not_overwritten() {
    let w = two_changes();
    w.run(&APPLY);
    edit(
        &w,
        "workflows/pr_approval.json",
        "\"Approval\"",
        "\"Sign-off\"",
    );
    save_a_plan(&w);
    {
        let mut s = w.stub.state.lock().unwrap();
        s.workflows[1]["name"] = json!("Theirs");
        s.workflows[1]["updatedAt"] = json!("2026-12-05T00:00:00Z");
    }
    let out = w.run(&["apply", "plan.json", "--auto-approve"]);
    assert_eq!(out.status.code(), Some(3));
    assert!(text(&out.stderr).contains("v2 DRAFT, edited since"));
    assert_eq!(writes(&w), 2);
}

#[test]
fn it_does_not_write_without_a_yes() {
    let w = two_changes();
    w.stub.state.lock().unwrap().calls.clear();
    for args in [
        &["apply", "--env", "dev"][..],
        &["apply", "--env", "dev", "--format", "json"],
        &["apply", "--env", "dev", "--no-input"],
    ] {
        let out = w.run(args);
        assert_eq!(out.status.code(), Some(1));
        let said = text(&out.stderr) + &text(&out.stdout);
        assert!(said.contains("--auto-approve"), "{said}");
    }
    assert!(w.stub.state.lock().unwrap().calls.is_empty());
}

#[test]
fn a_refusal_names_the_file_and_the_place() {
    let w = two_changes();
    w.stub.state.lock().unwrap().refuse_saves = Some(json!([
        { "path": "definition.components.1.label", "rule": "r", "code": "NEW_RULE", "message": "no" } ]));
    let out = w.run(&APPLY);
    assert_eq!(out.status.code(), Some(4));
    assert!(
        text(&out.stderr).contains(
            "forms/purchase_requisition.json#/definition/components/1/label: NEW_RULE — no"
        ),
        "{}",
        text(&out.stderr)
    );
    let mut args = APPLY.to_vec();
    args.extend(["--format", "json"]);
    let report: Value = serde_json::from_slice(&w.run(&args).stdout).unwrap();
    let error = &report["failed"]["error"];
    assert_eq!(error["code"], "KS-REMOTE-422");
    assert_eq!(error["file"], "forms/purchase_requisition.json");
    assert_eq!(
        error["kelir"]["details"][0]["pointer"],
        "/definition/components/1/label"
    );
    assert_eq!(report["notStarted"][0]["ref"]["key"], "pr_approval");
}

#[test]
fn a_key_whose_revisions_were_deleted_is_retired() {
    let w = two_changes();
    {
        let mut s = w.stub.state.lock().unwrap();
        s.workflows.clear();
        s.document_types.clear();
        s.retired_keys = vec!["pr_approval".into()];
    }
    let out = w.run(&APPLY);
    assert_eq!(out.status.code(), Some(4));
    assert!(text(&out.stderr).contains("KS-EXEC-306"));
}

/// One person drafts and another publishes.
#[test]
fn drafting_needs_only_the_drafting_grants() {
    let w = two_changes();
    let drafting = ["rad:form:create", "workflow:definition:create"];
    let grants = |keep: &[&str]| {
        let mut s = w.stub.state.lock().unwrap();
        s.permissions = State::fixture().permissions;
        s.permissions.extend(keep.iter().map(|g| g.to_string()));
    };
    grants(&drafting);
    save_a_plan(&w);
    let out = w.run(&["plan", "--env", "dev"]);
    assert!(
        text(&out.stdout).contains(
            "warning: andi cannot publish this: it needs `document-type:update`, \
             `rad:form:publish`, `workflow:definition:publish`"
        ),
        "{}",
        text(&out.stdout)
    );

    // A saved plan is held against whoever applies it.
    grants(&drafting[1..]);
    let out = w.run(&["apply", "plan.json", "--auto-approve"]);
    assert_eq!(out.status.code(), Some(4));
    assert!(text(&out.stdout).contains("andi does not hold `rad:form:create`"));
    assert_eq!(writes(&w), 0);

    grants(&drafting);
    let out = w.run(&["apply", "plan.json", "--auto-approve"]);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(writes(&w), 2);
}

#[test]
fn a_plan_file_cannot_make_apply_do_anything_but_draft() {
    let w = two_changes();
    save_a_plan(&w);
    let plan = w.json_file("plan.json");
    let before = live(&w);
    let run = |plan: &Value| {
        fs::write(w.app.path().join("plan.json"), plan.to_string()).unwrap();
        let out = w.run(&["apply", "plan.json", "--auto-approve"]);
        assert_eq!(writes(&w), 0);
        assert_eq!(live(&w), before);
        (out.status.code(), text(&out.stderr))
    };
    let mut p = plan.clone();
    p["phases"]["apply"] = p["phases"]["publish"].clone();
    let (code, said) = run(&p);
    assert_eq!(code, Some(3));
    assert!(
        said.contains("apply phase, which writes only drafts"),
        "{said}"
    );

    let mut p = plan.clone();
    p["phases"]["apply"][0]["pin"]["id"] = json!("../../document-types/t-1");
    let (code, said) = run(&p);
    assert_eq!(code, Some(1));
    assert!(said.contains("is not an id"), "{said}");

    let (code, said) = run(&json!({ "schema": "kelir-studio/plan@2" }));
    assert_eq!(code, Some(1));
    assert!(said.contains("not a saved plan"), "{said}");
}

/// Ctrl-C lets the write under way finish, so the report is true.
#[cfg(unix)]
#[test]
fn an_interrupted_run_finishes_its_write_and_reports() {
    let w = two_changes();
    let (tx, rx) = std::sync::mpsc::channel();
    let (heard, wait) = std::sync::mpsc::channel::<()>();
    // Kelir does not answer the first write until the signal was heard.
    w.stub.state.lock().unwrap().after_write = Some(Box::new(move |_, n| {
        if n == 1 {
            tx.send(()).unwrap();
            let _ = wait.recv();
        }
    }));
    let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_kelir"))
        .current_dir(w.app.path())
        .args(APPLY)
        .env("KELIR_TOKEN", kelir_stub::TEST_TOKEN)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    rx.recv().unwrap();
    let pid = child.id().to_string();
    let killed = std::process::Command::new("kill")
        .args(["-INT", &pid])
        .status()
        .unwrap();
    assert!(killed.success());
    let mut stderr = std::io::BufReader::new(child.stderr.take().unwrap());
    let mut line = String::new();
    while !line.contains("Stopping after the write under way.") {
        line.clear();
        let n = std::io::BufRead::read_line(&mut stderr, &mut line).unwrap();
        assert!(n > 0, "it ended without hearing the signal");
    }
    drop(heard);
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(130));
    assert!(
        text(&out.stdout).contains(
            "Interrupted on dev; nothing live has changed.\n  \
             done         form/purchase_requisition  draft r6\n  \
             not started  workflow/pr_approval\n"
        ),
        "{}",
        text(&out.stdout)
    );
    assert_eq!(writes(&w), 1);
}
