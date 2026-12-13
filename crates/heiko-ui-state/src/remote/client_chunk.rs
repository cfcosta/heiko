//! Session-owned, ephemeral reads of a single advertised client archive range.

use std::collections::BTreeMap;

use heiko_remote::{Payload, Up, outbox::ClientScope};
use heiko_ui_client::{
    release::{
        Notice,
        chunks::{ChunkAnswer, ChunkReply, ChunkRequest},
    },
    remote::ClientRequest,
};

use super::machine::{DriverCommand, MachineStep};

pub(super) const CORRELATION_BIT: u64 = 1 << 62;
pub(super) const MAX_IN_FLIGHT: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Disconnected,
    Invalid,
    Busy,
    TimedOut,
    Cancelled,
}

impl std::fmt::Display for Error {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(match self {
            Self::Disconnected => {
                "the computer is unavailable for a client archive transfer"
            }
            Self::Invalid => "the client archive range or reply is invalid",
            Self::Busy => "too many client archive ranges are in flight",
            Self::TimedOut => "the client archive range timed out",
            Self::Cancelled => "the client archive range was cancelled",
        })
    }
}

impl std::error::Error for Error {}

#[derive(Clone)]
struct Fetch {
    id: u64,
    connection: u64,
    scope: ClientScope,
    request: ChunkRequest,
    total: u64,
}

#[derive(Clone, Default)]
pub(super) struct Transfers {
    next: u64,
    pending: BTreeMap<u64, Fetch>,
}

pub(super) fn owns_correlation(value: u64) -> bool {
    value >> 62 == 1
}

impl Transfers {
    pub(super) fn start(
        &mut self,
        id: u64,
        connection: Option<u64>,
        scope: ClientScope,
        notice: Notice,
        request: ChunkRequest,
        step: &mut MachineStep,
    ) {
        let prepare = || {
            let conn_id = connection.ok_or(Error::Disconnected)?;
            if self.pending.len() >= MAX_IN_FLIGHT {
                return Err(Error::Busy);
            }
            notice
                .validate(&scope.host.to_string())
                .map_err(|_| Error::Invalid)?;
            let total = request
                .advertised_size(&notice)
                .map_err(|_| Error::Invalid)?;
            let next = self
                .next
                .checked_add(1)
                .filter(|value| *value < CORRELATION_BIT)
                .ok_or(Error::Busy)?;
            let correlation = next | CORRELATION_BIT;
            let body = Payload::encode_wire(&ClientRequest::ReleaseChunk {
                correlation,
                request: request.clone(),
            })
            .map_err(|_| Error::Invalid)?;
            Ok((conn_id, correlation, next, total, body))
        };
        match prepare() {
            Ok((conn_id, correlation, next, total, body)) => {
                self.next = next;
                self.pending.insert(
                    correlation,
                    Fetch {
                        id,
                        connection: conn_id,
                        scope,
                        request,
                        total,
                    },
                );
                step.commands.push(DriverCommand::SendEphemeral {
                    conn_id,
                    up: Up::Client { id: None, body },
                });
            }
            Err(error) => answer(step, id, Err(error)),
        }
    }

    pub(super) fn receive(
        &mut self,
        connection: u64,
        scope: Option<&ClientScope>,
        correlation: u64,
        body: Payload,
        step: &mut MachineStep,
    ) {
        if self.pending.get(&correlation).is_none_or(|fetch| {
            fetch.connection != connection || Some(&fetch.scope) != scope
        }) {
            return;
        }
        let fetch = self.pending.remove(&correlation).expect("current fetch");
        let result = body
            .decode::<ChunkReply>()
            .ok()
            .filter(|reply| {
                reply.request == fetch.request
                    && match &reply.answer {
                        ChunkAnswer::Ready { chunk } => {
                            chunk.total == fetch.total
                                && fetch.request.matches_chunk(chunk)
                        }
                        _ => true,
                    }
            })
            .ok_or(Error::Invalid);
        answer(step, fetch.id, result);
    }

    pub(super) fn cancel(&mut self, id: u64, step: &mut MachineStep) {
        self.pending.retain(|_, fetch| {
            if fetch.id == id {
                answer(step, id, Err(Error::Cancelled));
                return false;
            }
            true
        });
    }

    pub(super) fn disconnect_unless(
        &mut self,
        connection: Option<u64>,
        scope: Option<&ClientScope>,
        step: &mut MachineStep,
    ) {
        self.pending.retain(|_, fetch| {
            if Some(fetch.connection) != connection
                || Some(&fetch.scope) != scope
            {
                answer(step, fetch.id, Err(Error::Disconnected));
                return false;
            }
            true
        });
    }
}

fn answer(step: &mut MachineStep, id: u64, result: Result<ChunkReply, Error>) {
    step.commands
        .push(DriverCommand::AnswerReleaseChunk { id, result });
}

#[cfg(test)]
mod tests {
    use hegel::{TestCase, generators as gs};
    use heiko_crdt::dot::ReplicaId;
    use heiko_ui_client::{
        ApiVersion,
        PackageId,
        release::{FORMAT, Release, chunks::Chunk},
    };

    use super::*;

