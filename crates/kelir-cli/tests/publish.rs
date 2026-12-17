//! `kelir publish` end to end: the `kelir` binary against the stub Kelir.

mod common;

use std::fs;

use common::{World, edit, ours, relabel_the_form, text};
use kelir_stub::{Fault, State};
use serde_json::{Value, json};

const APPLY: [&str; 4] = ["apply", "--env", "dev", "--auto-approve"];
const PUBLISH: [&str; 4] = ["publish", "--env", "dev", "--auto-approve"];

fn ok(w: &World, args: &[&str]) -> String {
    let out = w.run(args);
    let said = text(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{args:?}\n{said}{}",
        text(&out.stderr)
    );
    said
}

/// An exit code and everything the command said.
fn run(w: &World, args: &[&str]) -> (i32, String) {
    let out = w.run(args);
    (
        out.status.code().unwrap(),
        text(&out.stdout) + &text(&out.stderr),
    )
}

fn writes(w: &World) -> usize {
    w.stub.state.lock().unwrap().writes
}

/// ADR-0007's order: at every moment, what a document type names is live.
fn types_name_only_live(s: &State) {
    let live = |rows: &[Value], id: &Value, status: &str| {
        rows.iter().any(|r| r["id"] == *id && r["status"] == status)
    };
    for t in &s.document_types {
        assert!(t["formId"].is_null() || live(&s.forms, &t["formId"], "PUBLISHED"));
        for b in t["workflows"].as_array().unwrap() {
            assert!(live(&s.workflows, &b["workflowDefinitionId"], "ACTIVE"));
        }
    }
}

/// One change to each kind, and to the numbering rule, staged and not live.
fn staged() -> World {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    edit(
        &w,
        "workflows/pr_approval.json",
        "\n  \"name\": \"PR approval\"",
        "\n  \"name\": \"Approval\"",
    );
    edit(&w, "lists/my_requisitions.json", "My requisitions", "Mine");
    edit(&w, "document-types/pr.json", "PROCUREMENT", "BUYING");
    edit(
        &w,
        "document-types/pr.json",
        "\"sequencePadding\": 4",
        "\"sequencePadding\": 5",
    );
    edit(
        &w,
        "menus/procurement.json",
        "\"label\": \"Procurement\"",
        "\"label\": \"Buying\"",
    );
    ok(&w, &APPLY);
    w
}

/// Everything the tenant holds, without the times.
fn tenant(w: &World) -> Value {
    let s = w.stub.state.lock().unwrap();
    let mut all = json!([
        s.forms,
        s.workflows,
        s.lists,
        s.document_types,
        s.menus,
        s.numbering["t-1"]
    ]);
    for row in all.as_array_mut().unwrap().iter_mut().take(5) {
        for r in row.as_array_mut().unwrap() {
            r["updatedAt"] = json!(0);
            r["publishedAt"] = json!(0);
        }
    }
    all
}

#[test]
fn it_publishes_in_order_and_a_second_run_writes_nothing() {
    let w = staged();
    w.stub.state.lock().unwrap().after_write = Some(Box::new(|s, _| types_name_only_live(s)));
    let out = w.run(&PUBLISH);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert!(text(&out.stdout).ends_with("Published 6 changes on dev.\n"));
    assert_eq!(
        text(&out.stderr),
        "   1  go-live       form purchase_requisition  r6\n   \
         2  go-live       workflow pr_approval  v2\n   \
         3  update        list my_requisitions\n   \
         4  update        document-type PR\n   \
         5  numbering     document-type PR\n   \
         6  update        menu procurement\n"
    );
    {
        let s = w.stub.state.lock().unwrap();
        let t = &s.document_types[0];
        assert_eq!(t["formId"], "forms-3");
        assert_eq!(t["workflows"][0]["workflowDefinitionId"], "workflows-2");
        assert_eq!(t["category"], "BUYING");
        assert_eq!(s.numbering["t-1"]["sequencePadding"], 5);
        assert_eq!(s.numbering["t-1"]["nextSequence"], 42, "the counter stays");
        assert_eq!(s.menus[1]["label"], "Buying");
    }
    let before = writes(&w);
    assert!(ok(&w, &PUBLISH).ends_with("Nothing to publish on dev.\n"));
    assert_eq!(writes(&w), before);
    assert_eq!(run(&w, &["diff", "--env", "dev", "--exit-code"]).0, 0);
}

#[test]
fn an_empty_tenant_gets_the_whole_app() {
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
        s.after_write = Some(Box::new(|s, _| types_name_only_live(s)));
    }
    ok(&w, &APPLY);
    let said = ok(&w, &PUBLISH);
    assert!(said.ends_with("Published 7 changes on dev.\n"), "{said}");
    assert_eq!(run(&w, &["diff", "--env", "dev", "--exit-code"]).0, 0);
    let before = writes(&w);
    ok(&w, &PUBLISH);
    assert_eq!(writes(&w), before);
    let s = w.stub.state.lock().unwrap();
    assert_eq!(s.menus[2]["parentMenuId"], s.menus[1]["id"]);
}

