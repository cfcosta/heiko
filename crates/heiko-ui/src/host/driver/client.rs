//! Private local-client traffic. None of these values are workspace updates
//! or part of the v4 wire format.

use std::sync::{Arc, Weak};

use heiko_ui_client::{
    operation::{Frozen, OperationId, Outcome, Status},
    read::Failure,
    release::chunks::{ChunkAnswer, ChunkReply},
    remote::{
        ClientConsumedReply,
        ClientQuery,
        ClientReadReply,
        ClientReadStatus,
    },
    resolve::PublicPin,
};
use heiko_ui_plugin::{
    Services,
    app::{ClientStatus, ClientStatusReply, Commit},
    client_services::{self, Error, Origin, Port, Read, Submission},
    wire::ClientReplyBody,
};
use heiko_ui_state::client_reads::{Notice, Reply, Subscriptions, Ticket};
use tokio::sync::oneshot;

use super::{Host, HostEventsTx};
use crate::mirror::{RemoteClientRequest, RemoteClientService};

#[derive(Clone)]
pub struct LocalClient {
    host: Weak<Host>,
    origin: Origin,
    installed: bool,
}

impl HostEventsTx {
    pub fn bundled_issue_edit(&self) -> Option<(Origin, PublicPin)> {
        let host = self.host.upgrade()?;
        let pin = port(&host).ok()?.bundled_issue_edit_pin()?;
        Some((
            Origin {
                host: host.effect_host.to_string(),
                principal: client_services::INSTALLED_PRINCIPAL.into(),
                package: heiko_ui_client::PackageId::new(
                    heiko_ui_client::agent_form::BUNDLED_PACKAGE,
                ),
            },
            pin,
        ))
    }

    /// Resolves the exact editor contract imported by the active approved layout.
    pub fn installed_issue_edit(
        &self,
        package: &heiko_ui_client::PackageId,
        digest: &str,
    ) -> Option<(Origin, PublicPin)> {
        let host = self.host.upgrade()?;
        let services = port(&host).ok()?;
        let expected = services.bundled_issue_edit_pin()?;
        let approved =
            services
                .installed_presentations()
                .into_iter()
                .any(|candidate| {
                    candidate.archive.digest() == digest
                        && &candidate.archive.metadata().package == package
                        && candidate.pins.values().any(|pin| pin == &expected)
                });
        approved.then(|| {
            (
                Origin {
                    host: host.effect_host.to_string(),
                    principal: client_services::INSTALLED_PRINCIPAL.into(),
                    package: package.clone(),
                },
                expected,
            )
        })
    }

    /// `origin` is supplied by the trusted local window when it mounts a package.
    pub fn client(&self, origin: Origin) -> LocalClient {
        LocalClient {
            host: self.host.clone(),
            origin,
            installed: false,
        }
    }

    /// The native window chooses this path for a mounted installed package.
    pub fn installed_client(&self, origin: Origin) -> LocalClient {
        LocalClient {
            host: self.host.clone(),
            origin,
            installed: true,
        }
    }

