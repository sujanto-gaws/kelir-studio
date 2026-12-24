//! The `kelir` command (CLI Specification).

mod apply;
mod package;
mod plan;

use std::collections::BTreeSet;
use std::io::{BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{LazyLock, OnceLock};
use std::time::Duration;

use clap::{Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};
use studio_core::auth::{AuthSource, Sessions};
use studio_core::backup::{self, BackupOptions, FolderOutcome};
use studio_core::edit;
use studio_core::envs::{self, Environment};
use studio_core::exec::Phase;
use studio_core::index::RemoteIndex;
use studio_core::kelir_rules;
use studio_core::model::{DefRef, Kind};
use studio_core::plan::{TokenExpiry, Verb};
use studio_core::pull::{self, Outcome, PullOptions, Scope};
use studio_core::read::{self, DiffState};
use studio_core::remote::{Client, KelirVersion};
use studio_core::secret::Secret;
use studio_core::validate::{self as validation, Severity};
use studio_core::workspace::{self, App, InitOptions, WriteOutcome};
use studio_core::{KsError, Result};

use crate::plan::PlanFlags;

/// What `--version` reports (CLI Specification, global options).
static LONG_VERSION: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{}\nKARF {}\nKelir >=1.0.0 <2.0.0\nkelir-schema {}",
        env!("CARGO_PKG_VERSION"),
        studio_core::KARF_VERSION,
        kelir_rules::schema_version()
    )
});

/// The read grants Phase 1's commands need (System Design §6).
const READ_GRANTS: [&str; 5] = [
    "rad:form:read",
    "workflow:definition:read",
    "document-type:read",
    "rad:list:read",
    "rad:menu:read",
];

/// Build Kelir applications as code.
#[derive(Parser)]
#[command(name = "kelir", version, long_version = LONG_VERSION.as_str())]
struct Cli {
    /// App root; by default the nearest directory at or above here holding plugin.json
    #[arg(long, global = true, env = "KELIR_ROOT")]
    root: Option<PathBuf>,

    /// Target environment, from kelir.envs.json
    #[arg(long, global = true, env = "KELIR_ENV")]
    env: Option<String>,

    /// Output format
    #[arg(long, global = true, env = "KELIR_FORMAT", value_enum, default_value_t = Format::Text)]
    format: Format,

    /// Errors only
    #[arg(short, long, global = true)]
    quiet: bool,

    /// Never prompt; a prompt that would be needed is an error (CI=true implies it)
    #[arg(long, global = true)]
    no_input: bool,

    /// Skip TLS verification; refused unless the target is localhost
    #[arg(long, global = true)]
    insecure: bool,

    /// Read the token from standard input, before any variable; implies --no-input
    #[arg(long, global = true)]
    token_stdin: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Text,
    Json,
    /// A plan as one pull-request comment; `plan` only.
    Markdown,
}

