//! Signed packages, and `apply --package` (FR-PKG-003, FR-PKG-004, FR-APPLY-011).

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::{World, kelir, ours, relabel_the_form, text};
use minisign::{KeyAlgorithm, KeyPair};
use serde_json::{Value, json};

struct Key {
    /// A secret key file, as `minisign -G -W` writes one.
    file: PathBuf,
    /// The one line an environment's `signingKeys` lists.
    public: String,
}

fn key(dir: &Path, name: &str) -> Key {
    let pair = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
    let file = dir.join(name);
    fs::write(&file, pair.sk.to_box(None).unwrap().into_string()).unwrap();
    Key {
        file,
        public: pair.pk.to_base64(),
    }
}

fn all(out: &Output) -> String {
    format!("{}{}", text(&out.stdout), text(&out.stderr))
}

/// The fixture's app with its form changed, packaged into `<out>/`.
fn packaged(w: &World, out: &Path, sign: Option<&Key>) -> PathBuf {
    let out_dir = out.to_str().unwrap();
    let mut args = vec!["package", "--allow-dirty", "--out", out_dir];
    if let Some(key) = sign {
        args.extend(["--sign", key.file.to_str().unwrap()]);
    }
    let made = w.run(&args);
    assert_eq!(made.status.code(), Some(0), "{}", all(&made));
    out.join("purchase-requisition-0.1.0.kelir")
}

/// A folder that holds an environments file and nothing else: where a
/// pipeline applies a package it was handed.
fn ops(w: &World, dev: Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let mut env = json!({ "baseUrl": w.stub.url, "tenant": "ACME" });
    env.as_object_mut()
        .unwrap()
        .extend(dev.as_object().unwrap().clone());
    let envs = json!({ "environments": { "dev": env }, "version": 1 });
    fs::write(dir.path().join("kelir.envs.json"), envs.to_string()).unwrap();
    dir
}

fn requests(w: &World) -> usize {
    w.stub.state.lock().unwrap().requests.len()
}

fn form_labels(w: &World, status: &str) -> Vec<String> {
    let s = w.stub.state.lock().unwrap();
    s.forms
        .iter()
        .filter(|f| f["status"] == status)
        .map(|f| f["definition"].to_string())
        .collect()
}

#[test]
fn a_signed_package_is_verified_with_its_key_and_with_no_other() {
    let w = World::new(ours());
    w.adopt();
    let keys = tempfile::tempdir().unwrap();
    let (ours_key, other) = (key(keys.path(), "ours.key"), key(keys.path(), "other.key"));
    let out = tempfile::tempdir().unwrap();
    let plain = fs::read(packaged(&w, &out.path().join("plain"), None)).unwrap();
    let file = packaged(&w, &out.path().join("signed"), Some(&ours_key));
    let file = file.to_str().unwrap();
    assert_ne!(fs::read(file).unwrap(), plain);

    let verify = |args: &[&str]| {
        let mut all_args = vec!["verify", file, "--format", "json"];
        all_args.extend(args);
        kelir(out.path(), &all_args, false)
    };
    let told = verify(&["--key", &ours_key.public]);
    assert_eq!(told.status.code(), Some(0), "{}", all(&told));
    let v: Value = serde_json::from_slice(&told.stdout).unwrap();
    assert_eq!(v["signature"], "verified");
    assert_eq!(v["signedBy"].as_str().unwrap().len(), 16);
    // The checksum is the unsigned package's: `signature` is not under it.
    let unsigned = kelir(
        out.path(),
        &[
            "verify",
            "plain/purchase-requisition-0.1.0.kelir",
            "--format",
            "json",
        ],
        false,
    );
    let u: Value = serde_json::from_slice(&unsigned.stdout).unwrap();
    assert_eq!(
        (&u["signature"], &u["checksum"]),
        (&json!("absent"), &v["checksum"])
    );

    // One of several keys is enough; a `.pub` file is a key too.
    let both = verify(&["--key", &other.public, "--key", &ours_key.public]);
    assert_eq!(both.status.code(), Some(0), "{}", all(&both));
    let public_file = keys.path().join("ours.pub");
    fs::write(
        &public_file,
        format!("untrusted comment: a key\n{}\n", ours_key.public),
    )
    .unwrap();
    assert_eq!(
        verify(&["--key", public_file.to_str().unwrap()])
            .status
            .code(),
        Some(0)
    );

    let none = verify(&[]);
    let n: Value = serde_json::from_slice(&none.stdout).unwrap();
    assert_eq!(
        (none.status.code(), &n["signature"]),
        (Some(0), &json!("unchecked"))
    );

    for (args, code) in [
        (vec!["--key", other.public.as_str()], "KS-PKG-612"),
        (vec!["--key", "not a key"], "KS-PKG-616"),
    ] {
        let refused = verify(&args);
        assert_eq!(refused.status.code(), Some(2), "{}", all(&refused));
        assert!(text(&refused.stdout).contains(code), "{}", all(&refused));
    }
    let refused = kelir(
        out.path(),
        &[
            "verify",
            "plain/purchase-requisition-0.1.0.kelir",
            "--key",
            &ours_key.public,
        ],
        false,
    );
    assert_eq!(refused.status.code(), Some(2));
    assert!(
        text(&refused.stderr).contains("KS-PKG-610"),
        "{}",
        all(&refused)
    );
    // The secret key is in nothing that was printed.
    let secret = fs::read_to_string(&ours_key.file).unwrap();
    let secret = secret.lines().last().unwrap();
    assert!(!all(&told).contains(secret) && !text(&fs::read(file).unwrap()).contains(secret));
}

