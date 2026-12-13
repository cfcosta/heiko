//! Accepts and executes native project-record operations.

use heiko_ui_client::{
    RecordRef,
    Revision,
    contract::{CommandHandler, RowRevision},
    operation::{Frozen, OperationId, Outcome, Request, Resource},
};
use heiko_ui_plugin::client_services::INSTALLED_PRINCIPAL;
use serde_json::Value;
use uuid::Uuid;

use super::{
    Registry,
    client_authority::{Authorized, Call, Caller, Operation, Refusal},
    client_edit_base,
    client_patch::{self, Command},
    client_records::valid_record_id,
};
use crate::store::client_receipts::{
    Admission,
    Completion,
    Error,
    ReadRecord,
    Receipt,
    retry_client_transaction,
};

#[cfg(test)]
mod custom_transaction_tests;
#[cfg(test)]
mod edit_base_tests;
#[cfg(test)]
mod installed_tests;
mod port;
mod retention;
mod status;

#[derive(Clone, Copy)]
enum Access {
    Policy,
    Installed,
}

impl Access {
    fn is_installed(self) -> bool {
        matches!(self, Self::Installed)
    }

    fn check_identity(self, caller: &Caller) -> Result<(), Error> {
        if (caller.principal == INSTALLED_PRINCIPAL) == self.is_installed() {
            Ok(())
        } else {
            Err(Error::InvalidOrigin)
        }
    }
}

impl Registry {
    pub async fn recover_records_operations(&self) -> Result<(), Error> {
        let host = self
            .0
            .client_service_policy
            .read()
            .expect("not poisoned")
            .host
            .clone();
        self.recover_records_for(Access::Policy, &host).await
    }

    async fn recover_records_for(
        &self,
        access: Access,
        host: &str,
    ) -> Result<(), Error> {
        if host.is_empty() {
            return Ok(());
        }
        let index = self
            .stores()
            .client_operations()
            .await
            .map_err(Error::Storage)?;
        loop {
            let pending = index
                .unfinished_client_operations(
                    host,
                    INSTALLED_PRINCIPAL,
                    access.is_installed(),
                )
                .await?;
            if pending.is_empty() {
                return Ok(());
            }
            for (origin, id) in pending {
                self.execute_records_with(access, &origin, id).await?;
            }
        }
    }

    /// The host-wide index binds an ID to one immutable request across
    /// providers and projects. The project store owns the terminal receipt.
    pub async fn reserve_records_operation(
        &self,
        origin: &Caller,
        operation: &Frozen,
    ) -> Result<Outcome, Error> {
        self.reserve_records_with(Access::Policy, origin, operation)
            .await
    }

    async fn reserve_records_with(
        &self,
        access: Access,
        origin: &Caller,
        operation: &Frozen,
    ) -> Result<Outcome, Error> {
        access.check_identity(origin)?;
        let request = operation.request();
        let (admission, digest) = if !valid_request(request) {
            (Admission::Invalid, None)
        } else {
            match self.with_command_authority(
                access,
                origin,
                &call(request),
                None,
                |authorized| authorized.provider.digest.clone(),
            ) {
                Ok(digest) => (Admission::Accept, Some(digest)),
                Err(reason) => (refusal(reason), None),
            }
        };
        if access.is_installed() && digest.is_none() {
            return Ok(admission.into());
        }
        let index = self
            .stores()
            .client_operations()
            .await
            .map_err(Error::Storage)?;
        let receipt = index
            .reserve_pinned_operation(origin, operation, admission, digest)
            .await?;
        Ok(receipt.outcome)
    }

    /// Executes a previously accepted command. Retrying an accepted ID reads
    /// its persisted answer once the project transaction has committed.
    pub async fn execute_records_operation(
        &self,
        origin: &Caller,
        id: OperationId,
    ) -> Result<Option<Outcome>, Error> {
        self.execute_records_with(Access::Policy, origin, id).await
    }

