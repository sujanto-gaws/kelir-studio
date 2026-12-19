//! `kelir apply` stages drafts, and only drafts; `kelir publish` makes a plan
//! live (CLI Specification §4.4). One flow, two phases.

use std::fs;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use studio_core::envs;
use studio_core::exec::{self, Done, Phase, Report};
use studio_core::model::DefRef;
use studio_core::plan::file::Saved;
use studio_core::plan::{self, Me, Plan, Verb};
use studio_core::validate as validation;
use studio_core::workspace::App;
use studio_core::{KsError, Result};

use crate::plan::{PlanFlags, deprecation, fresh, print_json, print_text};
use crate::{
    Cli, Format, Target, authenticated, authenticated_to, no_input, print_violations, prompt,
    report_error, require_app,
};

pub struct Args<'a> {
    pub phase: Phase,
    pub plan: Option<&'a Path>,
    /// A package to take the app from, and not the working copy.
    pub package: Option<&'a Path>,
    pub flags: &'a PlanFlags,
    pub auto_approve: bool,
    pub max_plan_age: Duration,
}

pub async fn command(cli: &Cli, args: &Args<'_>) -> Result<u8> {
    // Held to the end: the folder a package was unpacked into goes with it.
    let (app, _unpacked) = match args.package {
        Some(path) => {
            let (app, folder) = crate::package::unpack(cli, path)?;
            (app, Some(folder))
        }
        None => (require_app(cli)?, None),
    };
    let report = validation::validate(&app.root);
    if !report.ok(false) {
        print_violations(cli, &report, false);
        return Ok(2);
    }
    can_ask(cli, args.phase, args.auto_approve)?;
    let publishing = args.phase == Phase::Publish;
    let (target, mut plan, me) = match args.plan {
        Some(path) => saved(cli, &app, path, args).await?,
        None => {
            let (target, _) = authenticated(cli, Some(&app)).await?;
            let (plan, me) = fresh(&app, &target, args.flags, publishing, false).await?;
            (target, plan, me)
        }
    };
    if publishing
        && let Some(account) = target.env.account.as_ref().filter(|a| **a != me.username)
        && plan.publish.iter().any(|a| a.verb == Verb::GoLive)
    {
        plan.warnings.push(format!(
            "this publishes as {}, and the environment names {account}: later plans will call it drifted",
            me.username
        ));
    }
    if show(cli, &app, &target, &plan, me)? {
        return Ok(4);
    }
    if publishing && args.plan.is_none() && !plan.apply.is_empty() {
        let staged: Vec<String> = plan.apply.iter().map(|a| a.r.to_string()).collect();
        return Err(KsError::new(
            "KS-EXEC-305",
            format!("not staged yet: {}", staged.join(", ")),
        )
        .with_hint("run `kelir apply` first; nothing was written"));
    }
    confirmed(cli, &app, &target, &plan, args.phase, args.auto_approve).await
}

/// `kelir deprecate`: one definition goes out of use.
pub async fn deprecate(cli: &Cli, r: &DefRef, adopt: bool, auto_approve: bool) -> Result<u8> {
    let app = require_app(cli)?;
    if app.externals()?.contains(r) {
        return Err(KsError::new(
            "KS-USAGE-009",
            format!("{r} is external to this app, which must not change it"),
        )
        .with_hint("deprecate it from the app that owns it, or in Kelir"));
    }
    can_ask(cli, Phase::Deprecate, auto_approve)?;
    let (target, _) = authenticated(cli, Some(&app)).await?;
    let (plan, me) = deprecation(&app, &target, r, adopt).await?;
    if show(cli, &app, &target, &plan, me)? {
        return Ok(4);
    }
    confirmed(cli, &app, &target, &plan, Phase::Deprecate, auto_approve).await
}

fn can_ask(cli: &Cli, phase: Phase, auto_approve: bool) -> Result<()> {
    let can = !no_input(cli) && cli.format == Format::Text && std::io::stdin().is_terminal();
    if auto_approve || can {
        return Ok(());
    }
    Err(KsError::new(
        "KS-USAGE-007",
        format!(
            "`kelir {}` asks before it writes, and cannot ask here",
            phase.name()
        ),
    )
    .with_hint("pass --auto-approve to write without asking"))
}

/// Prints the plan, and says whether anything blocks it.
fn show(cli: &Cli, app: &App, target: &Target, plan: &Plan, me: Me) -> Result<bool> {
    let blocked = !plan.blocked.is_empty();
    match cli.format {
        Format::Text | Format::Markdown => print_text(cli, app, target, plan)?,
        Format::Json if blocked => print_json(app, target, plan, me.username)?,
        Format::Json => {}
    }
    Ok(blocked)
}

async fn confirmed(
    cli: &Cli,
    app: &App,
    target: &Target,
    plan: &Plan,
    phase: Phase,
    auto_approve: bool,
) -> Result<u8> {
    let writes = phase.actions(plan).len();
    if writes > 0 && !auto_approve && !confirm(target, phase, writes)? {
        eprintln!("Not confirmed. Nothing was written.");
        return Ok(1);
    }
    run(cli, app, target, plan, phase).await
}

