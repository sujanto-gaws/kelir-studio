//! `kelir package` and `kelir verify` (CLI Specification §4.5).

use std::fs;
use std::path::Path;

use serde_json::{Value, json};
use studio_core::package;
use studio_core::validate as validation;
use studio_core::{KsError, Result};

use crate::{Cli, print_violations, require_app, say};

/// A package is read whole, and none is near this large.
const MAX_PACKAGE_BYTES: u64 = 512 * 1024 * 1024;

pub fn build(cli: &Cli, out: Option<&Path>, allow_dirty: bool) -> Result<u8> {
    let app = require_app(cli)?;
    // What is invalid is not packaged, and what is not committed is not either.
    let report = validation::validate(&app.root);
    if !report.ok(false) {
        print_violations(cli, &report, false);
        return Ok(2);
    }
    package::check_release(&app, allow_dirty)?;
    let built = package::build(&app)?;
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
    say(
        cli,
        &format!(
            "packaged {}  {} files  {}",
            path.display(),
            files,
            built.checksum
        ),
        || {
            json!({ "schema": "kelir-studio/package@1", "file": path.display().to_string(),
                    "checksum": built.checksum, "files": listing(&built.listing) })
        },
    );
    Ok(0)
}

pub fn verify(cli: &Cli, path: &Path) -> Result<u8> {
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
    let bytes = fs::read(path).map_err(|e| unreadable(e.to_string()))?;
    let verified = package::verify(&bytes)?;
    let signed = match &verified.signature {
        Some(_) => "signed; the signature is not checked without a key",
        None => "not signed",
    };
    say(
        cli,
        &format!(
            "{} {}: the checksum holds for {} files ({signed})\n{}",
            verified.plugin_id,
            verified.version,
            verified.listing.lines().count(),
            verified.checksum
        ),
        || {
            json!({ "schema": "kelir-studio/verify@1", "pluginId": verified.plugin_id,
                    "version": verified.version, "checksum": verified.checksum,
                    "signature": match &verified.signature {
                        Some(_) => "present",
                        None => "absent",
                    },
                    "manifest": Value::Object(verified.manifest.clone()),
                    "files": listing(&verified.listing) })
        },
    );
    Ok(0)
}

/// R-31's lines as objects.
fn listing(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|line| line.split_once("  "))
        .map(|(sha256, path)| json!({ "path": path, "sha256": sha256 }))
        .collect()
}