#[derive(Subcommand)]
enum Command {
    /// Create an app skeleton: plugin.json, .gitattributes and .gitignore
    Init {
        /// Directory to create it in (default: here)
        dir: Option<PathBuf>,
        /// The app's plugin id
        #[arg(long)]
        id: String,
        /// Human title (default: the id)
        #[arg(long)]
        name: Option<String>,
        /// Publisher (default: `unknown`; set it before packaging)
        #[arg(long)]
        publisher: Option<String>,
        #[arg(long, default_value = "FEATURE", value_parser = ["DOCUMENT_TYPE", "FEATURE"])]
        category: String,
        /// Write into a non-empty directory
        #[arg(long)]
        force: bool,
    },
    /// Log in interactively; keeps only the refresh token, in the OS keychain
    Login {
        /// Username (default: the environment's `account`, else a prompt)
        #[arg(long)]
        username: Option<String>,
    },
    /// Revoke the session at Kelir and delete the keychain entry
    Logout,
    /// Show the user, tenant, Kelir version and read grants
    Whoami,
    /// Fetch definitions from the tenant into canonical files
    Pull {
        /// Just this definition, as <kind>/<key> (repeatable)
        #[arg(long, value_name = "KIND/KEY", conflicts_with = "from_document_type")]
        only: Vec<String>,
        /// Adopt a document type with its form, list, workflows and menus
        #[arg(long, value_name = "TYPE_CODE")]
        from_document_type: Option<String>,
        /// Back up the whole tenant into --out: a folder per document type, plus unassigned/
        #[arg(long, requires = "out", conflicts_with_all = ["only", "from_document_type"])]
        all: bool,
        /// Where --all writes; created if missing, updated in place if not
        #[arg(long, value_name = "DIR", requires = "all")]
        out: Option<PathBuf>,
        /// Take the newest revision of any status, not the newest live one
        #[arg(long)]
        include_drafts: bool,
        /// Delete files whose definition is not live remotely
        #[arg(long)]
        prune: bool,
        /// Print what would change and write nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Add a definition to the app: a minimal valid one, or a copy of another
    ///
    /// Example: kelir new workflow leave_approval --from workflow/pr_approval
    New {
        /// form, workflow, document-type, list or menu
        #[arg(value_parser = kind)]
        kind: Kind,
        key: String,
        /// Copy this definition, as <kind>/<key>
        #[arg(long, value_name = "KIND/KEY")]
        from: Option<String>,
    },
    /// Rename a definition's key, and every reference to it in the app
    ///
    /// Example: kelir rename form purchase_requisition requisition
    Rename {
        /// form, workflow, document-type, list or menu
        #[arg(value_parser = kind)]
        kind: Kind,
        old: String,
        new: String,
        /// Print what would change and write nothing
        #[arg(long)]
        dry_run: bool,
    },
    /// Check the app offline: layout, manifest, KARF properties and references
    Validate {
        /// Make warnings fail too
        #[arg(long)]
        strict: bool,
        /// Report only these files
        paths: Vec<PathBuf>,
    },
    /// Rewrite files in canonical form (KARF §4)
    Fmt {
        /// Change nothing; exit 2 listing the files that would change
        #[arg(long)]
        check: bool,
        /// Only these files
        paths: Vec<PathBuf>,
    },
    /// Compare each definition's file with the tenant
    Diff {
        /// Just this definition, as <kind>/<key> (repeatable)
        #[arg(long, value_name = "KIND/KEY")]
        only: Vec<String>,
        /// Show a unified diff of canonical bytes
        #[arg(long)]
        unified: bool,
        /// Exit 10 when anything differs
        #[arg(long)]
        exit_code: bool,
    },
    /// Show what apply and publish would change; changes nothing
    Plan {
        #[command(flatten)]
        flags: PlanFlags,
        /// Exit 10 when there is anything to do
        #[arg(long)]
        detailed_exitcode: bool,
        /// Plan with a token that only reads: what it may not write is a
        /// warning, and `apply` checks the token that applies
        #[arg(long)]
        skip_grant_check: bool,
        /// Save the plan as JSON
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
    /// Stage a plan's forms and workflows as drafts, which users do not see
    Apply {
        /// A plan saved with `kelir plan --out`; without one, apply plans first
        #[arg(value_name = "PLAN.JSON",
              conflicts_with_all = ["only", "adopt", "replace_drifted", "replace_drafts", "verify",
                                    "deprecate_removed", "deprecate_superseded"])]
        plan: Option<PathBuf>,
        /// Apply what this package holds, once its checksum and, where the
        /// environment asks, its signature hold; the working copy is not read
        #[arg(long, value_name = "PACKAGE", conflicts_with = "plan")]
        package: Option<PathBuf>,
        #[command(flatten)]
        flags: PlanFlags,
        /// Write without asking
        #[arg(long)]
        auto_approve: bool,
        /// Refuse a saved plan older than this, such as 30m, 24h or 7d
        #[arg(long, value_name = "AGE", default_value = "24h", value_parser = age)]
        max_plan_age: Duration,
    },
    /// Take one definition out of use; nothing is deleted
    Deprecate {
        /// form, workflow, document-type, list or menu
        #[arg(value_parser = kind)]
        kind: Kind,
        key: String,
        /// Deprecate a form or workflow another account published
        #[arg(long)]
        adopt: bool,
        /// Write without asking
        #[arg(long)]
        auto_approve: bool,
    },
    /// Bundle the app at its version into one file that can be checked anywhere
    ///
    /// Example: kelir package --out dist
    Package {
        /// Where to write <pluginId>-<version>.kelir (default: the app root)
        #[arg(long, value_name = "DIR")]
        out: Option<PathBuf>,
        /// Package the files as they are, committed or not
        #[arg(long)]
        allow_dirty: bool,
        /// Sign the package with this minisign secret key file; its password
        /// comes from KELIR_SIGNING_PASSWORD, or is asked for
        #[arg(long, value_name = "SECRET_KEY_FILE")]
        sign: Option<PathBuf>,
    },
    /// Check that a package's content is what its checksum says
    Verify {
        /// A file `kelir package` wrote
        #[arg(value_name = "PACKAGE")]
        package: PathBuf,
        /// A minisign public key, or a `.pub` file, the package must be signed by (repeatable)
        #[arg(long, value_name = "PUBLIC_KEY")]
        key: Vec<String>,
    },
    /// Serve this app's files to the studio in a browser, on this machine only
    ///
    /// Example: kelir studio --port 4600
    Studio {
        /// Listen on this port, not a free one
        #[arg(long)]
        port: Option<u16>,
        /// Print the link and open no browser
        #[arg(long)]
        no_open: bool,
    },
    /// Make staged drafts, lists, document types and menus live
    Publish {
        /// A plan saved with `kelir plan --out` and applied; without one, publish plans first
        #[arg(value_name = "PLAN.JSON",
              conflicts_with_all = ["only", "adopt", "replace_drifted", "deprecate_removed", "deprecate_superseded"])]
        plan: Option<PathBuf>,
        /// Publish what this package holds, once its checksum and, where the
        /// environment asks, its signature hold; the working copy is not read
        #[arg(long, value_name = "PACKAGE", conflicts_with = "plan")]
        package: Option<PathBuf>,
        #[command(flatten)]
        scope: plan::Scope,
        /// Write without asking
        #[arg(long)]
        auto_approve: bool,
        /// Refuse a saved plan older than this, such as 30m, 24h or 7d
        #[arg(long, value_name = "AGE", default_value = "24h", value_parser = age)]
        max_plan_age: Duration,
    },
}

fn kind(name: &str) -> std::result::Result<Kind, String> {
    Kind::from_name(name)
        .ok_or_else(|| "one of form, workflow, document-type, list, menu".to_string())
}

fn main() -> ExitCode {
    // CLI Specification §3: a usage error exits 1 (clap's own default is 2,
    // which is `validate`'s "invalid"); --help and --version exit 0.
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(e) => {
            let _ = e.print();
            return ExitCode::from(if e.use_stderr() { 1 } else { 0 });
        }
    };
    let format = cli.format;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("the async runtime starts");
    match runtime.block_on(run(cli)) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            report_error(&e, format);
            ExitCode::from(e.exit_code())
        }
    }
}

