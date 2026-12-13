//! The phone's replica reducer (#86): the one toolkit-free entry point that
//! applies what [`crate::remote::RemoteMachine`] hands a phone frontend
//! ([`RemoteOut`]) to its [`HeadlessWorkspace`].
//!
//! The live Rune phone, the desktop's phone preview, and the deterministic
//! sync harness all call [`HeadlessWorkspace::apply_remote`]: host updates,
//! cold-start restores, a host switch's reset, and Class A / Class B
//! anti-entropy go through it alike. It says what happened
//! ([`ReplicaOutcome`]) and what the frontend must carry out — events for
//! the computer, anti-entropy ups, a replica save — and touches no widget,
//! socket, or file. What only a frontend shows (the phone's name,
//! navigation, alerts) comes back untouched as [`ReplicaOutcome::Frontend`].
//! Pairing progress is both: the reducer records it in the workspace
//! ([`HeadlessWorkspace::apply_pairing`]) and hands it on for the
//! frontend's status line.
//!
//! The replay cursor is not decided here: the machine advances it only for
//! numbered frames it decoded whole (`decode_down`), before any of them
//! reaches this reducer.

use super::{
    WorkspaceEvent,
    headless::{HeadlessWorkspace, MerkleOutcome, MerkleReplyApplied},
};
use crate::{phones::PhoneUp, remote::RemoteOut};

/// What applying one [`RemoteOut`] did to the replica.
#[derive(Debug, Clone, PartialEq)]
pub enum ReplicaOutcome {
    /// The replica or its projection changed.
    Applied,
    /// Read, and nothing to change: an in-sync heartbeat, or a Merkle round
    /// still in progress.
    Unchanged,
    /// A Merkle answer for a generation or round no longer in progress:
    /// dropped without touching the replica.
    Stale,
    /// A Merkle candidate that failed verification or decoding: dropped,
    /// the visible replica untouched; the next heartbeat starts over.
    Rejected,
    /// For the frontend to show. Everything but `Pairing` is not the
    /// replica's to apply; `Pairing` was already recorded in the workspace.
    Frontend(Box<RemoteOut>),
}

/// What [`HeadlessWorkspace::apply_remote`] asks the frontend to carry out.
#[derive(Debug, Clone, PartialEq)]
pub struct RemoteApplied {
    pub outcome: ReplicaOutcome,
    /// Events for the computer (through the remote driver).
    pub events: Vec<WorkspaceEvent>,
    /// Anti-entropy requests to send the computer.
    pub ups: Vec<PhoneUp>,
    /// The replica changed in a way `replica.cbor` must keep.
    pub persist_replica: bool,
}

impl RemoteApplied {
    fn of(outcome: ReplicaOutcome) -> Self {
        Self {
            outcome,
            events: Vec::new(),
            ups: Vec::new(),
            persist_replica: false,
        }
    }

    fn merkle(applied: MerkleReplyApplied) -> Self {
        let outcome = match applied.outcome {
            MerkleOutcome::Published => ReplicaOutcome::Applied,
            MerkleOutcome::Progressed => ReplicaOutcome::Unchanged,
            MerkleOutcome::Stale => ReplicaOutcome::Stale,
            MerkleOutcome::Rejected => ReplicaOutcome::Rejected,
        };
        Self {
            outcome,
            events: applied.events,
            ups: applied.ups,
            persist_replica: applied.mutated,
        }
    }
}

