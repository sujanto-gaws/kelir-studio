//! What only the tenant can say (FR-PLAN-004) and, when asked, what Kelir
//! itself says of each write (FR-PLAN-010).

use std::collections::{BTreeMap, BTreeSet};

use kelir_schema::workflow::domain::graph::{self, AssigneeType, AssignmentRule, Graph};
use serde_json::{Value, json};

use super::{Action, Blocked, Facts, Me, Pin, Plan, PlanOptions, Verb};
use crate::error::{KsError, Result};
use crate::kelir_rules::pointer_of;
use crate::model::{DefRef, Kind};
use crate::normalise;
use crate::remote::Client;

#[derive(Debug, Default)]
pub struct Findings {
    pub refused: BTreeMap<DefRef, Vec<Blocked>>,
    pub warnings: Vec<String>,
}

impl Findings {
    fn add(&mut self, r: &DefRef, code: &str, reason: String) -> &mut Blocked {
        let of = self.refused.entry(r.clone()).or_default();
        of.push(Blocked {
            r#ref: r.clone(),
            code: code.into(),
            reason,
            pointer: None,
            hint: None,
            kelir_code: None,
        });
        of.last_mut().expect("just pushed")
    }
}

/// The grant Kelir checks for an action (System Design §6).
pub fn grant(verb: Verb, kind: Kind) -> &'static str {
    use Verb::{Create, Deprecate, GoLive, Revise};
    match (kind, verb) {
        // A revision is a new row, so Kelir asks for `create`.
        (Kind::Form, Create | Revise) => "rad:form:create",
        (Kind::Form, GoLive) => "rad:form:publish",
        (Kind::Form, Deprecate) => "rad:form:deprecate",
        (Kind::Form, _) => "rad:form:update",
        (Kind::Workflow, Create | Revise) => "workflow:definition:create",
        (Kind::Workflow, GoLive) => "workflow:definition:publish",
        (Kind::Workflow, Deprecate) => "workflow:definition:deprecate",
        (Kind::Workflow, _) => "workflow:definition:update",
        (Kind::List, Create) => "rad:list:create",
        (Kind::List, _) => "rad:list:update",
        (Kind::DocumentType, Create) => "document-type:create",
        (Kind::DocumentType, _) => "document-type:update",
        (Kind::Menu, Create) => "rad:menu:create",
        (Kind::Menu, _) => "rad:menu:update",
    }
}

/// Runs every check on what `plan` would write.
pub async fn run(
    client: &Client,
    plan: &Plan,
    facts: &Facts,
    opts: &PlanOptions,
    verify: bool,
) -> Result<Findings> {
    let mut found = Findings::default();
    grants(plan, facts, opts, &mut found);
    let workflows: BTreeSet<&DefRef> = plan
        .actions()
        .filter(|a| a.verb != Verb::Deprecate)
        .map(|a| &a.r)
        .filter(|r| r.kind == Kind::Workflow)
        .collect();
    roles(client, facts, &workflows, &mut found).await?;
    departments(client, facts, &workflows, &mut found).await?;
    users(client, facts, &workflows, &mut found).await?;
    if verify {
        // One at a time, so that a target that stores a dry run after all
        // stores one draft and not eight.
        let mut unasked = BTreeSet::new();
        for a in &plan.apply {
            if found.refused.contains_key(&a.r) {
                continue;
            }
            // A dry run is a write Kelir refuses an account that may not make
            // it. `--skip-grant-check` let such an action through, so it is
            // not asked, and the plan says so.
            if !facts.me.permissions.contains(grant(a.verb, a.r.kind)) {
                unasked.insert(format!("{} {}", a.r.kind, a.r.key));
                continue;
            }
            dry_run(client, a, &facts.desired[&a.r], &mut found).await?;
        }
        if !unasked.is_empty() {
            found.warnings.push(format!(
                "--verify did not ask Kelir about {}: {} may not write there",
                unasked.into_iter().collect::<Vec<_>>().join(", "),
                facts.me.username
            ));
        }
    }
    Ok(found)
}

/// The grants `actions` need that `me` does not hold, with the verbs that
/// need each.
fn missing<'a>(
    actions: &'a [Action],
    me: &Me,
) -> BTreeMap<(&'a DefRef, &'static str), Vec<&'a str>> {
    let mut missing: BTreeMap<_, Vec<&str>> = BTreeMap::new();
    for a in actions {
        let grant = grant(a.verb, a.r.kind);
        if !me.permissions.contains(grant) {
            missing
                .entry((&a.r, grant))
                .or_default()
                .push(a.verb.name());
        }
    }
    missing
}

