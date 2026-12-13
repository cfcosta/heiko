//! Opaque edit bases for rows owned by a legacy project transaction.

use heiko_ui_client::{
    RecordId,
    Revision,
    contract::{CommandHandler, FieldType, QueryResult, RowRevision},
    read::{RawRecord, Record},
};
use heiko_ui_client_luau::record_transaction::{
    REVISION_KEY,
    project_revision,
};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{
    Registry,
    client_authority::{Authorized, Call, Caller, Operation, Refusal},
    client_records::valid_record_id,
};

#[derive(Debug)]
pub enum Error {
    Refused(Refusal),
    InvalidRequest,
    InvalidRecord,
    Storage(String),
}

pub(super) struct Scope<'a> {
    host: &'a str,
    project: &'a str,
    provider: &'a str,
    service: &'a str,
    version: u32,
    method: &'a str,
}

impl<'a> Scope<'a> {
    pub(super) fn of(authorized: &'a Authorized<'_>, method: &'a str) -> Self {
        Self::new(
            &authorized.caller.host,
            &authorized.call.project,
            &authorized.call.pin,
            method,
        )
    }

    pub(super) fn new(
        host: &'a str,
        project: &'a str,
        pin: &'a heiko_ui_client::resolve::PublicPin,
        method: &'a str,
    ) -> Self {
        Self {
            host,
            project,
            provider: pin.provider.as_str(),
            service: &pin.name,
            version: pin.version.get(),
            method,
        }
    }

    pub(super) fn project(
        &self,
        id: &RecordId,
        stored: &Value,
        revision: Option<&Value>,
        fields: &std::collections::BTreeMap<String, FieldType>,
    ) -> Result<RawRecord, Error> {
        let object = stored.as_object().ok_or(Error::InvalidRecord)?;
        if object.get("id").and_then(Value::as_str) != Some(id.as_str()) {
            return Err(Error::InvalidRecord);
        }
        let revision = match revision {
            None => 0,
            Some(revision) => {
                project_revision(revision).ok_or(Error::InvalidRecord)?
            }
        };
        let projected = fields
            .keys()
            .map(|name| {
                object
                    .get(name)
                    .cloned()
                    .map(|value| (name.clone(), value))
                    .ok_or(Error::InvalidRecord)
            })
            .collect::<Result<_, _>>()?;
        let mut canonical = stored.clone();
        canonical.sort_all_objects();
        let bytes = serde_json::to_vec(&(
            "heiko/project-edit/v1",
            self.host,
            self.project,
            self.provider,
            self.service,
            self.version,
            self.method,
            id,
            revision,
            canonical,
        ))
        .map_err(|_| Error::InvalidRecord)?;
        let digest = Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>();
        let revision = Revision::new(format!("project-edit/v1:{digest}"));
        let snapshot = RawRecord {
            id: id.clone(),
            revision,
            fields: projected,
        };
        Record::validate(snapshot.clone(), fields, "edit base")
            .map_err(|_| Error::InvalidRecord)?;
        Ok(snapshot)
    }
}

impl Registry {
    /// Uses the exact approved method and project to read its editable
    /// projection. The native target is independent of any method arguments.
    pub async fn client_edit_base(
        &self,
        caller: Caller,
        call: Call,
        id: &RecordId,
    ) -> Result<Option<Record>, Error> {
        if !valid_record_id(id)
            || !call
                .arguments
                .as_object()
                .is_some_and(serde_json::Map::is_empty)
        {
            return Err(Error::InvalidRequest);
        }
        if !matches!(call.operation, Operation::Command(_)) {
            return Err(Error::InvalidRequest);
        }
        let row = self.read_edit_record(&caller, &call, id).await?;
        row.map(|row| {
            Record::validate(row, &call.pin.row, "edit base")
                .map_err(|_| Error::InvalidRecord)
        })
        .transpose()
    }

    pub(super) async fn read_edit_record(
        &self,
        caller: &Caller,
        call: &Call,
        id: &RecordId,
    ) -> Result<Option<RawRecord>, Error> {
        let (key, edit, digest) = self
            .with_authorized(caller, call, None, |authorized| {
                let edit = match &call.operation {
                    Operation::Command(method) => method,
                    Operation::Query(method) => {
                        let QueryResult::Record(query) =
                            &authorized.service.schema.queries[method].returns
                        else {
                            return Err(Error::InvalidRequest);
                        };
                        &query.edit
                    }
                };
                let command = &authorized.service.schema.commands[edit];
                if command.handler != CommandHandler::Transaction
                    || command.row_revision != RowRevision::Project
                {
                    return Err(Error::InvalidRequest);
                }
                Ok((
                    format!("{}{}", authorized.service.prefix, id.as_str()),
                    edit.clone(),
                    authorized.provider.digest.clone(),
                ))
            })
            .map_err(Error::Refused)??;
        let store = self
            .stores()
            .of(call.pin.provider.as_str(), &call.project)
            .await
            .map_err(Error::Storage)?;
        let stored = store
            .session()
            .await
            .get_many(&[key.clone(), REVISION_KEY.to_owned()])
            .await
            .map_err(Error::Storage)?;
        self.with_authorized(caller, call, Some(&digest), |authorized| {
            let Some(row) = stored.get(&key) else {
                return Ok(None);
            };
            Scope::of(&authorized, &edit)
                .project(
                    id,
                    row,
                    stored.get(REVISION_KEY),
                    &authorized.service.schema.row,
                )
                .map(Some)
        })
        .map_err(Error::Refused)?
    }
}
