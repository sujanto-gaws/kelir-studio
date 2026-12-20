//! One test per row of System Design §8.2's decision table, and its guards.

use super::*;
use serde_json::json;

const ME: &str = "u-me";
const OTHER: &str = "u-other";

fn form(title: &str) -> Value {
    json!({ "formKey": "pr", "title": title, "definition": { "formId": "pr" } })
}

fn form_ref() -> DefRef {
    DefRef::new(Kind::Form, "pr")
}

fn rev(n: i64, status: &str, by: Option<&str>, body: Value) -> Option<Revision> {
    Some(Revision {
        id: format!("f-{n}"),
        revision: n,
        status: status.into(),
        updated_at: "2026-12-01T00:00:00Z".into(),
        published_by: by.map(str::to_string),
        body,
    })
}

struct World(Facts, PlanOptions);

impl World {
    /// An app that holds `defs`, over an empty tenant. `dev` names no account.
    fn new(defs: Vec<(DefRef, Value)>) -> World {
        let desired: BTreeMap<_, _> = defs.into_iter().collect();
        World(
            Facts {
                held: desired.keys().map(|r| (r.clone(), Held::Nothing)).collect(),
                desired,
                live: Live::default(),
                externals: BTreeSet::new(),
                me: Me {
                    id: ME.into(),
                    username: "andi".into(),
                    permissions: BTreeSet::new(),
                    token_expires: TokenExpiry::Unknown,
                },
                owner: Owner {
                    id: ME.into(),
                    username: "andi".into(),
                    ..Owner::default()
                },
                last_apply: BTreeMap::new(),
                refused: BTreeMap::new(),
                retire: Default::default(),
            },
            PlanOptions::default(),
        )
    }

    fn form(versions: Versions) -> World {
        World::new(vec![(form_ref(), form("New"))]).versions(form_ref(), versions)
    }

    fn versions(mut self, r: DefRef, v: Versions) -> World {
        if let Some(live) = &v.live {
            self.0.live.0.insert(r.clone(), live.id.clone());
        }
        self.0.held.insert(r, Held::Versioned(Box::new(v)));
        self
    }

    fn row(mut self, r: DefRef, body: Value, row: Value) -> World {
        let id = format!("{}-1", r.kind);
        self.0.live.0.insert(r.clone(), id.clone());
        self.0.held.insert(
            r,
            Held::InPlace {
                id,
                updated_at: "2026-12-01T00:00:00Z".into(),
                body,
                row,
            },
        );
        self
    }

    fn live(mut self, r: DefRef, id: &str) -> World {
        self.0.live.0.insert(r, id.into());
        self
    }

    /// The environment names the signed-in account.
    fn named(mut self) -> World {
        self.0.owner.named = true;
        self
    }

    fn plan(&self) -> Plan {
        build(&self.0, &self.1)
    }
}

fn verbs(actions: &[Action]) -> Vec<(usize, Verb, String)> {
    actions
        .iter()
        .map(|a| (a.seq, a.verb, a.r.to_string()))
        .collect()
}

fn codes(plan: &Plan) -> Vec<&str> {
    plan.blocked.iter().map(|b| b.code.as_str()).collect()
}

/// The two steps that put a new revision of the form live.
fn drafts_then_goes_live(plan: &Plan, verb: Verb) {
    assert_eq!(codes(plan), Vec::<&str>::new());
    assert_eq!(verbs(&plan.apply), vec![(1, verb, "form/pr".into())]);
    assert_eq!(
        verbs(&plan.publish),
        vec![(2, Verb::GoLive, "form/pr".into())]
    );
    assert_eq!(plan.publish[0].after, vec![1]);
    assert_eq!(plan.publish[0].pin, None, "its draft does not exist yet");
    assert_eq!(plan.publish[0].desired_digest, digest(&form("New")));
}

fn is_no_op(plan: &Plan) {
    assert!(!plan.has_changes(), "{plan:?}");
    assert_eq!(codes(plan), Vec::<&str>::new());
    assert_eq!(plan.no_op.len(), 1);
}

#[test]
fn nothing_there_creates_and_goes_live() {
    let plan = World::new(vec![(form_ref(), form("New"))]).plan();
    drafts_then_goes_live(&plan, Verb::Create);
    assert_eq!(plan.apply[0].pin, Some(Pin::Absent));
}

