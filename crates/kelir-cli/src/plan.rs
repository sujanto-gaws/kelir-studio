//! `kelir plan` (CLI Specification §4.4).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use studio_core::index::RemoteIndex;
use studio_core::model::{DefRef, Kind};
use studio_core::plan::file::{self, Header};
use studio_core::plan::{self, Action, Facts, Live, Me, Owner, Plan, PlanOptions};
use studio_core::validate as validation;
use studio_core::workspace::App;
use studio_core::{KsError, Result};

use crate::{
    Cli, Format, Target, authenticated, parse_refs, print_violations, require_app, tenant_label,
};

/// What every command that plans takes.
#[derive(clap::Args, Clone)]
pub struct Scope {
    /// Just this definition, as <kind>/<key> (repeatable)
    #[arg(long, value_name = "KIND/KEY")]
    pub only: Vec<String>,
    /// Take over forms and workflows another account published under these keys
    #[arg(long)]
    pub adopt: bool,
    /// Plan over a live revision someone else published since
    #[arg(long)]
    pub replace_drifted: bool,
}

/// What `plan` and `apply` take besides.
#[derive(clap::Args)]
pub struct PlanFlags {
    #[command(flatten)]
    pub scope: Scope,
    /// Plan over drafts that were not written from this workspace
    #[arg(long)]
    pub replace_drafts: bool,
    /// Have Kelir check every form and workflow write without storing it
    #[arg(long)]
    pub verify: bool,
}

pub async fn command(
    cli: &Cli,
    flags: &PlanFlags,
    detailed_exitcode: bool,
    out: Option<&Path>,
) -> Result<u8> {
    let app = require_app(cli)?;
    // FR-PLAN-001: nothing is asked of the tenant for an invalid app.
    let report = validation::validate(&app.root);
    if !report.ok(false) {
        print_violations(cli, &report, false);
        return Ok(2);
    }
    scope(&app, &flags.scope.only)?;
    let (target, _) = authenticated(cli, Some(&app)).await?;
    let (plan, me) = fresh(&app, &target, flags, false).await?;
    let account = me.username;
    if let Some(out) = out {
        let json = file::to_bytes(&plan, &header(&app, &target, account.clone())?);
        fs::write(out, &json).map_err(|e| {
            KsError::new(
                "KS-USAGE-010",
                format!("cannot write {}: {e}", out.display()),
            )
        })?;
    }
    match cli.format {
        Format::Json => print_json(&app, &target, &plan, account)?,
        Format::Text => {
            print_text(cli, &app, &target, &plan)?;
            if let Some(out) = out
                && !cli.quiet
            {
                println!("Saved to {}.", out.display());
            }
        }
    }
    Ok(if !plan.blocked.is_empty() {
        4
    } else if detailed_exitcode && plan.has_changes() {
        10
    } else {
        0
    })
}

/// A plan made now, and whom it was made as.
pub async fn fresh(
    app: &App,
    target: &Target,
    flags: &PlanFlags,
    to_publish: bool,
) -> Result<(Plan, Me)> {
    let refs = scope(app, &flags.scope.only)?;
    if flags.verify {
        plan::require_dry_run(&target.client).await?;
    }
    let me = Me::load(&target.client).await?;
    let plan = make(app, target, &refs, me.clone(), flags, to_publish).await?;
    Ok((plan, me))
}

pub fn print_json(app: &App, target: &Target, plan: &Plan, account: String) -> Result<()> {
    let json = file::to_bytes(plan, &header(app, target, account)?);
    print!("{}", String::from_utf8_lossy(&json));
    Ok(())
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

fn header(app: &App, target: &Target, account: String) -> Result<Header> {
    Ok(Header {
        created_at: file::now(),
        cli: env!("CARGO_PKG_VERSION"),
        plugin_id: app.plugin_id()?.to_string(),
        version: app.version().map(str::to_string),
        commit: file::commit(&app.root),
        env: target.env.clone(),
        kelir_version: target.version.version.to_string(),
        account,
        workspace_digest: file::workspace_digest(app)?,
    })
}

async fn make(
    app: &App,
    target: &Target,
    refs: &[DefRef],
    me: Me,
    flags: &PlanFlags,
    to_publish: bool,
) -> Result<Plan> {
    let index = RemoteIndex::load(&target.client).await?;
    let owner = Owner::find(&target.client, &me, target.env.account.as_deref()).await?;
    let held = plan::read(&target.client, &index, refs, &owner).await?;
    let mut desired = BTreeMap::new();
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
        owner,
        last_apply: plan::last_apply(app, &target.env.name),
        refused: BTreeMap::new(),
    };
    let opts = PlanOptions {
        adopt: flags.scope.adopt,
        replace_drifted: flags.scope.replace_drifted,
        replace_drafts: flags.replace_drafts,
        to_publish,
    };
    plan::make(&target.client, facts, &opts, flags.verify).await
}

pub fn print_text(cli: &Cli, app: &App, target: &Target, plan: &Plan) -> Result<()> {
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
            let kelir = b
                .kelir_code
                .as_deref()
                .map(|c| format!(" ({c})"))
                .unwrap_or_default();
            println!(
                "  {}  {:<width$}  {}{kelir}{at}",
                b.code,
                name(&b.r#ref),
                b.reason
            );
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
