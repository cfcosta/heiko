//! Bounded graph results have their own read projection and no row bindings.

pub mod shared;

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    ContractError,
    RecordId,
    Revision,
    contract::{
        FieldType,
        FieldValue,
        GraphLinkKind,
        Query,
        QueryKey,
        QueryResult,
        unique_names,
    },
};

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
pub struct Link {
    #[n(0)]
    pub kind: GraphLinkKind,
    #[n(1)]
    pub id: RecordId,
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
pub struct GraphRecord {
    #[n(0)]
    #[serde(deserialize_with = "unique_names")]
    pub fields: BTreeMap<String, FieldValue>,
    #[n(1)]
    pub links: Vec<Link>,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(rename_all = "snake_case")]
pub enum Incomplete {
    #[n(0)]
    Bounds,
    #[n(1)]
    LinkClosure,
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
#[serde(tag = "status", rename_all = "snake_case", deny_unknown_fields)]
pub enum GraphResult {
    #[n(0)]
    Complete {
        #[n(0)]
        project: String,
        #[n(1)]
        snapshot: Revision,
        #[n(2)]
        epic: Option<RecordId>,
        #[n(3)]
        picker: Vec<RecordId>,
        #[n(4)]
        #[serde(deserialize_with = "unique_names")]
        records: BTreeMap<String, GraphRecord>,
    },
    #[n(1)]
    Incomplete {
        #[n(0)]
        project: String,
        #[n(1)]
        snapshot: Revision,
        #[n(2)]
        reason: Incomplete,
    },
}

fn invalid(path: impl Into<String>, message: &str) -> ContractError {
    ContractError {
        path: path.into(),
        message: message.to_owned(),
    }
}

impl GraphResult {
    /// Checks the declared shape and scope before exposing a graph to a layout.
    /// A missing dependency invalidates the entire snapshot as a displayable graph.
    pub fn validate(
        self,
        key: &QueryKey,
        query: &Query,
        fields: &BTreeMap<String, FieldType>,
    ) -> Result<Self, ContractError> {
        let QueryResult::Graph(shape) = &query.returns else {
            return Err(invalid(
                "status",
                "query does not declare a graph result",
            ));
        };
        let (project, snapshot) = match &self {
            Self::Complete {
                project, snapshot, ..
            }
            | Self::Incomplete {
                project, snapshot, ..
            } => (project, snapshot),
        };
        if project.is_empty()
            || *project != key.scope.project
            || key.cursor.is_some()
        {
            return Err(invalid(
                "project",
                "graph does not match the query scope",
            ));
        }
        if snapshot.as_str().is_empty() {
            return Err(invalid("snapshot", "missing snapshot revision"));
        }
        let Self::Complete {
            epic,
            picker,
            records,
            ..
        } = &self
        else {
            return Ok(self);
        };
        let limit = u32::from(query.limit) as usize;
        if picker.len() > limit {
            return Err(invalid("picker", "exceeds the graph query limit"));
        }
        if records.len() > limit {
            return Err(invalid("records", "exceeds the graph query limit"));
        }

        let mut picker_ids = BTreeSet::new();
        for (index, id) in picker.iter().enumerate() {
            if id.as_str().is_empty() || !picker_ids.insert(id) {
                return Err(invalid(
                    format!("picker[{index}]"),
                    "missing or repeated epic ID",
                ));
            }
        }
        let Some(epic) = epic else {
            if picker.is_empty() && records.is_empty() {
                return Ok(self);
            }
            return Err(invalid(
                "epic",
                "a nonempty graph needs a selected epic",
            ));
        };
        if !picker_ids.contains(epic) {
            return Err(invalid(
                "epic",
                "selected epic is absent from the picker",
            ));
        }

        let mut closed = records.contains_key(epic.as_str());
        let link_limit = u32::from(shape.links.limit) as usize;
        for (id, record) in records {
            let path = format!("records.{id}");
            if id.is_empty() {
                return Err(invalid(path, "missing record ID"));
            }
            if record.links.len() > link_limit {
                return Err(invalid(
                    format!("{path}.links"),
                    "exceeds the graph link limit",
                ));
            }
            for (name, value) in &record.fields {
                match (fields.get(name), value) {
                    (Some(FieldType::String), FieldValue::String(_))
                    | (Some(FieldType::Boolean), FieldValue::Boolean(_)) => {}
                    (Some(_), _) => {
                        return Err(invalid(
                            format!("{path}.fields.{name}"),
                            "wrong field type",
                        ));
                    }
                    (None, _) => {
                        return Err(invalid(
                            format!("{path}.fields.{name}"),
                            "undeclared graph field",
                        ));
                    }
                }
            }
            if let Some(missing) = fields
                .keys()
                .find(|name| !record.fields.contains_key(*name))
            {
                return Err(invalid(
                    format!("{path}.fields.{missing}"),
                    "missing graph field",
                ));
            }
            for (index, link) in record.links.iter().enumerate() {
                let at = format!("{path}.links[{index}]");
                if link.id.as_str().is_empty() {
                    return Err(invalid(format!("{at}.id"), "missing link ID"));
                }
                if !shape.links.kinds.contains(&link.kind) {
                    return Err(invalid(
                        format!("{at}.kind"),
                        "undeclared graph link kind",
                    ));
                }
                if matches!(
                    link.kind,
                    GraphLinkKind::Blocks | GraphLinkKind::Parent
                ) {
                    closed &= records.contains_key(link.id.as_str());
                }
            }
        }
        if closed {
            Ok(self)
        } else {
            Ok(Self::Incomplete {
                project: project.clone(),
                snapshot: snapshot.clone(),
                reason: Incomplete::LinkClosure,
            })
        }
    }
}
