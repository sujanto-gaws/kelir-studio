//! Packages (KARF §7): an app at one version as one file that can be checked
//! anywhere.
//!
//! [`build`] makes `<pluginId>-<version>.kelir` from a working copy, the same
//! bytes for the same content (R-29). [`verify`] reads one from anywhere, so it
//! trusts nothing in it: it takes only the entries the manifest lists, of a
//! bounded size, and recomputes the checksum as PMS 1.1.0 §2.1 has it (R-31).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::{Cursor, Read, Write as _};

use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};
use sha2::{Digest as _, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::canonical;
use crate::error::{KsError, Result};
use crate::git;
use crate::model::DefRef;
use crate::numbers;
use crate::workspace::{App, MANIFEST};

/// What a package's file name ends with.
pub const EXTENSION: &str = "kelir";

/// More than any app has, and few enough to read.
const MAX_ENTRIES: usize = 10_000;
/// A definition is some kilobytes. This is what one entry may unpack to.
const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
/// What a whole package may unpack to.
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

/// A package as [`build`] made it.
#[derive(Debug)]
pub struct Package {
    /// `<pluginId>-<version>.kelir`.
    pub file_name: String,
    pub bytes: Vec<u8>,
    pub checksum: String,
    /// R-31's listing: a line per file.
    pub listing: String,
}

/// A package whose checksum holds.
#[derive(Debug)]
pub struct Verified {
    pub plugin_id: String,
    pub version: String,
    /// The stored manifest, `checksum` and `signature` in it.
    pub manifest: Map<String, Value>,
    pub checksum: String,
    pub listing: String,
    /// The base64 of a minisign signature file, when the package has one.
    pub signature: Option<String>,
    /// Every file by its path, `plugin.json` among them.
    pub files: BTreeMap<String, Vec<u8>>,
}

fn refuse(code: &str, message: impl Into<String>) -> KsError {
    KsError::new(code, message)
}

/// RFC 8785, the JSON Canonicalization Scheme: members sorted by their names'
/// UTF-16 code units, no white space, the shortest escapes, and numbers as
/// ECMAScript writes them.
pub fn jcs(value: &Value) -> String {
    let mut out = String::new();
    write_jcs(&mut out, value);
    out
}

fn write_jcs(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&jcs_number(n)),
        Value::String(s) => write_jcs_string(out, s),
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs(out, item);
            }
            out.push(']');
        }
        Value::Object(members) => {
            let mut sorted: Vec<(&String, &Value)> = members.iter().collect();
            sorted.sort_by(|a, b| a.0.encode_utf16().cmp(b.0.encode_utf16()));
            out.push('{');
            for (i, (name, member)) in sorted.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_jcs_string(out, name);
                out.push(':');
                write_jcs(out, member);
            }
            out.push('}');
        }
    }
}

/// Every number is an IEEE 754 double in RFC 8785, so an integer too large to
/// be one exactly is written as the double nearest it.
fn jcs_number(n: &Number) -> String {
    const EXACT: u64 = 1 << 53;
    match (n.as_i64(), n.as_u64()) {
        (Some(i), _) if i.unsigned_abs() <= EXACT => i.to_string(),
        (_, Some(u)) if u <= EXACT => u.to_string(),
        _ => canonical::js_number(n.as_f64().expect("a JSON number is finite")),
    }
}