    fn fixture(scope: &ClientScope) -> (Notice, ChunkRequest) {
        let package = PackageId::new("layout");
        let digest = "a".repeat(64);
        let generation = 2.try_into().unwrap();
        (
            Notice {
                format: FORMAT,
                host: scope.host.to_string(),
                generation,
                package: package.clone(),
                publisher: "publisher".into(),
                release: Release::Published {
                    digest: digest.clone(),
                    bytes: 200,
                    api: ApiVersion::V1,
                    services: Default::default(),
                    grants: Vec::new(),
                },
            },
            ChunkRequest {
                generation,
                package,
                digest,
                offset: 16,
                length: 32,
            },
        )
    }

    #[hegel::test(test_cases = 36)]
    fn client_release_chunks_keep_a_bounded_connection_and_cancellation_model(
        tc: TestCase,
    ) {
        let mut transfers = Transfers::default();
        let mut scope = ClientScope {
            host: ReplicaId([1; 16]),
            pairing: "first".into(),
        };
        let mut connection = 7;
        let mut pending = BTreeMap::new();
        let schedule =
            tc.draw(gs::vecs(gs::integers::<u8>().max_value(8)).max_size(32));
        for (id, event) in schedule.into_iter().enumerate() {
            let id = id as u64;
            let (notice, request) = fixture(&scope);
            let mut step = MachineStep::default();
            match event {
                0 | 1 => {
                    transfers.start(
                        id,
                        Some(connection),
                        scope.clone(),
                        notice,
                        request.clone(),
                        &mut step,
                    );
                    match step.commands.as_slice() {
                        [
                            DriverCommand::SendEphemeral {
                                conn_id,
                                up: Up::Client { id: None, body },
                            },
                        ] if pending.len() < MAX_IN_FLIGHT => {
                            assert_eq!(*conn_id, connection);
                            let ClientRequest::ReleaseChunk {
                                correlation,
                                request: sent,
                            } = body.decode().unwrap()
                            else {
                                panic!("one ephemeral release range")
                            };
                            assert!(owns_correlation(correlation));
                            assert_eq!(sent, request);
                            assert!(pending.insert(correlation, id).is_none());
                        }
                        [
                            DriverCommand::AnswerReleaseChunk {
                                id: rejected,
                                result: Err(Error::Busy),
                            },
                        ] if pending.len() == MAX_IN_FLIGHT => {
                            assert_eq!(*rejected, id)
                        }
                        other => {
                            panic!("unexpected release admission {other:?}")
                        }
                    }
                }
                2 | 3 | 4 | 8 => {
                    let Some((&correlation, &owner)) =
                        pending.first_key_value()
                    else {
                        continue;
                    };
                    let reply = ChunkReply {
                        request,
                        answer: ChunkAnswer::Ready {
                            chunk: Chunk {
                                total: 200,
                                offset: if event == 4 { 17 } else { 16 },
                                bytes: vec![3; 32],
                            },
                        },
                    };
                    let body = if event == 8 {
                        use heiko_ui_client::remote::{
                            ClientReadReply,
                            ClientReadStatus,
                        };
                        Payload::encode_wire(&ClientReadReply {
                            answer: ClientReadStatus::Denied,
                        })
                        .unwrap()
                    } else {
                        Payload::encode_wire(&reply).unwrap()
                    };
                    transfers.receive(
                        if event == 3 {
                            connection - 1
                        } else {
                            connection
                        },
                        Some(&scope),
                        correlation,
                        body,
                        &mut step,
                    );
                    if event == 3 {
                        assert!(step.commands.is_empty());
                    } else {
                        pending.remove(&correlation);
                        assert_eq!(
                            step.commands,
                            [DriverCommand::AnswerReleaseChunk {
                                id: owner,
                                result: if matches!(event, 4 | 8) {
                                    Err(Error::Invalid)
                                } else {
                                    Ok(reply.clone())
                                },
                            }]
                        );
                        step.commands.clear();
                        transfers.receive(
                            connection,
                            Some(&scope),
                            correlation,
                            Payload::encode_wire(&reply).unwrap(),
                            &mut step,
                        );
                        assert!(step.commands.is_empty());
                    }
                }
                5 => {
                    let Some((_, owner)) = pending.pop_first() else {
                        continue;
                    };
                    transfers.cancel(owner, &mut step);
                    assert_eq!(
                        step.commands,
                        [DriverCommand::AnswerReleaseChunk {
                            id: owner,
                            result: Err(Error::Cancelled)
                        }]
                    );
                }
                6 => {
                    connection += 1;
                    scope.pairing = format!("device-{id}");
                    transfers.disconnect_unless(
                        Some(connection),
                        Some(&scope),
                        &mut step,
                    );
                    assert_eq!(
                        step.commands,
                        pending
                            .values()
                            .map(|&id| DriverCommand::AnswerReleaseChunk {
                                id,
                                result: Err(Error::Disconnected),
                            })
                            .collect::<Vec<_>>()
                    );
                    pending.clear();
                }
                _ => {
                    transfers.start(
                        id,
                        None,
                        scope.clone(),
                        notice,
                        request,
                        &mut step,
                    );
                    assert_eq!(
                        step.commands,
                        [DriverCommand::AnswerReleaseChunk {
                            id,
                            result: Err(Error::Disconnected)
                        }]
                    );
                }
            }
            assert_eq!(transfers.pending.len(), pending.len());
            assert!(step.outs.is_empty());
        }
    }
}
