//! Native preview diagnostics. These values are outside the client SDK.

use serde::{Deserialize, Serialize};

use crate::{PackageId, RecordRef};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SourceSpan {
    pub file: String,
    pub line: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Control {
    pub key: String,
    pub provider: PackageId,
    pub service: String,
    pub project: String,
    pub command: String,
    pub record: RecordRef,
    pub source: SourceSpan,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Inspection {
    pub package: PackageId,
    pub role: String,
    pub query_state: String,
    pub viewport: [serde_json::Number; 2],
    pub fixture_digest: String,
    pub clock_ms: u64,
    pub step: u64,
    pub event: String,
    pub target: Option<Control>,
    pub pending: Option<String>,
    pub refusal: Option<String>,
    pub visible_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replay {
    pub version: u8,
    pub package: PackageId,
    pub package_digest: String,
    pub fixture_digest: String,
    pub inspection_digest: String,
    pub file: String,
    pub test: String,
    pub hegel: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub replay: Replay,
    pub inspection: Inspection,
}
