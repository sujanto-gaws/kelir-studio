//! A package's signature (KARF R-32, PMS 1.1.0 §2.1): a minisign Ed25519
//! signature over the bytes of the `checksum` string, kept in the manifest as
//! the base64 of the minisign signature file. Its trusted comment names the
//! plugin and the version, so a signature cannot be moved to another package
//! that happens to have the same content.
//!
//! PMS 1.1.0 §2.1 (R-1, 2026-12-20) rules what KARF §7.1 proposed: the
//! signature is prehashed and a legacy one is refused, and the base64 is
//! RFC 4648 §4 with padding, with no white space and no line break.

use std::io::Cursor;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use minisign::{KeyAlgorithm, SecretKeyBox, SignatureBox};
pub use minisign::{PublicKey, SecretKey};

use crate::envs::Environment;
use crate::error::{KsError, Result};
use crate::package::Verified;
use crate::secret::Secret;

/// An Ed25519 signature file is some 300 bytes, and one of minisign's other
/// kind some 11 000. This is what one may be before it is read at all.
const MAX_SIGNATURE_CHARS: usize = 16 * 1024;

/// What became of a package's signature.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signed {
    /// It has none, and none was required.
    Unsigned,
    /// It has one, and no key was given to check it with.
    Unchecked,
    /// It holds, by the key with this id.
    By(String),
}

fn refuse(code: &str, message: impl Into<String>) -> KsError {
    KsError::new(code, message)
}

/// A minisign key id as the tool prints it.
fn key_id(keynum: &[u8]) -> String {
    keynum.iter().rev().map(|b| format!("{b:02X}")).collect()
}

/// `pluginId=<id> version=<v>`.
pub fn trusted_comment(plugin_id: &str, version: &str) -> String {
    format!("pluginId={plugin_id} version={version}")
}

/// A public key: the one line of base64 an environment lists, or the two
/// lines of a minisign `.pub` file.
pub fn public_key(text: &str) -> Result<PublicKey> {
    let line = text
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with("untrusted comment:"))
        .unwrap_or_default();
    let bad = |why: &str| {
        refuse(
            "KS-PKG-616",
            format!("this is not a minisign public key: {why}"),
        )
        .with_hint("a key is the last line of a minisign `.pub` file, beginning `RW`")
    };
    let key = PublicKey::from_base64(line).map_err(|_| bad("it does not decode"))?;
    if key.algorithm() != KeyAlgorithm::Ed25519 {
        return Err(bad(
            "KARF R-32 takes an Ed25519 key, and this is another kind",
        ));
    }
    Ok(key)
}

/// Whether a secret key file needs its password.
pub fn is_encrypted(key_file: &str) -> bool {
    SecretKeyBox::from_string(key_file)
        .and_then(SecretKeyBox::into_unencrypted_secret_key)
        .is_err()
}

/// The secret key in a minisign key file. `password` is needed unless the key
/// was made without one. Nothing is asked here.
pub fn secret_key(key_file: &str, password: Option<&Secret>) -> Result<SecretKey> {
    let bad = |why: String| {
        refuse(
            "KS-PKG-615",
            format!("the signing key cannot be used: {why}"),
        )
        .with_hint("give a secret key file that `minisign -G` wrote, and its password")
    };
    let boxed = SecretKeyBox::from_string(key_file).map_err(|e| bad(e.to_string()))?;
    let key = match password {
        // The library asks on the terminal when it is given no password, so it
        // is given none only for a key that has none.
        None => boxed
            .into_unencrypted_secret_key()
            .map_err(|_| bad("it is protected by a password, and none was given".into()))?,
        Some(password) => boxed
            .into_secret_key(Some(password.expose().to_string()))
            .map_err(|e| bad(e.to_string()))?,
    };
    if key.algorithm() != KeyAlgorithm::Ed25519 {
        return Err(bad(
            "KARF R-32 takes an Ed25519 key, and this is another kind".into(),
        ));
    }
    Ok(key)
}

/// The public half of a secret key, as an environment's `signingKeys` lists it.
pub fn public_of(key: &SecretKey) -> Result<String> {
    PublicKey::from_secret_key(key)
        .map(|k| k.to_base64())
        .map_err(|e| refuse("KS-PKG-615", format!("the signing key cannot be used: {e}")))
}