/// A saved plan, held against this workspace, this environment and this
/// account before anything is written. It is not planned again.
async fn saved(cli: &Cli, app: &App, path: &Path, args: &Args<'_>) -> Result<(Target, Plan, Me)> {
    let bytes = fs::read(path).map_err(|e| {
        KsError::new(
            "KS-USAGE-011",
            format!("cannot read {}: {e}", path.display()),
        )
    })?;
    let saved = Saved::parse(&bytes)?;
    let name = cli.env.clone().unwrap_or_else(|| saved.env.clone());
    let root = app.root.canonicalize().unwrap_or_else(|_| app.root.clone());
    saved.check(app, &envs::load(&root, &name)?, args.max_plan_age)?;
    let (target, _) = authenticated_to(cli, Some(app), &name).await?;
    // Someone else may have made the plan, so their grants say nothing here.
    let me = Me::load(&target.client).await?;
    let mut plan = saved.plan;
    let missing = match args.phase {
        Phase::Apply => plan::missing_to_apply(&plan, &me),
        _ => plan::missing_to_publish(&plan, &me),
    };
    plan.blocked.extend(missing);
    Ok((target, plan, me))
}

fn confirm(target: &Target, phase: Phase, writes: usize) -> Result<bool> {
    let env = &target.env;
    let (verb, effect) = match phase {
        Phase::Apply => ("stage", ""),
        Phase::Publish => ("publish", " Users see it at once."),
        Phase::Deprecate => ("deprecate with", " Users see it at once."),
    };
    let what = format!(
        "{writes} change{} on {}",
        if writes == 1 { "" } else { "s" },
        env.name
    );
    if env.protected {
        let answer = prompt(&format!(
            "{} is protected.{effect} Type its name to {verb} {what}: ",
            env.name
        ))?;
        Ok(answer == env.name)
    } else {
        let verb = match phase {
            Phase::Apply => "Stage",
            Phase::Publish => "Publish",
            Phase::Deprecate => "Deprecate with",
        };
        let answer = prompt(&format!("{verb} {what}?{effect} [y/N] "))?;
        Ok(matches!(answer.to_lowercase().as_str(), "y" | "yes"))
    }
}

async fn run(cli: &Cli, app: &App, target: &Target, plan: &Plan, phase: Phase) -> Result<u8> {
    let stop = Arc::new(AtomicBool::new(false));
    let seen = stop.clone();
    // The first Ctrl-C lets the write under way finish, so the report is
    // true; the second does not wait.
    let listener = tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if seen.swap(true, Ordering::SeqCst) {
                std::process::exit(130);
            }
            eprintln!("Stopping after the write under way.");
        }
    });
    let progress = cli.format == Format::Text && !cli.quiet;
    let report = exec::run(&target.client, app, plan, phase, &stop, |d| {
        if progress {
            eprintln!(
                "  {:>2}  {:<12}  {} {}{}",
                d.seq,
                d.verb.name(),
                d.r.kind,
                d.r.key,
                revision(phase, d)
            );
        }
    })
    .await;
    listener.abort();
    let report = report?;
    match cli.format {
        Format::Json => println!("{}", report.to_json(&target.env.name)),
        Format::Text | Format::Markdown => print_report(cli, target, &report),
    }
    Ok(match &report.failed {
        Some((_, e)) => e.exit_code(),
        None if report.interrupted => 130,
        None => 0,
    })
}

/// `  draft r6`, `  r6`, or nothing for a kind without revisions.
fn revision(phase: Phase, d: &Done) -> String {
    let draft = match phase {
        Phase::Apply => "draft ",
        _ => "",
    };
    d.revision.map_or(String::new(), |r| {
        format!("  {draft}{}", d.r.kind.revision_label(r))
    })
}

fn print_report(cli: &Cli, target: &Target, report: &Report) {
    for w in &report.warnings {
        eprintln!("warning: {w}");
    }
    if let Some((_, e)) = &report.failed {
        report_error(e, Format::Text);
    }
    let env = &target.env.name;
    let done = report.done.len();
    let publishing = report.phase != Phase::Apply;
    let s = if done == 1 { "" } else { "s" };
    if report.failed.is_none() && !report.interrupted {
        if cli.quiet {
        } else if done == 0 {
            let verb = match report.phase {
                Phase::Apply => "stage",
                p => p.name(),
            };
            println!("Nothing to {verb} on {env}.");
        } else if report.phase == Phase::Deprecate {
            println!("Deprecated with {done} change{s} on {env}.");
        } else if publishing {
            println!("Published {done} change{s} on {env}.");
        } else {
            println!("Staged {done} draft{s} on {env}. Nothing is live until it is published.");
        }
        return;
    }
    println!(
        "\n{} on {env}; {}.",
        if report.interrupted {
            "Interrupted"
        } else {
            "Stopped"
        },
        if !publishing || done == 0 {
            "nothing live has changed".to_string()
        } else {
            format!("{done} change{s} made")
        }
    );
    // A document type and its numbering rule are two writes under one name.
    let name = |verb: Verb, r: &DefRef| match verb {
        Verb::Numbering => format!("{r} (numbering)"),
        _ => r.to_string(),
    };
    for d in &report.done {
        println!(
            "  done         {}{}",
            name(d.verb, &d.r),
            revision(report.phase, d)
        );
    }
    if let Some((a, _)) = &report.failed {
        println!("  failed       {}", name(a.verb, &a.r));
    }
    for a in &report.not_started {
        println!("  not started  {}", name(a.verb, &a.r));
    }
    // A stale plan says itself what to do.
    let stale = matches!(&report.failed, Some((_, e)) if ["KS-EXEC-301", "KS-EXEC-305"].contains(&e.code.as_str()));
    if !stale && report.phase == Phase::Deprecate {
        println!("Run the same command to carry on: what is done is not written twice.");
    } else if !stale {
        println!(
            "Run `kelir {} --env {env}` to carry on: it plans again, and what is done is not written twice.",
            report.phase.name()
        );
    }
}