#[test]
fn a_live_revision_equal_to_the_file_is_a_no_op_whoever_published_it() {
    for (by, ours) in [(ME, true), (OTHER, false)] {
        let plan = World::form(Versions {
            live: rev(7, "PUBLISHED", Some(by), form("New")),
            published_by_us: ours,
            ..Versions::default()
        })
        .named()
        .plan();
        is_no_op(&plan);
        assert_eq!(plan.warnings, Vec::<String>::new());
    }
}

#[test]
fn a_live_revision_that_differs_is_revised() {
    let plan = World::form(Versions {
        live: rev(7, "PUBLISHED", Some(ME), form("Old")),
        published_by_us: true,
        ..Versions::default()
    })
    .plan();
    drafts_then_goes_live(&plan, Verb::Revise);
    assert_eq!(
        plan.apply[0].pin,
        Some(Pin::Versioned {
            id: "f-7".into(),
            revision: 7,
            status: "PUBLISHED".into(),
            updated_at: "2026-12-01T00:00:00Z".into()
        })
    );
    assert_eq!(plan.apply[0].changes.len(), 1);
    assert_eq!(plan.apply[0].changes[0].path, "/title");
    assert_eq!(plan.apply[0].detail, "r7 PUBLISHED → new draft");
}

#[test]
fn a_draft_equal_to_the_file_goes_live_as_it_is() {
    let plan = World::form(Versions {
        live: rev(7, "PUBLISHED", Some(ME), form("Old")),
        draft: rev(8, "DRAFT", None, form("New")),
        published_by_us: true,
        ..Versions::default()
    })
    .plan();
    assert_eq!(plan.apply, vec![]);
    assert_eq!(
        verbs(&plan.publish),
        vec![(1, Verb::GoLive, "form/pr".into())]
    );
    assert!(
        matches!(&plan.publish[0].pin, Some(Pin::Versioned { id, .. }) if id == "f-8"),
        "pinned to the draft"
    );
}

#[test]
fn the_apps_own_draft_is_updated_and_a_foreign_one_blocks() {
    let mut w = World::form(Versions {
        live: rev(7, "PUBLISHED", Some(ME), form("Old")),
        draft: rev(8, "DRAFT", None, form("Draft")),
        published_by_us: true,
        ..Versions::default()
    });
    let plan = w.plan();
    assert_eq!(codes(&plan), vec!["KS-PLAN-203"]);
    assert!(!plan.has_changes());

    w.1.replace_drafts = true;
    drafts_then_goes_live(&w.plan(), Verb::UpdateDraft);

    w.1.replace_drafts = false;
    w.0.last_apply.insert(form_ref(), digest(&form("Draft")));
    let plan = w.plan();
    drafts_then_goes_live(&plan, Verb::UpdateDraft);
    assert!(matches!(&plan.apply[0].pin, Some(Pin::Versioned { id, .. }) if id == "f-8"));

    // Someone edited it since this workspace wrote it.
    w.0.last_apply.insert(form_ref(), digest(&form("Before")));
    assert_eq!(codes(&w.plan()), vec!["KS-PLAN-203"]);
}

#[test]
fn older_drafts_are_named_and_left_alone() {
    let plan = World::form(Versions {
        draft: rev(3, "DRAFT", None, form("New")),
        older_drafts: 2,
        ..Versions::default()
    })
    .plan();
    assert_eq!(plan.publish.len(), 1);
    assert_eq!(
        plan.warnings,
        vec!["form/pr: 2 older drafts are left alone"]
    );
}

#[test]
fn a_key_with_only_deprecated_revisions_is_revised_even_when_equal() {
    let plan = World::form(Versions {
        retired: rev(4, "DEPRECATED", Some(OTHER), form("New")),
        ..Versions::default()
    })
    .plan();
    drafts_then_goes_live(&plan, Verb::Revise);
}

#[test]
fn a_key_this_account_never_published_is_in_use_until_adopted() {
    for draft in [None, rev(8, "DRAFT", None, form("New"))] {
        let mut w = World::form(Versions {
            live: rev(7, "PUBLISHED", Some(OTHER), form("Old")),
            draft,
            ..Versions::default()
        })
        .named();
        let plan = w.plan();
        assert_eq!(codes(&plan), vec!["KS-PLAN-201"]);
        assert!(!plan.has_changes(), "a matching draft does not go live");

        // Adopting is one flag: it is not also drift.
        w.1.adopt = true;
        let plan = w.plan();
        assert_eq!(codes(&plan), Vec::<&str>::new());
        assert!(plan.has_changes());
    }
}

