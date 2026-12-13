use std::sync::Arc;

use heiko_ui_client::{
    operation::{Frozen, OperationId, Outcome, Status, create},
    read::{Failure, Page},
    release::{
        Notice,
        chunks::{ChunkAnswer, ChunkRequest},
    },
};
use heiko_ui_plugin::{
    client_services::{
        ClientServices,
        EffectAuthority,
        Error,
        InstalledPresentation,
        Origin,
        Port,
        Read,
        Submission,
    },
    registry::HostFuture,
};

use super::{
    super::{
        Registry,
        WeakRegistry,
        client_authority::{Call, Operation, Refusal},
        client_records,
    },
    Access,
};
use crate::store::client_receipts;

struct Provider(WeakRegistry);

impl Registry {
    pub fn client_service_port(&self) -> Port {
        Arc::new(Provider(self.downgrade()))
    }
}

impl ClientServices for Provider {
    fn bundled_issue_edit_pin(
        &self,
    ) -> Option<heiko_ui_client::resolve::PublicPin> {
        self.0.upgrade()?.bundled_issue_edit_pin().cloned()
    }

    fn enable_bundled_agent_form(
        &self,
        host: &str,
    ) -> Option<(Origin, heiko_ui_client::resolve::PublicPin)> {
        let registry = self.0.upgrade()?;
        let origin = registry.enable_bundled_agent_form(host)?;
        Some((origin, super::super::agent_effects::creation_pin().clone()))
    }

    fn effect_authority(
        &self,
        origin: &Origin,
        request: &create::Frozen,
    ) -> Result<EffectAuthority, Error> {
        let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
        registry
            .external_effects()
            .ok_or(Error::Unavailable)?
            .authority(origin, request)
    }