fn report_error(e: &KsError, format: Format) {
    match format {
        Format::Json => println!("{}", e.to_json()),
        Format::Text | Format::Markdown => {
            let mut where_ = String::new();
            if let Some(file) = &e.file {
                where_ = format!(
                    " in {file}{}",
                    e.pointer
                        .as_deref()
                        .map(|p| format!("#{p}"))
                        .unwrap_or_default()
                );
            }
            eprintln!("error[{}]: {}{where_}", e.code, e.message);
            if let Some(details) = e
                .kelir
                .as_ref()
                .and_then(|k| k.get("details"))
                .and_then(Value::as_array)
            {
                for d in details {
                    let field = |f: &str| d.get(f).and_then(Value::as_str).unwrap_or("");
                    let place = match (&e.file, field("pointer")) {
                        (Some(file), p) if !p.is_empty() => format!("{file}#{p}"),
                        _ => field("path").to_string(),
                    };
                    eprintln!("  {place}: {} — {}", field("code"), field("message"));
                }
            }
            if let Some(hint) = &e.hint {
                eprintln!("  hint: {hint}");
            }
        }
    }
}

async fn run(cli: Cli) -> Result<u8> {
    let Some(command) = cli.command.as_ref() else {
        return Err(
            KsError::new("KS-USAGE-001", "no command given").with_hint("run `kelir --help`")
        );
    };
    match command {
        Command::Init {
            dir,
            id,
            name,
            publisher,
            category,
            force,
        } => {
            let dir = dir.clone().unwrap_or_else(|| PathBuf::from("."));
            workspace::init(
                &dir,
                &InitOptions {
                    plugin_id: id.clone(),
                    name: name.clone(),
                    publisher: publisher.clone(),
                    category: category.clone(),
                    force: *force,
                },
            )?;
            say(
                &cli,
                &format!("created {id} in {}", dir.display()),
                || json!({ "schema": "kelir-studio/init@1", "pluginId": id, "dir": dir.display().to_string() }),
            );
            Ok(0)
        }
        command if cli.format == Format::Markdown && !matches!(command, Command::Plan { .. }) => {
            Err(KsError::new(
                "KS-USAGE-018",
                "`--format markdown` is for `kelir plan`, whose output a pull request shows",
            )
            .with_hint("use `--format text` or `--format json` here"))
        }
        Command::Login { .. } | Command::Logout | Command::Studio { .. } if cli.token_stdin => {
            Err(KsError::new(
                "KS-USAGE-017",
                "--token-stdin is for a command that signs in once with a token; \
                 `login`, `logout` and `studio` use the keychain or a variable",
            ))
        }
        Command::Login { username } => login(&cli, username.as_deref()).await,
        Command::Logout => logout(&cli).await,
        Command::Whoami => whoami(&cli).await,
        Command::Pull {
            all: true,
            out: Some(out),
            include_drafts,
            prune,
            dry_run,
            ..
        } => {
            let opts = BackupOptions {
                include_drafts: *include_drafts,
                prune: *prune,
                dry_run: *dry_run,
            };
            backup_command(&cli, out, &opts).await
        }
        Command::Pull {
            only,
            from_document_type,
            include_drafts,
            prune,
            dry_run,
            ..
        } => {
            let scope = match (from_document_type, only.is_empty()) {
                (Some(code), _) => Scope::FromDocumentType(code.clone()),
                (None, false) => Scope::Only(parse_refs(only)?),
                (None, true) => Scope::Manifest,
            };
            let opts = PullOptions {
                scope,
                include_drafts: *include_drafts,
                prune: *prune,
                dry_run: *dry_run,
                skip_refused: false,
            };
            pull_command(&cli, &opts).await
        }
        Command::Diff {
            only,
            unified,
            exit_code,
        } => diff_command(&cli, only, *unified, *exit_code).await,
        Command::Plan {
            flags,
            detailed_exitcode,
            skip_grant_check,
            out,
        } => {
            plan::command(
                &cli,
                flags,
                *detailed_exitcode,
                *skip_grant_check,
                out.as_deref(),
            )
            .await
        }
        Command::Apply {
            plan,
            package,
            flags,
            auto_approve,
            max_plan_age,
        } => {
            let args = apply::Args {
                phase: Phase::Apply,
                plan: plan.as_deref(),
                package: package.as_deref(),
                flags,
                auto_approve: *auto_approve,
                max_plan_age: *max_plan_age,
            };
            apply::command(&cli, &args).await
        }
        Command::Deprecate {
            kind,
            key,
            adopt,
            auto_approve,
        } => {
            let r = DefRef::new(*kind, key.clone());
            apply::deprecate(&cli, &r, *adopt, *auto_approve).await
        }
        Command::Publish {
            plan,
            package,
            scope,
            auto_approve,
            max_plan_age,
        } => {
            let args = apply::Args {
                phase: Phase::Publish,
                plan: plan.as_deref(),
                package: package.as_deref(),
                flags: &PlanFlags {
                    scope: scope.clone(),
                    replace_drafts: false,
                    verify: false,
                },
                auto_approve: *auto_approve,
                max_plan_age: *max_plan_age,
            };
            apply::command(&cli, &args).await
        }
        Command::New { kind, key, from } => {
            new(&cli, &DefRef::new(*kind, key.clone()), from.as_deref())
        }
        Command::Rename {
            kind,
            old,
            new,
            dry_run,
        } => rename(&cli, &DefRef::new(*kind, old.clone()), new, *dry_run),
        Command::Package {
            out,
            allow_dirty,
            sign,
        } => package::build(&cli, out.as_deref(), *allow_dirty, sign.as_deref()),
        Command::Verify { package, key } => package::verify(&cli, package, key),
        Command::Studio { port, no_open } => studio(&cli, *port, *no_open).await,
        Command::Validate { strict, paths } => validate_command(&cli, *strict, paths),
        Command::Fmt { check, paths } => fmt_command(&cli, *check, paths),
    }
}