    async fn execute_records_with(
        &self,
        access: Access,
        origin: &Caller,
        id: OperationId,
    ) -> Result<Option<Outcome>, Error> {
        access.check_identity(origin)?;
        let stores = self.stores();
        let index = stores.client_operations().await.map_err(Error::Storage)?;
        let Some(entry) = index.client_receipt(origin, id).await? else {
            return Ok(None);
        };
        if entry.outcome != Outcome::Accepted {
            return Ok(Some(entry.outcome));
        }
        let request = entry.operation.request();
        let store = stores
            .of(request.pin.provider.as_str(), &request.project)
            .await
            .map_err(Error::Storage)?;
        let transactional = request.pin.commands[&request.method].handler
            == CommandHandler::Transaction;
        let execute = async |transaction: &mut ReadRecord<'_>| {
            self.complete_records_attempt(access, origin, &entry, transaction)
                .await
        };
        let outcome = if transactional {
            retry_client_transaction(|| {
                store.complete_client_transaction(origin, &entry, execute)
            })
            .await?
        } else {
            store
                .complete_client_operation(origin, &entry, execute)
                .await?
        };
        index.mark_client_operation_finished(origin, id).await?;
        Ok(Some(outcome))
    }

    fn with_command_authority<R>(
        &self,
        access: Access,
        origin: &Caller,
        call: &Call,
        digest: Option<&str>,
        start: impl FnOnce(Authorized<'_>) -> R,
    ) -> Result<R, Refusal> {
        match access {
            Access::Policy => self.with_authorized(origin, call, digest, start),
            Access::Installed => {
                self.with_installed_command(origin, call, digest, start)
            }
        }
    }

    async fn complete_records_attempt(
        &self,
        access: Access,
        origin: &Caller,
        entry: &Receipt,
        transaction: &mut ReadRecord<'_>,
    ) -> Result<Completion, Error> {
        let request = entry.operation.request();
        let Some(digest) = &entry.provider_digest else {
            return Ok(Completion::Refused(Outcome::NeedsReview));
        };
        if !valid_request(request) {
            return Ok(Completion::Refused(Outcome::Invalid));
        }
        let transactional = request.pin.commands[&request.method].handler
            == CommandHandler::Transaction;
        let call = call(request);
        let prefix = match self.with_command_authority(
            access,
            origin,
            &call,
            Some(digest),
            |authorized| authorized.service.prefix.clone(),
        ) {
            Ok(prefix) => prefix,
            Err(reason) => {
                return Ok(Completion::Refused(refusal(reason).into()));
            }
        };
        let key = format!("{prefix}{}", request.target.id.as_str());
        let (record, scoped) = if transactional {
            let Some(scoped) = transaction.records(prefix, key.clone()).await?
            else {
                return Ok(Completion::Refused(Outcome::Invalid));
            };
            (None, Some(scoped))
        } else {
            (transaction.get(&key).await?, None)
        };
        let patch = self.with_command_authority(
            access,
            origin,
            &call,
            Some(digest),
            |authorized| {
                let command = Command {
                    provider: authorized.provider,
                    service: authorized.service,
                    service_name: request
                        .pin
                        .name
                        .split_once('.')
                        .expect("validated service")
                        .1,
                    command: &request.method,
                    target: &request.target,
                    arguments: &request.arguments,
                };
                let fresh = || Revision::new(Uuid::now_v7().to_string());
                match scoped {
                    Some(scoped)
                        if authorized.service.schema.commands
                            [&request.method]
                            .row_revision
                            == RowRevision::Project =>
                    {
                        let scope = client_edit_base::Scope::of(
                            &authorized,
                            &request.method,
                        );
                        client_patch::apply_project_transaction(
                            command, scoped, &scope,
                        )
                        .map(
                            |(updated, row, revision)| {
                                (updated, row, Some(revision))
                            },
                        )
                    }
                    Some(scoped) => {
                        client_patch::apply_transaction(command, scoped, fresh)
                            .map(|(updated, row, revision)| {
                                (updated, row, Some(revision))
                            })
                    }
                    None => client_patch::apply(command, record, fresh)
                        .map(|(updated, row)| (updated, row, None)),
                }
            },
        );
        Ok(match patch {
            Ok(Ok((updated, row, revision))) => Completion::Applied {
                resource: resource(request, updated.reference),
                key,
                row,
                revision,
            },
            Ok(Err(client_patch::Error::Missing)) => {
                Completion::Refused(Outcome::Conflict { current: None })
            }
            Ok(Err(client_patch::Error::Conflict { actual })) => {
                Completion::Refused(Outcome::Conflict {
                    current: Some(resource(
                        request,
                        RecordRef {
                            id: request.target.id.clone(),
                            revision: actual,
                        },
                    )),
                })
            }
            Ok(Err(_)) => Completion::Refused(Outcome::Invalid),
            Err(reason) => Completion::Refused(refusal(reason).into()),
        })
    }
}

