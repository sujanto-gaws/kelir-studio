//! `kelir package` and `kelir verify` end to end (FR-PKG-001, -002, -004, -005).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{kelir, text};
use serde_json::Value;

/// The test app in a repository of its own, committed.
fn committed() -> tempfile::TempDir {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/apps/procurement");
    let dir = tempfile::tempdir().unwrap();
    copy(&source, dir.path());
    git(dir.path(), &["init", "-q", "-b", "main"]);
    // As `kelir init` sets it: the files are the same bytes on every system.
    fs::write(dir.path().join(".gitattributes"), "* text=auto eol=lf\n").unwrap();
    fs::write(dir.path().join(".gitignore"), "/dist/\n*.kelir\n.kelir/\n").unwrap();
    git(dir.path(), &["add", "-A"]);
    git(dir.path(), &["commit", "-qm", "one"]);
    dir
}

fn copy(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn git(root: &Path, args: &[&str]) {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
}

fn package(dir: &Path) -> PathBuf {
    let out = kelir(dir, &["package", "--out", "dist"], false);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}{}",
        text(&out.stdout),
        text(&out.stderr)
    );
    dir.join("dist/procurement-1.0.0.kelir")
}

fn hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The package of `testdata/apps/procurement`. It is the same on every system
/// CI builds on; a change to it is a change to every package's bytes, and is
/// made here on purpose or not at all.
const PACKAGE_SHA256: &str = "84bf39fb177ac164c5d04d39392427bec464acd76542c77278f230ef7bb3ab9a";

#[test]
fn the_same_commit_is_the_same_bytes_on_every_system() {
    let dir = committed();
    let first = fs::read(package(dir.path())).unwrap();
    assert_eq!(hex(&first), PACKAGE_SHA256);
    // Again, from another clone of the same commit, at another time.
    let clone = tempfile::tempdir().unwrap();
    git(
        dir.path(),
        &["clone", "-q", ".", clone.path().to_str().unwrap()],
    );
    assert_eq!(fs::read(package(clone.path())).unwrap(), first);
}