#[test]
fn drift_blocks_only_where_the_environment_names_the_account() {
    let drifted = || {
        World::form(Versions {
            live: rev(7, "PUBLISHED", Some(OTHER), form("Old")),
            published_by_us: true,
            ..Versions::default()
        })
    };
    let mut w = drifted().named();
    assert_eq!(codes(&w.plan()), vec!["KS-PLAN-202"]);
    w.1.replace_drifted = true;
    drafts_then_goes_live(&w.plan(), Verb::Revise);

    let plan = drifted().plan();
    drafts_then_goes_live(&plan, Verb::Revise);
    assert!(
        plan.warnings[0].contains("drift is not checked"),
        "{:?}",
        plan.warnings
    );
}

#[test]
fn a_removed_workflow_description_blocks() {
    let r = DefRef::new(Kind::Workflow, "flow");
    let file = |description: Option<&str>| {
        let mut v = json!({ "workflowKey": "flow", "name": "Flow", "definition": { "n": 1 } });
        if let Some(d) = description {
            v["description"] = json!(d);
        }
        v
    };
    let over = |desired: Value| {
        World::new(vec![(r.clone(), desired)])
            .versions(
                r.clone(),
                Versions {
                    live: rev(1, "ACTIVE", Some(ME), file(Some("Text"))),
                    published_by_us: true,
                    ..Versions::default()
                },
            )
            .plan()
    };
    let plan = over(file(None));
    assert_eq!(codes(&plan), vec!["KS-PLAN-225"]);
    assert_eq!(plan.blocked[0].pointer.as_deref(), Some("/description"));
    let plan = over(file(Some("")));
    assert_eq!(codes(&plan), Vec::<&str>::new());
    assert_eq!(plan.apply.len(), 1);
}

#[test]
fn a_definition_the_format_cannot_hold_blocks_only_itself() {
    let mut w = World::new(vec![(form_ref(), form("New"))]);
    w.0.held.insert(
        form_ref(),
        Held::Unreadable(KsError::new("KS-PULL-009", "sets `entityId`")),
    );
    assert_eq!(codes(&w.plan()), vec!["KS-PULL-009"]);
}

// In-place kinds.

fn dt(name: &str) -> Value {
    json!({ "typeCode": "PR", "name": name, "formKey": "pr", "status": "ACTIVE",
            "workflows": [ { "workflowKey": "flow", "priority": 1 } ],
            "numberingRule": { "ruleTemplate": "PR-{sequence}" } })
}

fn dt_ref() -> DefRef {
    DefRef::new(Kind::DocumentType, "PR")
}

fn dt_row(form: &str, flow: &str) -> Value {
    json!({ "formId": form, "workflows": [ { "workflowDefinitionId": flow, "priority": 1 } ] })
}

/// A document type whose form r7 and workflow v1 are live.
fn dt_world(held: Option<(Value, Value)>) -> World {
    let w = World::new(vec![(dt_ref(), dt("PR"))])
        .live(form_ref(), "f-7")
        .live(DefRef::new(Kind::Workflow, "flow"), "w-1");
    match held {
        Some((body, row)) => w.row(dt_ref(), body, row),
        None => w,
    }
}

#[test]
fn an_absent_document_type_is_created_and_then_numbered() {
    let plan = dt_world(None).plan();
    assert_eq!(
        verbs(&plan.publish),
        vec![
            (1, Verb::Create, "document-type/PR".into()),
            (2, Verb::Numbering, "document-type/PR".into())
        ]
    );
    assert_eq!(plan.publish[1].after, vec![1]);
}

#[test]
fn an_equal_row_on_the_latest_revisions_is_a_no_op() {
    is_no_op(&dt_world(Some((dt("PR"), dt_row("f-7", "w-1")))).plan());
}

#[test]
fn an_equal_row_on_an_older_revision_is_rebound() {
    for row in [dt_row("f-5", "w-1"), dt_row("f-7", "w-0")] {
        let plan = dt_world(Some((dt("PR"), row.clone()))).plan();
        assert_eq!(
            verbs(&plan.publish),
            vec![(1, Verb::Rebind, "document-type/PR".into())]
        );
        assert!(
            matches!(&plan.publish[0].pin, Some(Pin::InPlace { workflows: Some(w), .. }) if *w == row["workflows"]),
            "the stored bindings, for expectedWorkflows"
        );
    }
}

