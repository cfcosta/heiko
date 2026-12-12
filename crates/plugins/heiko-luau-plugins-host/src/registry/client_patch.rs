//! A row command can stage one checked write inside its caller's session.

use std::collections::BTreeMap;

use heiko_ui_client::{
    PackageId,
    RecordRef,
    Revision,
    contract::{CommandHandler, RowRevision},
    read::{RawRecord, Record},
};
use heiko_ui_client_luau::{
    Cancellation,
    Failure,
    record_patch::Patch,
    record_transaction::Store,
};
use serde_json::Value;

use super::{
    client_edit_base,
    client_records::{record, valid_record_id},
};
use crate::{client_services::RegisteredService, runtime::Loaded};

#[derive(Debug)]
pub(super) enum Error {
    Missing,
    Conflict {
        actual: Revision,
    },
    Invalid(String),
    Evaluation(Failure),
    #[cfg(test)]
    Storage(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Missing => f.write_str("record no longer exists"),
            Self::Conflict { actual } => {
                write!(f, "record has revision {}", actual.as_str())
            }
            #[cfg(test)]
            Self::Storage(message) => f.write_str(message),
            Self::Invalid(message) => f.write_str(message),
            Self::Evaluation(error) => error.fmt(f),
        }
    }
}

pub(super) struct Command<'a> {
    pub provider: &'a Loaded,
    pub service: &'a RegisteredService,
    pub service_name: &'a str,
    pub command: &'a str,
    pub target: &'a RecordRef,
    pub arguments: &'a BTreeMap<String, Value>,
}

pub(super) fn apply(
    request: Command<'_>,
    current: Option<Value>,
    fresh: impl FnOnce() -> Revision,
) -> Result<(Record, Value), Error> {
    let mut raw = checked_record(&request, current, CommandHandler::Patch)?;
    let schema = &request.service.schema.row;
    let patch = evaluate(&request, |patch| {
        patch.evaluate(
            &serde_json::to_value(&raw).expect("record data is serializable"),
            request.arguments,
            Cancellation::default(),
        )
    })?;
    let Value::Object(patch) = patch else {
        return Err(Error::Invalid(
            "the handler must return a field patch".to_owned(),
        ));
    };
    for (field, value) in patch {
        if !schema.contains_key(&field) {
            return Err(Error::Invalid(format!(
                "patch.{field}: field is not writable"
            )));
        }
        raw.fields.insert(field, value);
    }
    finish(&request, raw, fresh)
}

pub(super) fn apply_transaction(
    request: Command<'_>,
    store: Store,
    fresh: impl FnOnce() -> Revision,
) -> Result<(Record, Value, u64), Error> {
    let raw = checked_record(
        &request,
        store.rows.get(&store.target).cloned(),
        CommandHandler::Transaction,
    )?;
    let (row, revision) = stage(&request, store, &raw)?;
    let prefix = &request.service.prefix;
    let key = format!("{prefix}{}", request.target.id.as_str());
    let staged = record(prefix, &key, row)
        .map_err(|error| Error::Invalid(format!("{error:?}")))?;
    if staged.revision != raw.revision {
        return Err(Error::Invalid(
            "the native request owns the row revision".to_owned(),
        ));
    }
    let (updated, stored) = finish(&request, staged, fresh)?;
    Ok((updated, stored, revision))
}

pub(super) fn apply_project_transaction(
    request: Command<'_>,
    store: Store,
    scope: &client_edit_base::Scope<'_>,
) -> Result<(Record, Value, u64), Error> {
    checked_schema(
        &request,
        CommandHandler::Transaction,
        RowRevision::Project,
    )?;
    let current = store.rows.get(&store.target).ok_or(Error::Missing)?;
    let fields = &request.service.schema.row;
    let id = &request.target.id;
    let base = scope
        .project(id, current, store.revision.as_ref(), fields)
        .map_err(|error| Error::Invalid(format!("{error:?}")))?;
    check_revision(&request, &base)?;
    let (stored, revision) = stage(&request, store, &base)?;
    let updated = scope
        .project(id, &stored, Some(&Value::from(revision)), fields)
        .map_err(|error| Error::Invalid(format!("{error:?}")))?;
    let record =
        Record::validate(updated, fields, "project transaction result")
            .map_err(|error| Error::Invalid(format!("{error:?}")))?;
    Ok((record, stored, revision))
}