/// Human output to stdout, or the JSON document under `--format json`.
fn say(cli: &Cli, text: &str, json: impl FnOnce() -> Value) {
    match cli.format {
        Format::Json => println!("{}", json()),
        Format::Text | Format::Markdown if !cli.quiet => println!("{text}"),
        Format::Text | Format::Markdown => {}
    }
}

fn parse_refs(only: &[String]) -> Result<Vec<DefRef>> {
    only.iter()
        .map(|s| {
            DefRef::parse(s).ok_or_else(|| {
                KsError::new("KS-USAGE-006", format!("`{s}` is not <kind>/<key>"))
                    .with_hint("kinds: form, workflow, document-type, list, menu")
            })
        })
        .collect()
}

fn no_input(cli: &Cli) -> bool {
    // Standard input holds the token, so nothing can be asked on it.
    cli.no_input || cli.token_stdin || std::env::var("CI").is_ok_and(|v| v == "true")
}

/// The token `--token-stdin` gives, read once: a command may sign in twice.
fn stdin_token(cli: &Cli) -> Result<Option<&'static Secret>> {
    static TOKEN: OnceLock<Secret> = OnceLock::new();
    if !cli.token_stdin {
        return Ok(None);
    }
    if let Some(token) = TOKEN.get() {
        return Ok(Some(token));
    }
    let refuse = |message: &str| {
        KsError::new("KS-USAGE-017", message)
            .with_hint("pipe the token in: `printf %s \"$TOKEN\" | kelir --token-stdin …`")
    };
    let stdin = std::io::stdin();
    if stdin.is_terminal() {
        return Err(refuse(
            "--token-stdin reads the token from a pipe, and standard input is a terminal",
        ));
    }
    let mut text = String::new();
    // A token is a line; more than this is not one.
    stdin
        .lock()
        .take(4096)
        .read_to_string(&mut text)
        .map_err(|e| refuse(&format!("cannot read the token from standard input: {e}")))?;
    let text = Secret::new(text);
    let token = studio_core::auth::token(text.expose(), studio_core::auth::TOKEN_STDIN)?
        .ok_or_else(|| refuse("--token-stdin was given no token"))?;
    Ok(Some(TOKEN.get_or_init(|| token)))
}

/// `30m`, `24h` or `7d`.
fn age(text: &str) -> std::result::Result<Duration, String> {
    let unit = |c: char| match c {
        'm' => Some(60),
        'h' => Some(60 * 60),
        'd' => Some(24 * 60 * 60),
        _ => None,
    };
    text.char_indices()
        .last()
        .and_then(|(i, c)| {
            let count: u64 = text[..i].parse().ok()?;
            count.checked_mul(unit(c)?).map(Duration::from_secs)
        })
        .ok_or_else(|| "give a number and m, h or d, such as 24h".to_string())
}

fn env_name(cli: &Cli) -> Result<&str> {
    cli.env.as_deref().ok_or_else(|| {
        KsError::new(
            "KS-USAGE-001",
            "this command needs --env <name> or KELIR_ENV",
        )
    })
}

/// The app, when there is one; commands that only need an environment run
/// without it.
fn find_app(cli: &Cli) -> Result<Option<App>> {
    let start = cli.root.clone().unwrap_or_else(|| PathBuf::from("."));
    match App::find(&start) {
        Ok(app) => Ok(Some(app)),
        Err(e) if e.code == "KS-USAGE-002" && cli.root.is_none() => Ok(None),
        Err(e) => Err(e),
    }
}

fn require_app(cli: &Cli) -> Result<App> {
    let start = cli.root.clone().unwrap_or_else(|| PathBuf::from("."));
    App::find(&start)
}

struct Target {
    env: Environment,
    client: Client,
    version: KelirVersion,
}

/// The environment, a client, and the version gate before any other call
/// (FR-ENV-006).
async fn connect(cli: &Cli, app: Option<&App>, name: &str) -> Result<Target> {
    let here = PathBuf::from(".");
    let base: &Path = app.map(|a| a.root.as_path()).unwrap_or(&here);
    let base = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    let env = envs::load(&base, name)?;
    let client = Client::new(&env, cli.insecure)?;
    let range = match app {
        Some(app) => app.kelir_version()?,
        None => None,
    };
    let version = client.gate(range.as_ref()).await?;
    Ok(Target {
        env,
        client,
        version,
    })
}

async fn authenticated(cli: &Cli, app: Option<&App>) -> Result<(Target, AuthSource)> {
    authenticated_to(cli, app, env_name(cli)?).await
}

async fn authenticated_to(
    cli: &Cli,
    app: Option<&App>,
    name: &str,
) -> Result<(Target, AuthSource)> {
    let mut target = connect(cli, app, name).await?;
    let sessions = Sessions::system()?;
    let source = sessions
        .authenticate(
            &mut target.client,
            &target.env,
            &|name: &str| std::env::var(name).ok(),
            stdin_token(cli)?,
        )
        .await?;
    Ok((target, source))
}

fn tenant_label(env: &Environment) -> String {
    env.tenant
        .as_ref()
        .map(|t| format!(", tenant {t}"))
        .unwrap_or_default()
}