/// R-32: signs `checksum` for this plugin and version. The answer is what the
/// manifest's `signature` holds.
pub fn sign(checksum: &str, plugin_id: &str, version: &str, key: &SecretKey) -> Result<String> {
    let failed = |e: minisign::PError| refuse("KS-PKG-615", format!("signing failed: {e}"));
    let public = PublicKey::from_secret_key(key).map_err(failed)?;
    let signature = minisign::sign(
        Some(&public),
        key,
        Cursor::new(checksum.as_bytes()),
        Some(&trusted_comment(plugin_id, version)),
        Some("signature from kelir package"),
    )
    .map_err(failed)?;
    Ok(STANDARD.encode(signature.into_string()))
}

/// R-33, the signature's half. With no key, a signature is left unchecked.
/// With keys, the package must be signed, by one of them, for this plugin and
/// version.
pub fn check(package: &Verified, keys: &[PublicKey]) -> Result<Signed> {
    let who = format!("{} {}", package.plugin_id, package.version);
    let Some(stored) = &package.signature else {
        return if keys.is_empty() {
            Ok(Signed::Unsigned)
        } else {
            Err(refuse(
                "KS-PKG-610",
                format!("{who} is not signed, and a signature is required"),
            )
            .with_hint("build it with `kelir package --sign <secret key file>`"))
        };
    };
    if keys.is_empty() {
        return Ok(Signed::Unchecked);
    }
    let malformed = |why: &str| {
        refuse(
            "KS-PKG-611",
            format!("{who}: the signature cannot be read: {why}"),
        )
    };
    if stored.len() > MAX_SIGNATURE_CHARS {
        return Err(malformed("it is too long to be one"));
    }
    // The engine takes the standard alphabet with its padding, and nothing
    // else: white space and a line break are refused with any other byte.
    let file = STANDARD
        .decode(stored)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| malformed("it is not the base64 of a minisign signature file"))?;
    let signature = SignatureBox::from_string(&file)
        .map_err(|_| malformed("it is not a minisign signature"))?;
    if signature.algorithm() != KeyAlgorithm::Ed25519 {
        return Err(malformed(
            "KARF R-32 takes an Ed25519 signature, and this is another kind",
        ));
    }
    // PMS §2.1: prehashed (`ED`) only, so that two verifiers cannot disagree.
    if !signature.is_prehashed() {
        return Err(malformed(
            "it is a legacy (`Ed`) signature, and PMS 1.1.0 takes a prehashed (`ED`) one only",
        )
        .with_hint("sign with `kelir package --sign`, or with `minisign -S` and no `-l`"));
    }
    let id = key_id(signature.keynum());
    let Some(key) = keys.iter().find(|k| k.keynum() == signature.keynum()) else {
        return Err(refuse(
            "KS-PKG-612",
            format!("{who} is signed by key {id}, which is not one of the keys trusted here"),
        ));
    };
    // The trusted comment is under the signature, so it is read only once that holds.
    minisign::verify(
        key,
        &signature,
        Cursor::new(package.checksum.as_bytes()),
        true,
        false,
        false,
    )
    .map_err(|_| {
        refuse(
            "KS-PKG-613",
            format!("{who}: the signature by key {id} does not hold"),
        )
        .with_hint("the package or its signature was changed after it was signed")
    })?;
    let wanted = trusted_comment(&package.plugin_id, &package.version);
    match signature.trusted_comment() {
        Ok(comment) if comment == wanted => Ok(Signed::By(id)),
        _ => Err(refuse(
            "KS-PKG-614",
            format!("{who}: the signature is of another plugin or version"),
        )
        .with_hint(format!("its trusted comment must be `{wanted}`"))),
    }
}