fn write_jcs_string(out: &mut String, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{09}' => out.push_str("\\t"),
            '\u{0a}' => out.push_str("\\n"),
            '\u{0c}' => out.push_str("\\f"),
            '\u{0d}' => out.push_str("\\r"),
            c if c < '\u{20}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// R-31: the listing of a package's files and the checksum of it. `files` are
/// the definition files by path. The manifest's line is of its RFC 8785 form
/// without its top-level `checksum` and `signature`, and of nothing else.
pub fn checksum(
    manifest: &Map<String, Value>,
    files: &BTreeMap<String, Vec<u8>>,
) -> (String, String) {
    let mut bare = manifest.clone();
    bare.remove("checksum");
    bare.remove("signature");
    let manifest_digest = hex(&Sha256::digest(jcs(&Value::Object(bare)).as_bytes()));
    // A `BTreeMap` of strings is in byte order, which is R-31's.
    let mut lines: BTreeMap<&str, String> = files
        .iter()
        .filter(|(path, _)| path.as_str() != MANIFEST)
        .map(|(path, bytes)| (path.as_str(), hex(&Sha256::digest(bytes))))
        .collect();
    lines.insert(MANIFEST, manifest_digest);
    let mut listing = String::new();
    for (path, digest) in lines {
        let _ = writeln!(listing, "{digest}  {path}");
    }
    let checksum = format!("sha256:{}", hex(&Sha256::digest(listing.as_bytes())));
    (listing, checksum)
}

/// Builds the package of a valid app. Nothing is written.
pub fn build(app: &App) -> Result<Package> {
    let Value::Object(mut manifest) = app.manifest() else {
        unreachable!("an app's manifest is an object");
    };
    for member in ["checksum", "signature"] {
        if manifest.contains_key(member) {
            return Err(refuse(
                "KS-PKG-605",
                format!("`{MANIFEST}` already has `{member}`, which only a package holds"),
            )
            .with_file(MANIFEST)
            .with_hint(format!("remove `{member}`; `kelir package` sets it")));
        }
    }
    let version = app.version().ok_or_else(|| {
        refuse("KS-PKG-605", "the manifest has no `version` to package").with_file(MANIFEST)
    })?;
    let definitions = app.definitions()?;
    if definitions.is_empty() {
        return Err(refuse(
            "KS-PKG-606",
            "the app lists no definition, and PMS 1.1.0 takes no empty package",
        )
        .with_file(MANIFEST));
    }
    // What is packaged is what is committed, so each file must already be in
    // the one form its content has (R-30).
    let not_canonical = |path: &str| {
        refuse("KS-PKG-601", format!("{path} is not in canonical form"))
            .with_file(path)
            .with_hint("run `kelir fmt`, and commit what it changes")
    };
    let read = |path: &str| {
        fs::read(app.root.join(path))
            .map_err(|e| refuse("KS-PKG-601", format!("cannot read {path}: {e}")).with_file(path))
    };
    let stored = read(MANIFEST)?;
    if stored != canonical::to_bytes(None, &Value::Object(manifest.clone())) {
        return Err(not_canonical(MANIFEST));
    }
    // What `verify` would refuse is not built (PMS S5 and S6, §2.1).
    if let Some((number, why)) = numbers::first_refused(&stored) {
        return Err(refuse(
            "KS-PKG-602",
            format!("`{MANIFEST}` holds the number `{number}`: {why}"),
        )
        .with_file(MANIFEST));
    }
    if manifest.contains_key("assets") {
        return Err(refuse(
            "KS-PKG-602",
            format!("`{MANIFEST}` has `assets`, which a package of definitions holds no file for (PMS S6)"),
        )
        .with_file(MANIFEST)
        .with_hint("remove `assets`"));
    }
    let mut files = BTreeMap::new();
    for r in &definitions {
        let path = r.path();
        let bytes = read(&path)?;
        let value: Value = serde_json::from_slice(&bytes).map_err(|_| not_canonical(&path))?;
        if canonical::to_bytes(Some(r.kind), &value) != bytes {
            return Err(not_canonical(&path));
        }
        files.insert(path, bytes);
    }

    let (listing, checksum) = checksum(&manifest, &files);
    manifest.insert("checksum".into(), Value::String(checksum.clone()));
    files.insert(
        MANIFEST.into(),
        canonical::to_bytes(None, &Value::Object(manifest)),
    );
    Ok(Package {
        file_name: format!("{}-{version}.{EXTENSION}", app.plugin_id()?),
        bytes: zip(&files)?,
        checksum,
        listing,
    })
}

/// R-29: deflate, entries in byte order of their path, every time
/// 1980-01-01T00:00:00, mode 0644, and no extra field.
fn zip(files: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let failed =
        |e: &dyn std::fmt::Display| refuse("KS-PKG-605", format!("cannot write the package: {e}"));
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(6))
        .last_modified_time(DateTime::default())
        // Left unset, this is the system the package was built on, and the
        // same commit would be other bytes on Windows.
        .system(zip::System::Unix)
        .unix_permissions(0o644);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (path, bytes) in files {
        writer
            .start_file(path.as_str(), options)
            .map_err(|e| failed(&e))?;
        writer.write_all(bytes).map_err(|e| failed(&e))?;
    }
    Ok(writer.finish().map_err(|e| failed(&e))?.into_inner())
}

/// With `sign`'s output as `signature`, the same package signed (R-32). The
/// checksum does not cover `signature`, so it stays as it was.
pub fn with_signature(package: &Package, signature: &str) -> Result<Package> {
    let verified = verify(&package.bytes)?;
    let mut manifest = verified.manifest;
    manifest.insert("signature".into(), Value::String(signature.into()));
    let mut files = verified.files;
    files.insert(
        MANIFEST.into(),
        canonical::to_bytes(None, &Value::Object(manifest)),
    );
    Ok(Package {
        file_name: package.file_name.clone(),
        bytes: zip(&files)?,
        checksum: package.checksum.clone(),
        listing: package.listing.clone(),
    })
}