    fn create_approved(
        &self,
        approved: create::confirmation::Approved,
    ) -> HostFuture<'_, Result<create::Outcome, Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry
                .external_effects()
                .ok_or(Error::Unavailable)?
                .execute(&registry, approved)
                .await
        })
    }

    fn effect_status(
        &self,
        origin: Origin,
        request: create::Frozen,
    ) -> HostFuture<'_, Result<create::Status, Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry
                .external_effects()
                .ok_or(Error::Unavailable)?
                .status(&registry, &origin, &request)
                .await
        })
    }

    fn installed_presentations(&self) -> Vec<InstalledPresentation> {
        self.0
            .upgrade()
            .map(|registry| registry.installed_presentations())
            .unwrap_or_default()
    }

    fn watch_installed_read(
        &self,
        origin: &Origin,
        read: &Read,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        let registry = self.0.upgrade()?;
        let (service, _, _) =
            registry.installed_read_service(origin, read).ok()?;
        Some(registry.stores().watch_prefix(
            read.pin.provider.as_str(),
            &read.project,
            service.prefix,
        ))
    }

    fn watch_read(
        &self,
        origin: &Origin,
        read: &Read,
    ) -> Option<tokio::sync::watch::Receiver<()>> {
        let registry = self.0.upgrade()?;
        let (call, _) = record_read_call(read.clone());
        let prefix = registry
            .reserve_client_service(origin.clone(), call)
            .ok()?
            .start(|authorized| authorized.service.prefix.clone())
            .ok()?;
        Some(registry.stores().watch_prefix(
            read.pin.provider.as_str(),
            &read.project,
            prefix,
        ))
    }

    fn read_installed(
        &self,
        origin: Origin,
        call: Read,
    ) -> HostFuture<'_, Result<Page, Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry
                .query_installed_client_records(origin, call)
                .await
                .map_err(read_error)
        })
    }

    fn submit_installed(
        &self,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'_, Result<Submission, Error>> {
        self.submit_for(Access::Installed, origin, operation)
    }

    fn status_installed(
        &self,
        origin: Origin,
        project: String,
        operation: OperationId,
    ) -> HostFuture<'_, Result<Status, Error>> {
        Box::pin(async move {
            let host = self.0.upgrade().ok_or(Error::Unavailable)?;
            host.records_status_for(
                Access::Installed,
                &origin,
                &project,
                operation,
            )
            .await
            .map_err(ledger_error)
        })
    }

    fn recover_installed(
        &self,
        host: String,
    ) -> HostFuture<'_, Result<(), Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry
                .recover_records_for(Access::Installed, &host)
                .await
                .map_err(ledger_error)?;
            registry.recover_external_effects(&host).await
        })
    }

    fn release_chunk(
        &self,
        origin: Origin,
        request: ChunkRequest,
    ) -> HostFuture<'_, ChunkAnswer> {
        Box::pin(async move {
            let Some(registry) = self.0.upgrade() else {
                return ChunkAnswer::Unavailable;
            };
            registry.read_client_chunk(origin, request).await
        })
    }

    fn release_builds(
        &self,
    ) -> Vec<heiko_ui_plugin::client_services::ReleaseBuild> {
        self.0
            .upgrade()
            .map(|registry| registry.release_builds())
            .unwrap_or_default()
    }

    fn publish_installed_release(
        &self,
        host: String,
        reviewed: heiko_ui_plugin::client_services::ReleaseBuild,
    ) -> HostFuture<'_, Result<Notice, Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry.publish_installed_release(host, reviewed).await
        })
    }

    fn release_notice(
        &self,
        host: String,
    ) -> HostFuture<'_, Result<Option<Notice>, Error>> {
        Box::pin(async move {
            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            registry
                .client_release_notice(&host)
                .await
                .map_err(|_| Error::Storage)
        })
    }

    fn shared_graphs(
        &self,
        host: String,
    ) -> HostFuture<'_, Vec<heiko_ui_client::graph::shared::Published>> {
        Box::pin(async move {
            match self.0.upgrade() {
                Some(registry) => registry.client_shared_graphs(&host).await,
                None => Vec::new(),
            }
        })
    }

    fn read_graph(
        &self,
        origin: Origin,
        call: Read,
    ) -> HostFuture<'_, Result<heiko_ui_client::graph::GraphResult, Error>>
    {
        Box::pin(async move {
            use super::super::client_graph;

            let registry = self.0.upgrade().ok_or(Error::Unavailable)?;
            if call.cursor.is_some() {
                return Err(Error::Invalid);
            }
            registry
                .query_client_graph(
                    origin,
                    Call {
                        project: call.project,
                        pin: call.pin,
                        operation: Operation::Query(call.method),
                        arguments: serde_json::to_value(call.arguments)
                            .expect("typed query"),
                    },
                )
                .await
                .map_err(|error| match error {
                    client_graph::Error::Refused(
                        Refusal::ProviderUnavailable
                        | Refusal::ProviderDisabled,
                    ) => Error::Unavailable,
                    client_graph::Error::Refused(_) => Error::Denied,
                    client_graph::Error::InvalidArguments
                    | client_graph::Error::Projection(_) => Error::Invalid,
                    client_graph::Error::Storage(_)
                    | client_graph::Error::InvalidRecord { .. } => {
                        Error::Storage
                    }
                })
        })
    }

    fn recover(&self) -> HostFuture<'_, Result<(), Error>> {
        Box::pin(async {
            let host = self.0.upgrade().ok_or(Error::Unavailable)?;
            host.recover_records_operations()
                .await
                .map_err(ledger_error)
        })
    }

    fn read<'a>(
        &'a self,
        origin: Origin,
        call: Read,
    ) -> HostFuture<'a, Result<Page, Error>> {
        Box::pin(async move {
            let host = self.0.upgrade().ok_or(Error::Unavailable)?;
            let (call, cursor) = record_read_call(call);
            host.query_client_records_page(origin, call, cursor)
                .await
                .map_err(read_error)
        })
    }

    fn submit<'a>(
        &'a self,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'a, Result<Submission, Error>> {
        self.submit_for(Access::Policy, origin, operation)
    }

    fn status<'a>(
        &'a self,
        origin: Origin,
        project: String,
        operation: OperationId,
    ) -> HostFuture<'a, Result<Status, Error>> {
        Box::pin(async move {
            let host = self.0.upgrade().ok_or(Error::Unavailable)?;
            host.records_operation_status(&origin, &project, operation)
                .await
                .map_err(ledger_error)
        })
    }

    fn consume<'a>(
        &'a self,
        origin: Origin,
        project: String,
        operation: OperationId,
        status: Status,
    ) -> HostFuture<'a, Result<bool, Error>> {
        Box::pin(async move {
            let host = self.0.upgrade().ok_or(Error::Unavailable)?;
            host.confirm_records_consumption(
                &origin,
                &project,
                operation,
                status,
                super::retention::now_seconds(),
            )
            .await
            .map_err(ledger_error)
        })
    }
}

