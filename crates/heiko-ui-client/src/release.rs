//! Public release metadata travels independently of executable client bytes.

use std::{
    collections::{BTreeMap, BTreeSet},
    num::NonZeroU64,
};

use serde::{Deserialize, Serialize};

use crate::{
    ApiVersion,
    PackageId,
    bundle::MAX_BUNDLE_BYTES,
    contract::{Service, ServiceContract, unique_names},
    imports::valid_alias,
    resolve::PublicPin,
};

pub const FORMAT: u32 = 1;
pub const MAX_NOTICE_BYTES: usize = 64 * 1024;
const MAX_SERVICES: usize = 32;
const MAX_GRANTS: usize = 256;

/// Reserved under `Catalog.plugin_data` to keep the catalog wire shape stable.
pub const CATALOG_KEY: &str = "heiko.client-release";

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
pub struct Notice {
    #[n(0)]
    pub format: u32,
    #[n(1)]
    pub host: String,
    #[n(2)]
    pub generation: NonZeroU64,
    #[n(3)]
    pub package: PackageId,
    #[n(4)]
    pub publisher: String,
    #[n(5)]
    pub release: Release,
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
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Release {
    #[n(0)]
    Published {
        #[n(0)]
        digest: String,
        #[n(1)]
        bytes: u64,
        #[n(2)]
        api: ApiVersion,
        #[serde(deserialize_with = "unique_names")]
        #[cbor(n(3), with = "crate::cbor_unique_map")]
        services: BTreeMap<String, PublicPin>,
        #[n(4)]
        grants: Vec<Grant>,
    },
    #[n(1)]
    Withdrawn,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    #[n(0)]
    pub provider: PackageId,
    #[n(1)]
    pub service: String,
    #[n(2)]
    pub operation: Operation,
}

#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    minicbor::Encode,
    minicbor::Decode,
)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub enum Operation {
    #[n(0)]
    Query(#[n(0)] String),
    #[n(1)]
    Command(#[n(0)] String),
}

/// The notice names the grant requirements without disclosing a person's
/// grants, project IDs or permissions configuration.
pub fn required_grants(services: &BTreeMap<String, PublicPin>) -> Vec<Grant> {
    services
        .values()
        .flat_map(|pin| {
            pin.queries
                .keys()
                .cloned()
                .map(Operation::Query)
                .chain(pin.commands.keys().cloned().map(Operation::Command))
                .map(|operation| Grant {
                    provider: pin.provider.clone(),
                    service: pin.name.clone(),
                    operation,
                })
        })
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl Notice {
    pub fn decode(encoded: &str) -> Result<Self, String> {
        if encoded.len() > MAX_NOTICE_BYTES {
            return Err("client release notice exceeds its size limit".into());
        }
        serde_json::from_str(encoded).map_err(|error| error.to_string())
    }

    pub fn validate(&self, authenticated_host: &str) -> Result<(), String> {
        if self.format != FORMAT {
            return Err("unsupported client release format".into());
        }
        if self.host != authenticated_host || !identity(&self.host) {
            return Err("client release belongs to a different host".into());
        }
        if !identity(self.package.as_str()) || !identity(&self.publisher) {
            return Err("invalid client release identity".into());
        }
        if let Release::Published {
            digest,
            bytes,
            services,
            grants,
            ..
        } = &self.release
        {
            if digest.len() != 64
                || !digest.bytes().all(|byte| {
                    byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
                })
            {
                return Err("invalid client release digest".into());
            }
            if !(1..=MAX_BUNDLE_BYTES as u64).contains(bytes)
                || services.len() > MAX_SERVICES
                || grants.len() > MAX_GRANTS
            {
                return Err("client release exceeds its size limits".into());
            }
            for (alias, pin) in services {
                let (_, service) = pin
                    .name
                    .split_once('.')
                    .filter(|(owner, local)| {
                        crate::contract::is_identifier(owner)
                            && crate::contract::is_identifier(local)
                    })
                    .ok_or_else(|| {
                        format!("{alias}: invalid public service name")
                    })?;
                if !valid_alias(alias)
                    || !identity(pin.provider.as_str())
                    || !pin.fingerprints_match()
                {
                    return Err(format!("{alias}: invalid public service pin"));
                }
                ServiceContract(BTreeMap::from([(
                    service.to_owned(),
                    Service {
                        version: pin.version,
                        scope: pin.scope,
                        row: pin.row.clone(),
                        queries: pin.queries.clone(),
                        commands: pin.commands.clone(),
                    },
                )]))
                .validate_pin()
                .map_err(|error| format!("{alias}: {error}"))?;
            }
            if *grants != required_grants(services) {
                return Err(
                    "client release grants do not match its public pins".into(),
                );
            }
        }
        if serde_json::to_vec(self)
            .map_err(|error| error.to_string())?
            .len()
            > MAX_NOTICE_BYTES
        {
            return Err("client release notice exceeds its size limit".into());
        }
        Ok(())
    }
}

fn identity(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 160
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_')
        })
}