/// What an environment asks of a package before it is applied there
/// (KARF §6, FR-APPLY-011).
pub fn check_for(package: &Verified, env: &Environment) -> Result<Signed> {
    let keys = env
        .signing_keys
        .iter()
        .map(|k| public_key(k).map_err(|e| e.with_env(&env.name)))
        .collect::<Result<Vec<_>>>()?;
    if env.require_signature && keys.is_empty() {
        return Err(refuse(
            "KS-ENV-008",
            format!(
                "{} requires a signature and lists no `signingKeys`",
                env.name
            ),
        )
        .with_env(&env.name)
        .with_hint("list the public keys whose packages this environment takes"));
    }
    if !env.require_signature && package.signature.is_none() {
        return Ok(Signed::Unsigned);
    }
    check(package, &keys).map_err(|e| e.with_env(&env.name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::App;
    use minisign::KeyPair;
    use std::path::Path;

    /// The test app's package, verified and not signed.
    fn package() -> Verified {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/apps/procurement");
        let built = crate::package::build(&App::open(&source).unwrap()).unwrap();
        crate::package::verify(&built.bytes).unwrap()
    }

    fn pair() -> (SecretKey, PublicKey) {
        let pair = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
        (pair.sk, pair.pk)
    }

    fn signed(key: &SecretKey) -> Verified {
        let mut package = package();
        package.signature = Some(sign(&package.checksum, "procurement", "1.0.0", key).unwrap());
        package
    }

    fn code(result: Result<Signed>) -> String {
        result.expect_err("it is refused").code.clone()
    }

    fn env(require: bool, keys: &[&str]) -> Environment {
        crate::envs::parse(
            &serde_json::json!({ "version": 1, "environments": { "prod": {
                "baseUrl": "https://kelir.example.com", "requireSignature": require, "signingKeys": keys } } }),
            "prod",
        )
        .unwrap()
    }

    #[test]
    fn a_signature_holds_for_its_key_its_checksum_and_its_plugin_and_version() {
        let (secret, public) = pair();
        let package = signed(&secret);
        let Signed::By(id) = check(&package, std::slice::from_ref(&public)).unwrap() else {
            panic!("signed");
        };
        assert_eq!(id.len(), 16);
        // Among other keys too, and whatever their order.
        let (_, other) = pair();
        assert_eq!(
            check(&package, &[other.clone(), public.clone()]).unwrap(),
            Signed::By(id)
        );

        // R-32 as KARF §7.1 reads it: the whole signature file, in base64 with
        // padding; prehashed; and the trusted comment that names the package.
        let stored = package.signature.as_deref().unwrap();
        let file = String::from_utf8(STANDARD.decode(stored).unwrap()).unwrap();
        let lines: Vec<&str> = file.lines().collect();
        assert_eq!(lines.len(), 4, "{file}");
        assert!(lines[0].starts_with("untrusted comment: "));
        assert_eq!(
            lines[2],
            "trusted comment: pluginId=procurement version=1.0.0"
        );
        let raw = STANDARD.decode(lines[1]).unwrap();
        assert_eq!(&raw[..2], b"ED", "prehashed");
        assert_eq!(raw.len(), 2 + 8 + 64);

        assert_eq!(code(check(&package, &[other])), "KS-PKG-612");
        assert_eq!(check(&package, &[]).unwrap(), Signed::Unchecked);
    }

    /// `testdata/signing/`: what the `minisign` tool itself signed.
    #[test]
    fn what_the_minisign_tool_signed_prehashed_is_verified_and_legacy_is_refused() {
        let key = public_key(include_str!("../../../testdata/signing/minisign.pub")).unwrap();
        let mut package = package();
        package.checksum = include_str!("../../../testdata/signing/checksum.txt")
            .trim_end()
            .to_string();
        let tag = |file: &str| STANDARD.decode(file.lines().nth(1).unwrap()).unwrap()[..2].to_vec();

        // PMS 1.1.0 §2.1: a legacy signature is refused, though it would hold.
        let legacy = include_str!("../../../testdata/signing/legacy.minisig");
        assert_eq!(tag(legacy), b"Ed");
        package.signature = Some(STANDARD.encode(legacy));
        let e = check(&package, std::slice::from_ref(&key)).unwrap_err();
        assert_eq!(e.code, "KS-PKG-611");
        assert!(e.message.contains("legacy"), "{}", e.message);

        let prehashed = include_str!("../../../testdata/signing/prehashed.minisig");
        assert_eq!(tag(prehashed), b"ED");
        package.signature = Some(STANDARD.encode(prehashed));
        assert_eq!(
            check(&package, std::slice::from_ref(&key)).unwrap(),
            Signed::By("AB7A8D3FDA675DEA".into()),
            "the id the tool printed for this key"
        );
        // The same signature over any other checksum does not hold.
        package.checksum.pop();
        package.checksum.push('2');
        assert_eq!(code(check(&package, &[key])), "KS-PKG-613");
    }

    /// PMS 1.1.0 §2.1: `signature` is RFC 4648 §4 base64 with its padding, and
    /// holds no white space and no line break.
    #[test]
    fn a_signature_in_any_other_base64_is_refused() {
        let (secret, public) = pair();
        let mut package = signed(&secret);
        let stored = package.signature.clone().unwrap();
        assert!(stored.ends_with('='), "this one is padded: {stored}");
        let half = stored.len() / 2;
        for other in [
            format!("{stored}\n"),
            format!(" {stored}"),
            format!("{}\n{}", &stored[..half], &stored[half..]),
            format!("{} {}", &stored[..half], &stored[half..]),
            format!("{}\r\n{}", &stored[..76], &stored[76..]),
            stored.trim_end_matches('=').to_string(),
            stored.replace('+', "-").replace('/', "_") + "-",
        ] {
            package.signature = Some(other.clone());
            assert_eq!(
                code(check(&package, std::slice::from_ref(&public))),
                "KS-PKG-611",
                "{other:?}"
            );
        }
        package.signature = Some(stored);
        assert!(check(&package, &[public]).is_ok());
    }

    #[test]
    fn a_signature_of_something_else_does_not_hold() {
        let (secret, public) = pair();
        let keys = [public];
        let mut package = signed(&secret);
        // Of another checksum: the content was changed and the checksum made right again.
        let theirs = sign(
            &format!("sha256:{}", "0".repeat(64)),
            "procurement",
            "1.0.0",
            &secret,
        )
        .unwrap();
        package.signature = Some(theirs);
        assert_eq!(code(check(&package, &keys)), "KS-PKG-613");
        // Of the same content under another name or version.
        for (id, version) in [
            ("procurement", "1.0.1"),
            ("other", "1.0.0"),
            ("procurement", "1.0.0 "),
        ] {
            package.signature = Some(sign(&package.checksum, id, version, &secret).unwrap());
            assert_eq!(code(check(&package, &keys)), "KS-PKG-614", "{id} {version}");
        }
        // One character of the signature, or of its trusted comment, changed.
        let good = sign(&package.checksum, "procurement", "1.0.0", &secret).unwrap();
        let file = String::from_utf8(STANDARD.decode(&good).unwrap()).unwrap();
        let forged = file.replace("version=1.0.0", "version=1.0.1");
        package.version = "1.0.1".into();
        package.signature = Some(STANDARD.encode(forged));
        assert_eq!(
            code(check(&package, &keys)),
            "KS-PKG-613",
            "a comment the key did not sign"
        );
        package.version = "1.0.0".into();
        let lines: Vec<&str> = file.lines().collect();
        let mut raw = STANDARD.decode(lines[1]).unwrap();
        raw[40] ^= 1;
        let bent = file.replace(lines[1], &STANDARD.encode(raw));
        package.signature = Some(STANDARD.encode(bent));
        assert_eq!(code(check(&package, &keys)), "KS-PKG-613");
    }

    #[test]
    fn what_is_not_a_signature_is_told_as_that() {
        let (secret, public) = pair();
        let keys = [public];
        let mut package = signed(&secret);
        let good = package.signature.clone().unwrap();
        let url_safe = good.replace('+', "-").replace('/', "_");
        for bad in [
            "",
            "not base64!",
            &STANDARD.encode("not a signature"),
            &STANDARD.encode([0xff, 0xfe]),
            good.trim_end_matches('='),
            &"A".repeat(MAX_SIGNATURE_CHARS + 4),
        ] {
            package.signature = Some(bad.to_string());
            assert_eq!(code(check(&package, &keys)), "KS-PKG-611", "{bad:.40}");
        }
        if url_safe != good {
            package.signature = Some(url_safe);
            assert_eq!(
                code(check(&package, &keys)),
                "KS-PKG-611",
                "the other alphabet"
            );
        }
        package.signature = None;
        assert_eq!(code(check(&package, &keys)), "KS-PKG-610");
        assert_eq!(check(&package, &[]).unwrap(), Signed::Unsigned);
    }

    #[test]
    fn only_an_ed25519_key_signs_or_verifies() {
        let other = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::SlhDsa).unwrap();
        let file = other.sk.to_box(None).unwrap().into_string();
        assert_eq!(secret_key(&file, None).unwrap_err().code, "KS-PKG-615");
        assert_eq!(
            public_key(&other.pk.to_base64()).unwrap_err().code,
            "KS-PKG-616"
        );
        for bad in ["", "RWQ", "not a key", &"A".repeat(56)] {
            assert_eq!(public_key(bad).unwrap_err().code, "KS-PKG-616", "{bad}");
        }
        // A signature of the other kind is told as that, whatever keys are trusted.
        let theirs = minisign::sign(
            None,
            &other.sk,
            Cursor::new(b"sha256:00"),
            Some("pluginId=procurement version=1.0.0"),
            None,
        )
        .unwrap();
        let mut package = package();
        package.signature = Some(STANDARD.encode(theirs.into_string()));
        let (_, ours) = pair();
        let e = check(&package, &[ours]).unwrap_err();
        assert_eq!(e.code, "KS-PKG-611");
        assert!(e.message.contains("Ed25519"), "{}", e.message);
        // A `.pub` file as minisign writes it, and its last line alone.
        let (_, public) = pair();
        let line = public.to_base64();
        let file = format!("untrusted comment: minisign public key\n{line}\n");
        assert!(public_key(&file).unwrap() == public && public_key(&line).unwrap() == public);
    }

    #[test]
    fn a_key_with_a_password_needs_it_and_nothing_is_asked() {
        let pair = KeyPair::generate_encrypted_keypair(
            KeyAlgorithm::Ed25519,
            Some("correct horse".into()),
        )
        .unwrap();
        let file = pair.sk.to_box(None).unwrap().into_string();
        assert!(is_encrypted(&file));
        assert_eq!(secret_key(&file, None).unwrap_err().code, "KS-PKG-615");
        let wrong = Secret::new("battery staple");
        let e = secret_key(&file, Some(&wrong)).unwrap_err();
        assert_eq!(e.code, "KS-PKG-615");
        assert!(!e.message.contains("battery"), "{}", e.message);
        let key = secret_key(&file, Some(&Secret::new("correct horse"))).unwrap();
        assert_eq!(public_of(&key).unwrap(), pair.pk.to_base64());

        let (plain, _) = self::pair();
        let file = plain.to_box(None).unwrap().into_string();
        assert!(!is_encrypted(&file));
        secret_key(&file, None).unwrap();
        assert_eq!(
            secret_key("not a key file", None).unwrap_err().code,
            "KS-PKG-615"
        );
    }

    #[test]
    fn an_environment_says_what_it_asks_of_a_package() {
        let (secret, public) = pair();
        let (_, other) = pair();
        let (ours, theirs) = (public.to_base64(), other.to_base64());
        let unsigned = package();
        let signed = signed(&secret);

        // It asks for nothing: any package, and a signature is checked where it can be.
        assert_eq!(
            check_for(&unsigned, &env(false, &[])).unwrap(),
            Signed::Unsigned
        );
        assert_eq!(
            check_for(&unsigned, &env(false, &[&ours])).unwrap(),
            Signed::Unsigned
        );
        assert_eq!(
            check_for(&signed, &env(false, &[])).unwrap(),
            Signed::Unchecked
        );
        assert!(matches!(
            check_for(&signed, &env(false, &[&ours])).unwrap(),
            Signed::By(_)
        ));
        assert_eq!(
            code(check_for(&signed, &env(false, &[&theirs]))),
            "KS-PKG-612"
        );

        // It requires one: signed, by one of its keys, and it must list some.
        assert!(matches!(
            check_for(&signed, &env(true, &[&theirs, &ours])).unwrap(),
            Signed::By(_)
        ));
        assert_eq!(
            code(check_for(&unsigned, &env(true, &[&ours]))),
            "KS-PKG-610"
        );
        assert_eq!(
            code(check_for(&signed, &env(true, &[&theirs]))),
            "KS-PKG-612"
        );
        assert_eq!(code(check_for(&signed, &env(true, &[]))), "KS-ENV-008");
        assert_eq!(code(check_for(&unsigned, &env(true, &[]))), "KS-ENV-008");
        assert_eq!(code(check_for(&signed, &env(true, &["RWQ"]))), "KS-PKG-616");
        let e = check_for(&unsigned, &env(true, &[&ours])).unwrap_err();
        assert_eq!(e.env.as_deref(), Some("prod"));
    }
}