    pub(crate) fn client_request(&self, remote: RemoteClientRequest) {
        let Some(host) = self.host.upgrade() else {
            return;
        };
        let guard = host.job();
        host.runtime_handle().spawn(async move {
            let _guard = guard;
            let service = port(&host);
            match remote.request {
                RemoteClientService::ReleaseChunk {
                    correlation,
                    request,
                    advertised,
                } if remote.delivery.is_none() => {
                    let answer = match (advertised, service) {
                        (Err(error), _) => error,
                        (Ok(total), Ok(service)) => {
                            let answer = service
                                .release_chunk(remote.origin, request.clone())
                                .await;
                            match &answer {
                                ChunkAnswer::Ready { chunk }
                                    if chunk.total != total
                                        || !request.matches_chunk(chunk) =>
                                {
                                    ChunkAnswer::Unavailable
                                }
                                _ => answer,
                            }
                        }
                        (Ok(_), Err(_)) => ChunkAnswer::Unavailable,
                    };
                    let response =
                        ClientReplyBody::ReleaseChunk(Box::new(ChunkReply {
                            request,
                            answer,
                        }));
                    if let Ok(body) =
                        heiko_crdt::canonical::encode_wire(&response)
                    {
                        let _ = (remote.reply)(correlation, body).await;
                    }
                }
                RemoteClientService::Command(operation)
                    if remote.delivery.is_some() =>
                {
                    if let Ok(service) = service {
                        accept_command(
                            service,
                            remote.origin,
                            operation,
                            remote.commit,
                        )
                        .await;
                    }
                }
                RemoteClientService::Read { correlation, query }
                    if remote.delivery.is_none() =>
                {
                    let answer =
                        remote_read(service, remote.origin, *query).await;
                    let mut encoded = heiko_crdt::canonical::encode_wire(
                        &ClientReplyBody::Read(Box::new(ClientReadReply {
                            answer,
                        })),
                    );
                    if encoded.as_ref().is_ok_and(|body| {
                        body.len() > heiko_remote::wire::MAX_CLIENT_REPLY
                    }) {
                        encoded = heiko_crdt::canonical::encode_wire(
                            &ClientReplyBody::Read(Box::new(ClientReadReply {
                                answer: ClientReadStatus::Failed,
                            })),
                        );
                    }
                    if let Ok(body) = encoded {
                        let _ = (remote.reply)(correlation, body).await;
                    }
                }
                RemoteClientService::Lookup {
                    correlation,
                    project,
                    operation,
                } if remote.delivery.is_none() => {
                    let status = match service {
                        Ok(service) => {
                            service
                                .status(
                                    remote.origin,
                                    project.clone(),
                                    operation,
                                )
                                .await
                        }
                        Err(error) => Err(error),
                    };
                    let answer = match status {
                        Ok(status) => ClientStatus::Report { status },
                        Err(Error::Denied | Error::Invalid) => {
                            ClientStatus::Report {
                                status: Status::NeedsReview,
                            }
                        }
                        Err(_) => ClientStatus::Unavailable,
                    };
                    let response = ClientReplyBody::Status(ClientStatusReply {
                        operation,
                        project,
                        answer,
                    });
                    if let Ok(body) =
                        heiko_crdt::canonical::encode_wire(&response)
                    {
                        let _ = (remote.reply)(correlation, body).await;
                    }
                }
                RemoteClientService::Consume {
                    correlation,
                    project,
                    operation,
                    status,
                } if remote.delivery.is_none() => {
                    let consumed = match service {
                        Ok(service) => service
                            .consume(
                                remote.origin,
                                project.clone(),
                                operation,
                                status,
                            )
                            .await
                            .unwrap_or(false),
                        Err(_) => false,
                    };
                    let response =
                        ClientReplyBody::Consumed(ClientConsumedReply {
                            operation,
                            project,
                            consumed,
                        });
                    if let Ok(body) =
                        heiko_crdt::canonical::encode_wire(&response)
                    {
                        let _ = (remote.reply)(correlation, body).await;
                    }
                }
                _ => {}
            }
        });
    }
}

async fn remote_read(
    service: Result<Port, Error>,
    origin: Origin,
    query: ClientQuery,
) -> ClientReadStatus {
    let Some(key) = query.key(&origin.host, &origin.principal) else {
        return ClientReadStatus::Invalid;
    };
    let result = match service {
        Ok(service) => {
            service
                .read(
                    origin,
                    Read {
                        project: query.project,
                        pin: query.pin,
                        method: query.method,
                        arguments: query.arguments,
                        cursor: key.cursor.clone(),
                    },
                )
                .await
        }
        Err(error) => Err(error),
    };
    match result {
        Ok(page)
            if page.key() == &key
                && page.rows().len() <= query.limit as usize =>
        {
            ClientReadStatus::Ready {
                page: page.into_raw(),
            }
        }
        Ok(page) if page.key() == &key => {
            ClientReadStatus::Overflow { limit: query.limit }
        }
        Ok(_) | Err(Error::Invalid | Error::ChangedPayload) => {
            ClientReadStatus::Invalid
        }
        Err(Error::Unavailable) => ClientReadStatus::Unavailable,
        Err(Error::Denied) => ClientReadStatus::Denied,
        Err(Error::Overflow { .. }) => {
            ClientReadStatus::Overflow { limit: query.limit }
        }
        Err(Error::RefreshRequired) => ClientReadStatus::RefreshRequired,
        Err(Error::Storage) => ClientReadStatus::Failed,
    }
}

