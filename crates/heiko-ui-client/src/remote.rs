//! Shared wire values for authenticated client services.

use serde::{Deserialize, Serialize};

use crate::{
    PackageId,
    operation::{OperationId, Status},
};

/// The service body carries no host or pairing identity.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub enum ClientRequest {
    Command {
        package: PackageId,
        frozen: Vec<u8>,
    },
    Lookup {
        correlation: u64,
        package: PackageId,
        project: String,
        operation: OperationId,
    },
    Consume {
        correlation: u64,
        package: PackageId,
        project: String,
        operation: OperationId,
        status: Status,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientConsumedReply {
    pub operation: OperationId,
    pub project: String,
    pub consumed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientStatusReply {
    pub operation: OperationId,
    pub project: String,
    pub answer: ClientStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ClientStatus {
    Report { status: Status },
    Unavailable,
}