impl Provider {
    fn submit_for(
        &self,
        access: Access,
        origin: Origin,
        operation: Frozen,
    ) -> HostFuture<'_, Result<Submission, Error>> {
        Box::pin(async move {
            let host = self.0.upgrade().ok_or(Error::Unavailable)?;
            let admission = host
                .reserve_records_with(access, &origin, &operation)
                .await
                .map_err(ledger_error)?;
            if admission != Outcome::Accepted {
                return Ok(Submission::Refused(admission));
            }
            let id = operation.request().id;
            Ok(Submission::Accepted(Box::pin(async move {
                host.execute_records_with(access, &origin, id)
                    .await
                    .map(|outcome| outcome.unwrap_or(Outcome::NeedsReview))
                    .map_err(ledger_error)
            })))
        })
    }
}

fn record_read_call(
    read: Read,
) -> (Call, Option<heiko_ui_client::read::Cursor>) {
    (
        Call {
            project: read.project,
            pin: read.pin,
            operation: Operation::Query(read.method),
            arguments: serde_json::to_value(read.arguments)
                .expect("typed arguments"),
        },
        read.cursor,
    )
}

fn read_error(error: client_records::Error) -> Error {
    match error {
        client_records::Error::Refused(
            Refusal::ProviderChanged
            | Refusal::ProviderDisabled
            | Refusal::ProviderUnavailable
            | Refusal::SchemaChanged
            | Refusal::MethodNotImported,
        ) => Error::Unavailable,
        client_records::Error::Refused(_) => Error::Denied,
        client_records::Error::Storage(_) => Error::Storage,
        client_records::Error::Result(Failure::Overflow { limit }) => {
            Error::Overflow { limit }
        }
        client_records::Error::Result(Failure::RefreshRequired) => {
            Error::RefreshRequired
        }
        client_records::Error::InvalidArguments
        | client_records::Error::InvalidRecord { .. }
        | client_records::Error::Result(_) => Error::Invalid,
    }
}