async fn accept_command(
    service: Port,
    origin: Origin,
    operation: Frozen,
    commit: Commit,
) {
    match service.submit(origin, operation).await {
        Ok(Submission::Accepted(completion)) => {
            commit.confirm();
            let _ = completion.await;
        }
        Ok(Submission::Refused(_)) => commit.confirm(),
        Err(_) => commit.reject(),
    }
}

pub(super) fn recover(
    host: &Arc<Host>,
    closed: tokio_util::sync::CancellationToken,
) {
    let runtime = host.runtime_handle();
    let host = Arc::downgrade(host);
    runtime.spawn(async move {
        let Some(host) = host.upgrade() else { return };
        let Ok(service) = port(&host) else { return };
        tokio::select! {
            biased;
            () = closed.cancelled() => {}
            result = async {
                let installed_id = host.replica_id().to_string();
                let bundled_id = host.effect_host.to_string();
                let (remote, installed, bundled) = tokio::join!(
                    service.recover(),
                    service.recover_installed(installed_id.clone()),
                    async {
                        if bundled_id == installed_id {
                            return Ok(());
                        }
                        service.recover_installed(bundled_id).await
                    },
                );
                remote.and(installed).and(bundled)
            } => {
                if let Err(error) = result {
                    eprintln!("heiko: client operation recovery failed: {error:?}");
                }
            }
        }
    });
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandAnswer {
    pub id: OperationId,
    pub origin: Origin,
    pub project: String,
    pub result: Result<Outcome, Error>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Accepted,
    Refused,
}

pub struct LocalSubmission {
    /// Admission confirms that accepted work is durable. Refused work does
    /// not execute. A separate answer delivers the outcome.
    pub admitted: oneshot::Receiver<Result<Admission, Error>>,
    pub answer: oneshot::Receiver<CommandAnswer>,
}

pub struct ReadAnswer {
    ticket: Ticket,
    reply: Reply,
}

impl ReadAnswer {
    pub fn deliver(self, reads: &mut Subscriptions) -> Vec<Notice> {
        reads.deliver(&self.ticket, self.reply)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusAnswer {
    pub id: OperationId,
    pub origin: Origin,
    pub project: String,
    pub result: Result<Status, Error>,
}

impl LocalClient {
    pub fn submit(&self, operation: Frozen) -> LocalSubmission {
        let (admitted, admission_rx) = oneshot::channel();
        let (answer, answer_rx) = oneshot::channel();
        let origin = self.origin.clone();
        let installed = self.installed;
        let id = operation.request().id;
        let project = operation.request().project.clone();
        match self.host.upgrade() {
            Some(host) => {
                let runtime = host.runtime_handle();
                let busy = host.job();
                runtime.spawn(async move {
                    let _busy = busy;
                    let service = port(&host);
                    let result = match service {
                        Ok(service) if installed => {
                            if !host.accepts_installed_origin(&origin) {
                                Ok(Submission::Refused(Outcome::Denied))
                            } else if origin.host
                                == host.effect_host.to_string()
                                && host.save_crdt().await.is_err()
                            {
                                Err(Error::Storage)
                            } else {
                                service
                                    .submit_installed(origin.clone(), operation)
                                    .await
                            }
                        }
                        Ok(service) => {
                            service.submit(origin.clone(), operation).await
                        }
                        Err(error) => Err(error),
                    };
                    let result = match result {
                        Ok(Submission::Accepted(completion)) => {
                            let _ = admitted.send(Ok(Admission::Accepted));
                            completion.await
                        }
                        Ok(Submission::Refused(outcome)) => {
                            let _ = admitted.send(Ok(Admission::Refused));
                            Ok(outcome)
                        }
                        Err(error) => {
                            let _ = admitted.send(Err(error));
                            Err(error)
                        }
                    };
                    let _ = answer.send(CommandAnswer {
                        id,
                        origin,
                        project,
                        result,
                    });
                });
            }
            None => {
                let _ = admitted.send(Err(Error::Unavailable));
                let _ = answer.send(CommandAnswer {
                    id,
                    origin,
                    project,
                    result: Err(Error::Unavailable),
                });
            }
        }
        LocalSubmission {
            admitted: admission_rx,
            answer: answer_rx,
        }
    }

    pub async fn read(&self, ticket: Ticket, pin: PublicPin) -> ReadAnswer {
        let key = &ticket.key;
        let scope = &key.scope;
        let reply = if scope.host != self.origin.host
            || scope.principal != self.origin.principal
            || scope.provider != pin.provider
            || scope.service != pin.name
            || scope.version != pin.version
        {
            Reply::Denied
        } else if !pin.queries.contains_key(&scope.query)
            || key
                .cursor
                .as_ref()
                .is_some_and(|cursor| &cursor.scope != scope)
        {
            read_error(Error::Invalid)
        } else {
            let result = match self.host.upgrade() {
                Some(host) => {
                    let _busy = host.job();
                    match port(&host) {
                        Ok(service) => {
                            service
                                .read(
                                    self.origin.clone(),
                                    Read {
                                        project: scope.project.clone(),
                                        pin,
                                        method: scope.query.clone(),
                                        arguments: scope.arguments.clone(),
                                        cursor: key.cursor.clone(),
                                    },
                                )
                                .await
                        }
                        Err(error) => Err(error),
                    }
                }
                None => Err(Error::Unavailable),
            };
            match result {
                Ok(page) if page.key() == key => Reply::Ready(page),
                Ok(_) => read_error(Error::Invalid),
                Err(error) => read_error(error),
            }
        };
        ReadAnswer { ticket, reply }
    }

    pub async fn status(
        &self,
        project: String,
        id: OperationId,
    ) -> StatusAnswer {
        let origin = self.origin.clone();
        let result = match self.host.upgrade() {
            Some(host) => {
                let _busy = host.job();
                match port(&host) {
                    Ok(service) if self.installed => {
                        if host.accepts_installed_origin(&origin) {
                            service
                                .status_installed(
                                    origin.clone(),
                                    project.clone(),
                                    id,
                                )
                                .await
                        } else {
                            Ok(Status::NeedsReview)
                        }
                    }
                    Ok(service) => {
                        service
                            .status(origin.clone(), project.clone(), id)
                            .await
                    }
                    Err(error) => Err(error),
                }
            }
            None => Err(Error::Unavailable),
        };
        StatusAnswer {
            id,
            origin,
            project,
            result,
        }
    }
}

pub(super) fn port(host: &Arc<Host>) -> Result<Port, Error> {
    client_services::port(&host.provided(Services::default())).cloned()
}

fn read_error(error: Error) -> Reply {
    match error {
        Error::Unavailable => Reply::Unavailable,
        Error::Denied => Reply::Denied,
        Error::Overflow { limit } => Reply::Failed(Failure::Overflow { limit }),
        Error::RefreshRequired => Reply::Failed(Failure::RefreshRequired),
        Error::Invalid | Error::ChangedPayload | Error::Storage => {
            Reply::Failed(Failure::ReadFailed(
                "The client service could not read the records".to_owned(),
            ))
        }
    }
}
