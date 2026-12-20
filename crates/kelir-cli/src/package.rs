//! `kelir package` and `kelir verify` (CLI Specification §4.5).

use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use studio_core::package::{self, Verified};
use studio_core::secret::Secret;
use studio_core::signature::{self, Signed};
use studio_core::validate as validation;
use studio_core::workspace::{App, MANIFEST};
use studio_core::{KsError, Result, canonical, envs};

use crate::{Cli, Format, env_name, no_input, print_violations, require_app, say};

/// A package is read whole, and none is near this large.
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

pub fn build(cli: &Cli, out: Option<&Path>, allow_dirty: bool, sign: Option<&Path>) -> Result<u8> {
    let app = require_app(cli)?;
    // What is invalid is not packaged, and what is not committed is not either.
    let report = validation::validate(&app.root);
    if !report.ok(false) {
        print_violations(cli, &report, false);
        return Ok(2);
    }
    package::check_release(&app, allow_dirty)?;
    // The key is read before anything is built, so a wrong password costs nothing.
    let key = sign.map(|path| signing_key(cli, path)).transpose()?;
    let mut built = package::build(&app)?;
    let mut signed_by = None;
    if let Some(key) = &key {
        let version = app.version().unwrap_or_default();
        let signature = signature::sign(&built.checksum, app.plugin_id()?, version, key)?;
        built = package::with_signature(&built, &signature)?;
        // What is written is what a verifier will accept.
        let public = signature::public_key(&signature::public_of(key)?)?;
        match signature::check(&package::verify(&built.bytes)?, &[public])? {
            Signed::By(id) => signed_by = Some(id),
            _ => unreachable!("a key was given, so the signature was checked"),
        }
    }
    let dir = out.unwrap_or(&app.root);
    let cannot = |e: std::io::Error, what: &Path| {
        KsError::new(
            "KS-USAGE-010",
            format!("cannot write {}: {e}", what.display()),
        )
    };
    fs::create_dir_all(dir).map_err(|e| cannot(e, dir))?;
    let path = dir.join(&built.file_name);
    fs::write(&path, &built.bytes).map_err(|e| cannot(e, &path))?;
    let files = built.listing.lines().count();
    let signed = match &signed_by {
        Some(id) => format!("  signed by key {id}"),
        None => String::new(),
    };
    say(
        cli,
        &format!(
            "packaged {}  {} files  {}{signed}",
            path.display(),
            files,
            built.checksum
        ),
        || {
            json!({ "schema": "kelir-studio/package@1", "file": path.display().to_string(),
                    "checksum": built.checksum, "signedBy": signed_by,
                    "files": listing(&built.listing) })
        },
    );
    Ok(0)
}

/// The secret key in `path`. Its password, when it has one, is
/// `KELIR_SIGNING_PASSWORD`, or is asked for at a terminal. It is never a flag.
fn signing_key(cli: &Cli, path: &Path) -> Result<signature::SecretKey> {
    let text = fs::read_to_string(path).map(Secret::new).map_err(|e| {
        KsError::new(
            "KS-USAGE-010",
            format!("cannot read {}: {e}", path.display()),
        )
    })?;
    if !signature::is_encrypted(text.expose()) {
        return signature::secret_key(text.expose(), None);
    }
    let password = match std::env::var("KELIR_SIGNING_PASSWORD") {
        Ok(password) if !password.is_empty() => Secret::new(password),
        _ if !no_input(cli) && std::io::stdin().is_terminal() => {
            rpassword::prompt_password(format!("password for {}: ", path.display()))
                .map(Secret::new)
                .map_err(|e| {
                    KsError::new("KS-USAGE-007", format!("cannot read the password: {e}"))
                })?
        }
        _ => {
            return Err(KsError::new(
                "KS-USAGE-007",
                "the signing key has a password, and it cannot be asked for here",
            )
            .with_hint("set KELIR_SIGNING_PASSWORD"));
        }
    };
    signature::secret_key(text.expose(), Some(&password))
}