async fn login(cli: &Cli, username: Option<&str>) -> Result<u8> {
    let app = find_app(cli)?;
    let mut target = connect(cli, app.as_ref(), env_name(cli)?).await?;
    let interactive = !no_input(cli) && std::io::stdin().is_terminal();
    let username = match username
        .map(str::to_string)
        .or_else(|| target.env.account.clone())
    {
        Some(u) => u,
        None if interactive => prompt("username: ")?,
        None => {
            return Err(
                KsError::new("KS-USAGE-007", "a username is needed and prompting is off")
                    .with_hint("pass --username, or set `account` for the environment"),
            );
        }
    };
    if !interactive {
        return Err(KsError::new(
            "KS-USAGE-007",
            "`kelir login` reads the password from a terminal, and none is attached",
        )
        .with_hint("in CI, set KELIR_USERNAME and KELIR_PASSWORD, or a token (K2)"));
    }
    let password =
        rpassword::prompt_password(format!("password for {username}@{}: ", target.env.name))
            .map(Secret::new)
            .map_err(|e| KsError::new("KS-USAGE-007", format!("cannot read the password: {e}")))?;
    let sessions = Sessions::system()?;
    sessions
        .login(&mut target.client, &target.env, &username, &password)
        .await?;
    say(
        cli,
        &format!(
            "logged in to {} as {username}{} (Kelir {})",
            target.env.name,
            tenant_label(&target.env),
            target.version.label()
        ),
        || json!({ "schema": "kelir-studio/login@1", "env": target.env.name, "username": username }),
    );
    Ok(0)
}

