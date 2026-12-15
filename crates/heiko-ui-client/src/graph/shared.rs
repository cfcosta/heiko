//! A shareable graph bound to an authorized host, project, and provider.

use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};

use crate::{
    RecordId,
    contract::{FieldValue, QueryKey, QueryScope},
    graph::GraphResult,
    resolve::PublicPin,
};

const FORMAT: u32 = 1;
pub const KEY: &str = "heiko.client-graph";
const MAX_BYTES: usize = 256 * 1024;

/// Issued by the trusted host/device selection. An access revision changes
/// if the published provider, project grant or pairing authority changes.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Access {
    #[n(0)]
    pub host: String,
    #[n(1)]
    pub project: String,
    #[n(2)]
    pub pin: PublicPin,
    #[n(3)]
    pub method: String,
    #[n(4)]
    pub revision: NonZeroU64,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Published {
    #[n(0)]
    format: u32,
    #[n(1)]
    access: Access,
    #[n(2)]
    generation: NonZeroU64,
    #[n(3)]
    requested: Option<RecordId>,
    #[n(4)]
    graph: GraphResult,
}

impl Published {
    /// Encodes an already authorized project graph that may be sent to all
    /// paired devices. Targeted results never enter this constructor.
    pub fn share(
        access: Access,
        generation: NonZeroU64,
        requested: Option<RecordId>,
        graph: GraphResult,
    ) -> Result<Self, String> {
        let mut publication = Self {
            format: FORMAT,
            access,
            generation,
            requested,
            graph,
        };
        publication.graph = publication.validate()?;
        publication.encode()?;
        Ok(publication)
    }

    pub fn access(&self) -> &Access {
        &self.access
    }
    pub fn graph(&self) -> &GraphResult {
        &self.graph
    }
    pub fn generation(&self) -> NonZeroU64 {
        self.generation
    }
    pub fn requested(&self) -> Option<&RecordId> {
        self.requested.as_ref()
    }

    fn validate(&self) -> Result<GraphResult, String> {
        let access = &self.access;
        if self.format != FORMAT
            || access.host.is_empty()
            || access.host.len() > 160
            || access.project.is_empty()
            || access.project.len() > 128
            || !access.pin.fingerprints_match()
        {
            return Err("invalid shared graph scope".into());
        }
        let query = access
            .pin
            .queries
            .get(&access.method)
            .ok_or("missing graph query pin")?;
        let arguments = self
            .requested
            .iter()
            .map(|id| {
                (
                    "epic".to_owned(),
                    FieldValue::String(id.as_str().to_owned()),
                )
            })
            .collect();
        self.graph
            .clone()
            .validate(
                &QueryKey {
                    scope: QueryScope {
                        host: access.host.clone(),
                        principal: String::new(),
                        project: access.project.clone(),
                        provider: access.pin.provider.clone(),
                        service: access.pin.name.clone(),
                        version: access.pin.version,
                        query: access.method.clone(),
                        arguments,
                    },
                    cursor: None,
                },
                query,
                &access.pin.row,
            )
            .map_err(|error| error.to_string())
    }

    pub fn encode(&self) -> Result<String, String> {
        let encoded =
            serde_json::to_string(self).map_err(|error| error.to_string())?;
        if encoded.len() > MAX_BYTES {
            return Err("shared project graph is too large".into());
        }
        Ok(encoded)
    }

    pub fn decode(encoded: &str) -> Result<Self, String> {
        if encoded.len() > MAX_BYTES {
            return Err("shared project graph is too large".into());
        }
        let mut graph: Self =
            serde_json::from_str(encoded).map_err(|error| error.to_string())?;
        graph.graph = graph.validate()?;
        Ok(graph)
    }
}