fn read_package(path: &Path) -> Result<Verified> {
    let unreadable = |why: String| {
        KsError::new(
            "KS-USAGE-010",
            format!("cannot read {}: {why}", path.display()),
        )
    };
    let size = fs::metadata(path)
        .map_err(|e| unreadable(e.to_string()))?
        .len();
    if size > MAX_PACKAGE_BYTES {
        return Err(KsError::new(
            "KS-PKG-605",
            format!("{} is not a package: it is {size} bytes", path.display()),
        ));
    }
    package::verify(&fs::read(path).map_err(|e| unreadable(e.to_string()))?)
}

pub fn verify(cli: &Cli, path: &Path, keys: &[String]) -> Result<u8> {
    let verified = read_package(path)?;
    let keys = keys
        .iter()
        .map(|given| {
            // A file's content, or the key itself.
            let text = fs::read_to_string(given).unwrap_or_else(|_| given.clone());
            signature::public_key(&text)
        })
        .collect::<Result<Vec<_>>>()?;
    let signed = signature::check(&verified, &keys)?;
    let (word, told) = match &signed {
        Signed::Unsigned => ("absent", "not signed".to_string()),
        Signed::Unchecked => (
            "unchecked",
            "signed; the signature is not checked without a key".to_string(),
        ),
        Signed::By(id) => ("verified", format!("signed by key {id}")),
    };
    say(
        cli,
        &format!(
            "{} {}: the checksum holds for {} files ({told})\n{}",
            verified.plugin_id,
            verified.version,
            verified.listing.lines().count(),
            verified.checksum
        ),
        || {
            json!({ "schema": "kelir-studio/verify@1", "pluginId": verified.plugin_id,
                    "version": verified.version, "checksum": verified.checksum,
                    "signature": word,
                    "signedBy": match &signed {
                        Signed::By(id) => Some(id),
                        _ => None,
                    },
                    "manifest": Value::Object(verified.manifest.clone()),
                    "files": listing(&verified.listing) })
        },
    );
    Ok(0)
}

/// A package as an app in a folder of its own, for `apply --package`
/// (FR-APPLY-011). Its checksum holds, and its signature is what the
/// environment asks. The environments file is the one here: a package has none.
pub fn unpack(cli: &Cli, path: &Path) -> Result<(App, tempfile::TempDir)> {
    let here = cli.root.clone().unwrap_or_else(|| PathBuf::from("."));
    let here = here.canonicalize().unwrap_or(here);
    let name = env_name(cli)?;
    let env = envs::load(&here, name)?;
    let verified = read_package(path)?;
    let signed = signature::check_for(&verified, &env)?;
    if cli.format != Format::Json && !cli.quiet {
        eprintln!(
            "package {} {}: the checksum holds; {}",
            verified.plugin_id,
            verified.version,
            match &signed {
                Signed::Unsigned => "not signed, and this environment asks for no signature".into(),
                Signed::Unchecked =>
                    "signed, and not checked: this environment lists no `signingKeys`".into(),
                Signed::By(id) => format!("signed by key {id}"),
            }
        );
    }
    let cannot =
        |e: std::io::Error| KsError::new("KS-USAGE-010", format!("cannot unpack the package: {e}"));
    let folder = tempfile::tempdir().map_err(cannot)?;
    for (file, bytes) in &verified.files {
        // `verify` took only the manifest and the paths it lists, each a
        // kind's folder and a file name. Anything else would leave the folder.
        let inside = Path::new(file).components().count() <= 2
            && Path::new(file)
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_)));
        if !inside {
            return Err(KsError::new(
                "KS-PKG-605",
                format!("this is not a package: `{file}` is not a path in one"),
            ));
        }
        let target = folder.path().join(file);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(cannot)?;
        }
        fs::write(&target, bytes).map_err(cannot)?;
    }
    // As a working copy has it: `checksum` and `signature` are a package's alone.
    let mut manifest = verified.manifest.clone();
    manifest.remove("checksum");
    manifest.remove("signature");
    fs::write(
        folder.path().join(MANIFEST),
        canonical::to_bytes(None, &Value::Object(manifest)),
    )
    .map_err(cannot)?;
    let envs_file = envs::find(&here).expect("it was just read");
    fs::copy(envs_file, folder.path().join(envs::ENVS_FILE)).map_err(cannot)?;
    Ok((App::open(folder.path())?, folder))
}

/// R-31's lines as objects.
fn listing(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| line.split_once("  "))
        .map(|(sha256, path)| json!({ "path": path, "sha256": sha256 }))
        .collect()
}