/// Stopped at any write, a document type still names only what is live, and
/// the next run carries on to the same end without doing anything twice.
#[test]
fn a_run_cut_short_at_any_write_converges() {
    let w = staged();
    let from = writes(&w);
    ok(&w, &PUBLISH);
    let (end, all) = (tenant(&w), writes(&w) - from);
    assert_eq!(all, 6);
    for at in 1..=all {
        for fault in [Fault::Before, Fault::After] {
            let w = staged();
            let from = writes(&w);
            w.stub.state.lock().unwrap().fault = Some((from + at, fault));
            let (code, said) = run(&w, &PUBLISH);
            assert_eq!(code, 4, "{at} {fault:?}: {said}");
            let live = match at {
                1 => "nothing live has changed".into(),
                2 => "1 change went live".into(),
                n => format!("{} changes went live", n - 1),
            };
            assert!(
                said.contains(&format!("Stopped on dev; {live}.")),
                "{at}: {said}"
            );
            assert_eq!(said.matches("  done  ").count(), at - 1, "{said}");
            assert_eq!(said.matches("  not started  ").count(), all - at, "{said}");
            assert!(said.contains("Run `kelir publish --env dev` to carry on"));
            types_name_only_live(&w.stub.state.lock().unwrap());

            w.stub.state.lock().unwrap().fault = None;
            ok(&w, &PUBLISH);
            assert_eq!(tenant(&w), end, "{at} {fault:?}");
            assert_eq!(writes(&w) - from, all, "{at} {fault:?}: nothing twice");
        }
    }
}

#[test]
fn it_publishes_only_what_apply_staged() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    let (code, said) = run(&w, &PUBLISH);
    assert_eq!(code, 3, "{said}");
    assert!(
        said.contains("KS-EXEC-305") && said.contains("not staged yet: form/purchase_requisition"),
        "{said}"
    );

    // A plan saved before apply ran is the same.
    ok(&w, &["plan", "--env", "dev", "--out", "plan.json"]);
    let (code, said) = run(&w, &["publish", "plan.json", "--auto-approve"]);
    assert_eq!(code, 3, "{said}");
    assert!(said.contains("has no draft to put live"), "{said}");
    assert_eq!(writes(&w), 0);

    ok(&w, &["apply", "plan.json", "--auto-approve"]);
    let said = ok(&w, &["publish", "plan.json", "--auto-approve"]);
    assert!(said.ends_with("Published 2 changes on dev.\n"), "{said}");
    assert_eq!(writes(&w), 3);

    // It is applied once.
    let (code, said) = run(&w, &["publish", "plan.json", "--auto-approve"]);
    assert_eq!(code, 3);
    assert!(said.contains("KS-EXEC-301"), "{said}");
}

/// A saved plan whose form is staged by it and not yet live.
fn saved_and_applied() -> World {
    let w = staged();
    ok(&w, &["plan", "--env", "dev", "--out", "pinned.json"]);
    w
}

#[test]
fn a_draft_that_is_not_the_files_is_not_published() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    ok(&w, &["plan", "--env", "dev", "--out", "plan.json"]);
    ok(&w, &["apply", "plan.json", "--auto-approve"]);
    w.stub.state.lock().unwrap().forms[2]["title"] = json!("Theirs");
    let (code, said) = run(&w, &["publish", "plan.json", "--auto-approve"]);
    assert_eq!(code, 3);
    assert!(
        said.contains("r6 DRAFT, which differs from it") && said.contains("KS-EXEC-301"),
        "{said}"
    );
    assert_eq!(writes(&w), 1);
}

/// Each thing someone else may do between a saved plan and its publish.
#[test]
fn a_change_since_the_plan_stops_it_before_that_write() {
    type Meddle = fn(&mut State);
    let cases: [(&str, usize, Meddle); 6] = [
        ("form/purchase_requisition", 0, |s| {
            s.forms[2]["updatedAt"] = json!("later")
        }),
        // Live moved under the same draft: the plan showed another diff.
        ("form/purchase_requisition", 0, |s| {
            s.forms.remove(1);
        }),
        ("list/my_requisitions", 2, |s| {
            s.lists[0]["updatedAt"] = json!("later")
        }),
        ("document-type/PR", 3, |s| {
            s.document_types[0]["updatedAt"] = json!("later")
        }),
        // A rule has no time of its own in Kelir's answers.
        ("document-type/PR", 3, |s| {
            s.numbering.get_mut("t-1").unwrap()["ruleTemplate"] = json!("X-{sequence}")
        }),
        ("menu/procurement", 5, |s| {
            s.menus.remove(1);
        }),
    ];
    for (r, done, meddle) in cases {
        let w = saved_and_applied();
        let from = writes(&w);
        meddle(&mut w.stub.state.lock().unwrap());
        let (code, said) = run(&w, &["publish", "pinned.json", "--auto-approve"]);
        assert_eq!(code, 3, "{r}: {said}");
        assert!(
            said.contains(&format!("{r} changed in the tenant")),
            "{said}"
        );
        assert_eq!(writes(&w) - from, done, "{r}");
    }
}