fn stage(
    request: &Command<'_>,
    store: Store,
    raw: &RawRecord,
) -> Result<(Value, u64), Error> {
    let staged = evaluate(request, |patch| {
        store.run(
            patch,
            &serde_json::to_value(raw).expect("record data is serializable"),
            request.arguments,
            Cancellation::default(),
        )
    })?;
    let row = staged.row.ok_or_else(|| {
        Error::Invalid("the transaction did not stage its row".to_owned())
    })?;
    let revision = staged.revision.ok_or_else(|| {
        Error::Invalid(
            "the transaction did not bump its project revision".to_owned(),
        )
    })?;
    if row != staged.returned {
        return Err(Error::Invalid(
            "the transaction must return the row it staged".to_owned(),
        ));
    }

    Ok((row, revision))
}

fn checked_record(
    request: &Command<'_>,
    current: Option<Value>,
    kind: CommandHandler,
) -> Result<RawRecord, Error> {
    checked_schema(request, kind, RowRevision::Record)?;
    let prefix = &request.service.prefix;
    let key = format!("{prefix}{}", request.target.id.as_str());
    let current = current.ok_or(Error::Missing)?;
    let raw = record(prefix, &key, current)
        .map_err(|error| Error::Invalid(format!("{error:?}")))?;
    check_revision(request, &raw)?;
    Record::validate(raw.clone(), &request.service.schema.row, "record")
        .map_err(|error| Error::Invalid(format!("{error:?}")))?;
    Ok(raw)
}

fn checked_schema(
    request: &Command<'_>,
    kind: CommandHandler,
    revision: RowRevision,
) -> Result<(), Error> {
    let target = request.target;
    if !valid_record_id(&target.id) || target.revision.as_str().is_empty() {
        return Err(Error::Invalid(
            "invalid command or record target".to_owned(),
        ));
    }
    let schema = request
        .service
        .schema
        .commands
        .get(request.command)
        .filter(|spec| spec.handler == kind && spec.row_revision == revision)
        .ok_or_else(|| {
            Error::Invalid("unknown row command handler".to_owned())
        })?;
    schema
        .validate_arguments(request.arguments)
        .map_err(|error| Error::Invalid(error.to_string()))
}

fn check_revision(request: &Command<'_>, row: &RawRecord) -> Result<(), Error> {
    if row.revision == request.target.revision {
        Ok(())
    } else {
        Err(Error::Conflict {
            actual: row.revision.clone(),
        })
    }
}

