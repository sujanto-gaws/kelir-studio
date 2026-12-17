//! `kelir apply` (CLI Specification §4.4): stages drafts, and only drafts.

use std::fs;
use std::io::IsTerminal;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use studio_core::envs;
use studio_core::exec::{self, Report};
use studio_core::plan::file::Saved;
use studio_core::plan::{self, Me, Plan};
use studio_core::validate as validation;
use studio_core::workspace::App;
use studio_core::{KsError, Result};

use crate::plan::{PlanFlags, fresh, print_json, print_text};
use crate::{
    Cli, Format, Target, authenticated, authenticated_to, no_input, print_violations, prompt,
    report_error, require_app,
};

pub struct Args<'a> {
    pub plan: Option<&'a Path>,
    pub flags: &'a PlanFlags,
    pub auto_approve: bool,
    pub max_plan_age: Duration,
}

pub async fn command(cli: &Cli, args: &Args<'_>) -> Result<u8> {
    let app = require_app(cli)?;
    let report = validation::validate(&app.root);
    if !report.ok(false) {
        print_violations(cli, &report, false);
        return Ok(2);
    }
    let can_ask = !no_input(cli) && cli.format == Format::Text && std::io::stdin().is_terminal();
    if !args.auto_approve && !can_ask {
        return Err(KsError::new(
            "KS-USAGE-007",
            "`kelir apply` asks before it writes, and cannot ask here",
        )
        .with_hint("pass --auto-approve to write without asking"));
    }
    let (target, plan, account) = match args.plan {
        Some(path) => saved(cli, &app, path, args.max_plan_age).await?,
        None => {
            let (target, _) = authenticated(cli, Some(&app)).await?;
            let (plan, account) = fresh(&app, &target, args.flags).await?;
            (target, plan, account)
        }
    };
    if cli.format == Format::Text {
        print_text(cli, &app, &target, &plan)?;
    }
    if !plan.blocked.is_empty() {
        if cli.format == Format::Json {
            print_json(&app, &target, &plan, account)?;
        }
        return Ok(4);
    }
    if !plan.apply.is_empty() && !args.auto_approve && !confirm(&target, plan.apply.len())? {
        eprintln!("Not confirmed. Nothing was written.");
        return Ok(1);
    }
    run(cli, &app, &target, &plan).await
}

/// A saved plan, held against this workspace, this environment and this
/// account before anything is written. It is not planned again.
async fn saved(
    cli: &Cli,
    app: &App,
    path: &Path,
    max_age: Duration,
) -> Result<(Target, Plan, String)> {
    let bytes = fs::read(path).map_err(|e| {
        KsError::new(
            "KS-USAGE-011",
            format!("cannot read {}: {e}", path.display()),
        )
    })?;
    let saved = Saved::parse(&bytes)?;
    let name = cli.env.clone().unwrap_or_else(|| saved.env.clone());
    let root = app.root.canonicalize().unwrap_or_else(|_| app.root.clone());
    saved.check(app, &envs::load(&root, &name)?, max_age)?;
    let (target, _) = authenticated_to(cli, Some(app), &name).await?;
    // Someone else may have made the plan, so their grants say nothing here.
    let me = Me::load(&target.client).await?;
    let mut plan = saved.plan;
    plan.blocked.extend(plan::missing_to_apply(&plan, &me));
    Ok((target, plan, me.username))
}

fn confirm(target: &Target, writes: usize) -> Result<bool> {
    let env = &target.env;
    let what = format!(
        "{writes} change{} on {}",
        if writes == 1 { "" } else { "s" },
        env.name
    );
    if env.protected {
        let answer = prompt(&format!(
            "{} is protected. Type its name to stage {what}: ",
            env.name
        ))?;
        Ok(answer == env.name)
    } else {
        let answer = prompt(&format!("Stage {what}? [y/N] "))?;
        Ok(matches!(answer.to_lowercase().as_str(), "y" | "yes"))
    }
}

async fn run(cli: &Cli, app: &App, target: &Target, plan: &Plan) -> Result<u8> {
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
    let report = exec::apply(&target.client, app, plan, &stop, |d| {
        if progress {
            eprintln!(
                "  {:>2}  {:<12}  {} {}  draft {}",
                d.seq,
                d.verb.name(),
                d.r.kind,
                d.r.key,
                d.r.kind.revision_label(d.revision)
            );
        }
    })
    .await;
    listener.abort();
    let report = report?;
    match cli.format {
        Format::Json => println!("{}", report.to_json(&target.env.name)),
        Format::Text => print_report(cli, target, &report),
    }
    Ok(match &report.failed {
        Some((_, e)) => e.exit_code(),
        None if report.interrupted => 130,
        None => 0,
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
    if report.failed.is_none() && !report.interrupted {
        if cli.quiet {
        } else if done == 0 {
            println!("Nothing to stage on {env}.");
        } else {
            println!(
                "Staged {done} draft{} on {env}. Nothing is live until it is published.",
                if done == 1 { "" } else { "s" }
            );
        }
        return;
    }
    println!(
        "\n{} on {env}; nothing live has changed.",
        if report.interrupted {
            "Interrupted"
        } else {
            "Stopped"
        }
    );
    for d in &report.done {
        println!(
            "  done         {}  draft {}",
            d.r,
            d.r.kind.revision_label(d.revision)
        );
    }
    if let Some((a, _)) = &report.failed {
        println!("  failed       {}", a.r);
    }
    for a in &report.not_started {
        println!("  not started  {}", a.r);
    }
    // A stale plan says itself what to do.
    let stale = matches!(&report.failed, Some((_, e)) if e.code == "KS-EXEC-301");
    if !stale {
        println!(
            "Run `kelir apply --env {env}` to carry on: it plans again, and what is done is not written twice."
        );
    }
}