fn prompt(label: &str) -> Result<String> {
    eprint!("{label}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| KsError::new("KS-USAGE-007", format!("cannot read input: {e}")))?;
    Ok(line.trim().to_string())
}

async fn logout(cli: &Cli) -> Result<u8> {
    let name = env_name(cli)?;
    let app = find_app(cli)?;
    let here = PathBuf::from(".");
    let base = app.as_ref().map(|a| a.root.clone()).unwrap_or(here);
    let env = envs::load(&base.canonicalize().unwrap_or(base), name)?;
    // No version gate: logout succeeds even if the instance is unreachable.
    let client = Client::new(&env, cli.insecure)?;
    let outcome = Sessions::system()?.logout(&client, &env).await?;
    if let Some(warning) = &outcome.warning {
        eprintln!("warning: {warning}");
    }
    let text = if outcome.had_session {
        format!("logged out of {}", env.name)
    } else {
        format!("not logged in to {}; nothing to do", env.name)
    };
    say(
        cli,
        &text,
        || json!({ "schema": "kelir-studio/logout@1", "env": env.name, "hadSession": outcome.had_session }),
    );
    Ok(0)
}

async fn whoami(cli: &Cli) -> Result<u8> {
    let app = find_app(cli)?;
    let (target, source) = authenticated(cli, app.as_ref()).await?;
    let me = target.client.get("/auth/me").await?;
    let username = me
        .get("username")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let permissions: Vec<String> = me
        .get("permissions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(str::to_string))
        .collect();
    let relevant: Vec<&String> = permissions
        .iter()
        .filter(|p| {
            ["rad:", "workflow:definition:", "document-type:"]
                .iter()
                .any(|s| p.starts_with(s))
        })
        .collect();
    let missing: Vec<&str> = READ_GRANTS
        .iter()
        .copied()
        .filter(|g| !permissions.iter().any(|p| p == g))
        .collect();
    let mut text = format!(
        "{}  {}  tenant {}  Kelir {}\nuser {username} ({})\ngrants  {}",
        target.env.name,
        target.env.base_url.as_str().trim_end_matches('/'),
        target.env.tenant.as_deref().unwrap_or("-"),
        target.version.label(),
        source.describe(),
        if relevant.is_empty() {
            "none".to_string()
        } else {
            relevant
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        },
    );
    if !missing.is_empty() {
        text.push_str(&format!(
            "\nmissing  {}  (pull and diff need them)",
            missing.join(" ")
        ));
    }
    let lacks = |kinds: &[Kind], verbs: &[studio_core::plan::Verb]| -> Vec<&'static str> {
        let grants: BTreeSet<&str> = kinds
            .iter()
            .flat_map(|k| verbs.iter().map(|v| studio_core::plan::grant(*v, *k)))
            .collect();
        grants
            .into_iter()
            .filter(|g| !permissions.iter().any(|p| p == g))
            .collect()
    };
    let apply = lacks(&Kind::ALL, &[Verb::Create, Verb::Update]);
    let publish = lacks(&[Kind::Form, Kind::Workflow], &[Verb::GoLive]);
    for (what, lacking) in [("apply", &apply), ("publish", &publish)] {
        if !lacking.is_empty() {
            text.push_str(&format!("\n{what} lacks  {}", lacking.join(" ")));
        }
    }
    // Kelir after 1.1.0 names the expiry (`tokenExpiresAt`, Kelir #1182).
    // Before, `/auth/me` names none, and a token may not read its own record.
    let expiry = TokenExpiry::read(&me);
    if let Some(told) = expiry.told_now() {
        text.push_str(&format!("\ntoken  expires {told}"));
    } else if expiry == TokenExpiry::Unknown && matches!(source, AuthSource::ServiceToken(_)) {
        text.push_str(
            "\ntoken  expires within a year of its issue; this Kelir does not tell a token when",
        );
    }
    let credential = match &source {
        AuthSource::Token(from) => json!({ "kind": "token", "from": from }),
        AuthSource::ServiceToken(from) => json!({ "kind": "service-token", "from": from }),
        AuthSource::Password(_) => json!({ "kind": "password", "from": "KELIR_USERNAME" }),
        AuthSource::Keychain(_) => json!({ "kind": "session", "from": "keychain" }),
    };
    say(cli, &text, || {
        let mut said = json!({ "schema": "kelir-studio/whoami@1", "env": target.env.name,
                "baseUrl": target.env.base_url.as_str(), "tenant": target.env.tenant,
                "kelirVersion": target.version.version.to_string(), "username": username,
                "permissions": permissions, "missing": missing,
                "credential": credential,
                "lacks": { "read": missing, "apply": apply, "publish": publish } });
        // Absent where Kelir does not say: unknown, and not "never".
        if let Some(at) = expiry.to_json() {
            said["tokenExpiresAt"] = at;
        }
        said
    });
    Ok(0)
}

async fn pull_command(cli: &Cli, opts: &PullOptions) -> Result<u8> {
    let mut app = require_app(cli)?;
    let (target, _) = authenticated(cli, Some(&app)).await?;
    let index = RemoteIndex::load(&target.client).await?;
    let report = pull::pull(&mut app, &target.client, &index, opts).await?;

    if cli.format == Format::Json {
        let defs: Vec<Value> = report
            .defs
            .iter()
            .map(|d| {
                json!({ "kind": d.r.kind.name(), "key": d.r.key, "path": d.r.path(),
                        "outcome": d.outcome.name(), "remote": d.label })
            })
            .collect();
        println!(
            "{}",
            json!({ "schema": "kelir-studio/pull-report@1", "env": target.env.name,
                    "tenant": target.env.tenant, "kelirVersion": target.version.version.to_string(),
                    "dryRun": opts.dry_run, "definitions": defs, "notes": report.notes,
                    "manifestChanged": report.manifest != WriteOutcome::Unchanged })
        );
        return Ok(0);
    }
    if cli.quiet {
        return Ok(0);
    }
    let verb = if opts.dry_run { "would pull" } else { "pulled" };
    let n = report.fetched();
    println!(
        "{verb} {n} definition{} from {} (Kelir {}{})",
        if n == 1 { "" } else { "s" },
        target.env.name,
        target.version.version,
        tenant_label(&target.env)
    );
    let width = report
        .defs
        .iter()
        .map(|d| d.r.path().len())
        .max()
        .unwrap_or(0);
    for d in &report.defs {
        let sign = match d.outcome {
            Outcome::Created => '+',
            Outcome::Changed => '~',
            Outcome::Pruned => '-',
            _ => continue,
        };
        let label = d.label.as_deref().unwrap_or("");
        let line = format!("  {sign} {:width$}  {label}", d.r.path());
        println!("{}", line.trim_end());
    }
    if report.manifest != WriteOutcome::Unchanged {
        println!("  ~ plugin.json");
    }
    let unchanged = report
        .defs
        .iter()
        .filter(|d| d.outcome == Outcome::Unchanged)
        .count();
    if unchanged > 0 {
        println!("  {unchanged} unchanged");
    }
    for note in &report.notes {
        println!("note: {note}");
    }
    Ok(0)
}

async fn diff_command(cli: &Cli, only: &[String], unified: bool, exit_code: bool) -> Result<u8> {
    let app = require_app(cli)?;
    let refs: Vec<DefRef> = if only.is_empty() {
        app.definitions()?.into_iter().collect()
    } else {
        parse_refs(only)?
    };
    let (target, _) = authenticated(cli, Some(&app)).await?;
    let index = RemoteIndex::load(&target.client).await?;
    let remotes = read::fetch(&target.client, &index, &refs, false).await?;
    let diffs = read::compare(&app, remotes)?;
    let changed = diffs.iter().any(|d| d.state.is_change());

    if cli.format == Format::Json {
        let defs: Vec<Value> = diffs
            .iter()
            .map(|d| {
                let mut v = json!({ "kind": d.r.kind.name(), "key": d.r.key, "path": d.r.path(),
                                    "state": d.state.name(), "remote": d.remote_label,
                                    "changes": d.changes, "notes": d.notes });
                if unified && let Some(u) = &d.unified {
                    v["unified"] = json!(u);
                }
                v
            })
            .collect();
        println!(
            "{}",
            json!({ "schema": "kelir-studio/diff@1", "env": target.env.name, "tenant": target.env.tenant,
                    "kelirVersion": target.version.version.to_string(), "hasChanges": changed,
                    "definitions": defs })
        );
    } else if !cli.quiet {
        let width = diffs.iter().map(|d| d.r.path().len()).max().unwrap_or(0);
        for d in &diffs {
            let remote = d
                .remote_label
                .as_ref()
                .filter(|_| d.state == DiffState::Differs)
                .map(|l| format!("(remote {l})"))
                .unwrap_or_default();
            let line = format!("{} {:width$}  {remote}", d.state.sign(), d.r.path());
            println!("{}", line.trim_end());
            if unified {
                if let Some(u) = &d.unified {
                    for line in u.lines() {
                        println!("    {line}");
                    }
                }
            } else {
                let pw = d.changes.iter().map(|c| c.path.len()).max().unwrap_or(0);
                for c in &d.changes {
                    println!("    {} {:pw$}  {}", c.op.sign(), c.path, c.summary);
                }
            }
            for note in &d.notes {
                println!("! {:width$}  {note}", d.r.path());
            }
        }
    }
    Ok(if exit_code && changed { 10 } else { 0 })
}

/// The app root without reading its manifest, so a broken one can be reported.
fn app_root(cli: &Cli) -> Result<PathBuf> {
    let start = cli.root.clone().unwrap_or_else(|| PathBuf::from("."));
    workspace::find_root(&start)
}

/// `<path>…` as paths relative to the app root, `/`-separated.
fn relative_paths(root: &Path, paths: &[PathBuf]) -> Result<Option<BTreeSet<String>>> {
    if paths.is_empty() {
        return Ok(None);
    }
    let mut out = BTreeSet::new();
    for p in paths {
        let abs = p
            .canonicalize()
            .map_err(|e| KsError::new("KS-USAGE-008", format!("{}: {e}", p.display())))?;
        let rel = abs.strip_prefix(root).map_err(|_| {
            KsError::new(
                "KS-USAGE-008",
                format!("{} is outside the app at {}", p.display(), root.display()),
            )
        })?;
        let rel: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        out.insert(rel.join("/"));
    }
    Ok(Some(out))
}

/// `kelir new` (FR-WSP-006).
fn new(cli: &Cli, r: &DefRef, from: Option<&str>) -> Result<u8> {
    let mut app = require_app(cli)?;
    let from = match from {
        Some(from) => parse_refs(&[from.to_string()])?.pop(),
        None => None,
    };
    edit::create(&mut app, r, from.as_ref())?;
    say(
        cli,
        &format!("created {} (added to plugin.json)", r.path()),
        || json!({ "schema": "kelir-studio/new@1", "kind": r.kind.name(), "key": r.key, "path": r.path() }),
    );
    Ok(0)
}

/// `kelir rename` (FR-WSP-007).
fn rename(cli: &Cli, r: &DefRef, new: &str, dry_run: bool) -> Result<u8> {
    let mut app = require_app(cli)?;
    let done = edit::rename(&mut app, r, new, dry_run)?;
    let (did, what) = match dry_run {
        true => ("would rename", "would change"),
        false => ("renamed", "changed"),
    };
    let mut text = format!("{did} {r} to {}, which {what}:", done.to.key);
    for path in &done.changed {
        text.push_str(&format!("\n  {path}"));
    }
    text.push_str(&format!(
        "\nKelir cannot rename a key: publishing creates {} `{}`, and leaves `{}` as it is \
         unless you publish with --deprecate-removed once this is committed.",
        r.kind, done.to.key, r.key
    ));
    say(cli, &text, || {
        json!({ "schema": "kelir-studio/rename@1", "kind": r.kind.name(), "from": r.key,
                "to": done.to.key, "changed": done.changed, "dryRun": dry_run })
    });
    Ok(0)
}

/// `kelir studio` (FR-UI-001): serves until Ctrl-C.
async fn studio(cli: &Cli, port: Option<u16>, no_open: bool) -> Result<u8> {
    let root = app_root(cli)?;
    if let Some(name) = &cli.env {
        // Named, so a name that is not there is told now and not by a page.
        envs::load(&root.canonicalize().unwrap_or(root.clone()), name)?;
    }
    let options = studio_server::Options {
        port,
        env: cli.env.clone(),
        insecure: cli.insecure,
    };
    let server = studio_server::bind(&root, options).await?;
    let (url, root) = (server.url(), server.root().display().to_string());
    // Only for someone at a terminal, not for a script that reads the link.
    let at_terminal = std::io::stdout().is_terminal() && !no_input(cli);
    let opened = match server.browser_url()? {
        Some(url) if !no_open && cli.format == Format::Text && at_terminal => browse(&url),
        _ => false,
    };
    let state = match (studio_server::HAS_UI, opened) {
        (true, true) => "Opened in your browser.",
        (true, false) => "Open the link in a browser.",
        (false, _) => {
            "This build does not include the studio's pages: only the local API is served."
        }
    };
    say(
        cli,
        &format!(
            "Kelir Studio\n  {url}\n  workspace  {root}\n{state}\n\
             Keep the link to yourself: it opens this app's files. Press Ctrl-C to stop."
        ),
        || json!({ "schema": "kelir-studio/studio@1", "url": url, "root": root }),
    );
    server
        .run(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(0)
}

/// Starts the default browser; `false` when there is none to start.
fn browse(url: &str) -> bool {
    use std::process::{Command, Stdio};

    let (program, args): (&str, &[&str]) = if cfg!(target_os = "macos") {
        ("open", &[])
    } else if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else {
        ("xdg-open", &[])
    };
    Command::new(program)
        .args(args)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

/// `kelir validate` (FR-VAL-001..006): offline, no credentials.
fn validate_command(cli: &Cli, strict: bool, paths: &[PathBuf]) -> Result<u8> {
    let root = app_root(cli)?;
    let mut report = validation::validate(&root);
    if let Some(only) = relative_paths(&root, paths)? {
        report.retain_files(&only);
    }
    print_violations(cli, &report, strict);
    Ok(if report.ok(strict) { 0 } else { 2 })
}

fn print_violations(cli: &Cli, report: &validation::Report, strict: bool) {
    let (errors, warnings) = (
        report.count(Severity::Error),
        report.count(Severity::Warning),
    );
    let ok = report.ok(strict);
    match cli.format {
        Format::Json => println!("{}", report.to_json(strict)),
        Format::Text | Format::Markdown if cli.quiet && ok => {}
        Format::Text | Format::Markdown => {
            for v in &report.violations {
                let at = if v.pointer.is_empty() {
                    String::new()
                } else {
                    format!("#{}", v.pointer)
                };
                let severity = match v.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                };
                let kelir = match &v.kelir_code {
                    Some(code) => format!(" ({code})"),
                    None => String::new(),
                };
                println!(
                    "{severity}[{}]: {}{at}: {}{kelir}",
                    v.code, v.file, v.message
                );
            }
            let plural =
                |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
            println!(
                "{}: {} checked, {}, {}",
                if ok { "ok" } else { "failed" },
                plural(report.files, "definition"),
                plural(errors, "error"),
                plural(warnings, "warning"),
            );
            println!("not checked offline: {}", validation::DEFERRED.join(", "));
        }
    }
}

/// `kelir fmt` (FR-WSP-005).
fn fmt_command(cli: &Cli, check: bool, paths: &[PathBuf]) -> Result<u8> {
    let root = app_root(cli)?;
    let only = relative_paths(&root, paths)?;
    let report = workspace::fmt(&root, check, only.as_ref())?;
    let failed = !report.errors.is_empty() || (check && !report.changed.is_empty());
    match cli.format {
        Format::Json => {
            let errors: Vec<Value> = report.errors.iter().map(|e| e.to_json()).collect();
            println!(
                "{}",
                json!({ "schema": "kelir-studio/fmt@1", "check": check, "changed": report.changed,
                        "errors": errors })
            );
        }
        Format::Text | Format::Markdown => {
            for e in &report.errors {
                report_error(e, Format::Text);
            }
            if !cli.quiet || failed {
                let verb = if check { "would rewrite" } else { "rewrote" };
                for file in &report.changed {
                    println!("{verb} {file}");
                }
                if report.changed.is_empty() && report.errors.is_empty() && !cli.quiet {
                    println!("every file is in canonical form");
                }
            }
        }
    }
    Ok(if failed { 2 } else { 0 })
}

/// `kelir pull --all --out <dir>` (FR-PULL-008).
async fn backup_command(cli: &Cli, out: &Path, opts: &BackupOptions) -> Result<u8> {
    let app = find_app(cli)?;
    let (target, _) = authenticated(cli, app.as_ref()).await?;
    let index = RemoteIndex::load(&target.client).await?;
    let report = backup::backup(out, &target.client, &index, opts).await?;
    let code = if report.failed() { 2 } else { 0 };

    if cli.format == Format::Json {
        let folders: Vec<Value> = report
            .folders
            .iter()
            .map(|f| {
                let mut v = json!({ "folder": f.name, "documentType": f.document_type });
                match &f.outcome {
                    FolderOutcome::Pulled(r) => {
                        let defs: Vec<Value> = r
                            .defs
                            .iter()
                            .map(|d| {
                                json!({ "kind": d.r.kind.name(), "key": d.r.key, "path": d.r.path(),
                                        "outcome": d.outcome.name(), "remote": d.label })
                            })
                            .collect();
                        let refused: Vec<Value> = r.refused.iter().map(KsError::to_json).collect();
                        v["state"] = json!("pulled");
                        v["definitions"] = json!(defs);
                        v["notes"] = json!(r.notes);
                        v["refused"] = json!(refused);
                        v["manifestChanged"] = json!(r.manifest != WriteOutcome::Unchanged);
                    }
                    FolderOutcome::Failed(e) => {
                        v["state"] = json!("failed");
                        v["error"] = e.to_json();
                    }
                    FolderOutcome::Stale { pruned } => {
                        v["state"] = json!(if *pruned { "pruned" } else { "stale" });
                    }
                }
                v
            })
            .collect();
        println!(
            "{}",
            json!({ "schema": "kelir-studio/backup-report@1", "env": target.env.name,
                    "tenant": target.env.tenant, "kelirVersion": target.version.version.to_string(),
                    "out": out.display().to_string(), "dryRun": opts.dry_run,
                    "ok": !report.failed(), "folders": folders })
        );
        return Ok(code);
    }

    let mut errors = Vec::new();
    let mut notes = Vec::new();
    let mut lines = Vec::new();
    let width = report
        .folders
        .iter()
        .map(|f| f.name.len() + 1)
        .max()
        .unwrap_or(0);
    let mut backed_up = 0;
    for f in &report.folders {
        let folder = format!("{}/", f.name);
        let summary = match &f.outcome {
            FolderOutcome::Pulled(r) => {
                backed_up += 1;
                let count = |o: Outcome| r.defs.iter().filter(|d| d.outcome == o).count();
                let n = r.fetched();
                let mut parts = vec![format!("{n} definition{}", if n == 1 { "" } else { "s" })];
                for (o, word) in [
                    (Outcome::Created, "new"),
                    (Outcome::Changed, "changed"),
                    (Outcome::Pruned, "pruned"),
                    (Outcome::Refused, "refused"),
                ] {
                    let n = count(o);
                    if n > 0 {
                        parts.push(format!("{n} {word}"));
                    }
                }
                notes.extend(r.notes.iter().map(|n| format!("{folder}{n}")));
                for e in &r.refused {
                    let file = e.file.as_deref().unwrap_or("");
                    errors.push(e.clone().with_file(format!("{folder}{file}")));
                }
                parts.join(", ")
            }
            FolderOutcome::Failed(e) => {
                let file = e
                    .file
                    .as_deref()
                    .map(|p| format!("{folder}{p}"))
                    .unwrap_or_else(|| folder.clone());
                errors.push(e.clone().with_file(file));
                "refused; nothing written".to_string()
            }
            FolderOutcome::Stale { pruned: true } => {
                "its document type is gone; removed".to_string()
            }
            FolderOutcome::Stale { pruned: false } => {
                "its document type is gone; kept (--prune removes it)".to_string()
            }
        };
        lines.push(format!("  {folder:width$}  {summary}"));
    }
    if !cli.quiet || code != 0 {
        let verb = if opts.dry_run {
            "would back up"
        } else {
            "backed up"
        };
        println!(
            "{verb} {backed_up} folder{} from {} (Kelir {}{}) into {}",
            if backed_up == 1 { "" } else { "s" },
            target.env.name,
            target.version.version,
            tenant_label(&target.env),
            out.display()
        );
        for line in lines {
            println!("{}", line.trim_end());
        }
        if !cli.quiet {
            for note in notes {
                println!("note: {note}");
            }
        }
    }
    for e in &errors {
        report_error(e, Format::Text);
    }
    Ok(code)
}
