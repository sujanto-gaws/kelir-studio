//! `kelir plan` (CLI Specification §4.4).

use std::collections::BTreeSet;

use studio_core::index::RemoteIndex;
use studio_core::model::{DefRef, Kind};
use studio_core::plan::{self, Action, Facts, Live, Me, Plan, PlanOptions};
use studio_core::validate as validation;
use studio_core::workspace::App;
use studio_core::{KsError, Result};

use crate::{
    Cli, Format, Target, authenticated, parse_refs, print_violations, require_app, tenant_label,
};

pub struct Args<'a> {
    pub only: &'a [String],
    pub detailed_exitcode: bool,
    pub opts: PlanOptions,
}

pub async fn command(cli: &Cli, args: &Args<'_>) -> Result<u8> {
    let app = require_app(cli)?;
    // FR-PLAN-001: nothing is asked of the tenant for an invalid app.
    let report = validation::validate(&app.root);
    if !report.ok(false) {
        print_violations(cli, &report, false);
        return Ok(2);
    }
    if cli.format == Format::Json {
        return Err(KsError::new(
            "KS-USAGE-010",
            "`plan --format json` is not available yet",
        ));
    }
    let refs = scope(&app, args.only)?;
    let (target, _) = authenticated(cli, Some(&app)).await?;
    let plan = make(&app, &target, &refs, &args.opts).await?;
    print(cli, &app, &target, &plan)?;
    Ok(if !plan.blocked.is_empty() {
        4
    } else if args.detailed_exitcode && plan.has_changes() {
        10
    } else {
        0
    })
}

/// What the plan covers: the manifest's definitions, or the selected ones of them.
fn scope(app: &App, only: &[String]) -> Result<Vec<DefRef>> {
    let owned = app.definitions()?;
    if only.is_empty() {
        return Ok(owned.into_iter().collect());
    }
    let picked: BTreeSet<DefRef> = parse_refs(only)?.into_iter().collect();
    if let Some(r) = picked.iter().find(|r| !owned.contains(r)) {
        return Err(KsError::new(
            "KS-USAGE-009",
            format!("{r} is not one of this app's definitions"),
        )
        .with_hint("a plan covers what plugin.json's `definitions` lists"));
    }
    Ok(picked.into_iter().collect())
}

async fn make(app: &App, target: &Target, refs: &[DefRef], opts: &PlanOptions) -> Result<Plan> {
    let me = Me::load(&target.client).await?;
    let index = RemoteIndex::load(&target.client).await?;
    let held = plan::read(&target.client, &index, refs, &me).await?;
    let mut desired = std::collections::BTreeMap::new();
    for r in refs {
        let body = app.read_definition(r)?.ok_or_else(|| {
            KsError::new("KS-WSP-007", format!("{} does not exist", r.path())).with_file(r.path())
        })?;
        desired.insert(r.clone(), body);
    }
    let facts = Facts {
        desired,
        held,
        live: Live::from_index(&index),
        externals: app.externals()?,
        me,
        account: target.env.account.clone(),
        last_apply: plan::last_apply(app, &target.env.name),
    };
    Ok(plan::build(&facts, opts))
}

fn print(cli: &Cli, app: &App, target: &Target, plan: &Plan) -> Result<()> {
    if cli.quiet && plan.blocked.is_empty() {
        return Ok(());
    }
    println!(
        "Plan for {} {} → {} (Kelir {}{})",
        app.plugin_id()?,
        app.version().unwrap_or("-"),
        target.env.name,
        target.version.version,
        tenant_label(&target.env)
    );
    let name = |r: &DefRef| format!("{} {}", r.kind, r.key);
    let width = plan
        .actions()
        .map(|a| name(&a.r).chars().count())
        .chain(plan.blocked.iter().map(|b| name(&b.r#ref).chars().count()))
        .max()
        .unwrap_or(0);
    let section = |title: &str, actions: &[Action]| {
        if actions.is_empty() {
            return;
        }
        println!("\n{title}");
        for a in actions {
            println!(
                "  {:>2}  {:<12}  {:<width$}  {}",
                a.seq,
                a.verb.name(),
                name(&a.r),
                a.detail
            );
            for c in &a.changes {
                println!("        {} {}  {}", c.op.sign(), c.path, c.summary);
            }
        }
    };
    section("apply (drafts, invisible to users)", &plan.apply);
    section("publish (go live)", &plan.publish);
    if !plan.blocked.is_empty() {
        println!("\nblocked");
        for b in &plan.blocked {
            let at = b
                .pointer
                .as_deref()
                .map(|p| format!(" at {}#{p}", b.r#ref.path()))
                .unwrap_or_default();
            println!("  {}  {:<width$}  {}{at}", b.code, name(&b.r#ref), b.reason);
            if let Some(hint) = &b.hint {
                println!("        hint: {hint}");
            }
        }
    }
    if !plan.no_op.is_empty() {
        println!("\nno change: {}", unchanged(&plan.no_op));
    }
    if !plan.warnings.is_empty() {
        println!();
        for w in &plan.warnings {
            println!("warning: {w}");
        }
    }
    println!(
        "\n{} to stage, {} to go live, {} blocked.",
        plan.apply.len(),
        plan.publish.len(),
        plan.blocked.len()
    );
    Ok(())
}

/// `workflow pr_approval, list mine, menus ×2`.
fn unchanged(refs: &[DefRef]) -> String {
    Kind::ALL
        .into_iter()
        .filter_map(|kind| {
            let of: Vec<&DefRef> = refs.iter().filter(|r| r.kind == kind).collect();
            match of.as_slice() {
                [] => None,
                [one] => Some(format!("{kind} {}", one.key)),
                many => Some(format!("{kind}s ×{}", many.len())),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}