/// R-33, the checksum's half: what `bytes` hold, if it is a package whose
/// checksum is the one its content has. A signature is returned, not judged.
pub fn verify(bytes: &[u8]) -> Result<Verified> {
    let not_a_package = |why: String| {
        refuse("KS-PKG-605", format!("this is not a package: {why}"))
            .with_hint("a package is what `kelir package` writes")
    };
    let mut archive =
        ZipArchive::new(Cursor::new(bytes)).map_err(|e| not_a_package(e.to_string()))?;
    if archive.len() > MAX_ENTRIES {
        return Err(not_a_package(format!("it has {} entries", archive.len())));
    }
    let names = entry_names(bytes).map_err(|why| not_a_package(why.into()))?;
    for (i, name) in names.iter().enumerate() {
        if names[..i].contains(name) {
            return Err(not_a_package(format!(
                "it holds `{}` twice",
                String::from_utf8_lossy(name)
            )));
        }
    }
    if names.len() != archive.len() {
        return Err(not_a_package("its directory can be read two ways".into()));
    }
    let mut files: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut total = 0;
    for (index, walked) in names.iter().enumerate() {
        let entry = archive
            .by_index(index)
            .map_err(|e| not_a_package(e.to_string()))?;
        // The library and `entry_names` read one directory.
        if entry.name_raw() != *walked {
            return Err(not_a_package("its directory can be read two ways".into()));
        }
        // The name as its bytes are, with no decoding that could make two names one.
        let name = std::str::from_utf8(entry.name_raw())
            .map_err(|_| not_a_package("an entry's name is not UTF-8".into()))?
            .to_string();
        if entry.is_dir() || entry.is_symlink() {
            return Err(not_a_package(format!("`{name}` is not a file")));
        }
        // The size an entry claims is not believed: reading stops at the limit.
        let mut content = Vec::new();
        entry
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut content)
            .map_err(|e| not_a_package(format!("`{name}` cannot be read: {e}")))?;
        total += content.len() as u64;
        if content.len() as u64 > MAX_ENTRY_BYTES || total > MAX_TOTAL_BYTES {
            return Err(not_a_package(format!(
                "`{name}` is larger than a package may hold"
            )));
        }
        // No name is there twice: `entry_names` saw to it.
        files.insert(name, content);
    }

    let stored = files
        .get(MANIFEST)
        .ok_or_else(|| not_a_package(format!("it has no `{MANIFEST}`")))?;
    let manifest = strict_object(stored)?;
    let text = |name: &str| {
        manifest
            .get(name)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                refuse(
                    "KS-PKG-602",
                    format!("the package's manifest has no `{name}`"),
                )
                .with_file(MANIFEST)
            })
    };
    let plugin_id = text("pluginId")?;
    let version = text("version")?;
    let stated = text("checksum")?;
    let signature = match manifest.get("signature") {
        None => None,
        Some(Value::String(s)) => Some(s.clone()),
        Some(_) => {
            return Err(
                refuse("KS-PKG-602", "the manifest's `signature` is not a string")
                    .with_file(MANIFEST),
            );
        }
    };

    // PMS S6 (§2.1, R-2): a manifest with no entrypoint has no code for an
    // event to call, and no file for an asset.
    if !manifest.contains_key("entrypoints") {
        let refused = |member: &str, why: &str| {
            refuse(
                "KS-PKG-602",
                format!("the package's manifest is refused: `{member}` {why} (PMS S6)"),
            )
            .with_file(MANIFEST)
        };
        if manifest.contains_key("assets") {
            return Err(refused(
                "assets",
                "is not for a package of definitions, which holds no such file",
            ));
        }
        match manifest.get("events") {
            None => {}
            Some(Value::Array(events)) if events.is_empty() => {}
            Some(_) => {
                return Err(refused(
                    "events",
                    "holds an entry, and a package of definitions has no handler",
                ));
            }
        }
    }

    // R-30: the manifest and the files it lists, and nothing else.
    let app = App::from_manifest(manifest.clone()).map_err(|e| {
        refuse(
            "KS-PKG-602",
            format!("the package's manifest cannot be read: {}", e.message),
        )
        .with_file(MANIFEST)
    })?;
    // A path is made of a key, and a package is unpacked by its paths: a key
    // that is no file name (R-3) could name a file outside the package.
    // `definitions` refuses one.
    let definitions = app
        .definitions()
        .map_err(|e| not_a_package(e.message.clone()))?;
    let mut listed: Vec<String> = definitions.iter().map(DefRef::path).collect();
    listed.push(MANIFEST.into());
    if let Some(missing) = listed.iter().find(|path| !files.contains_key(*path)) {
        return Err(not_a_package(format!(
            "the manifest lists `{missing}`, which is not in it"
        )));
    }
    if let Some(extra) = files.keys().find(|path| !listed.contains(path)) {
        return Err(not_a_package(format!(
            "it holds `{extra}`, which the manifest does not list"
        )));
    }

    let (listing, actual) = checksum(&manifest, &files);
    if stated != actual {
        return Err(refuse(
            "KS-PKG-603",
            format!("{plugin_id} {version}: the checksum does not hold; the package was changed after it was built"),
        )
        .with_hint(format!("the manifest says {stated}, and the content has {actual}")));
    }
    Ok(Verified {
        plugin_id,
        version,
        manifest,
        checksum: actual,
        listing,
        signature,
        files,
    })
}

/// The name of every entry, from the ZIP's directory as it is written.
///
/// The library that unpacks keeps one of two entries with the same name and
/// says nothing, and another tool may keep the other, so the checksum would
/// hold for content that tool never shows. Each name is also compared with the
/// one before the entry's own data, which a reader that does not use the
/// directory goes by.
fn entry_names(bytes: &[u8]) -> std::result::Result<Vec<&[u8]>, &'static str> {
    const END: &[u8] = b"PK\x05\x06";
    let cut = "it is cut short";
    let u16_at = |at: usize| {
        bytes
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]) as usize)
            .ok_or(cut)
    };
    let u32_at = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
            .ok_or(cut)
    };
    // The end record is the last thing in the file, with no comment after
    // it, on one disk, and the directory ends where it begins. Readers differ
    // in which end record they take when there is more than one candidate, so
    // a package leaves them no choice.
    let end = bytes
        .len()
        .checked_sub(22)
        .filter(|at| bytes[*at..].starts_with(END))
        .ok_or("it does not end with a ZIP directory's end record")?;
    let (count, size, mut at) = (u16_at(end + 10)?, u32_at(end + 12)?, u32_at(end + 16)?);
    if count == usize::from(u16::MAX) || at == u32::MAX as usize || size == u32::MAX as usize {
        return Err("it is a ZIP64 archive, which no package is");
    }
    if u16_at(end + 4)? != 0 || u16_at(end + 6)? != 0 || u16_at(end + 8)? != count {
        return Err("it is one part of an archive in several");
    }
    if at.checked_add(size) != Some(end) {
        return Err("its directory does not end where its end record begins");
    }
    let mut names = Vec::with_capacity(count);
    for _ in 0..count {
        if bytes.get(at..at + 4) != Some(b"PK\x01\x02") {
            return Err("its directory is damaged");
        }
        let (name_len, extra, comment) = (u16_at(at + 28)?, u16_at(at + 30)?, u16_at(at + 32)?);
        let name = bytes.get(at + 46..at + 46 + name_len).ok_or(cut)?;
        let local = u32_at(at + 42)?;
        if bytes.get(local..local + 4) != Some(b"PK\x03\x04") {
            return Err("an entry is not where the directory says");
        }
        let local_len = u16_at(local + 26)?;
        if bytes.get(local + 30..local + 30 + local_len) != Some(name) {
            return Err("an entry has one name in the directory and another at its data");
        }
        names.push(name);
        at += 46 + name_len + extra + comment;
    }
    Ok(names)
}