#[test]
fn a_package_is_built_told_and_verified() {
    let dir = committed();
    let out = kelir(
        dir.path(),
        &["package", "--out", "dist", "--format", "json"],
        false,
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let built: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(built["schema"], "kelir-studio/package@1");
    assert_eq!(built["files"].as_array().unwrap().len(), 13);
    let file = dir.path().join("dist/procurement-1.0.0.kelir");
    // The tree is as it was: the package is ignored, and nothing else was written.
    let status = Command::new("git")
        .arg("-C")
        .arg(dir.path())
        .args(["status", "--porcelain"])
        .output()
        .unwrap();
    assert_eq!(text(&status.stdout), "");

    let out = kelir(
        dir.path(),
        &["verify", "dist/procurement-1.0.0.kelir"],
        false,
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    assert_eq!(
        text(&out.stdout),
        format!(
            "procurement 1.0.0: the checksum holds for 13 files (not signed)\n{}\n",
            built["checksum"].as_str().unwrap()
        )
    );
    // `verify` needs no app around it.
    let elsewhere = tempfile::tempdir().unwrap();
    let out = kelir(
        elsewhere.path(),
        &["verify", file.to_str().unwrap(), "--format", "json"],
        false,
    );
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    let verified: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(verified["schema"], "kelir-studio/verify@1");
    assert_eq!(verified["checksum"], built["checksum"]);
    assert_eq!(verified["manifest"]["checksum"], built["checksum"]);
    assert_eq!(verified["signature"], "absent");
    assert_eq!(verified["files"], built["files"]);
}

#[test]
fn a_changed_package_fails_with_exit_2() {
    let dir = committed();
    let file = package(dir.path());
    let good = fs::read(&file).unwrap();
    // Each byte of the stored content in turn would take long; every 97th does.
    let mut refused = 0;
    for at in (0..good.len()).step_by(97) {
        let mut bad = good.clone();
        bad[at] ^= 0x20;
        fs::write(&file, &bad).unwrap();
        let out = kelir(
            dir.path(),
            &["verify", "dist/procurement-1.0.0.kelir"],
            false,
        );
        if out.status.code() == Some(0) {
            // A byte no reader uses, such as a version-made-by field: the content is the same.
            let again = kelir(
                dir.path(),
                &["verify", "dist/procurement-1.0.0.kelir", "--format", "json"],
                false,
            );
            let v: Value = serde_json::from_slice(&again.stdout).unwrap();
            assert_eq!(v["manifest"]["pluginId"], "procurement", "byte {at}");
            continue;
        }
        assert_eq!(
            out.status.code(),
            Some(2),
            "byte {at}: {}",
            text(&out.stderr)
        );
        assert!(
            text(&out.stderr).contains("KS-PKG-60"),
            "byte {at}: {}",
            text(&out.stderr)
        );
        refused += 1;
    }
    assert!(
        refused > 30,
        "{refused} of {} changes were refused",
        good.len() / 97 + 1
    );
}

#[test]
fn what_is_invalid_uncommitted_or_already_tagged_is_not_packaged() {
    let dir = committed();
    let root = dir.path();
    let refused = |code: &str, exit: i32| {
        let out = kelir(root, &["package", "--out", "dist"], false);
        assert_eq!(
            out.status.code(),
            Some(exit),
            "{}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
        assert!(
            format!("{}{}", text(&out.stdout), text(&out.stderr)).contains(code),
            "{code}"
        );
        assert!(!root.join("dist").exists(), "nothing is written");
    };
    let form = root.join("forms/supplier_note.json");
    let good = fs::read_to_string(&form).unwrap();

    fs::write(&form, good.replace("Supplier Note", "Supplier note")).unwrap();
    refused("KS-PKG-607", 2);
    let out = kelir(root, &["package", "--out", "dist", "--allow-dirty"], false);
    assert_eq!(out.status.code(), Some(0), "{}", text(&out.stderr));
    fs::remove_dir_all(root.join("dist")).unwrap();

    fs::write(
        &form,
        good.replace("\"formKey\": \"supplier_note\"", "\"formKey\": \"other\""),
    )
    .unwrap();
    git(root, &["commit", "-qam", "invalid"]);
    refused("KS-WSP-", 2);
    fs::write(&form, &good).unwrap();
    git(root, &["commit", "-qam", "valid again"]);

    git(root, &["tag", "procurement@1.0.0"]);
    package(root);
    fs::remove_dir_all(root.join("dist")).unwrap();
    git(
        root,
        &["commit", "-q", "--allow-empty", "-m", "after the tag"],
    );
    refused("KS-PKG-604", 2);
}

/// The checksum again, by `unzip`, `sha256sum` and `jq`, and no code of ours.
#[cfg(target_os = "linux")]
#[test]
fn standard_tools_compute_the_same_checksum() {
    let dir = committed();
    let file = package(dir.path());
    let script = r#"
        set -euo pipefail
        unzip -q "$1" -d x && cd x
        {
          find . -type f ! -name plugin.json | sed 's|^\./||' | xargs sha256sum
          printf '%s  plugin.json\n' "$(jq -cjS 'del(.checksum, .signature)' plugin.json | sha256sum | cut -d' ' -f1)"
        } | LC_ALL=C sort -k2 > ../listing
        grep -v '  plugin.json$' ../listing | sha256sum -c --quiet
        echo "sha256:$(sha256sum < ../listing | cut -d' ' -f1) $(jq -r .checksum plugin.json)"
    "#;
    let out = Command::new("bash")
        .current_dir(dir.path().join("dist"))
        .args(["-c", script, "sh", file.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out.stderr));
    let said = text(&out.stdout);
    let (computed, stated) = said.trim().split_once(' ').unwrap();
    assert_eq!(computed, stated);
    assert!(
        stated.starts_with("sha256:") && stated.len() == 71,
        "{stated}"
    );
}