impl HeadlessWorkspace {
    /// Applies `out` from the phone's remote machine at `now` on this
    /// device's clock (see the module docs).
    pub fn apply_remote(&mut self, out: RemoteOut, now: u64) -> RemoteApplied {
        match out {
            RemoteOut::Host(update) => RemoteApplied {
                events: self.apply(&update, now).events,
                ..RemoteApplied::of(ReplicaOutcome::Applied)
            },
            RemoteOut::RestoreReplica(replica) => RemoteApplied {
                events: self.restore_replica(*replica, now),
                ..RemoteApplied::of(ReplicaOutcome::Applied)
            },
            RemoteOut::RestoreClassA(class_a) => RemoteApplied {
                events: self.restore_class_a(*class_a, now),
                ..RemoteApplied::of(ReplicaOutcome::Applied)
            },
            RemoteOut::ResetCrdt => {
                self.reset_replica();
                RemoteApplied::of(ReplicaOutcome::Applied)
            }
            RemoteOut::RootHeartbeat { generation, root } => {
                let ups = self.reconcile_heartbeat(generation, &root);
                RemoteApplied {
                    ups,
                    ..RemoteApplied::of(ReplicaOutcome::Unchanged)
                }
            }
            RemoteOut::MerkleReply {
                generation,
                domain,
                target_root,
                answers,
            } => RemoteApplied::merkle(self.apply_merkle_reply(
                generation,
                domain,
                target_root,
                &answers,
                now,
            )),
            RemoteOut::MerklePut {
                generation,
                domain,
                target_root,
                entries,
                chunks,
                deleted,
            } => RemoteApplied::merkle(self.apply_merkle_put(
                generation,
                domain,
                target_root,
                entries,
                &chunks,
                &deleted,
                now,
            )),
            RemoteOut::PersistReplica => RemoteApplied {
                persist_replica: true,
                ..RemoteApplied::of(ReplicaOutcome::Unchanged)
            },
            out @ RemoteOut::ClientScopeChanged(_) => {
                if let RemoteOut::ClientScopeChanged(scope) = &out {
                    self.bind_client_release_host(
                        scope.as_ref().map(|scope| scope.host),
                    );
                    self.bind_client_graph_peer(scope.clone());
                }
                RemoteApplied::of(ReplicaOutcome::Frontend(Box::new(out)))
            }
            RemoteOut::ClientFormSaved { scope, saved } => {
                if self.client_peer.as_ref() != Some(&scope) {
                    return RemoteApplied::of(ReplicaOutcome::Stale);
                }
                let Some(event) = self.mark_client_form_saved(&saved, now)
                else {
                    return RemoteApplied::of(ReplicaOutcome::Unchanged);
                };
                RemoteApplied {
                    events: vec![event],
                    persist_replica: true,
                    ..RemoteApplied::of(ReplicaOutcome::Applied)
                }
            }
            RemoteOut::Pairing(update) => RemoteApplied {
                events: self.apply_pairing(update.clone()),
                ..RemoteApplied::of(ReplicaOutcome::Frontend(Box::new(
                    RemoteOut::Pairing(update),
                )))
            },
            out @ (RemoteOut::PhoneName(_)
            | RemoteOut::StartPairing(_)
            | RemoteOut::NavigateBack
            | RemoteOut::ClientOperation { .. }
            | RemoteOut::ClientReleaseConnection(_)
            | RemoteOut::LegacyPageReply { .. }
            | RemoteOut::LegacyPageDisconnected
            | RemoteOut::ClientRead { .. }
            | RemoteOut::ClientOperationDiscarded { .. }
            | RemoteOut::Alert { .. }) => {
                RemoteApplied::of(ReplicaOutcome::Frontend(Box::new(out)))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use heiko_crdt::{dot::DotContext, sync::Domain};
    use heiko_remote::ReplicaId;

    use super::*;
    use crate::{
        catalog::{Catalog, Project},
        class_b::ClassBMerkle,
        pairing::PairStep,
        update::HostUpdate,
        workspace::Synced,
    };

    fn host_with_projects(names: &[&str]) -> Synced {
        let mut catalog = Catalog::default();
        for name in names {
            catalog.projects.push(Project::new(
                (*name).to_owned(),
                (*name).to_owned(),
                [],
            ));
        }
        Synced {
            catalog,
            ..Synced::default()
        }
    }

    fn phone() -> HeadlessWorkspace {
        HeadlessWorkspace::new(ReplicaId::from_bytes([3; 16]))
    }

    /// What only a frontend shows comes back untouched; the replica's own
    /// inputs never do.
    #[test]
    fn frontend_outputs_pass_through_and_replica_outputs_apply() {
        let mut ws = phone();
        for out in [
            RemoteOut::PhoneName("Pixel".into()),
            RemoteOut::StartPairing(PairStep::Welcome),
            RemoteOut::NavigateBack,
            RemoteOut::Alert {
                title: "t".into(),
                message: "m".into(),
            },
        ] {
            let applied = ws.apply_remote(out.clone(), 1);
            assert_eq!(
                applied.outcome,
                ReplicaOutcome::Frontend(Box::new(out))
            );
            assert!(applied.events.is_empty() && applied.ups.is_empty());
        }
        let host = host_with_projects(&["alpha"]);
        let applied = ws.apply_remote(
            RemoteOut::Host(HostUpdate::catalog(host.catalog.clone())),
            2,
        );
        assert_eq!(applied.outcome, ReplicaOutcome::Applied);
        assert_eq!(ws.synced.catalog.projects.len(), 1);
        let persist = ws.apply_remote(RemoteOut::PersistReplica, 3);
        assert_eq!(persist.outcome, ReplicaOutcome::Unchanged);
        assert!(persist.persist_replica);
    }

    /// Pairing progress is the workspace's as well as the frontend's: the
    /// reducer records it (a pairing finished on a pairing screen shows
    /// the computer) and still hands it on for the status line.
    #[test]
    fn pairing_updates_are_recorded_and_handed_on() {
        use crate::{
            pairing::{Computer, PairingUpdate},
            route::Route,
        };

        let mut ws = phone();
        ws.navigate(Route::Pair(PairStep::Scan));
        let computer = Computer {
            name: "desk".into(),
            address: "127.0.0.1:7000".parse().unwrap(),
            fingerprint: heiko_remote::Fingerprint([1; 32]),
            via: None,
        };
        let out = RemoteOut::Pairing(PairingUpdate::Paired(computer.clone()));
        let applied = ws.apply_remote(out.clone(), 1);
        assert_eq!(applied.outcome, ReplicaOutcome::Frontend(Box::new(out)));
        assert_eq!(ws.pairing.computer, Some(computer));
        assert_eq!(ws.route(), &Route::Pair(PairStep::Paired));
    }

    /// #78 at the reducer: a Merkle answer for no reconcile in progress, or
    /// for another generation, is `Stale` and changes nothing; one that
    /// fails verification is `Rejected` and leaves the visible replica as
    /// it was; the reconcile against the advertised generation publishes
    /// it whole (`Applied`) and asks for a replica save.
    #[test]
    fn merkle_answers_are_stale_rejected_or_published_never_partial() {
        let host = host_with_projects(&["alpha", "beta"]);
        let views = BTreeMap::new();
        let merkle = ClassBMerkle::from_synced(&host, &views);
        let root = merkle.root_digest(&host.crdt, &DotContext::new());
        let mut ws = phone();
        let before = ws.synced.clone();

        let stale = ws.apply_remote(
            RemoteOut::MerkleReply {
                generation: 1,
                domain: Domain::Catalog,
                target_root: root.catalog,
                answers: Vec::new(),
            },
            1,
        );
        assert_eq!(stale.outcome, ReplicaOutcome::Stale);

        let heartbeat = ws.apply_remote(
            RemoteOut::RootHeartbeat {
                generation: 7,
                root,
            },
            2,
        );
        assert_eq!(heartbeat.outcome, ReplicaOutcome::Unchanged);
        assert!(!heartbeat.ups.is_empty(), "drift asks for probes");
        assert_eq!(ws.reconciling_generation(), Some(7));

        let other_generation = ws.apply_remote(
            RemoteOut::MerkleReply {
                generation: 6,
                domain: Domain::Catalog,
                target_root: root.catalog,
                answers: Vec::new(),
            },
            3,
        );
        assert_eq!(other_generation.outcome, ReplicaOutcome::Stale);
        assert_eq!(ws.reconciling_generation(), Some(7));

        // Drive the reconcile with honest answers until it publishes.
        let mut ups = heartbeat.ups;
        let mut published = false;
        for _ in 0..32 {
            let Some(up) = ups.pop() else { break };
            let applied = match up {
                PhoneUp::MerkleProbe {
                    generation,
                    domain,
                    target_root,
                    prefixes,
                } => ws.apply_remote(
                    RemoteOut::MerkleReply {
                        generation,
                        domain,
                        target_root,
                        answers: merkle.answer_probe(domain, &prefixes),
                    },
                    4,
                ),
                PhoneUp::MerkleFetch {
                    generation,
                    domain,
                    target_root,
                    keys,
                } => {
                    let (entries, deleted) = merkle.answer_fetch(domain, &keys);
                    ws.apply_remote(
                        RemoteOut::MerklePut {
                            generation,
                            domain,
                            target_root,
                            entries,
                            chunks: Vec::new(),
                            deleted,
                        },
                        4,
                    )
                }
                _ => continue,
            };
            assert_ne!(applied.outcome, ReplicaOutcome::Rejected);
            if applied.outcome == ReplicaOutcome::Applied {
                assert!(applied.persist_replica);
                published = true;
            } else {
                assert_eq!(
                    ws.synced.catalog, before.catalog,
                    "no partial state"
                );
            }
            ups.extend(applied.ups);
        }
        assert!(published, "the reconcile publishes the advertised state");
        assert_eq!(ws.synced.catalog.projects.len(), 2);
        assert_eq!(ws.reconciling_generation(), None);

        // A forged answer for a fresh reconcile is rejected whole.
        let moved = host_with_projects(&["gamma"]);
        let moved_merkle = ClassBMerkle::from_synced(&moved, &views);
        let moved_root =
            moved_merkle.root_digest(&moved.crdt, &DotContext::new());
        let shown = ws.synced.clone();
        let heartbeat = ws.apply_remote(
            RemoteOut::RootHeartbeat {
                generation: 8,
                root: moved_root,
            },
            5,
        );
        let Some(PhoneUp::MerkleProbe {
            generation,
            domain,
            target_root,
            prefixes,
        }) = heartbeat
            .ups
            .into_iter()
            .find(|up| matches!(up, PhoneUp::MerkleProbe { .. }))
        else {
            panic!("drift asks for a probe");
        };
        let forged = ws.apply_remote(
            RemoteOut::MerkleReply {
                generation,
                domain,
                target_root,
                // Answers from the old tree do not verify against the new root.
                answers: merkle.answer_probe(domain, &prefixes),
            },
            6,
        );
        assert_eq!(forged.outcome, ReplicaOutcome::Rejected);
        assert_eq!(ws.synced, shown, "a rejected candidate changes nothing");
        assert_eq!(ws.reconciling_generation(), None);
    }
}
