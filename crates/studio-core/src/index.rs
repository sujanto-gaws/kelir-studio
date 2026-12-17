//! System Design §5.1: every definition in the tenant, listed once.
//!
//! Kelir `v1.0.0`'s listings return every revision of every key (soft-deleted
//! rows excluded), sorted by key and then revision descending, but no bodies:
//! a body is read by id. The menu listing is unpaged and returns full rows.

use std::collections::{BTreeMap, HashMap};

use serde_json::Value;

use crate::error::{KsError, Result};
use crate::model::{DefRef, Kind};
use crate::remote::Client;

/// One row of a listing.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub kind: Kind,
    pub key: String,
    /// Forms' `revision`, workflows' `version`; `None` for in-place kinds.
    pub revision: Option<i64>,
    pub status: Option<String>,
    /// The listing row as Kelir returned it.
    pub summary: Value,
}

impl Row {
    fn from(kind: Kind, value: Value) -> Result<Row> {
        let text = |field: &str| value.get(field).and_then(Value::as_str).map(str::to_string);
        let (Some(id), Some(key)) = (text("id"), text(kind.key_field())) else {
            return Err(KsError::new(
                "KS-REMOTE-200",
                format!("a {kind} row has no `id` or `{}`", kind.key_field()),
            ));
        };
        let revision = kind
            .revision_field()
            .and_then(|f| value.get(f))
            .and_then(Value::as_i64);
        Ok(Row {
            id,
            kind,
            key,
            revision,
            status: text("status"),
            summary: value,
        })
    }

    pub fn is_live(&self) -> bool {
        match self.kind.live_status() {
            Some(live) => self.status.as_deref() == Some(live),
            None => true,
        }
    }

    /// `r5 PUBLISHED`, `v3 ACTIVE`, or `ACTIVE` for an in-place kind.
    pub fn label(&self) -> String {
        let status = self.status.clone().unwrap_or_default();
        match self.revision {
            Some(rev) => format!("{} {status}", self.kind.revision_label(rev)),
            None => status,
        }
    }
}

#[derive(Debug, Default)]
pub struct RemoteIndex {
    /// Per definition, its rows; versioned kinds' newest revision first.
    by_ref: BTreeMap<DefRef, Vec<Row>>,
    by_id: HashMap<String, (Kind, usize, DefRef)>,
}

impl RemoteIndex {
    /// Lists the five kinds, concurrently.
    pub async fn load(client: &Client) -> Result<RemoteIndex> {
        let (forms, workflows, types, lists, menus) = futures::try_join!(
            client.list_all(Kind::Form.route()),
            client.list_all(Kind::Workflow.route()),
            client.list_all(Kind::DocumentType.route()),
            client.list_all(Kind::List.route()),
            client.list_all(Kind::Menu.route()),
        )?;
        let mut rows = Vec::new();
        for (kind, batch) in [
            (Kind::Form, forms),
            (Kind::Workflow, workflows),
            (Kind::DocumentType, types),
            (Kind::List, lists),
            (Kind::Menu, menus),
        ] {
            for value in batch {
                rows.push(Row::from(kind, value)?);
            }
        }
        Ok(RemoteIndex::from_rows(rows))
    }

    /// One definition's rows alone, as they are now.
    pub async fn load_key(client: &Client, r: &DefRef) -> Result<RemoteIndex> {
        let key: String = url::form_urlencoded::byte_serialize(r.key.as_bytes()).collect();
        // The search also matches other keys and titles that contain this one.
        let found = client
            .list_all(&format!("{}?search={key}", r.kind.route()))
            .await?;
        let mut rows = Vec::new();
        for value in found {
            let row = Row::from(r.kind, value)?;
            if row.key == r.key {
                rows.push(row);
            }
        }
        Ok(RemoteIndex::from_rows(rows))
    }

    pub fn from_rows(rows: Vec<Row>) -> RemoteIndex {
        let mut by_ref: BTreeMap<DefRef, Vec<Row>> = BTreeMap::new();
        for row in rows {
            by_ref
                .entry(DefRef::new(row.kind, row.key.clone()))
                .or_default()
                .push(row);
        }
        let mut by_id = HashMap::new();
        for (r, rows) in by_ref.iter_mut() {
            rows.sort_by_key(|row| std::cmp::Reverse(row.revision));
            for (i, row) in rows.iter().enumerate() {
                by_id.insert(row.id.clone(), (row.kind, i, r.clone()));
            }
        }
        RemoteIndex { by_ref, by_id }
    }

    pub fn rows(&self, r: &DefRef) -> &[Row] {
        self.by_ref.get(r).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn refs(&self, kind: Kind) -> impl Iterator<Item = &DefRef> {
        self.by_ref.keys().filter(move |r| r.kind == kind)
    }

    /// The row with this id, if it is of this kind.
    pub fn by_id(&self, kind: Kind, id: &str) -> Option<&Row> {
        let (k, i, r) = self.by_id.get(id)?;
        (*k == kind).then(|| &self.by_ref[r][*i])
    }

    /// The newest revision of any status, or the in-place row.
    pub fn latest(&self, r: &DefRef) -> Option<&Row> {
        self.rows(r).first()
    }

    /// The newest `PUBLISHED` form or `ACTIVE` workflow revision, or the in-place row.
    pub fn latest_live(&self, r: &DefRef) -> Option<&Row> {
        self.rows(r).iter().find(|row| row.is_live())
    }

    /// The newest draft newer than the latest live revision (FR-DIFF-004).
    pub fn draft_after_live(&self, r: &DefRef) -> Option<&Row> {
        if !r.kind.is_versioned() {
            return None;
        }
        let live = self.latest_live(r).and_then(|row| row.revision);
        self.rows(r)
            .iter()
            .find(|row| row.status.as_deref() == Some("DRAFT") && row.revision > live)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn form(id: &str, key: &str, revision: i64, status: &str) -> Row {
        Row::from(
            Kind::Form,
            json!({ "id": id, "formKey": key, "revision": revision, "status": status }),
        )
        .unwrap()
    }

    #[test]
    fn picks_latest_live_and_a_newer_draft() {
        let index = RemoteIndex::from_rows(vec![
            form("a3", "f", 3, "DRAFT"),
            form("a1", "f", 1, "PUBLISHED"),
            form("a2", "f", 2, "PUBLISHED"),
        ]);
        let r = DefRef::new(Kind::Form, "f");
        assert_eq!(index.latest(&r).unwrap().id, "a3");
        assert_eq!(index.latest_live(&r).unwrap().id, "a2");
        assert_eq!(index.draft_after_live(&r).unwrap().id, "a3");
        assert_eq!(index.by_id(Kind::Form, "a1").unwrap().revision, Some(1));
        assert_eq!(
            index.by_id(Kind::Workflow, "a1"),
            None,
            "an id resolves within its kind"
        );
        assert_eq!(index.latest_live(&r).unwrap().label(), "r2 PUBLISHED");
    }

    #[test]
    fn a_key_with_only_drafts_has_no_live_revision() {
        let index = RemoteIndex::from_rows(vec![form("d1", "g", 1, "DRAFT")]);
        let r = DefRef::new(Kind::Form, "g");
        assert_eq!(index.latest_live(&r), None);
        assert_eq!(index.draft_after_live(&r).unwrap().id, "d1");
    }
}