fn evaluate<T>(
    request: &Command<'_>,
    run: impl FnOnce(Patch<'_>) -> Result<T, Failure>,
) -> Result<T, Error> {
    let mut modules = request.provider.files.libs.clone();
    let direct = request.service.transaction_modules.get(request.command);
    let entry = if let Some(module) = direct {
        module.clone()
    } else {
        let mut entry = "provider-entry".to_owned();
        while modules.contains_key(&entry) {
            entry.push('_');
        }
        modules.insert(entry.clone(), request.provider.files.source.clone());
        entry
    };
    run(Patch {
        package: PackageId::new(request.provider.declaration.name.clone()),
        modules,
        entry: &entry,
        service: request.service_name,
        command: request.command,
        direct: direct.is_some(),
    })
    .map_err(Error::Evaluation)
}

fn finish(
    request: &Command<'_>,
    mut raw: RawRecord,
    fresh: impl FnOnce() -> Revision,
) -> Result<(Record, Value), Error> {
    let mut updated =
        Record::validate(raw.clone(), &request.service.schema.row, "patch")
            .map_err(|error| Error::Invalid(format!("{error:?}")))?;
    let revision = fresh();
    if revision == raw.revision || revision.as_str().is_empty() {
        return Err(Error::Invalid(
            "revision source reused a record revision".to_owned(),
        ));
    }
    raw.revision = revision.clone();
    updated.reference.revision = revision;
    let stored =
        serde_json::to_value(raw).expect("record data is serializable");
    Ok((updated, stored))
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, sync::Arc};

    use heiko_ui_client::{RecordId, read::FieldValue};
    use serde_json::json;

    use super::*;
    use crate::{
        registry::client_authority::tests::registry,
        store::{Fuse, Kv, Session},
    };

    async fn stage(
        session: &mut Session,
        request: Command<'_>,
        fresh: impl FnOnce() -> Revision,
    ) -> Result<Record, Error> {
        let key =
            format!("{}{}", request.service.prefix, request.target.id.as_str());
        let current = session.get(&key).await.map_err(Error::Storage)?;
        let (record, value) = apply(request, current, fresh)?;
        session.try_put(&key, value).map_err(Error::Storage)?;
        Ok(record)
    }

    async fn store() -> Arc<Kv> {
        let kv = Arc::new(Kv::memory(Fuse::never()).await.unwrap());
        let mut session = kv.session().await;
        for (id, rev) in [("a", "r4"), ("b", "r7")] {
            session.put(
                &format!("task/{id}"),
                json!({"id":id,"revision":rev,"done":false}),
            );
        }
        session.put("peer/b", json!({"private":true}));
        session.commit().await.unwrap();
        kv
    }

    fn command<'a>(provider: &'a Loaded, target: &'a RecordRef) -> Command<'a> {
        static NO_ARGUMENTS: BTreeMap<String, Value> = BTreeMap::new();
        Command {
            provider,
            service: &provider.services["tasks"],
            service_name: "tasks",
            command: "finish",
            target,
            arguments: &NO_ARGUMENTS,
        }
    }

    fn target(id: &str, revision: &str) -> RecordRef {
        RecordRef {
            id: RecordId::new(id),
            revision: Revision::new(revision),
        }
    }

    #[tokio::test]
    async fn client_record_patch_stages_one_revision_checked_write() {
        let (_, provider, _) = registry().await;
        let kv = store().await;
        let b = target("b", "r7");
        let before = kv.session().await.list("").await.unwrap();

        let mut abandoned = kv.session().await;
        let staged = stage(&mut abandoned, command(&provider, &b), || {
            Revision::new("r8")
        })
        .await
        .unwrap();
        assert_eq!(staged.fields["done"], FieldValue::Boolean(true));
        assert_eq!(staged.reference.revision.as_str(), "r8");
        drop(abandoned);
        assert_eq!(kv.session().await.list("").await.unwrap(), before);

        let apply = |revision| {
            let kv = Arc::clone(&kv);
            let command = command(&provider, &b);
            async move {
                let mut session = kv.session().await;
                let patch =
                    stage(&mut session, command, || Revision::new(revision))
                        .await?;
                session.commit().await.map_err(Error::Storage)?;
                Ok::<_, Error>(patch)
            }
        };
        let (first, second) = tokio::join!(apply("r8"), apply("r9"));
        assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
        assert!(
            matches!(first.as_ref().err().or(second.as_ref().err()), Some(Error::Conflict { actual }) if matches!(actual.as_str(), "r8" | "r9"))
        );
        let now = kv.session().await;
        assert_eq!(
            now.get("task/a").await.unwrap(),
            Some(
                before
                    .iter()
                    .find(|(key, _)| key == "task/a")
                    .unwrap()
                    .1
                    .clone()
            )
        );
        assert_eq!(
            now.get("peer/b").await.unwrap(),
            Some(json!({"private":true}))
        );
    }

    #[tokio::test]
    async fn client_record_patch_rejects_unsafe_fields_and_does_not_advance_revision()
     {
        let (_, provider, _) = registry().await;
        let kv = store().await;
        let before = kv.session().await.list("").await.unwrap();
        let count = Cell::new(0);
        let revision = || {
            count.set(count.get() + 1);
            Revision::new("new")
        };
        let b = target("b", "r7");
        for body in [
            "return {done=true, don=true}",
            "return {done='yes'}",
            "return {id='a'}",
            "return {revision='r9'}",
            "error('bad handler')",
            "task.done = true; return {}",
            "local function helper() h.store.put('task/a', {}); end; helper(); return {}",
        ] {
            let mut invalid = provider.clone();
            invalid.files.source =
                invalid.files.source.replace("return {done=true}", body);
            let mut session = kv.session().await;
            let result =
                stage(&mut session, command(&invalid, &b), revision).await;
            assert!(result.is_err(), "{body}");
            assert_eq!(session.list("").await.unwrap(), before);
            drop(session);
        }
        let mut session = kv.session().await;
        assert!(matches!(
            stage(
                &mut session,
                command(&provider, &target("b", "r4")),
                revision
            )
            .await,
            Err(Error::Conflict { .. })
        ));
        assert!(matches!(
            stage(
                &mut session,
                command(&provider, &target("../wrong", "r7")),
                revision
            )
            .await,
            Err(Error::Invalid(_))
        ));
        assert!(matches!(
            stage(
                &mut session,
                command(&provider, &target("missing", "r7")),
                revision
            )
            .await,
            Err(Error::Missing)
        ));
        assert_eq!(count.get(), 0);
        assert_eq!(session.list("").await.unwrap(), before);
    }
}
