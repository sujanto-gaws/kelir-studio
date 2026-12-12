//! KARF §3.2: version ranges as node-semver comparator sets, and nothing else.
//!
//! Comparators `<`, `<=`, `>`, `>=`, `=` (or a bare version) are joined by
//! spaces (AND) and `||` (OR). Caret, tilde, hyphen and `x` ranges are refused
//! (`KS-WSP-011`), so the meaning is the same in Rust and TypeScript.

use std::fmt;

use semver::Version;

use crate::error::KsError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    text: String,
    sets: Vec<Vec<Comparator>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Comparator {
    op: Op,
    version: Version,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
}

impl Range {
    pub fn parse(text: &str) -> Result<Range, KsError> {
        let refuse = |why: &str| {
            KsError::new("KS-WSP-011", format!("version range `{text}` {why}"))
                .with_hint("use comparators only, e.g. \">=1.0.0 <2.0.0\" (KARF §3.2)")
        };
        let mut sets = Vec::new();
        for set in text.split("||") {
            let mut comparators = Vec::new();
            for token in set.split_whitespace() {
                if token == "-" {
                    return Err(refuse("uses a hyphen range"));
                }
                let (op, rest) = if let Some(r) = token.strip_prefix(">=") {
                    (Op::Ge, r)
                } else if let Some(r) = token.strip_prefix("<=") {
                    (Op::Le, r)
                } else if let Some(r) = token.strip_prefix('>') {
                    (Op::Gt, r)
                } else if let Some(r) = token.strip_prefix('<') {
                    (Op::Lt, r)
                } else if let Some(r) = token.strip_prefix('=') {
                    (Op::Eq, r)
                } else if token.starts_with('^') || token.starts_with('~') {
                    return Err(refuse("uses a caret or tilde range"));
                } else {
                    (Op::Eq, token)
                };
                let version = Version::parse(rest).map_err(|_| {
                    refuse(&format!(
                        "has `{token}`, which is not a comparator on a full version"
                    ))
                })?;
                comparators.push(Comparator { op, version });
            }
            if comparators.is_empty() {
                return Err(refuse("has an empty comparator set"));
            }
            sets.push(comparators);
        }
        Ok(Range {
            text: text.to_string(),
            sets,
        })
    }

    /// node-semver's `satisfies`: a pre-release matches only a set holding a
    /// comparator with a pre-release on the same `major.minor.patch`.
    pub fn matches(&self, v: &Version) -> bool {
        self.sets.iter().any(|set| {
            let all = set.iter().all(|c| match c.op {
                Op::Lt => v < &c.version,
                Op::Le => v <= &c.version,
                Op::Gt => v > &c.version,
                Op::Ge => v >= &c.version,
                Op::Eq => v == &c.version,
            });
            all && (v.pre.is_empty()
                || set.iter().any(|c| {
                    !c.version.pre.is_empty()
                        && (c.version.major, c.version.minor, c.version.patch)
                            == (v.major, v.minor, v.patch)
                }))
        })
    }
}

impl fmt::Display for Range {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> Version {
        Version::parse(s).unwrap()
    }

    #[test]
    fn comparator_sets_and_or() {
        let r = Range::parse(">=1.0.0 <2.0.0").unwrap();
        assert!(r.matches(&v("1.0.0")));
        assert!(r.matches(&v("1.9.9")));
        assert!(!r.matches(&v("2.0.0")));
        assert!(!r.matches(&v("0.9.0")));
        let r = Range::parse("=1.0.2 || >=1.2.0 <1.3.0").unwrap();
        assert!(r.matches(&v("1.0.2")));
        assert!(!r.matches(&v("1.1.0")));
        assert!(r.matches(&v("1.2.5")));
        assert!(Range::parse("1.0.0").unwrap().matches(&v("1.0.0")));
    }

    #[test]
    fn a_pre_release_matches_only_its_own_release_line() {
        let r = Range::parse(">=1.0.0 <2.0.0").unwrap();
        assert!(!r.matches(&v("1.1.0-rc.1")));
        let r = Range::parse(">=1.1.0-rc.0 <2.0.0").unwrap();
        assert!(r.matches(&v("1.1.0-rc.1")));
        assert!(!r.matches(&v("1.2.0-rc.1")));
    }

    #[test]
    fn caret_tilde_hyphen_and_x_ranges_are_refused() {
        for bad in [
            "^1.0.0",
            "~1.0.0",
            "1.0.0 - 2.0.0",
            "1.x",
            ">=1.0",
            "",
            ">=1.0.0 ||",
        ] {
            let e = Range::parse(bad).unwrap_err();
            assert_eq!(e.code, "KS-WSP-011", "for {bad:?}");
        }
    }
}