/// What keeps `me` from applying: a block per definition and grant.
pub fn missing_to_apply(plan: &Plan, me: &Me) -> Vec<Blocked> {
    missing_grants(&plan.apply, me)
}

/// What keeps `me` from publishing.
pub fn missing_to_publish(plan: &Plan, me: &Me) -> Vec<Blocked> {
    missing_grants(&plan.publish, me)
}

fn missing_grants(actions: &[Action], me: &Me) -> Vec<Blocked> {
    missing(actions, me)
        .into_iter()
        .map(|((r, grant), verbs)| Blocked {
            r#ref: r.clone(),
            code: "KS-PLAN-220".into(),
            reason: format!(
                "{} does not hold `{grant}`, which {} needs",
                me.username,
                verbs.join(" and ")
            ),
            pointer: None,
            hint: Some("sign in as an account that holds it, or ask for the grant".into()),
            kelir_code: None,
        })
        .collect()
}

/// Going live may be someone else's job, so what `publish` needs and this
/// account lacks is a warning, except in a plan made to publish.
fn grants(plan: &Plan, facts: &Facts, opts: &PlanOptions, found: &mut Findings) {
    if opts.skip_grant_check {
        let lacks: BTreeSet<String> = missing(&plan.apply, &facts.me)
            .into_keys()
            .chain(missing(&plan.publish, &facts.me).into_keys())
            .map(|(_, grant)| format!("`{grant}`"))
            .collect();
        if !lacks.is_empty() {
            found.warnings.push(format!(
                "{} planned this and cannot write it: it lacks {}. \
                 The account that applies is checked when it does",
                facts.me.username,
                lacks.into_iter().collect::<Vec<_>>().join(", ")
            ));
        }
        return;
    }
    let blocks = if opts.to_publish {
        missing_to_publish(plan, &facts.me)
    } else {
        missing_to_apply(plan, &facts.me)
    };
    for b in blocks {
        found.refused.entry(b.r#ref.clone()).or_default().push(b);
    }
    if opts.to_publish {
        return;
    }
    let publish: BTreeSet<String> = missing(&plan.publish, &facts.me)
        .into_keys()
        .map(|(_, grant)| format!("`{grant}`"))
        .collect();
    if !publish.is_empty() {
        found.warnings.push(format!(
            "{} cannot publish this: it needs {}",
            facts.me.username,
            publish.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
}

fn definition(facts: &Facts, r: &DefRef) -> Value {
    facts.desired[r]
        .get("definition")
        .cloned()
        .unwrap_or_default()
}

fn pointer(facts: &Facts, r: &DefRef, path: &str) -> Option<String> {
    facts.desired[r].as_object().map(|b| pointer_of(b, path))
}

/// The codes of a listing's live rows, or `None`, with a warning, for an
/// account that may not read them.
async fn codes(
    client: &Client,
    facts: &Facts,
    (route, field, grant, what): (&str, &str, &str, &str),
    found: &mut Findings,
) -> Result<Option<BTreeSet<String>>> {
    if !facts.me.permissions.contains(grant) {
        found.warnings.push(format!(
            "{what} are not checked: {} does not hold `{grant}`",
            facts.me.username
        ));
        return Ok(None);
    }
    let rows = client.list_all(route).await?;
    Ok(Some(
        rows.iter()
            .filter_map(|row| row.get(field)?.as_str().map(str::to_string))
            .collect(),
    ))
}

async fn roles(
    client: &Client,
    facts: &Facts,
    workflows: &BTreeSet<&DefRef>,
    found: &mut Findings,
) -> Result<()> {
    let named: Vec<_> = workflows
        .iter()
        .flat_map(|r| {
            graph::role_references(&definition(facts, r))
                .into_iter()
                .map(move |x| (*r, x.path, x.role_code))
        })
        .collect();
    if named.is_empty() {
        return Ok(());
    }
    let source = (
        "/identity/roles",
        "roleCode",
        "identity:role:read",
        "workflow roles",
    );
    let Some(live) = codes(client, facts, source, found).await? else {
        return Ok(());
    };
    for (r, path, code) in named.iter().filter(|(_, _, code)| !live.contains(code)) {
        let b = found.add(
            r,
            "KS-PLAN-221",
            format!("`{code}` is not a live role in this tenant"),
        );
        b.pointer = pointer(facts, r, path);
        b.hint = Some("create the role, or name a live one".into());
    }
    Ok(())
}

async fn departments(
    client: &Client,
    facts: &Facts,
    workflows: &BTreeSet<&DefRef>,
    found: &mut Findings,
) -> Result<()> {
    let named: Vec<_> = workflows
        .iter()
        .flat_map(|r| {
            graph::department_references(&definition(facts, r))
                .into_iter()
                .map(move |x| (*r, x.path, x.department_code))
        })
        .collect();
    if named.is_empty() {
        return Ok(());
    }
    let source = (
        "/organization/departments",
        "departmentCode",
        "organization:department:read",
        "workflow departments",
    );
    let Some(live) = codes(client, facts, source, found).await? else {
        return Ok(());
    };
    for (r, path, code) in named.iter().filter(|(_, _, code)| !live.contains(code)) {
        let b = found.add(
            r,
            "KS-PLAN-226",
            format!("`{code}` is not a live department in this tenant"),
        );
        b.pointer = pointer(facts, r, path);
        b.hint = Some("create the department, or name a live one".into());
    }
    Ok(())
}

/// Every user a definition assigns by id, with the path of the rule. The
/// indices are the file's: an app reaches the planner only when valid, and
/// Kelir's parser drops nothing from a valid definition.
fn user_references(definition: &Value) -> Vec<(String, String)> {
    let graph = Graph::parse(definition, 1);
    let user = |rule: &AssignmentRule| {
        (rule.assignee_type == AssigneeType::User)
            .then(|| rule.user_id.clone())
            .flatten()
    };
    let states = graph.states.iter().enumerate().filter_map(|(i, s)| {
        let id = user(&s.task.as_ref()?.assignment)?;
        Some((format!("definition.states.{i}.task.assignment"), id))
    });
    let transitions = graph.transitions.iter().enumerate().filter_map(|(i, t)| {
        let id = user(t.allowed_by.as_ref()?)?;
        Some((format!("definition.transitions.{i}.allowedBy"), id))
    });
    states.chain(transitions).collect()
}

async fn users(
    client: &Client,
    facts: &Facts,
    workflows: &BTreeSet<&DefRef>,
    found: &mut Findings,
) -> Result<()> {
    const GRANT: &str = "identity:user:read";
    let named: Vec<_> = workflows
        .iter()
        .flat_map(|r| {
            user_references(&definition(facts, r))
                .into_iter()
                .map(move |(path, id)| (*r, path, id))
        })
        .collect();
    if named.is_empty() {
        return Ok(());
    }
    if !facts.me.permissions.contains(GRANT) {
        found.warnings.push(format!(
            "workflow users are not checked: {} does not hold `{GRANT}`",
            facts.me.username
        ));
        return Ok(());
    }
    let mut known: BTreeMap<&str, bool> = BTreeMap::new();
    for (r, path, id) in &named {
        let exists = match known.get(id.as_str()) {
            Some(exists) => *exists,
            None => {
                let exists = user_exists(client, id).await?;
                known.insert(id, exists);
                exists
            }
        };
        if !exists {
            found
                .add(
                    r,
                    "KS-PLAN-222",
                    format!("`{id}` is not a user in this tenant"),
                )
                .pointer = pointer(facts, r, path);
        }
    }
    Ok(())
}

async fn user_exists(client: &Client, id: &str) -> Result<bool> {
    // A user id is a UUID. Anything else names nobody, and could not be put
    // in a path safely.
    let uuid = id.len() == 36 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    if !uuid {
        return Ok(false);
    }
    match client.get(&format!("/identity/users/{id}")).await {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.code.as_str(), "KS-REMOTE-404" | "KS-REMOTE-422") => Ok(false),
        Err(e) => Err(e),
    }
}

/// The definition writes `--verify` sends, by kind route.
const VERIFIED: [(&str, &str); 3] = [("", "post"), ("/{id}", "put"), ("/{id}/revisions", "post")];

/// Refuses a target that does not state `dryRun` on every definition write:
/// one that ignores the flag stores the write (System Design §6.6).
pub async fn require_dry_run(client: &Client) -> Result<()> {
    let document = client.open_api().await?;
    let lists_it = |kind: Kind, suffix: &str, method: &str| {
        document["paths"][format!("/api/v1{}{suffix}", kind.route())][method]["parameters"]
            .as_array()
            .is_some_and(|ps| {
                ps.iter()
                    .any(|p| p["name"] == "dryRun" && p["in"] == "query")
            })
    };
    let all = [Kind::Form, Kind::Workflow]
        .into_iter()
        .all(|kind| VERIFIED.iter().all(|(s, m)| lists_it(kind, s, m)));
    if all {
        return Ok(());
    }
    Err(KsError::new(
        "KS-PLAN-231",
        format!(
            "{} cannot check a write without storing it, so nothing was sent",
            client.env_name()
        ),
    )
    .with_env(client.env_name())
    .with_hint("plan without --verify; Kelir v1.0.0 has no dry run"))
}

async fn dry_run(client: &Client, a: &Action, file: &Value, found: &mut Findings) -> Result<()> {
    let body = normalise::to_request(a.r.kind, file, a.verb == Verb::Create);
    let route = a.r.kind.route();
    let (path, put) = match (&a.pin, a.verb) {
        (Some(Pin::Versioned { id, .. }), Verb::UpdateDraft) => (format!("{route}/{id}"), true),
        (Some(Pin::Versioned { id, .. }), _) => (format!("{route}/{id}/revisions"), false),
        _ => (route.to_string(), false),
    };
    let answer = match client.dry_run(&path, &body, put).await {
        Ok(answer) => answer,
        Err(e) if matches!(e.code.as_str(), "KS-REMOTE-409" | "KS-REMOTE-422") => {
            let details = e.kelir.as_ref().and_then(|k| k.get("details"));
            if !refusals(a, file, details, "save", found) {
                let retired = a.verb == Verb::Create && e.code == "KS-REMOTE-409";
                found
                    .add(
                        &a.r,
                        "KS-PLAN-232",
                        format!("Kelir would refuse to save it: {}", e.message),
                    )
                    .hint = retired.then(|| {
                    "every revision of this key was deleted, and Kelir does not reuse a key".into()
                });
            }
            return Ok(());
        }
        Err(e) => return Err(e),
    };
    // Kelir answers an update 200 whether it stored it or not, so the answer's
    // shape is what tells them apart.
    if answer.get("valid") != Some(&json!(true)) {
        let id = answer.get("id").and_then(Value::as_str).unwrap_or("?");
        return Err(KsError::new(
            "KS-PLAN-233",
            format!(
                "{} stored a dry run of {}: it is now draft {id}",
                client.env_name(),
                a.r
            ),
        )
        .with_env(client.env_name())
        .with_hint("delete that draft in Kelir, and plan without --verify"));
    }
    if answer.get("publishable") == Some(&json!(false))
        && !refusals(a, file, answer.get("publishDetails"), "publish", found)
    {
        found.add(
            &a.r,
            "KS-PLAN-232",
            "Kelir would refuse to publish it".into(),
        );
    }
    Ok(())
}

/// One block per detail of a Kelir refusal; `false` when there were none.
fn refusals(
    a: &Action,
    file: &Value,
    details: Option<&Value>,
    step: &str,
    found: &mut Findings,
) -> bool {
    let details = details.and_then(Value::as_array).map(Vec::as_slice);
    for d in details.unwrap_or_default() {
        let text = |name: &str| d.get(name).and_then(Value::as_str).map(str::to_string);
        let b = found.add(
            &a.r,
            "KS-PLAN-232",
            format!(
                "Kelir would refuse to {step} it: {}",
                text("message").unwrap_or_default()
            ),
        );
        b.kelir_code = text("code");
        b.pointer = file
            .as_object()
            .zip(text("path"))
            .map(|(body, path)| pointer_of(body, &path));
    }
    details.is_some_and(|d| !d.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn users_are_found_in_both_forms_and_places() {
        let definition = json!({
            "workflowKey": "flow", "name": "Flow", "version": "1.0.0", "initialState": "DRAFT",
            "states": [
                { "code": "DRAFT", "name": "Draft", "mapsToDocumentStatus": "DRAFT" },
                { "code": "REVIEW", "name": "Review", "mapsToDocumentStatus": "IN_APPROVAL",
                  "task": { "taskDefinitionKey": "t", "taskName": "T", "taskType": "APPROVAL_TASK",
                            "assignment": { "assigneeType": "USER", "userId": "u-a" } } },
                { "code": "DONE", "name": "Done", "mapsToDocumentStatus": "COMPLETED", "isFinal": true } ],
            "transitions": [
                { "from": "DRAFT", "to": "REVIEW", "action": "SUBMIT", "allowedBy": "OWNER" },
                { "from": "REVIEW", "to": "DONE", "action": "APPROVE", "allowedBy": "USER:u-b" } ]
        });
        assert_eq!(
            user_references(&definition),
            vec![
                (
                    "definition.states.1.task.assignment".to_string(),
                    "u-a".to_string()
                ),
                (
                    "definition.transitions.1.allowedBy".to_string(),
                    "u-b".to_string()
                ),
            ]
        );
    }
}