#[test]
fn an_equal_row_is_rebound_when_its_form_goes_live_in_this_plan() {
    let mut w = dt_world(Some((dt("PR"), dt_row("f-7", "w-1"))));
    w.0.desired.insert(form_ref(), form("New"));
    let w = w.versions(
        form_ref(),
        Versions {
            live: rev(7, "PUBLISHED", Some(ME), form("Old")),
            published_by_us: true,
            ..Versions::default()
        },
    );
    let plan = w.plan();
    assert_eq!(
        verbs(&plan.publish),
        vec![
            (2, Verb::GoLive, "form/pr".into()),
            (3, Verb::Rebind, "document-type/PR".into())
        ]
    );
    assert_eq!(plan.publish[1].after, vec![2]);
}

#[test]
fn a_row_that_differs_is_updated_once_and_numbering_is_its_own_step() {
    let mut other = dt("Other");
    other["numberingRule"]["ruleTemplate"] = json!("X-{sequence}");
    // On an older revision too: the update rebinds it.
    let plan = dt_world(Some((other, dt_row("f-5", "w-1")))).plan();
    assert_eq!(
        verbs(&plan.publish),
        vec![
            (1, Verb::Update, "document-type/PR".into()),
            (2, Verb::Numbering, "document-type/PR".into())
        ]
    );
    let paths = |a: &Action| a.changes.iter().map(|c| c.path.clone()).collect::<Vec<_>>();
    assert_eq!(paths(&plan.publish[0]), vec!["/name"]);
    assert_eq!(paths(&plan.publish[1]), vec!["/numberingRule/ruleTemplate"]);

    let mut bare = dt("PR");
    bare.as_object_mut().unwrap().remove("numberingRule");
    let mut w = dt_world(Some((dt("PR"), dt_row("f-7", "w-1"))));
    w.0.desired.insert(dt_ref(), bare);
    let plan = w.plan();
    assert_eq!(
        verbs(&plan.publish),
        vec![(1, Verb::Numbering, "document-type/PR".into())]
    );
    assert_eq!(plan.publish[0].detail, "remove the rule");
    assert_eq!(plan.no_op, vec![]);
}

#[test]
fn a_reference_nothing_makes_live_blocks_once() {
    let mut w =
        World::new(vec![(dt_ref(), dt("PR"))]).live(DefRef::new(Kind::Workflow, "flow"), "w-1");
    let plan = w.plan();
    assert_eq!(codes(&plan), vec!["KS-PLAN-210"]);
    assert_eq!(plan.blocked[0].pointer.as_deref(), Some("/formKey"));
    assert!(!plan.has_changes());

    w.0.externals.insert(form_ref());
    assert_eq!(codes(&w.plan()), vec!["KS-PLAN-224"]);

    // A form that is itself blocked is reported there, not again here.
    w.0.desired.insert(form_ref(), form("New"));
    let w = w.versions(
        form_ref(),
        Versions {
            draft: rev(1, "DRAFT", None, form("Theirs")),
            ..Versions::default()
        },
    );
    assert_eq!(codes(&w.plan()), vec!["KS-PLAN-203"]);
}

#[test]
fn menus_go_parents_first_and_a_core_menu_is_not_ours() {
    let menu = |key: &str, parent: Option<&str>| {
        let mut v = json!({ "menuKey": key, "label": key, "sortOrder": 0, "isEnabled": true });
        if let Some(p) = parent {
            v["parentMenuKey"] = json!(p);
        }
        (DefRef::new(Kind::Menu, key), v)
    };
    let mut w = World::new(vec![
        menu("a", Some("b")),
        menu("b", Some("c")),
        menu("c", None),
    ]);
    let plan = w.plan();
    assert_eq!(
        verbs(&plan.publish),
        vec![
            (1, Verb::Create, "menu/c".into()),
            (2, Verb::Create, "menu/b".into()),
            (3, Verb::Create, "menu/a".into())
        ]
    );
    assert_eq!(plan.publish[2].after, vec![2]);

    let c = DefRef::new(Kind::Menu, "c");
    w.0.live.0.insert(c.clone(), "m-1".into());
    w.0.held.insert(
        c,
        Held::NotConfig {
            source: "CORE".into(),
        },
    );
    assert_eq!(codes(&w.plan()), vec!["KS-PLAN-204"]);
}

#[test]
fn lists_precede_the_document_types_that_name_them() {
    let mut pr = dt("PR");
    pr["listKey"] = json!("mine");
    let w = World::new(vec![
        (dt_ref(), pr),
        (
            DefRef::new(Kind::List, "mine"),
            json!({ "listKey": "mine" }),
        ),
    ])
    .live(form_ref(), "f-7")
    .live(DefRef::new(Kind::Workflow, "flow"), "w-1");
    let plan = w.plan();
    assert_eq!(plan.publish[0].r.kind, Kind::List);
    assert_eq!(plan.publish[1].after, vec![1]);
}