#[test]
fn publishing_needs_the_publish_grants() {
    let w = staged();
    let from = writes(&w);
    ok(&w, &["plan", "--env", "dev", "--out", "plan.json"]);
    w.stub
        .state
        .lock()
        .unwrap()
        .permissions
        .retain(|p| p != "rad:form:publish");
    for args in [&PUBLISH[..], &["publish", "plan.json", "--auto-approve"]] {
        let (code, said) = run(&w, args);
        assert_eq!(code, 4, "{said}");
        assert!(
            said.contains("andi does not hold `rad:form:publish`"),
            "{said}"
        );
    }
    assert_eq!(writes(&w), from);
    // The drafting grants are not its business.
    let mut s = w.stub.state.lock().unwrap();
    s.permissions.retain(|p| !p.ends_with(":create"));
    s.permissions.push("rad:form:publish".into());
    drop(s);
    ok(&w, &PUBLISH);
}

#[test]
fn it_does_not_publish_without_a_yes() {
    let w = staged();
    let from = writes(&w);
    let (code, said) = run(&w, &["publish", "--env", "dev"]);
    assert_eq!(code, 1);
    assert!(
        said.contains("`kelir publish` asks before it writes"),
        "{said}"
    );
    assert_eq!(writes(&w), from);
}

/// What a file leaves out is cleared, or, where Kelir always has a value,
/// left alone. Either way the next plan has nothing to do.
#[test]
fn what_a_file_leaves_out_does_not_come_back() {
    let w = World::new(ours());
    w.adopt();
    let drop_member = |path: &str, names: &[&str]| {
        let mut v = w.json_file(path);
        for n in names {
            assert!(
                v.as_object_mut().unwrap().shift_remove(*n).is_some(),
                "{path} {n}"
            );
        }
        fs::write(w.app.path().join(path), v.to_string()).unwrap();
    };
    drop_member(
        "document-types/pr.json",
        &[
            "category",
            "listKey",
            "numberingRule",
            "status",
            "defaultSecurityLevel",
        ],
    );
    drop_member("lists/my_requisitions.json", &["defaultSort"]);
    drop_member("menus/procurement.json", &["parentMenuKey"]);
    ok(&w, &["fmt"]);
    let said = ok(&w, &PUBLISH);
    assert!(said.ends_with("Published 4 changes on dev.\n"), "{said}");
    {
        let s = w.stub.state.lock().unwrap();
        let t = &s.document_types[0];
        assert_eq!([&t["category"], &t["listId"]], [&Value::Null, &Value::Null]);
        assert_eq!(t["status"], "ACTIVE");
        assert!(s.numbering.is_empty());
        assert_eq!(s.lists[0]["defaultSort"], Value::Null);
        assert_eq!(s.menus[1]["parentMenuId"], Value::Null);
    }
    assert!(ok(&w, &PUBLISH).ends_with("Nothing to publish on dev.\n"));
    assert_eq!(run(&w, &["diff", "--env", "dev", "--exit-code"]).0, 0);
}

/// Kelir answers bindings by priority, whatever order they were sent in.
#[test]
fn the_order_of_bindings_is_not_a_change() {
    let w = World::new(ours());
    w.adopt();
    let mut t = w.json_file("document-types/pr.json");
    let mut second = t["workflows"][0].clone();
    second["priority"] = json!(2);
    second["conditionExpression"] = json!("amount > 10");
    t["workflows"].as_array_mut().unwrap().insert(0, second);
    fs::write(w.app.path().join("document-types/pr.json"), t.to_string()).unwrap();
    ok(&w, &PUBLISH);
    assert_eq!(
        w.stub.state.lock().unwrap().document_types[0]["workflows"][0]["priority"],
        1
    );
    assert!(ok(&w, &PUBLISH).ends_with("Nothing to publish on dev.\n"));
    assert_eq!(run(&w, &["diff", "--env", "dev", "--exit-code"]).0, 0);
    let before = w.json_file("document-types/pr.json");
    ok(&w, &["pull", "--env", "dev"]);
    assert_eq!(w.json_file("document-types/pr.json"), before);
}

#[test]
fn a_refused_rebinding_names_the_file_and_says_why() {
    let w = staged();
    w.stub.state.lock().unwrap().unpinned = vec!["PR".into()];
    let (code, said) = run(&w, &PUBLISH);
    assert_eq!(code, 4, "{said}");
    assert!(
        said.contains("document-types/pr.json#/formKey: DOCUMENTS_WITHOUT_A_PINNED_FORM"),
        "{said}"
    );
    assert!(said.contains("pinned no form revision"), "{said}");
    types_name_only_live(&w.stub.state.lock().unwrap());
}

#[test]
fn publishing_as_another_account_than_the_environments_is_a_warning() {
    let w = staged();
    let mut envs = w.json_file("kelir.envs.json");
    envs["environments"]["dev"]["account"] = json!("ci");
    fs::write(w.app.path().join("kelir.envs.json"), envs.to_string()).unwrap();
    let said = ok(&w, &PUBLISH);
    assert!(
        said.contains("this publishes as andi, and the environment names ci"),
        "{said}"
    );
}
