//! Scoped reads and validation of project service pages.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU32,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    ContractError,
    PackageId,
    RecordId,
    RecordRef,
    Revision,
    contract::{FieldType, Query, QueryResult},
};

/// A read is shared only by consumers with the same authorization and scope.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct QueryScope {
    #[n(0)]
    pub host: String,
    #[n(1)]
    pub principal: String,
    #[n(2)]
    pub provider: PackageId,
    #[n(3)]
    pub service: String,
    #[n(4)]
    pub project: String,
    #[n(5)]
    pub version: NonZeroU32,
    #[n(6)]
    pub query: String,
    #[n(7)]
    pub arguments: BTreeMap<String, FieldValue>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    #[n(0)]
    pub scope: QueryScope,
    #[n(1)]
    pub snapshot: Revision,
    #[n(2)]
    pub token: String,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct QueryKey {
    #[n(0)]
    pub scope: QueryScope,
    #[n(1)]
    pub cursor: Option<Cursor>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(untagged)]
pub enum FieldValue {
    #[n(0)]
    Boolean(#[n(0)] bool),
    #[n(1)]
    String(#[n(0)] String),
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
pub struct RawRecord {
    #[n(0)]
    pub id: RecordId,
    #[n(1)]
    pub revision: Revision,
    #[serde(flatten)]
    #[cbor(n(2), with = "crate::cbor_json::map")]
    pub fields: BTreeMap<String, Value>,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct RawPage {
    #[n(0)]
    pub snapshot: Revision,
    #[n(1)]
    pub rows: Vec<RawRecord>,
    #[n(2)]
    pub next: Option<Cursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct Record {
    #[n(0)]
    pub reference: RecordRef,
    #[n(1)]
    pub fields: BTreeMap<String, FieldValue>,
}

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub struct Page {
    #[n(0)]
    key: QueryKey,
    #[n(1)]
    snapshot: Revision,
    #[n(2)]
    rows: Vec<Record>,
    #[n(3)]
    next: Option<Cursor>,
    #[n(4)]
    limit: usize,
    #[n(5)]
    sort_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub enum Failure {
    #[n(0)]
    Overflow {
        #[n(0)]
        limit: usize,
    },
    #[n(1)]
    RefreshRequired,
    #[n(2)]
    Invalid(#[n(0)] ContractError),
    #[n(3)]
    ReadFailed(#[n(0)] String),
}

#[derive(Debug, Clone, PartialEq, Eq, minicbor::Encode, minicbor::Decode)]
pub enum ReadState {
    #[n(0)]
    Loading,
    #[n(1)]
    Ready(#[n(0)] Page),
    #[n(2)]
    Stale(#[n(0)] Page),
    #[n(3)]
    Unavailable,
    #[n(4)]
    Denied,
    #[n(5)]
    Error(#[n(0)] Failure),
}

impl ReadState {
    /// Only a successful first page with a complete, empty result is empty.
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Ready(page) if page.key.cursor.is_none() && page.rows.is_empty() && page.next.is_none())
    }

    #[cfg(test)]
    fn visible_rows(&self) -> &[Record] {
        match self {
            Self::Ready(page) | Self::Stale(page) => page.rows(),
            Self::Loading
            | Self::Unavailable
            | Self::Denied
            | Self::Error(_) => &[],
        }
    }
}

impl Record {
    pub fn validate(
        raw: RawRecord,
        schema: &BTreeMap<String, FieldType>,
        path: &str,
    ) -> Result<Self, Failure> {
        if raw.id.as_str().is_empty() {
            return Err(invalid(format!("{path}.id"), "missing record ID"));
        }
        if raw.revision.as_str().is_empty() {
            return Err(invalid(
                format!("{path}.revision"),
                "missing record revision",
            ));
        }
        let mut fields = BTreeMap::new();
        for (name, value) in raw.fields {
            let value = match (schema.get(&name), value) {
                (Some(FieldType::String), Value::String(value)) => {
                    FieldValue::String(value)
                }
                (Some(FieldType::Boolean), Value::Bool(value)) => {
                    FieldValue::Boolean(value)
                }
                (Some(_), _) => {
                    return Err(invalid(
                        format!("{path}.{name}"),
                        "wrong record field type",
                    ));
                }
                (None, _) => {
                    return Err(invalid(
                        format!("{path}.{name}"),
                        "unknown record field",
                    ));
                }
            };
            fields.insert(name, value);
        }
        if let Some(missing) =
            schema.keys().find(|name| !fields.contains_key(*name))
        {
            return Err(invalid(
                format!("{path}.{missing}"),
                "missing record field",
            ));
        }
        Ok(Self {
            reference: RecordRef {
                id: raw.id,
                revision: raw.revision,
            },
            fields,
        })
    }
}

impl Page {
    pub fn validate(
        key: QueryKey,
        page: RawPage,
        query: &Query,
        schema: &BTreeMap<String, FieldType>,
    ) -> Result<Self, Failure> {
        match &query.returns {
            QueryResult::Rows => {}
            QueryResult::Paged(_) => {
                if !query.accepts_arguments(&key.scope.arguments, schema) {
                    return Err(invalid(
                        "rows",
                        "paged query arguments do not match the row schema",
                    ));
                }
            }
            QueryResult::Graph(_) => {
                return Err(invalid("rows", "query declares a graph result"));
            }
            QueryResult::Record(_) => {
                let id = query.record_target(&key.scope.arguments).ok_or_else(
                    || invalid("rows", "record query needs a native ID"),
                )?;
                if key.cursor.is_some()
                    || page.next.is_some()
                    || page.rows.len() > 1
                    || page.rows.first().is_some_and(|row| {
                        row.id != id || row.revision != page.snapshot
                    })
                {
                    return Err(invalid(
                        "rows",
                        "result is outside the requested record",
                    ));
                }
            }
        }
        let limit = u32::from(query.limit) as usize;
        if page.rows.len() > limit {
            return Err(Failure::Overflow { limit });
        }
        if page.snapshot.as_str().is_empty() {
            return Err(invalid("snapshot", "missing snapshot revision"));
        }
        if matches!(query.returns, QueryResult::Paged(_))
            && key.cursor.as_ref().is_some_and(|cursor| {
                cursor.scope == key.scope && cursor.snapshot != page.snapshot
            })
        {
            return Err(Failure::RefreshRequired);
        }
        for (path, cursor) in [("cursor", &key.cursor), ("next", &page.next)] {
            if let Some(cursor) = cursor
                && (cursor.scope != key.scope
                    || cursor.snapshot != page.snapshot
                    || cursor.token.is_empty())
            {
                return Err(invalid(
                    path,
                    "cursor does not match the query scope and snapshot",
                ));
            }
        }
        if page.next.is_some()
            && (page.next == key.cursor || page.rows.is_empty())
        {
            return Err(invalid(
                "next",
                "cursor must advance to a page of results",
            ));
        }
        let mut ids = BTreeSet::new();
        let mut rows = Vec::with_capacity(page.rows.len());
        for (index, raw) in page.rows.into_iter().enumerate() {
            let path = format!("rows[{index}]");
            if raw.id.as_str().is_empty() || !ids.insert(raw.id.clone()) {
                return Err(invalid(
                    format!("{path}.id"),
                    "missing or repeated record ID",
                ));
            }
            rows.push(Record::validate(raw, schema, &path)?);
        }
        let sort_by = match &query.returns {
            QueryResult::Paged(page) => {
                if let Some(field) = &page.filter_by
                    && rows.iter().any(|row| {
                        row.fields.get(field) != key.scope.arguments.get(field)
                    })
                {
                    return Err(invalid(
                        "rows",
                        "record does not match the declared filter",
                    ));
                }
                Some(page.sort_by.clone())
            }
            _ => None,
        };
        if let Some(sort) = &sort_by
            && (!schema.contains_key(sort)
                || rows
                    .windows(2)
                    .any(|pair| !ordered(sort, &pair[0], &pair[1])))
        {
            return Err(invalid(
                "rows",
                "paged rows must be in declared field and ID order",
            ));
        }
        Ok(Self {
            key,
            snapshot: page.snapshot,
            rows,
            next: page.next,
            limit,
            sort_by,
        })
    }

    pub fn into_raw(self) -> RawPage {
        let rows = self
            .rows
            .into_iter()
            .map(|record| RawRecord {
                id: record.reference.id,
                revision: record.reference.revision,
                fields: record
                    .fields
                    .into_iter()
                    .map(|(name, field)| {
                        (
                            name,
                            match field {
                                FieldValue::Boolean(value) => {
                                    Value::Bool(value)
                                }
                                FieldValue::String(value) => {
                                    Value::String(value)
                                }
                            },
                        )
                    })
                    .collect(),
            })
            .collect();
        RawPage {
            snapshot: self.snapshot,
            rows,
            next: self.next,
        }
    }

    pub fn rows(&self) -> &[Record] {
        &self.rows
    }

    pub fn key(&self) -> &QueryKey {
        &self.key
    }

    pub fn snapshot(&self) -> &Revision {
        &self.snapshot
    }

    pub fn next(&self) -> Option<&Cursor> {
        self.next.as_ref()
    }

    /// Commits an entire page after confirming that it follows this snapshot.
    pub fn append(&mut self, page: Self) -> Result<(), Failure> {
        if self.next.is_none()
            || self.next != page.key.cursor
            || self.key.scope != page.key.scope
            || self.snapshot != page.snapshot
            || self.limit != page.limit
            || self.sort_by != page.sort_by
        {
            return Err(invalid(
                "cursor",
                "page does not continue this result",
            ));
        }
        if self.sort_by.is_none()
            && page.rows.len() > self.limit - self.rows.len()
        {
            return Err(Failure::Overflow { limit: self.limit });
        }
        let ids: BTreeSet<_> =
            self.rows.iter().map(|row| &row.reference.id).collect();
        if let Some(index) = page
            .rows
            .iter()
            .position(|row| ids.contains(&row.reference.id))
        {
            return Err(invalid(
                format!("rows[{index}].id"),
                "record already appeared in this result",
            ));
        }
        if let Some(sort) = &self.sort_by
            && let (Some(last), Some(first)) =
                (self.rows.last(), page.rows.first())
            && !ordered(sort, last, first)
        {
            return Err(invalid(
                "rows",
                "paged rows must advance in declared field and ID order",
            ));
        }
        self.rows.extend(page.rows);
        self.next = page.next;
        Ok(())
    }
}

fn ordered(sort: &str, left: &Record, right: &Record) -> bool {
    (&left.fields[sort], &left.reference.id)
        < (&right.fields[sort], &right.reference.id)
}

fn invalid(path: impl Into<String>, message: &str) -> Failure {
    Failure::Invalid(ContractError {
        path: path.into(),
        message: message.to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use serde_json::json;

    use super::*;
    use crate::contract::QueryResult;

    fn key(project: &str) -> QueryKey {
        QueryKey {
            scope: QueryScope {
                host: "host".to_owned(),
                principal: "owner".to_owned(),
                provider: PackageId::new("checklist"),
                service: "checklist.tasks".to_owned(),
                project: project.to_owned(),
                version: NonZeroU32::MIN,
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            cursor: None,
        }
    }

    fn raw(count: usize) -> RawPage {
        RawPage {
            snapshot: Revision::new("0007"),
            rows: (0..count)
                .map(|index| RawRecord {
                    id: RecordId::new(format!("9007199254740993-{index}")),
                    revision: Revision::new("0009"),
                    fields: BTreeMap::from([
                        ("title".to_owned(), json!("Write tests")),
                        ("done".to_owned(), json!(false)),
                    ]),
                })
                .collect(),
            next: None,
        }
    }

    fn validate(key: QueryKey, page: RawPage) -> Result<Page, Failure> {
        Page::validate(
            key,
            page,
            &Query {
                returns: QueryResult::Rows,
                limit: 50.try_into().unwrap(),
            },
            &BTreeMap::from([
                ("title".to_owned(), FieldType::String),
                ("done".to_owned(), FieldType::Boolean),
            ]),
        )
    }

    #[hegel::test(test_cases = 48)]
    fn client_read_states_only_show_successful_empty(tc: TestCase) {
        let count = tc.draw(gs::sampled_from(vec![0, 2, 50]));
        let variant = tc.draw(gs::integers::<u8>().max_value(5));
        let ready = validate(key("work"), raw(count)).unwrap();
        let state = match variant {
            0 => ReadState::Ready(ready),
            1 => ReadState::Stale(ready),
            2 => ReadState::Loading,
            3 => ReadState::Unavailable,
            4 => ReadState::Denied,
            _ => ReadState::Error(Failure::ReadFailed("lost".to_owned())),
        };
        assert_eq!(state.is_empty(), variant == 0 && count == 0);
        assert_eq!(
            state.visible_rows().len(),
            if variant <= 1 { count } else { 0 }
        );
        if let Some(first) = state.visible_rows().first() {
            assert_eq!(first.reference.id.as_str(), "9007199254740993-0");
            assert_eq!(first.reference.revision.as_str(), "0009");
        }
        let revoked = ReadState::Denied;
        assert!(revoked.visible_rows().is_empty());
        assert!(!revoked.is_empty());
    }

    #[test]
    fn client_read_states_reject_invalid_pages_atomically() {
        assert_eq!(
            validate(key("work"), raw(51)),
            Err(Failure::Overflow { limit: 50 })
        );
        let mut duplicate = raw(2);
        duplicate.rows[1].id = duplicate.rows[0].id.clone();
        let mut unknown = raw(2);
        unknown.rows[1]
            .fields
            .insert("private".to_owned(), json!(true));
        let mut wrong = raw(2);
        wrong.rows[1]
            .fields
            .insert("done".to_owned(), json!("false"));
        for (page, path) in [
            (duplicate, "rows[1].id"),
            (unknown, "rows[1].private"),
            (wrong, "rows[1].done"),
        ] {
            let Err(Failure::Invalid(error)) = validate(key("work"), page)
            else {
                panic!("expected invalid page")
            };
            assert_eq!(error.path, path);
        }
        let mut first = raw(1);
        let cursor = Cursor {
            scope: key("work").scope,
            snapshot: first.snapshot.clone(),
            token: "after-one".to_owned(),
        };
        first.next = Some(cursor.clone());
        let mut accepted = validate(key("work"), first.clone()).unwrap();
        let original = accepted.clone();
        assert!(validate(key("home"), first.clone()).is_err());
        first.snapshot = Revision::new("0008");
        assert!(validate(key("work"), first).is_err());
        let following = QueryKey {
            cursor: Some(cursor),
            ..key("work")
        };
        let duplicate = validate(following.clone(), raw(1)).unwrap();
        assert!(accepted.append(duplicate).is_err());
        assert_eq!(accepted, original);
        let mut page = raw(2);
        page.rows.remove(0);
        accepted.append(validate(following, page).unwrap()).unwrap();
        assert_eq!(accepted.rows().len(), 2);
        assert!(accepted.next().is_none());
    }
}