#[test]
fn a_package_is_applied_and_published_without_a_working_copy() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    let out = tempfile::tempdir().unwrap();
    let file = packaged(&w, out.path(), None);
    let file = file.to_str().unwrap();
    let here = ops(&w, json!({}));
    assert!(form_labels(&w, "DRAFT").is_empty());

    let applied = kelir(
        here.path(),
        &["apply", "--package", file, "--env", "dev", "--auto-approve"],
        true,
    );
    assert_eq!(applied.status.code(), Some(0), "{}", all(&applied));
    assert!(
        text(&applied.stderr).contains(
            "package purchase-requisition 0.1.0: the checksum holds; not signed, \
             and this environment asks for no signature"
        ),
        "{}",
        all(&applied)
    );
    let drafts = form_labels(&w, "DRAFT");
    assert!(
        drafts.len() == 1 && drafts[0].contains("\"Goods\""),
        "{drafts:?}"
    );

    let published = kelir(
        here.path(),
        &[
            "publish",
            "--package",
            file,
            "--env",
            "dev",
            "--auto-approve",
        ],
        true,
    );
    assert_eq!(published.status.code(), Some(0), "{}", all(&published));
    assert!(form_labels(&w, "DRAFT").is_empty());
    assert!(
        form_labels(&w, "PUBLISHED")
            .iter()
            .any(|f| f.contains("\"Goods\""))
    );

    // Nothing was written where the command ran: no hint, no unpacked file.
    let left: Vec<String> = fs::read_dir(here.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(left, ["kelir.envs.json"]);

    // A plan file and a package are two sources, and one command takes one.
    let both = kelir(
        here.path(),
        &[
            "apply",
            "plan.json",
            "--package",
            file,
            "--env",
            "dev",
            "--auto-approve",
        ],
        true,
    );
    assert_eq!(both.status.code(), Some(1), "{}", all(&both));
}

#[test]
fn a_package_that_does_not_verify_reaches_no_tenant() {
    let w = World::new(ours());
    w.adopt();
    relabel_the_form(&w);
    let keys = tempfile::tempdir().unwrap();
    let (ours_key, other) = (key(keys.path(), "ours.key"), key(keys.path(), "other.key"));
    let out = tempfile::tempdir().unwrap();
    let plain = packaged(&w, &out.path().join("plain"), None);
    let signed = packaged(&w, &out.path().join("signed"), Some(&ours_key));
    let by_other = packaged(&w, &out.path().join("other"), Some(&other));
    let changed = out.path().join("changed.kelir");
    let mut bytes = fs::read(&signed).unwrap();
    // A byte of the first entry's content.
    bytes[60] ^= 0x01;
    fs::write(&changed, bytes).unwrap();

    let strict = ops(
        &w,
        json!({ "requireSignature": true, "signingKeys": [ours_key.public] }),
    );
    let no_keys = ops(&w, json!({ "requireSignature": true }));
    let lax = ops(&w, json!({ "signingKeys": [ours_key.public] }));
    let before = requests(&w);
    for (here, file, code) in [
        (&strict, &plain, "KS-PKG-610"),
        (&strict, &by_other, "KS-PKG-612"),
        (&strict, &changed, "KS-PKG-60"),
        (&no_keys, &signed, "KS-ENV-008"),
        // Not required, but a signature that is there must hold.
        (&lax, &by_other, "KS-PKG-612"),
        (&lax, &changed, "KS-PKG-60"),
    ] {
        for command in ["apply", "publish"] {
            let refused = kelir(
                here.path(),
                &[
                    command,
                    "--package",
                    file.to_str().unwrap(),
                    "--env",
                    "dev",
                    "--auto-approve",
                ],
                true,
            );
            assert_eq!(refused.status.code(), Some(2), "{code}: {}", all(&refused));
            assert!(
                text(&refused.stderr).contains(code),
                "{code}: {}",
                all(&refused)
            );
        }
    }
    assert_eq!(requests(&w), before, "nothing was asked of the tenant");

    let applied = kelir(
        strict.path(),
        &[
            "apply",
            "--package",
            signed.to_str().unwrap(),
            "--env",
            "dev",
            "--auto-approve",
        ],
        true,
    );
    assert_eq!(applied.status.code(), Some(0), "{}", all(&applied));
    assert!(
        text(&applied.stderr).contains("signed by key "),
        "{}",
        all(&applied)
    );
    assert_eq!(form_labels(&w, "DRAFT").len(), 1);
    // Unsigned, where no signature is asked for, is taken.
    let unsigned = kelir(
        lax.path(),
        &[
            "apply",
            "--package",
            plain.to_str().unwrap(),
            "--env",
            "dev",
            "--auto-approve",
        ],
        true,
    );
    assert_eq!(unsigned.status.code(), Some(0), "{}", all(&unsigned));
}