/// Kelir answers bindings by priority, and a file has its own order.
#[test]
fn bindings_in_another_order_than_kelirs_are_not_rebound() {
    let file = |order: [(&str, i64); 2]| {
        let mut d = dt("PR");
        d["workflows"] = json!([
            { "workflowKey": order[0].0, "priority": order[0].1 },
            { "workflowKey": order[1].0, "priority": order[1].1 }
        ]);
        d
    };
    let world = |row: Value| {
        let mut w = World::new(vec![(dt_ref(), file([("flow", 20), ("other", 10)]))])
            .live(form_ref(), "f-7")
            .live(DefRef::new(Kind::Workflow, "flow"), "w-1")
            .live(DefRef::new(Kind::Workflow, "other"), "o-1");
        // As Kelir answers: `other` first, for its priority.
        w = w.row(dt_ref(), file([("other", 10), ("flow", 20)]), row);
        w
    };
    let row = |other: &str, flow: &str| {
        json!({ "formId": "f-7", "workflows": [
            { "workflowDefinitionId": other, "priority": 10 },
            { "workflowDefinitionId": flow, "priority": 20 } ] })
    };
    let plan = world(row("o-1", "w-1")).plan();
    assert_eq!(verbs(&plan.publish), vec![]);
    assert_eq!(plan.no_op, vec![dt_ref()]);

    // And one that does pin an older revision is found where Kelir has it.
    let plan = world(row("o-1", "w-0")).plan();
    assert_eq!(
        verbs(&plan.publish),
        vec![(1, Verb::Rebind, "document-type/PR".into())]
    );
    assert_eq!(
        plan.publish[0].detail,
        "workflow flow → its latest live revision"
    );
}

/// Kelir #1182: `tokenExpiresAt` is a time for an API token, `null` for a
/// person, and absent before the Kelir that has it.
#[test]
fn a_token_is_warned_of_when_it_expires_soon_and_never_when_kelir_did_not_say() {
    let now = DateTime::parse_from_rfc3339("2026-12-20T12:00:00Z")
        .unwrap()
        .to_utc();
    let read = |me: Value| TokenExpiry::read(&me);
    assert_eq!(read(json!({ "id": "u" })), TokenExpiry::Unknown);
    assert_eq!(
        read(json!({ "tokenExpiresAt": null })),
        TokenExpiry::Session
    );
    // What is no time is not taken for "never".
    for odd in [json!("soon"), json!(1798000000), json!(""), json!(false)] {
        assert_eq!(read(json!({ "tokenExpiresAt": odd })), TokenExpiry::Unknown);
    }
    for quiet in [TokenExpiry::Unknown, TokenExpiry::Session] {
        assert_eq!(quiet.warning("ci", now), None);
        assert_eq!(quiet.told(now), None);
    }
    assert_eq!(TokenExpiry::Unknown.to_json(), None);
    assert_eq!(TokenExpiry::Session.to_json(), Some(Value::Null));

    let at = |text: &str| read(json!({ "tokenExpiresAt": text }));
    // Another offset is the same moment.
    assert_eq!(at("2027-01-03T19:00:00+07:00"), at("2027-01-03T12:00:00Z"));
    assert_eq!(
        at("2027-01-03T19:00:00+07:00").to_json(),
        Some(json!("2027-01-03T12:00:00Z"))
    );
    assert_eq!(at("2027-01-03T12:00:01Z").warning("ci", now), None);
    assert_eq!(at("2027-12-19T00:00:00Z").warning("ci", now), None);
    assert_eq!(
        at("2027-12-19T00:00:00Z").told(now).unwrap(),
        "2027-12-19T00:00:00Z (in 363 days)"
    );
    for (expires, said) in [
        ("2027-01-03T12:00:00Z", "2027-01-03T12:00:00Z (in 14 days)"),
        ("2026-12-21T12:00:00Z", "2026-12-21T12:00:00Z (in 1 day)"),
        ("2026-12-20T17:30:00Z", "2026-12-20T17:30:00Z (in 5 hours)"),
        (
            "2026-12-20T12:20:00Z",
            "2026-12-20T12:20:00Z (in less than an hour)",
        ),
        (
            "2026-12-20T11:00:00Z",
            "2026-12-20T11:00:00Z (already past)",
        ),
    ] {
        assert_eq!(
            at(expires).warning("ci", now).unwrap(),
            format!("the token of ci expires {said}; issue a new one before it is refused")
        );
    }
}