fn valid_request(request: &Request) -> bool {
    valid_record_id(&request.target.id)
        && request
            .pin
            .commands
            .get(&request.method)
            .is_some_and(|command| {
                command.validate_arguments(&request.arguments).is_ok()
            })
}

fn call(request: &Request) -> Call {
    Call {
        project: request.project.clone(),
        pin: request.pin.clone(),
        operation: Operation::Command(request.method.clone()),
        arguments: Value::Object(
            request.arguments.clone().into_iter().collect(),
        ),
    }
}

fn refusal(reason: Refusal) -> Admission {
    match reason {
        Refusal::WrongHost
        | Refusal::UnknownProject
        | Refusal::CallerNotApproved
        | Refusal::GrantRequired
        | Refusal::ProviderDisabled => Admission::Denied,
        Refusal::ProviderChanged
        | Refusal::ProviderUnavailable
        | Refusal::SchemaChanged
        | Refusal::MethodNotImported => Admission::Unsupported,
    }
}

fn resource(request: &Request, record: RecordRef) -> Resource {
    Resource {
        provider: request.pin.provider.clone(),
        service: request.pin.name.clone(),
        project: request.project.clone(),
        record,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        path::Path,
        sync::Arc,
    };

    use heiko_ui_client::{
        PackageId,
        RecordId,
        activation::Proposal,
        operation::SubmittedFields,
        read::QueryScope,
    };
    use serde_json::json;

    use super::*;
    use crate::{
        registry::client_authority::{
            Grant,
            tests::{caller, pin_with, policy, registry},
        },
        runtime::Loaded,
        store::{Fuse, Stores},
    };

    pub(in crate::registry) fn operation(
        provider: &Loaded,
        method: &str,
        arguments: BTreeMap<String, Value>,
    ) -> Frozen {
        let pin = pin_with(provider, &[method]);
        let proposal = Proposal {
            scope: QueryScope {
                host: "desk".to_owned(),
                principal: "owner".to_owned(),
                provider: pin.provider.clone(),
                service: pin.name.clone(),
                project: "work".to_owned(),
                version: pin.version,
                query: "list".to_owned(),
                arguments: BTreeMap::new(),
            },
            pin,
            command: method.to_owned(),
            record: RecordRef {
                id: RecordId::new("a"),
                revision: Revision::new("base"),
            },
            arguments,
        };
        Frozen::submit(OperationId::new(), &proposal, &SubmittedFields::new())
            .unwrap()
    }

    pub(in crate::registry) async fn host(
        path: &Path,
        fuse: Arc<Fuse>,
    ) -> (Registry, Loaded) {
        let (registry, first, _) = registry().await;
        let registry = registry
            .with_stores(Arc::new(Stores::at(path.to_owned()).with_fuse(fuse)));
        let mut policy = policy();
        policy
            .projects
            .insert("guest".to_owned(), BTreeSet::from(["work".to_owned()]));
        policy.grants.insert(Grant {
            principal: "guest".to_owned(),
            caller: PackageId::new("layout"),
            project: "work".to_owned(),
            provider: PackageId::new("first"),
            service: "checklist.tasks".to_owned(),
            operation: Operation::Command("reopen".to_owned()),
        });
        registry.set_client_service_policy(policy);
        (registry, first)
    }

    pub(in crate::registry) async fn seed(registry: &Registry) {
        let store = registry.stores().of("first", "work").await.unwrap();
        let mut tx = store.session().await;
        tx.put("task/a", original());
        tx.commit().await.unwrap();
    }

    fn original() -> Value {
        json!({"id":"a","revision":"base","done":false})
    }

    pub(super) fn invalid_target(provider: &Loaded) -> Frozen {
        let valid = operation(provider, "finish", BTreeMap::new());
        let mut value: Value = serde_json::from_slice(valid.bytes()).unwrap();
        value["target"]["id"] = json!("../other");
        Frozen::decode(&serde_json::to_vec(&value).unwrap()).unwrap()
    }

    pub(in crate::registry) async fn record(registry: &Registry) -> Value {
        registry
            .stores()
            .of("first", "work")
            .await
            .unwrap()
            .session()
            .await
            .get("task/a")
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn client_atomic_result_respects_all_two_origin_orderings() {
        for actions in [
            [0, 1, 2, 3],
            [0, 2, 1, 3],
            [0, 2, 3, 1],
            [2, 3, 0, 1],
            [2, 0, 3, 1],
            [2, 0, 1, 3],
        ] {
            let dir = tempfile::tempdir().unwrap();
            let (registry, provider) = host(dir.path(), Fuse::never()).await;
            seed(&registry).await;
            let origins = [caller("owner"), caller("guest")];
            let operations = [
                operation(&provider, "finish", BTreeMap::new()),
                operation(&provider, "reopen", BTreeMap::new()),
            ];
            let mut results = [None, None];
            for action in actions {
                let i = action / 2;
                let origin = &origins[i];
                let operation = &operations[i];
                if action % 2 == 0 {
                    assert_eq!(
                        registry
                            .reserve_records_operation(origin, operation)
                            .await
                            .unwrap(),
                        Outcome::Accepted
                    );
                } else {
                    results[i] = registry
                        .execute_records_operation(
                            origin,
                            operation.request().id,
                        )
                        .await
                        .unwrap();
                }
            }
            let winner = usize::from(matches!(
                &results[1],
                Some(Outcome::Applied { .. })
            ));
            let Some(Outcome::Applied { resource }) = &results[winner] else {
                panic!("one write applied: {results:?}")
            };
            assert_eq!(
                results[1 - winner],
                Some(Outcome::Conflict {
                    current: Some(resource.clone())
                })
            );
            let previous = record(&registry).await;
            assert_eq!(previous["revision"], resource.record.revision.as_str());
            assert_ne!(previous["revision"], "base");
            assert_eq!(previous["done"], winner == 0);
            drop(registry);

            let (reopened, _) = host(dir.path(), Fuse::never()).await;
            for (i, expected) in results.into_iter().enumerate() {
                assert_eq!(
                    reopened
                        .execute_records_operation(
                            &origins[i],
                            operations[i].request().id
                        )
                        .await
                        .unwrap(),
                    expected
                );
            }
            assert_eq!(record(&reopened).await, previous);
        }
    }

    #[tokio::test]
    async fn client_atomic_result_reopens_each_boundary_and_recovers_a_lost_reply()
     {
        for cut in 0..=5 {
            let dir = tempfile::tempdir().unwrap();
            let (setup, provider) = host(dir.path(), Fuse::never()).await;
            seed(&setup).await;
            drop(setup);
            let command = operation(&provider, "finish", BTreeMap::new());
            let id = command.request().id;
            let origin = caller("owner");
            let (crash, _) = host(dir.path(), Fuse::after(cut)).await;
            let reservation =
                crash.reserve_records_operation(&origin, &command).await;
            assert_eq!(reservation.is_ok(), cut >= 2, "cut {cut}");
            let lost = if reservation.is_ok() {
                let answer = crash.execute_records_operation(&origin, id).await;
                assert_eq!(answer.is_ok(), cut == 5, "cut {cut}");
                answer.ok().flatten()
            } else {
                None
            };
            drop(crash);

            let (reopened, _) = host(dir.path(), Fuse::never()).await;
            let stores = reopened.stores();
            let row = record(&reopened).await;
            let index = stores
                .client_operations()
                .await
                .unwrap()
                .client_receipt(&origin, id)
                .await
                .unwrap();
            assert_eq!(index.is_some(), cut >= 2, "cut {cut}");
            let receipt = stores
                .of("first", "work")
                .await
                .unwrap()
                .client_receipt(&origin, id)
                .await
                .unwrap();
            assert_eq!(receipt.is_some(), cut == 5, "cut {cut}");
            if let Some(receipt) = receipt {
                assert_eq!(Some(&receipt.outcome), lost.as_ref());
                assert!(
                    matches!(receipt.outcome, Outcome::Applied { resource } if row["revision"] == resource.record.revision.as_str())
                );
                assert_eq!(row["done"], true);
            } else {
                assert_eq!(row, original());
            }
            reopened
                .reserve_records_operation(&origin, &command)
                .await
                .unwrap();
            let answer = reopened
                .execute_records_operation(&origin, id)
                .await
                .unwrap();
            assert!(
                matches!(&answer, Some(Outcome::Applied { resource }) if record(&reopened).await["revision"] == resource.record.revision.as_str())
            );
            if let Some(lost) = lost {
                assert_eq!(answer, Some(lost));
            }
            let applied = record(&reopened).await;
            assert_eq!(
                reopened
                    .execute_records_operation(&origin, id)
                    .await
                    .unwrap(),
                answer
            );
            assert_eq!(record(&reopened).await, applied);
        }
    }

    #[tokio::test]
    async fn client_remote_acceptance_replays_only_durable_work_after_reopen() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        use heiko_ui_client::operation::Status;
        use heiko_ui_plugin::client_services::{
            Error as PortError,
            Submission,
        };

        for cut in [0, 2, 3, 4, 5] {
            let dir = tempfile::tempdir().unwrap();
            let (initial, provider) = host(dir.path(), Fuse::never()).await;
            seed(&initial).await;
            drop(initial);
            let origin = caller("owner");
            let command = operation(&provider, "finish", BTreeMap::new());
            let id = command.request().id;
            let (crashed, _) = host(dir.path(), Fuse::after(cut)).await;
            let port = crashed.client_service_port();
            match port.submit(origin.clone(), command.clone()).await {
                Ok(Submission::Accepted(continue_after_ack)) if cut >= 2 => {
                    let result = continue_after_ack.await;
                    assert_eq!(
                        result.is_ok(),
                        cut == 5,
                        "crash boundary {cut}"
                    );
                }
                Err(PortError::Storage) if cut == 0 => {}
                _ => panic!("unexpected durable admission at boundary {cut}"),
            }
            drop(port);
            drop(crashed);

            let writes = Arc::new(AtomicUsize::new(0));
            let count = writes.clone();
            let (reopened, _) = host(dir.path(), Fuse::never()).await;
            let reopened = reopened.with_stores(Arc::new(
                Stores::at(dir.path().to_owned()).with_changed(Arc::new(
                    move || {
                        count.fetch_add(1, Ordering::SeqCst);
                    },
                )),
            ));
            let port = reopened.client_service_port();
            if cut == 5 {
                // A crash after the domain transaction and before the recovery
                // index hint must still recover the same terminal receipt.
                let pool = sqlx::SqlitePool::connect_with(
                    sqlx::sqlite::SqliteConnectOptions::new()
                        .filename(dir.path().join(".client-operations.db")),
                )
                .await
                .unwrap();
                assert_eq!(
                    sqlx::query("UPDATE client_receipts SET finished = 0")
                        .execute(&pool)
                        .await
                        .unwrap()
                        .rows_affected(),
                    1,
                );
                pool.close().await;
            }
            let before = record(&reopened).await;
            port.recover().await.unwrap();
            let expected_recovery = (2..5).contains(&cut);
            assert_eq!(
                writes.load(Ordering::SeqCst),
                usize::from(expected_recovery)
            );
            let stored = record(&reopened).await;
            if cut == 0 {
                assert_eq!(stored, original());
                assert_eq!(
                    port.status(origin.clone(), "work".into(), id).await,
                    Ok(Status::NeedsReview)
                );
                let Submission::Accepted(execute) =
                    port.submit(origin.clone(), command.clone()).await.unwrap()
                else {
                    panic!("the request must remain retryable");
                };
                assert!(matches!(execute.await, Ok(Outcome::Applied { .. })));
                assert_eq!(writes.load(Ordering::SeqCst), 1);
            } else {
                assert_eq!(stored["done"], true);
                assert_eq!(stored == before, cut == 5);
            }
            let after = record(&reopened).await;
            assert!(matches!(
                port.status(origin.clone(), "work".into(), id).await,
                Ok(Status::Terminal { outcome: Outcome::Applied { resource }, .. })
                    if resource.record.revision.as_str() == after["revision"]
            ));
            let replacement = std::str::from_utf8(command.bytes())
                .unwrap()
                .replace("\"base\"", "\"changed\"");
            assert!(matches!(
                port.submit(
                    origin.clone(),
                    Frozen::decode(replacement.as_bytes()).unwrap()
                )
                .await,
                Err(PortError::ChangedPayload),
            ));
            let Submission::Accepted(retry) =
                port.submit(origin.clone(), command).await.unwrap()
            else {
                panic!("repeated admission should recover the original result");
            };
            assert!(matches!(retry.await, Ok(Outcome::Applied { .. })));
            port.recover().await.unwrap();
            assert_eq!(record(&reopened).await, after);
            assert_eq!(writes.load(Ordering::SeqCst), usize::from(cut != 5));

            let refused = invalid_target(&provider);
            let refused_id = refused.request().id;
            assert!(matches!(
                port.submit(origin.clone(), refused).await,
                Ok(Submission::Refused(Outcome::Invalid))
            ));
            assert!(matches!(
                port.status(origin, "work".into(), refused_id).await,
                Ok(Status::Terminal {
                    outcome: Outcome::Invalid,
                    ..
                })
            ));
            assert_eq!(record(&reopened).await, after);
        }
    }

    #[tokio::test]
    async fn client_atomic_result_records_refusals_without_changing_the_domain()
    {
        let dir = tempfile::tempdir().unwrap();
        let (registry, provider) = host(dir.path(), Fuse::never()).await;
        seed(&registry).await;
        let owner = caller("owner");
        let bad = invalid_target(&provider);
        assert_eq!(
            registry
                .reserve_records_operation(&owner, &bad)
                .await
                .unwrap(),
            Outcome::Invalid
        );
        assert_eq!(
            registry
                .execute_records_operation(&owner, bad.request().id)
                .await
                .unwrap(),
            Some(Outcome::Invalid)
        );

        for expected in [Outcome::Denied, Outcome::Unsupported] {
            let command = operation(&provider, "finish", BTreeMap::new());
            let id = command.request().id;
            assert_eq!(
                registry
                    .reserve_records_operation(&owner, &command)
                    .await
                    .unwrap(),
                Outcome::Accepted
            );
            let mut changed = policy();
            if expected == Outcome::Denied {
                changed.grants.clear();
            } else {
                let mut state = registry.0.state.write().unwrap();
                state.active[0].loaded.digest =
                    "replacement version".to_owned();
            }
            registry.set_client_service_policy(changed);
            assert_eq!(
                registry
                    .execute_records_operation(&owner, id)
                    .await
                    .unwrap(),
                Some(expected.clone())
            );
            registry.set_client_service_policy(policy());
            registry.0.state.write().unwrap().active[0].loaded.digest =
                provider.digest.clone();
            assert_eq!(
                registry
                    .execute_records_operation(&owner, id)
                    .await
                    .unwrap(),
                Some(expected)
            );
        }
        assert_eq!(record(&registry).await, original());
    }

    #[tokio::test]
    async fn client_command_arguments_apply_owned_values_without_overriding_identity()
     {
        use crate::runtime::{Files, PLUGIN, load};

        let dir = tempfile::tempdir().unwrap();
        let (registry, _) = host(dir.path(), Fuse::never()).await;
        let files = Files::from_paths(
            &[
                ("heiko.toml".into(), b"name = \"first\"\nversion = \"1.0.0\"\ndescription = \"Edit fixture\"\ncontract = \"src/contract.luau\"\n".to_vec()),
                ("src/contract.luau".into(), br#"
return { tasks = {
    version = 1, scope = "project", row = { title = "string", description = "string" },
    queries = {list = {returns = "rows", limit = 50}},
    commands = {edit = {target = "row", returns = "row", arguments = {
        title = "string", description = "string",
    }}},
} }
"#.to_vec()),
                ("src/plugin.luau".into(), br#"
local h = require("heiko")
return h.plugin({uses = {store=true}, services = {tasks = {
    records = {prefix = "task/"}, queries = {list = h.records.list},
    commands = {edit = function(row, args)
        assert(row.id == "a" and row.revision == "base")
        assert(args.id == nil and args.expected_revision == nil)
        assert(table.isfrozen(args))
        return {title = args.title, description = args.description}
    end},
}}})
"#.to_vec()),
            ],
            PLUGIN,
        ).unwrap();
        let provider = load("first", files).await.unwrap();
        registry.0.state.write().unwrap().active[0].loaded = provider.clone();
        let mut policy = policy();
        policy.grants.insert(Grant {
            principal: "owner".to_owned(),
            caller: PackageId::new("layout"),
            project: "work".to_owned(),
            provider: PackageId::new("first"),
            service: "checklist.tasks".to_owned(),
            operation: Operation::Command("edit".to_owned()),
        });
        registry.set_client_service_policy(policy);
        let store = registry.stores().of("first", "work").await.unwrap();
        let mut insert = store.session().await;
        let other = json!({"id":"b","revision":"other-r","title":"B","description":"Untouched"});
        insert.put("task/a", json!({"id":"a","revision":"base","title":"A","description":"Original"}));
        insert.put("task/b", other.clone());
        insert.commit().await.unwrap();

        let origin = caller("owner");
        let arguments = [
            ("title".into(), json!("Renamed")),
            ("description".into(), json!("First\nSecond")),
        ]
        .into();
        let command = operation(&provider, "edit", arguments);
        let id = command.request().id;
        let mut changed: Value =
            serde_json::from_slice(command.bytes()).unwrap();
        for (name, value) in
            [("id", json!("b")), ("expected_revision", json!("other-r"))]
        {
            let mut smuggled = changed.clone();
            smuggled["arguments"][name] = value;
            let error = Frozen::decode(&serde_json::to_vec(&smuggled).unwrap())
                .unwrap_err();
            assert_eq!(error.path, format!("arguments.{name}"));
        }
        assert_eq!(
            registry
                .reserve_records_operation(&origin, &command)
                .await
                .unwrap(),
            Outcome::Accepted
        );
        changed["arguments"]["title"] = json!("Another title");
        let replacement =
            Frozen::decode(&serde_json::to_vec(&changed).unwrap()).unwrap();
        assert_eq!(
            registry
                .reserve_records_operation(&origin, &replacement)
                .await,
            Err(Error::ChangedPayload)
        );

        let outcome = registry
            .execute_records_operation(&origin, id)
            .await
            .unwrap();
        let Some(Outcome::Applied { resource }) = outcome else {
            panic!("typed edit was not applied: {outcome:?}");
        };
        assert_eq!(resource.record.id.as_str(), "a");
        let after = record(&registry).await;
        assert_eq!(after["title"], "Renamed");
        assert_eq!(after["description"], "First\nSecond");
        assert_eq!(
            store.session().await.get("task/b").await.unwrap(),
            Some(other)
        );

        changed["id"] = json!(OperationId::new());
        let stale =
            Frozen::decode(&serde_json::to_vec(&changed).unwrap()).unwrap();
        assert_eq!(
            registry
                .reserve_records_operation(&origin, &stale)
                .await
                .unwrap(),
            Outcome::Accepted
        );
        assert_eq!(
            registry
                .execute_records_operation(&origin, stale.request().id)
                .await
                .unwrap(),
            Some(Outcome::Conflict {
                current: Some(resource)
            }),
        );
        assert_eq!(record(&registry).await, after);
    }

    #[tokio::test]
    async fn client_atomic_result_indexes_idempotency_across_project_stores() {
        let dir = tempfile::tempdir().unwrap();
        let (work, provider) = host(dir.path(), Fuse::never()).await;
        let (home, _) = host(dir.path(), Fuse::never()).await;
        work.stores().client_operations().await.unwrap();
        home.stores().client_operations().await.unwrap();
        let first = operation(&provider, "finish", BTreeMap::new());
        let second = std::str::from_utf8(first.bytes())
            .unwrap()
            .replace(r#""project":"work""#, r#""project":"home""#);
        let second = Frozen::decode(second.as_bytes()).unwrap();
        assert_ne!(first.hash(), second.hash());
        let origin = caller("owner");
        let (left, right) = tokio::join!(
            work.reserve_records_operation(&origin, &first),
            home.reserve_records_operation(&origin, &second),
        );
        assert!(
            matches!(
                (&left, &right),
                (Ok(Outcome::Accepted), Err(Error::ChangedPayload))
                    | (Err(Error::ChangedPayload), Ok(Outcome::Denied))
            ),
            "{left:?} {right:?}"
        );
    }
}