fn ledger_error(error: client_receipts::Error) -> Error {
    match error {
        client_receipts::Error::ChangedPayload => Error::ChangedPayload,
        client_receipts::Error::InvalidOrigin => Error::Denied,
        client_receipts::Error::Busy | client_receipts::Error::Storage(_) => {
            Error::Storage
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{collections::BTreeMap, sync::Mutex};

    use heiko_luau_plugins::LuauPluginsUi;
    use heiko_ui_client::read::FieldValue;
    use heiko_ui_plugin::{
        Services,
        client_services::port,
        registry::HostState,
        services::names::CLIENT_SERVICES,
    };

    use super::*;
    use crate::{
        half::LuauPluginsHost,
        registry::{
            client_authority::tests::{caller, pin},
            client_operations::tests::{host, operation, record, seed},
        },
        store::Fuse,
    };

    #[derive(Debug, PartialEq, Eq)]
    enum Call {
        Read(Origin, Box<Read>),
        Submit(Origin, Box<Frozen>),
        Status(Origin, String, OperationId),
    }

    #[derive(Default)]
    struct Fake(Mutex<Vec<Call>>);

    impl ClientServices for Fake {
        fn read<'a>(
            &'a self,
            origin: Origin,
            read: Read,
        ) -> HostFuture<'a, Result<Page, Error>> {
            self.0
                .lock()
                .unwrap()
                .push(Call::Read(origin, Box::new(read)));
            Box::pin(async { Err(Error::Denied) })
        }

        fn submit<'a>(
            &'a self,
            origin: Origin,
            operation: Frozen,
        ) -> HostFuture<'a, Result<Submission, Error>> {
            self.0
                .lock()
                .unwrap()
                .push(Call::Submit(origin, Box::new(operation)));
            Box::pin(async { Ok(Submission::Refused(Outcome::Unsupported)) })
        }

        fn status<'a>(
            &'a self,
            origin: Origin,
            project: String,
            operation: OperationId,
        ) -> HostFuture<'a, Result<Status, Error>> {
            self.0
                .lock()
                .unwrap()
                .push(Call::Status(origin, project, operation));
            Box::pin(async { Ok(Status::NeedsReview) })
        }
    }

    #[tokio::test]
    async fn client_service_port_uses_the_same_typed_registry_for_all_calls() {
        let dir = tempfile::tempdir().unwrap();
        let (_, provider) = host(dir.path(), Fuse::never()).await;
        let origin = caller("owner");
        let request = operation(&provider, "finish", BTreeMap::new());
        let read = Read {
            cursor: None,
            project: "work".to_owned(),
            pin: pin(&provider, true),
            method: "list".to_owned(),
            arguments: BTreeMap::new(),
        };
        let fake = Arc::new(Fake::default());
        let offered = Services::default()
            .offer_unique(CLIENT_SERVICES, fake.clone() as Port);
        let service = port(&offered).unwrap();
        assert_eq!(
            service.read(origin.clone(), read.clone()).await,
            Err(Error::Denied)
        );
        assert!(matches!(
            service.submit(origin.clone(), request.clone()).await,
            Ok(Submission::Refused(Outcome::Unsupported))
        ));
        let id = request.request().id;
        assert_eq!(
            service.status(origin.clone(), "work".to_owned(), id).await,
            Ok(Status::NeedsReview)
        );
        assert_eq!(
            *fake.0.lock().unwrap(),
            [
                Call::Read(origin.clone(), Box::new(read)),
                Call::Submit(origin.clone(), Box::new(request)),
                Call::Status(origin, "work".to_owned(), id),
            ]
        );
        let second = Services::default()
            .offer_unique(CLIENT_SERVICES, Arc::new(Fake::default()) as Port);
        assert!(matches!(
            port(&offered.clone().and(&second)),
            Err(Error::Unavailable)
        ));
        assert!(matches!(
            port(&second.and(&offered)),
            Err(Error::Unavailable)
        ));
        assert!(matches!(
            port(&Services::default()),
            Err(Error::Unavailable)
        ));
    }

    #[tokio::test]
    async fn client_service_port_runs_a_real_provider_through_the_host_half() {
        let dir = tempfile::tempdir().unwrap();
        let (host, provider) = host(dir.path(), Fuse::never()).await;
        seed(&host).await;
        let owner = caller("owner");
        let state: HostState = Box::new(host.clone());
        let plugins = heiko_ui_plugin::Registry::new()
            .with(LuauPluginsUi)
            .host(LuauPluginsHost);
        let plugin = plugins.get(crate::NAME).unwrap();
        let provided = plugin.provide(&state, Services::default());
        let service = port(&provided).unwrap();
        assert!(matches!(
            port(&plugin.provide(&state, provided.clone())),
            Err(Error::Unavailable)
        ));
        let read = Read {
            cursor: None,
            project: "work".to_owned(),
            pin: pin(&provider, true),
            method: "list".to_owned(),
            arguments: BTreeMap::new(),
        };
        let initial = service.read(owner.clone(), read.clone()).await.unwrap();
        assert_eq!(initial.key().scope.principal, owner.principal);
        assert_eq!(initial.key().scope.host, owner.host);
        let request = operation(&provider, "finish", BTreeMap::new());
        assert_eq!(initial.rows()[0].reference, request.request().target);
        let id = request.request().id;
        let Submission::Accepted(finish) =
            service.submit(owner.clone(), request).await.unwrap()
        else {
            panic!("records submission accepted");
        };
        assert_eq!(
            service
                .status(owner.clone(), "work".to_owned(), id)
                .await
                .unwrap(),
            Status::Pending
        );
        assert_eq!(record(&host).await["done"], false);
        let outcome = finish.await.unwrap();
        let Outcome::Applied { resource } = &outcome else {
            panic!("write applied: {outcome:?}");
        };
        let page = service.read(owner.clone(), read.clone()).await.unwrap();
        assert_eq!(page.rows()[0].reference, resource.record);
        assert_eq!(page.rows()[0].fields["done"], FieldValue::Boolean(true));
        assert_eq!(
            service
                .status(owner.clone(), "work".to_owned(), id)
                .await
                .unwrap(),
            Status::Terminal {
                version: 1,
                outcome: outcome.clone()
            },
        );

        for missing in [false, true] {
            {
                let mut state = host.0.state.write().unwrap();
                if missing {
                    state.disabled.clear();
                    state.active.clear();
                } else {
                    state.disabled.insert("first".to_owned());
                }
            }
            assert_eq!(
                service.read(owner.clone(), read.clone()).await,
                Err(Error::Unavailable)
            );
        }
        assert_eq!(record(&host).await["done"], true);
        assert_eq!(
            record(&host).await["revision"],
            resource.record.revision.as_str()
        );
    }
}
