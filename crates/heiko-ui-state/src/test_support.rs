//! Shared `#[cfg(test)]` fixture builders for `heiko-ui-state` unit tests.

use heiko_agent::tool::RunId;
use heiko_crdt::dot::{Hlc, ReplicaId};
use heiko_remote::{Credentials, Fingerprint};

pub(crate) fn replica(byte: u8) -> ReplicaId {
    ReplicaId::from_bytes([byte; 16])
}

pub(crate) fn run_id(id: &str) -> RunId {
    RunId(id.into())
}

pub(crate) fn hlc_stamp(device: u8, millis: u64) -> Hlc {
    Hlc::new(millis, 0, replica(device))
}

pub(crate) fn credentials(
    host_byte: u8,
    host: &str,
    fingerprint_byte: u8,
) -> Credentials {
    Credentials {
        version: 1,
        host_id: replica(host_byte),
        host: host.into(),
        address: "127.0.0.1:7443".parse().unwrap(),
        fingerprint: Fingerprint([fingerprint_byte; 32]),
        device: "d".repeat(22),
        token: "t".repeat(43),
    }
}

pub(crate) fn default_credentials() -> Credentials {
    credentials(1, "desk", 2)
}