/// A stored manifest, refused where two readers could take it differently: a
/// byte-order mark, a member named twice in one object, or a number that
/// RFC 8785 does not write the same for every reader (PMS 1.1.0 §2.1). The
/// checksum is of the manifest as parsed, so it must parse one way.
fn strict_object(bytes: &[u8]) -> Result<Map<String, Value>> {
    let bad = |why: String| {
        refuse(
            "KS-PKG-602",
            format!("the package's manifest is refused: {why}"),
        )
        .with_file(MANIFEST)
    };
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(bad("it begins with a byte-order mark".into()));
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let value = Strict
        .deserialize(&mut de)
        .map_err(|e| bad(e.to_string()))?;
    de.end().map_err(|e| bad(e.to_string()))?;
    // PMS S5 (§2.1, R-2): before RFC 8785 writes it, as a member named twice is.
    if let Some((number, why)) = numbers::first_refused(bytes) {
        return Err(bad(format!("the number `{number}`: {why}")));
    }
    match value {
        Value::Object(members) => Ok(members),
        _ => Err(bad("it is not a JSON object".into())),
    }
}

/// Reads any JSON value, and fails on an object that names a member twice.
struct Strict;

impl<'de> DeserializeSeed<'de> for Strict {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, d: D) -> std::result::Result<Value, D::Error> {
        d.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a JSON value")
    }

    fn visit_bool<E>(self, v: bool) -> std::result::Result<Value, E> {
        Ok(Value::Bool(v))
    }

    fn visit_i64<E>(self, v: i64) -> std::result::Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E>(self, v: u64) -> std::result::Result<Value, E> {
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        Number::from_f64(v)
            .map(Value::Number)
            .ok_or_else(|| E::custom("a number that is not finite"))
    }

    fn visit_str<E>(self, v: &str) -> std::result::Result<Value, E> {
        Ok(Value::String(v.into()))
    }

    fn visit_unit<E>(self) -> std::result::Result<Value, E> {
        Ok(Value::Null)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> std::result::Result<Value, A::Error> {
        let mut items = Vec::new();
        while let Some(item) = seq.next_element_seed(Strict)? {
            items.push(item);
        }
        Ok(Value::Array(items))
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> std::result::Result<Value, A::Error> {
        let mut members = Map::new();
        while let Some(name) = map.next_key::<String>()? {
            let value = map.next_value_seed(Strict)?;
            if members.insert(name.clone(), value).is_some() {
                return Err(de::Error::custom(format!("`{name}` is there twice")));
            }
        }
        Ok(Value::Object(members))
    }
}

/// What git must say before a version is packaged (R-34, FR-PKG-005).
///
/// A package is of a commit: the tree is clean unless `allow_dirty`. And a
/// version is packaged once: where the tag `<pluginId>@<version>` exists, only
/// its own commit builds that version again, and no version at or below one
/// already tagged is built anywhere else.
pub fn check_release(app: &App, allow_dirty: bool) -> Result<()> {
    let dirty = |what: String| {
        refuse("KS-PKG-607", what).with_hint(
            "commit or stash the changes; `--allow-dirty` packages the files as they are",
        )
    };
    let changes = git::changes(&app.root);
    let clean = match &changes {
        Some(changes) => changes.is_empty(),
        None => false,
    };
    if !allow_dirty {
        match &changes {
            None => {
                return Err(dirty(
                    "this is not a git repository, so the package would be of no commit".into(),
                ));
            }
            Some(changes) if !changes.is_empty() => {
                let first = changes.keys().next().expect("it is not empty");
                let more = match changes.len() - 1 {
                    0 => String::new(),
                    n => format!(" and {n} more"),
                };
                return Err(dirty(format!("{first}{more} differ from the last commit")));
            }
            Some(_) => {}
        }
    }
    let id = app.plugin_id()?;
    let Some(version) = app.version().and_then(|v| semver::Version::parse(v).ok()) else {
        return Ok(());
    };
    let Some(tags) = git::run(&app.root, &["tag", "--list", &format!("{id}@*")], "") else {
        return Ok(());
    };
    let commit = |name: &str| {
        git::run(&app.root, &["rev-list", "-n", "1", name, "--"], "").map(|s| s.trim().to_string())
    };
    let prefix = format!("{id}@");
    let tagged: Vec<(semver::Version, &str)> = tags
        .lines()
        .filter_map(|tag| {
            Some((
                semver::Version::parse(tag.strip_prefix(&prefix)?).ok()?,
                tag,
            ))
        })
        .collect();
    if let Some((_, tag)) = tagged.iter().find(|(v, _)| *v == version) {
        // The tagged commit, clean, has the content the tag names.
        if clean && commit(tag).is_some() && commit(tag) == commit("HEAD") {
            return Ok(());
        }
        return Err(refuse(
            "KS-PKG-604",
            format!("{id} {version} is already tagged ({tag}), and a version is packaged once"),
        )
        .with_file(MANIFEST)
        .with_hint(
            "raise `version` in plugin.json; or check out the tag to build that package again",
        ));
    }
    if let Some((newest, tag)) = tagged.iter().max_by(|a, b| a.0.cmp(&b.0))
        && *newest > version
    {
        return Err(refuse(
            "KS-PKG-604",
            format!("{id} {version} is lower than {newest}, which is already tagged ({tag})"),
        )
        .with_file(MANIFEST)
        .with_hint(format!("set `version` in plugin.json above {newest}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::Path;
    use std::process::Command;

    /// The test app, copied to where a test may change it.
    fn app() -> (tempfile::TempDir, App) {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/apps/procurement");
        let dir = tempfile::tempdir().unwrap();
        copy(&source, dir.path());
        let app = App::open(dir.path()).unwrap();
        (dir, app)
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
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn committed() -> (tempfile::TempDir, App) {
        let (dir, app) = app();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-qm", "one"]);
        (dir, app)
    }

    fn code<T: std::fmt::Debug>(result: Result<T>) -> String {
        result.expect_err("it is refused").code.clone()
    }

    /// A package of these files, whatever they are, stating `manifest`'s checksum.
    fn packed(manifest: &Map<String, Value>, files: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
        let mut files = files.clone();
        files.insert(
            MANIFEST.into(),
            canonical::to_bytes(None, &Value::Object(manifest.clone())),
        );
        zip(&files).unwrap()
    }

    #[test]
    fn jcs_is_rfc_8785() {
        // RFC 8785 §3.2.2 and §3.2.3: its own examples.
        let input: Value = serde_json::from_str(
            r#"{"numbers":[333333333.33333329,1E30,4.50,2e-3,0.000000000000000000000000001],
                "string":"\u20ac$\u000F\u000aA'\u0042\u0022\u005c\\\"\/","literals":[null,true,false]}"#,
        )
        .unwrap();
        assert_eq!(
            jcs(&input),
            "{\"literals\":[null,true,false],\"numbers\":[333333333.3333333,1e+30,4.5,0.002,1e-27],\
             \"string\":\"€$\\u000f\\nA'B\\\"\\\\\\\\\\\"/\"}"
        );
        let sorted: Value = serde_json::from_str(
            r#"{"\u20ac":"Euro Sign","\r":"Carriage Return","\ufb33":"Hebrew Letter Dalet With Dagesh",
                "1":"One","\ud83d\ude00":"Emoji: Grinning Face","\u0080":"Control","\u00f6":"Latin Small Letter O With Diaeresis"}"#,
        )
        .unwrap();
        let Value::Object(expected) = serde_json::from_str::<Value>(&jcs(&sorted)).unwrap() else {
            panic!("an object");
        };
        let order: Vec<&str> = expected.values().map(|v| v.as_str().unwrap()).collect();
        assert_eq!(
            order,
            [
                "Carriage Return",
                "One",
                "Control",
                "Latin Small Letter O With Diaeresis",
                "Euro Sign",
                "Emoji: Grinning Face",
                "Hebrew Letter Dalet With Dagesh"
            ]
        );
        // An integer past 2^53 is the double nearest it; one within is itself.
        assert_eq!(
            jcs(&json!([9007199254740992u64, 9007199254740993u64, -5, 1.0])),
            "[9007199254740992,9007199254740992,-5,1]"
        );
    }

    #[test]
    fn the_checksum_covers_the_manifest_but_for_its_own_two_members() {
        let (_dir, app) = app();
        let built = build(&app).unwrap();
        let verified = verify(&built.bytes).unwrap();
        let files = verified.files.clone();
        let of = |change: &dyn Fn(&mut Map<String, Value>)| {
            let mut m = verified.manifest.clone();
            change(&mut m);
            checksum(&m, &files).1
        };
        let same = built.checksum.clone();
        assert_eq!(of(&|_| {}), same);
        assert_eq!(
            of(&|m| drop(m.insert("checksum".into(), json!("sha256:00")))),
            same
        );
        assert_eq!(
            of(&|m| drop(m.insert("signature".into(), json!("abc")))),
            same
        );
        assert_eq!(of(&|m| drop(m.remove("checksum"))), same);
        // Everything else is covered, a nested `checksum` among it.
        for (name, value) in [
            ("name", json!("Another")),
            ("version", json!("1.0.1")),
            ("kelirVersion", json!(">=9")),
            ("permissions", json!(["document:read"])),
            (
                "dependencies",
                json!([{ "pluginId": "x", "checksum": "y" }]),
            ),
        ] {
            assert_ne!(
                of(&|m| drop(m.insert(name.into(), value.clone()))),
                same,
                "{name}"
            );
        }
        // The listing is `sha256sum`'s, in byte order, the manifest among the others.
        let paths: Vec<&str> = built
            .listing
            .lines()
            .map(|l| l.split_once("  ").unwrap().1)
            .collect();
        let mut sorted = paths.clone();
        sorted.sort_unstable();
        assert_eq!(paths, sorted);
        assert!(paths.contains(&MANIFEST) && paths.len() == 13, "{paths:?}");
        assert!(
            built
                .listing
                .lines()
                .all(|l| l.len() > 66 && l.as_bytes()[64..66] == *b"  ")
        );
    }

    #[test]
    fn the_same_content_is_the_same_bytes_laid_out_as_r29_says() {
        let (_dir, app) = app();
        let built = build(&app).unwrap();
        assert_eq!(built.file_name, "procurement-1.0.0.kelir");
        assert_eq!(build(&app).unwrap().bytes, built.bytes);
        let (_other, again) = self::app();
        assert_eq!(
            build(&again).unwrap().bytes,
            built.bytes,
            "wherever the app is"
        );

        // The central directory, read here by hand.
        let b = &built.bytes;
        let u16_at = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]) as usize;
        let u32_at =
            |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) as usize;
        let end = b.len() - 22;
        assert_eq!(&b[end..end + 4], b"PK\x05\x06", "no archive comment");
        let (count, mut at) = (u16_at(end + 10), u32_at(end + 16));
        let mut names = Vec::new();
        for _ in 0..count {
            assert_eq!(&b[at..at + 4], b"PK\x01\x02");
            assert_eq!(u16_at(at + 10), 8, "deflate");
            assert_eq!(
                (u16_at(at + 12), u16_at(at + 14)),
                (0, 0x21),
                "1980-01-01T00:00:00"
            );
            assert_eq!(
                (u16_at(at + 30), u16_at(at + 32)),
                (0, 0),
                "no extra field, no comment"
            );
            assert_eq!(u32_at(at + 38) >> 16, 0o100644);
            let (name_len, local) = (u16_at(at + 28), u32_at(at + 42));
            names.push(String::from_utf8(b[at + 46..at + 46 + name_len].to_vec()).unwrap());
            assert_eq!(&b[local..local + 4], b"PK\x03\x04");
            assert_eq!((u16_at(local + 10), u16_at(local + 12)), (0, 0x21));
            assert_eq!(u16_at(local + 28), 0, "no extra field");
            at += 46 + name_len;
        }
        let mut sorted = names.clone();
        sorted.sort_unstable();
        assert_eq!(names, sorted);
        assert_eq!(names.len(), 13);
    }

    #[test]
    fn a_package_holds_the_files_as_they_are_and_the_manifest_with_its_checksum() {
        let (dir, app) = app();
        let built = build(&app).unwrap();
        let verified = verify(&built.bytes).unwrap();
        assert_eq!(
            (verified.plugin_id.as_str(), verified.version.as_str()),
            ("procurement", "1.0.0")
        );
        assert_eq!(verified.checksum, built.checksum);
        assert_eq!(verified.signature, None);
        for (path, bytes) in &verified.files {
            if path != MANIFEST {
                assert_eq!(*bytes, fs::read(dir.path().join(path)).unwrap(), "{path}");
            }
        }
        let mut manifest = verified.manifest.clone();
        assert_eq!(manifest.remove("checksum"), Some(json!(built.checksum)));
        assert_eq!(Value::Object(manifest), app.manifest());
    }

    #[test]
    fn what_is_not_ready_is_not_packaged() {
        let (dir, app) = app();
        let form = dir.path().join("forms/supplier_note.json");
        let text = fs::read_to_string(&form).unwrap();
        fs::write(&form, text.replace("\n  ", "\n    ")).unwrap();
        let e = build(&app).unwrap_err();
        assert_eq!(
            (e.code.as_str(), e.file.as_deref()),
            ("KS-PKG-601", Some("forms/supplier_note.json"))
        );
        fs::write(&form, &text).unwrap();
        build(&app).unwrap();

        let manifest = dir.path().join(MANIFEST);
        let stored = fs::read_to_string(&manifest).unwrap();
        fs::write(&manifest, format!("{stored}\n")).unwrap();
        assert_eq!(code(build(&App::open(dir.path()).unwrap())), "KS-PKG-601");

        let Value::Object(mut m) = app.manifest() else {
            panic!()
        };
        for member in ["checksum", "signature"] {
            let mut with = m.clone();
            with.insert(member.into(), json!("x"));
            fs::write(&manifest, canonical::to_bytes(None, &Value::Object(with))).unwrap();
            assert_eq!(
                code(build(&App::open(dir.path()).unwrap())),
                "KS-PKG-605",
                "{member}"
            );
        }
        m.insert("definitions".into(), json!({}));
        fs::write(&manifest, canonical::to_bytes(None, &Value::Object(m))).unwrap();
        assert_eq!(code(build(&App::open(dir.path()).unwrap())), "KS-PKG-606");
    }

    #[test]
    fn one_changed_byte_anywhere_fails_the_checksum() {
        let (_dir, app) = app();
        let verified = verify(&build(&app).unwrap().bytes).unwrap();
        let mut definitions = verified.files.clone();
        definitions.remove(MANIFEST);
        assert!(
            verify(&packed(&verified.manifest, &definitions)).is_ok(),
            "the helper packs a good one"
        );

        for path in definitions.keys() {
            let mut changed = definitions.clone();
            let bytes = changed.get_mut(path).unwrap();
            let last = bytes.len() - 2;
            bytes[last] ^= 0x01;
            assert_eq!(
                code(verify(&packed(&verified.manifest, &changed))),
                "KS-PKG-603",
                "{path}"
            );
        }
        for (name, value) in [
            ("version", json!("1.0.1")),
            ("name", json!("procurement ")),
            ("kelirVersion", json!(">=1.0.0")),
        ] {
            let mut manifest = verified.manifest.clone();
            assert_ne!(
                manifest.insert(name.into(), value.clone()),
                Some(value),
                "{name} changes"
            );
            assert_eq!(
                code(verify(&packed(&manifest, &definitions))),
                "KS-PKG-603",
                "{name}"
            );
        }
        let mut manifest = verified.manifest.clone();
        manifest.insert(
            "checksum".into(),
            json!(format!("sha256:{}", "0".repeat(64))),
        );
        assert_eq!(code(verify(&packed(&manifest, &definitions))), "KS-PKG-603");
    }

    #[test]
    fn a_package_holds_what_its_manifest_lists_and_nothing_else() {
        let (_dir, app) = app();
        let built = build(&app).unwrap();
        let verified = verify(&built.bytes).unwrap();
        let mut definitions = verified.files.clone();
        definitions.remove(MANIFEST);

        for extra in [
            "README.md",
            "forms/other.json",
            "../outside.json",
            "/etc/passwd",
            ".git/config",
            "forms/",
        ] {
            let mut more = definitions.clone();
            more.insert(extra.into(), b"{}".to_vec());
            assert_eq!(
                code(verify(&packed(&verified.manifest, &more))),
                "KS-PKG-605",
                "{extra}"
            );
        }
        let mut fewer = definitions.clone();
        fewer.remove("lists/supplier_notes.json");
        assert_eq!(
            code(verify(&packed(&verified.manifest, &fewer))),
            "KS-PKG-605"
        );
        assert_eq!(
            code(verify(&zip(&definitions).unwrap())),
            "KS-PKG-605",
            "no manifest"
        );
        assert_eq!(code(verify(b"not a zip")), "KS-PKG-605");
        assert_eq!(
            code(verify(&built.bytes[..built.bytes.len() - 30])),
            "KS-PKG-605",
            "cut short"
        );

        // One name twice: `lists/supplier_notes.json` renamed, in both headers, to its neighbour's length-mate.
        let mut twice = built.bytes.clone();
        let (from, to) = (
            b"menus/procurement_suppliers.json",
            b"menus/procurement_supplierz.json",
        );
        assert_eq!(
            code(verify(&replace(&mut twice, from, to))),
            "KS-PKG-605",
            "an unlisted name"
        );
        // One name twice. The manifest lists `menus/aa.json` alone, and the
        // entry beside it is renamed to that in both of its headers.
        let mut manifest = verified.manifest.clone();
        manifest["definitions"]["menus"]
            .as_array_mut()
            .unwrap()
            .push(json!("aa"));
        let mut pair = definitions.clone();
        pair.insert("menus/aa.json".into(), b"{}".to_vec());
        pair.insert("menus/ab.json".into(), b"[]".to_vec());
        let mut doubled = packed(&manifest, &pair);
        let e = verify(&replace(&mut doubled, b"menus/ab.json", b"menus/aa.json")).unwrap_err();
        assert_eq!(e.code, "KS-PKG-605");
        assert!(e.message.contains("twice"), "{}", e.message);

        // One entry under two names: the directory's, and another before its data.
        let mut split = packed(&manifest, &pair);
        let at = split
            .windows(13)
            .position(|w| w == b"menus/aa.json")
            .unwrap();
        split[at + 7] = b'z';
        let e = verify(&split).unwrap_err();
        assert_eq!(e.code, "KS-PKG-605");
        assert!(e.message.contains("another at its data"), "{}", e.message);

        // A key that is a path out of the package, with the entry it names.
        for key in ["../../outside", "a/b", "..", "nul"] {
            let mut manifest = verified.manifest.clone();
            manifest["definitions"]["menus"]
                .as_array_mut()
                .unwrap()
                .push(json!(key));
            let mut out = definitions.clone();
            out.insert(format!("menus/{key}.json"), b"{}".to_vec());
            let e = verify(&packed(&manifest, &out)).unwrap_err();
            assert_eq!(e.code, "KS-PKG-602", "{key}");
            assert!(
                e.message.contains("cannot be a file's name"),
                "{}",
                e.message
            );
        }

        // Anything after the end record gives a reader a second place to look
        // for one: a comment, declared or not.
        let mut trailed = built.bytes.clone();
        trailed.push(b'x');
        let e = verify(&trailed).unwrap_err();
        assert_eq!(e.code, "KS-PKG-605");
        let mut commented = built.bytes.clone();
        let end = commented.len() - 22;
        commented[end + 20] = 1;
        commented.push(b'x');
        assert!(
            ZipArchive::new(Cursor::new(&commented[..])).is_ok(),
            "a ZIP other readers take"
        );
        let e = verify(&commented).unwrap_err();
        assert_eq!(e.code, "KS-PKG-605");
        assert!(e.message.contains("end record"), "{}", e.message);
        // A directory that is not the one the end record closes.
        let mut moved = built.bytes.clone();
        moved[end + 12] ^= 1;
        assert_eq!(code(verify(&moved)), "KS-PKG-605");
    }

    fn replace(bytes: &mut [u8], from: &[u8], to: &[u8]) -> Vec<u8> {
        assert_eq!(from.len(), to.len());
        let mut found = 0;
        let mut at = 0;
        while at + from.len() <= bytes.len() {
            if &bytes[at..at + from.len()] == from {
                bytes[at..at + from.len()].copy_from_slice(to);
                found += 1;
            }
            at += 1;
        }
        assert!(found >= 2, "the local header and the central one");
        bytes.to_vec()
    }

    #[test]
    fn a_manifest_two_readers_could_take_differently_is_refused() {
        let (_dir, app) = app();
        let verified = verify(&build(&app).unwrap().bytes).unwrap();
        let mut files = verified.files.clone();
        let good = String::from_utf8(files[MANIFEST].clone()).unwrap();
        let mut with = |manifest: Vec<u8>| {
            files.insert(MANIFEST.into(), manifest);
            verify(&zip(&files).unwrap())
        };
        assert!(with(good.clone().into_bytes()).is_ok());
        let mut marked = vec![0xEF, 0xBB, 0xBF];
        marked.extend(good.as_bytes());
        let e = with(marked).unwrap_err();
        assert_eq!(e.code, "KS-PKG-602");
        assert!(e.message.contains("byte-order mark"), "{}", e.message);
        // The second `version` is the one most readers keep, and the first the one some do.
        let twice = good.replacen("{\n", "{\n  \"version\": \"0.0.1\",\n", 1);
        assert_eq!(code(with(twice.into_bytes())), "KS-PKG-602");
        let nested = good.replacen(
            "\"definitions\": {",
            "\"definitions\": {\n    \"forms\": [],",
            1,
        );
        assert_ne!(nested, good);
        assert_eq!(code(with(nested.into_bytes())), "KS-PKG-602");
        assert_eq!(code(with(b"[]".to_vec())), "KS-PKG-602");
        assert_eq!(
            code(with(format!("{good}{good}").into_bytes())),
            "KS-PKG-602"
        );
        assert_eq!(
            code(with(
                good.replace("\"checksum\"", "\"checksun\"").into_bytes()
            )),
            "KS-PKG-602"
        );
    }

    /// PMS 1.1.0 §2.1, R-2: S5's numbers, and S6's `assets` and `events`.
    #[test]
    fn a_manifest_pms_refuses_is_neither_verified_nor_built() {
        let (dir, app) = app();
        let verified = verify(&build(&app).unwrap().bytes).unwrap();
        let good = String::from_utf8(verified.files[MANIFEST].clone()).unwrap();
        // Each with the checksum its content has, so only the rule refuses it.
        let with = |change: &str| {
            let text = good.replacen("{\n", &format!("{{\n  {change},\n"), 1);
            let mut manifest: Map<String, Value> = serde_json::from_str(&text).unwrap();
            let mut files = verified.files.clone();
            files.remove(MANIFEST);
            let (_, sum) = checksum(&manifest, &files);
            manifest.insert("checksum".into(), Value::String(sum.clone()));
            let stated = verified.checksum.as_str();
            files.insert(MANIFEST.into(), text.replace(stated, &sum).into_bytes());
            verify(&zip(&files).unwrap())
        };
        assert!(with("\"description\": \"x\"").is_ok());
        assert!(with("\"events\": []").is_ok());
        for (change, told) in [
            ("\"assets\": {}", "`assets`"),
            ("\"assets\": { \"icon\": \"icon.svg\" }", "`assets`"),
            (
                "\"events\": [{ \"event\": \"x\", \"handler\": \"y\" }]",
                "`events`",
            ),
            ("\"events\": {}", "`events`"),
            ("\"x\": -0", "`-0`"),
            ("\"x\": [9007199254740992]", "`9007199254740992`"),
            ("\"x\": { \"default\": 1.00000000000000000001 }", "`1.0000"),
            ("\"x\": 1e-400", "`1e-400`"),
        ] {
            let e = with(change).unwrap_err();
            assert_eq!(e.code, "KS-PKG-602", "{change}: {}", e.message);
            assert!(e.message.contains(told), "{change}: {}", e.message);
        }

        // And `kelir package` does not build what `kelir verify` would refuse.
        let path = dir.path().join(MANIFEST);
        let text = fs::read_to_string(&path).unwrap();
        let mut manifest: Value = serde_json::from_str(&text).unwrap();
        manifest["assets"] = json!({ "icon": "icon.svg" });
        fs::write(&path, canonical::to_bytes(None, &manifest)).unwrap();
        let e = build(&App::open(dir.path()).unwrap()).unwrap_err();
        assert_eq!(e.code, "KS-PKG-602");
        assert!(e.message.contains("`assets`"), "{}", e.message);
    }

    #[test]
    fn an_entry_that_unpacks_to_too_much_is_not_read_to_its_end() {
        let (_dir, app) = app();
        let verified = verify(&build(&app).unwrap().bytes).unwrap();
        let mut files = verified.files.clone();
        files.insert(
            "forms/supplier_note.json".into(),
            vec![b' '; MAX_ENTRY_BYTES as usize + 1],
        );
        let bomb = zip(&files).unwrap();
        assert!(bomb.len() < 1024 * 1024, "{} bytes hold 32 MiB", bomb.len());
        let e = verify(&bomb).unwrap_err();
        assert_eq!(e.code, "KS-PKG-605");
        assert!(
            e.message.contains("larger than a package may hold"),
            "{}",
            e.message
        );
    }

    #[test]
    fn a_version_is_packaged_from_a_commit_and_once() {
        let (dir, app) = app();
        let root = dir.path();
        assert_eq!(
            code(check_release(&app, false)),
            "KS-PKG-607",
            "no repository"
        );
        check_release(&app, true).unwrap();

        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["add", "-A"]);
        assert_eq!(
            code(check_release(&app, false)),
            "KS-PKG-607",
            "nothing committed"
        );
        git(root, &["commit", "-qm", "one"]);
        check_release(&app, false).unwrap();
        fs::write(root.join("notes.txt"), "x").unwrap();
        assert_eq!(
            code(check_release(&app, false)),
            "KS-PKG-607",
            "an untracked file"
        );
        check_release(&app, true).unwrap();
        fs::remove_file(root.join("notes.txt")).unwrap();

        // Tagged: its own commit builds it again, and nothing else does.
        git(root, &["tag", "procurement@1.0.0"]);
        git(root, &["tag", "other-app@9.0.0"]);
        git(root, &["tag", "v9.0.0"]);
        check_release(&app, false).unwrap();
        fs::write(root.join("notes.txt"), "x").unwrap();
        assert_eq!(
            code(check_release(&app, true)),
            "KS-PKG-604",
            "the tagged commit, changed"
        );
        git(root, &["add", "-A"]);
        git(root, &["commit", "-qm", "two"]);
        assert_eq!(
            code(check_release(&app, false)),
            "KS-PKG-604",
            "a later commit, the same version"
        );

        let set_version = |v: &str| {
            let Value::Object(mut m) = App::open(root).unwrap().manifest() else {
                panic!()
            };
            m.insert("version".into(), json!(v));
            fs::write(
                root.join(MANIFEST),
                canonical::to_bytes(None, &Value::Object(m)),
            )
            .unwrap();
            git(root, &["commit", "-qam", v]);
            App::open(root).unwrap()
        };
        assert_eq!(
            code(check_release(&set_version("0.9.0"), false)),
            "KS-PKG-604",
            "lower than a tag"
        );
        check_release(&set_version("1.0.1"), false).unwrap();
        git(root, &["tag", "procurement@2.0.0"]);
        assert_eq!(
            code(check_release(&set_version("1.5.0"), false)),
            "KS-PKG-604"
        );
        check_release(&set_version("2.0.1"), false).unwrap();
    }

    #[test]
    fn a_committed_app_is_packaged() {
        let (_dir, app) = committed();
        check_release(&app, false).unwrap();
        assert!(verify(&build(&app).unwrap().bytes).is_ok());
    }
}
